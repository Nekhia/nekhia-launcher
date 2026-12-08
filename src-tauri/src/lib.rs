use mc_launcher_core::{
    account::Account,
    core::version::VersionJson,
    install::{
        assets::{AssetIndexJson, asset_index_path},
        client::install_version_files,
        loader::{InstallerInvocation, run_loader_installer},
        request::InstallResult,
        vanilla::plan_vanilla_downloads,
    },
    loader::{LoaderKind, forge, neoforge},
    net::download::{DownloadPlan, DownloadTask, execute_plan},
    prelude::{
        InstallRequest, JavaInstallPolicy, LaunchOptions, Launcher, LoaderSpec, LoaderVersion,
        ProgressEvent,
    },
    progress::{InstallStage, ProgressReporter},
};
use serde::Serialize;
use std::{
    collections::HashSet,
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_opener::OpenerExt;

mod java_runtime;
mod microsoft_auth;
mod modrinth;

#[derive(Default)]
struct MinecraftLaunchState {
    is_running: Arc<AtomicBool>,
}

struct ResetMinecraftLaunchState(Arc<AtomicBool>);

impl Drop for ResetMinecraftLaunchState {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct InstallProgressUpdate {
    profile_id: String,
    version_id: String,
    stage: String,
    task_label: Option<String>,
    received: Option<u64>,
    total: Option<u64>,
    percent: Option<u8>,
}

// Libraries and the client jar take this share of the overall bar; assets take the rest.
const LIBRARIES_PROGRESS_SHARE: f64 = 20.0;

struct InstallTracker {
    minecraft_dir: PathBuf,
    version_id: String,
    libraries_total: Option<usize>,
    libraries_done: usize,
    assets_total: Option<usize>,
    assets_done: usize,
}

impl InstallTracker {
    fn new(minecraft_dir: PathBuf, version_id: String) -> Self {
        Self {
            minecraft_dir,
            version_id,
            libraries_total: None,
            libraries_done: 0,
            assets_total: None,
            assets_done: 0,
        }
    }

    fn observe(&mut self, launcher: &Launcher, event: &ProgressEvent) -> Option<u8> {
        let (label, finished) = match event {
            ProgressEvent::TaskStarted { label, .. } => (label, false),
            ProgressEvent::TaskSkipped { label, .. } | ProgressEvent::TaskFinished { label } => {
                (label, true)
            }
            _ => return self.percent(),
        };
        let is_asset_object = label.starts_with("asset ");
        let is_asset_index = label.starts_with("assets index");

        if self.libraries_total.is_none() {
            self.libraries_total =
                launcher
                    .load_version(&self.version_id)
                    .ok()
                    .and_then(|version| {
                        plan_vanilla_downloads(&version, &self.minecraft_dir)
                            .ok()
                            .map(|plan| plan.tasks.len())
                    });
        }

        if finished {
            if is_asset_object {
                self.assets_done += 1;
            } else {
                self.libraries_done += 1;
            }
        }
        if finished && is_asset_index {
            self.assets_total = self.read_assets_total(launcher);
        }
        self.percent()
    }

    fn read_assets_total(&self, launcher: &Launcher) -> Option<usize> {
        let version = launcher.load_version(&self.version_id).ok()?;
        let index_id = version.asset_index?.id;
        let bytes = fs::read(asset_index_path(&self.minecraft_dir, &index_id)).ok()?;
        let index: AssetIndexJson = serde_json::from_slice(&bytes).ok()?;
        Some(index.objects.len())
    }

    fn percent(&self) -> Option<u8> {
        let libraries_total = self.libraries_total?.max(1);
        let libraries_ratio = (self.libraries_done as f64 / libraries_total as f64).min(1.0);
        let percent = match self.assets_total {
            None => LIBRARIES_PROGRESS_SHARE * libraries_ratio,
            Some(0) => 100.0,
            Some(assets_total) => {
                let assets_ratio = (self.assets_done as f64 / assets_total as f64).min(1.0);
                LIBRARIES_PROGRESS_SHARE + (100.0 - LIBRARIES_PROGRESS_SHARE) * assets_ratio
            }
        };
        Some(percent.floor().min(100.0) as u8)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InstallProfileResult {
    profile_id: String,
    version_id: String,
    launch_version_id: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct MinecraftProcessStarted {
    profile_id: String,
    version_id: String,
}

fn parse_loader(loader: Option<&str>) -> Result<Option<LoaderSpec>, String> {
    match loader {
        None | Some("vanilla") => Ok(None),
        Some("fabric") => Ok(Some(LoaderSpec::Fabric {
            version: LoaderVersion::LatestStable,
        })),
        Some("quilt") => Ok(Some(LoaderSpec::Quilt {
            version: LoaderVersion::LatestStable,
        })),
        Some("forge") => Ok(Some(LoaderSpec::Forge {
            version: LoaderVersion::LatestStable,
        })),
        Some("neoforge") => Ok(Some(LoaderSpec::NeoForge {
            version: LoaderVersion::LatestStable,
        })),
        Some(_) => Err("Loader non pris en charge.".to_string()),
    }
}

// L’installeur Forge/NeoForge refuse de s’exécuter sans ce fichier du launcher officiel.
fn ensure_launcher_profiles(minecraft_dir: &Path) -> Result<(), String> {
    let path = minecraft_dir.join("launcher_profiles.json");
    if path.exists() {
        return Ok(());
    }
    fs::create_dir_all(minecraft_dir)
        .and_then(|_| fs::write(&path, r#"{"profiles":{},"version":3}"#))
        .map_err(|error| format!("Impossible de préparer {} : {error}", path.display()))
}

fn install_java_loader(
    launcher: &Launcher,
    minecraft_version: &str,
    loader: LoaderKind,
    java: PathBuf,
    reporter: &mut dyn ProgressReporter,
) -> Result<InstallResult, String> {
    let (name, loader_version, url, version_id) = match loader {
        LoaderKind::Forge => {
            let versions = forge::list_forge_versions().map_err(|error| error.to_string())?;
            let version = forge::latest_for_minecraft(&versions, minecraft_version)
                .map_err(|error| error.to_string())?;
            let id =
                forge::forge_installed_version_id(version).map_err(|error| error.to_string())?;
            (
                "forge",
                version.to_string(),
                forge::installer_url(version),
                id,
            )
        }
        LoaderKind::NeoForge => {
            let versions = neoforge::list_neoforge_versions().map_err(|error| error.to_string())?;
            let version = neoforge::latest_for_minecraft(&versions, minecraft_version)
                .map_err(|error| error.to_string())?;
            let id = neoforge::neoforge_installed_version_id(minecraft_version, version);
            (
                "neoforge",
                version.to_string(),
                neoforge::installer_url(version),
                id,
            )
        }
        _ => return Err("Loader Java non pris en charge.".to_string()),
    };
    validate_version_id(&loader_version)?;
    validate_version_id(&version_id)?;
    let installer_path = launcher
        .minecraft_dir()
        .join("versions")
        .join(".installers")
        .join(format!("{name}-{loader_version}-installer.jar"));
    let plan = DownloadPlan {
        tasks: vec![DownloadTask {
            url,
            destination: installer_path.clone(),
            checksum: None,
            label: format!("{name} installer {loader_version}"),
        }],
    };
    reporter.report(ProgressEvent::StageStarted {
        stage: InstallStage::LoaderInstall,
    });
    execute_plan(&plan, reporter)
        .map_err(|error| format!("Téléchargement de l’installeur : {error}"))?;
    run_loader_installer(&InstallerInvocation {
        loader,
        java_executable: java,
        installer_path,
        minecraft_dir: launcher.minecraft_dir().to_path_buf(),
    })
    .map_err(|error| format!("Échec de l’installeur {name} : {error}"))?;
    let version = launcher
        .load_version(&version_id)
        .map_err(|error| format!("Impossible de charger les métadonnées du loader : {error}"))?;
    install_version_files(&version, launcher.minecraft_dir(), reporter)
        .map_err(|error| format!("Échec du téléchargement des fichiers du loader : {error}"))?;
    Ok(InstallResult { version_id })
}

fn validate_profile_id(profile_id: &str) -> Result<(), String> {
    let bytes = profile_id.as_bytes();
    let valid = bytes.len() == 36
        && bytes.iter().enumerate().all(|(index, byte)| {
            if [8, 13, 18, 23].contains(&index) {
                *byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        });

    if valid {
        Ok(())
    } else {
        Err("Identifiant de profil invalide.".to_string())
    }
}

fn parse_server_address(address: &str) -> Result<(String, u16), String> {
    let invalid = || {
        "Adresse de serveur invalide (ex. play.exemple.fr ou play.exemple.fr:25566).".to_string()
    };
    let (host, port) = match address.trim().rsplit_once(':') {
        Some((host, port)) => (host, port.parse::<u16>().map_err(|_| invalid())?),
        None => (address.trim(), 25565),
    };
    let is_valid = port != 0
        && !host.is_empty()
        && !host.starts_with('-')
        && host.len() <= 253
        && host.chars().all(|character| {
            character.is_ascii_alphanumeric() || character == '.' || character == '-'
        });
    if is_valid {
        Ok((host.to_string(), port))
    } else {
        Err(invalid())
    }
}

fn validate_offline_username(username: &str) -> Result<(), String> {
    let is_valid = (3..=16).contains(&username.len())
        && username
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '_');
    if is_valid {
        Ok(())
    } else {
        Err(
            "Le pseudo hors ligne doit faire 3 à 16 caractères (lettres, chiffres ou _)."
                .to_string(),
        )
    }
}

fn validate_version_id(version_id: &str) -> Result<(), String> {
    let valid = !version_id.is_empty()
        && version_id.len() <= 64
        && version_id != "."
        && version_id != ".."
        && version_id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || ".-_".contains(character));

    if valid {
        Ok(())
    } else {
        Err("Identifiant de version Minecraft invalide.".to_string())
    }
}

fn parse_java_major_version(output: &str) -> Option<i32> {
    let version = output.lines().find_map(|line| {
        let opening_quote = line.find('"')?;
        let version_start = &line[opening_quote + 1..];
        let closing_quote = version_start.find('"')?;
        Some(&version_start[..closing_quote])
    })?;
    let first_part = version.split('.').next()?;
    let major_part = if first_part == "1" {
        version.split('.').nth(1)?
    } else {
        first_part
    };
    let major_digits = major_part
        .chars()
        .take_while(|character| character.is_ascii_digit())
        .collect::<String>();

    major_digits.parse().ok()
}

fn read_java_major_version(executable: &Path) -> Result<i32, String> {
    let output = Command::new(executable)
        .arg("-version")
        .output()
        .map_err(|error| {
            format!(
                "Impossible de vérifier Java depuis {} : {error}",
                executable.display()
            )
        })?;
    if !output.status.success() {
        return Err(format!(
            "La vérification de Java depuis {} a échoué avec le statut {:?}.",
            executable.display(),
            output.status
        ));
    }

    let version_output = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    parse_java_major_version(&version_output).ok_or_else(|| {
        format!(
            "La version Java de {} n’a pas pu être lue.",
            executable.display()
        )
    })
}

fn find_java_executable(required_major_version: Option<i32>) -> Result<PathBuf, String> {
    let executable_name = if cfg!(windows) { "java.exe" } else { "java" };
    let mut candidates = Vec::new();

    if let Some(java_home) = env::var_os("JAVA_HOME") {
        candidates.push(PathBuf::from(java_home).join("bin").join(executable_name));
    }
    if let Some(path) = env::var_os("PATH") {
        candidates.extend(
            env::split_paths(&path)
                .filter(|directory| !directory.as_os_str().is_empty())
                .map(|directory| directory.join(executable_name)),
        );
    }

    let mut checked = HashSet::new();
    let mut detected_versions = Vec::new();
    let mut probe_errors = Vec::new();

    for candidate in candidates {
        if !checked.insert(candidate.clone()) || !candidate.is_file() {
            continue;
        }

        let major_version = match read_java_major_version(&candidate) {
            Ok(version) => version,
            Err(error) => {
                probe_errors.push(error);
                continue;
            }
        };
        detected_versions.push(major_version);

        if required_major_version.is_some_and(|required| required != major_version) {
            continue;
        }

        return Ok(prefer_windowless_java(candidate));
    }

    detected_versions.sort_unstable();
    detected_versions.dedup();
    let detected = if detected_versions.is_empty() {
        String::new()
    } else {
        format!(
            " Versions détectées : {}.",
            detected_versions
                .iter()
                .map(i32::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let details = if probe_errors.is_empty() {
        String::new()
    } else {
        format!(" Détails : {}.", probe_errors.join("; "))
    };

    match required_major_version {
        Some(required) => Err(format!(
            "Cette version de Minecraft nécessite Java {required}. Configure une installation compatible dans JAVA_HOME ou PATH.{detected}{details}"
        )),
        None => Err(format!(
            "Java est introuvable. Installe-le et configure JAVA_HOME ou PATH.{details}"
        )),
    }
}

fn prefer_windowless_java(java_executable: PathBuf) -> PathBuf {
    if cfg!(windows) {
        let javaw_executable = java_executable.with_file_name("javaw.exe");
        if javaw_executable.is_file() {
            return javaw_executable;
        }
    }
    java_executable
}

fn validate_java_component(component: &str) -> Result<(), String> {
    let valid = !component.is_empty()
        && component.len() <= 64
        && component != "."
        && component != ".."
        && component
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || ".-_".contains(character));

    if valid {
        Ok(())
    } else {
        Err("Composant de runtime Java invalide.".to_string())
    }
}

fn supports_mojang_java_runtime(os: &str, arch: &str) -> bool {
    java_runtime::supports_platform(os, arch)
}

fn ensure_java_runtime(
    minecraft_dir: &Path,
    version: &VersionJson,
    on_install: impl FnOnce(),
) -> Result<Option<PathBuf>, String> {
    let Some(java_version) = version.java_version.as_ref() else {
        return Ok(None);
    };
    validate_java_component(&java_version.component)?;
    if !supports_mojang_java_runtime(env::consts::OS, env::consts::ARCH) {
        return Err(format!(
            "L’installation automatique de Java n’est pas encore disponible pour {} sur {}.",
            env::consts::ARCH,
            env::consts::OS
        ));
    }

    let required_major_version = java_version.major_version;
    if let Some(executable) =
        mc_launcher_core::runtime::get_executable_path(&java_version.component, minecraft_dir)
    {
        if executable.is_file()
            && read_java_major_version(&executable).ok() == Some(required_major_version)
        {
            return Ok(Some(executable));
        }
    }

    on_install();
    let executable =
        java_runtime::install_mojang_java_runtime(&java_version.component, minecraft_dir)?;
    let installed_major_version = read_java_major_version(&executable)?;
    if installed_major_version != required_major_version {
        return Err(format!(
            "Le runtime Java installé est en version {installed_major_version}, mais Minecraft exige Java {required_major_version}."
        ));
    }

    Ok(Some(executable))
}

fn progress_update(
    profile_id: &str,
    version_id: &str,
    event: ProgressEvent,
) -> InstallProgressUpdate {
    let (stage, task_label, received, total) = match event {
        ProgressEvent::StageStarted { stage } => {
            let stage = match stage {
                InstallStage::ResolveVersion => "ResolveVersion",
                InstallStage::DownloadLibraries => "DownloadLibraries",
                InstallStage::DownloadAssets => "DownloadAssets",
                InstallStage::InstallRuntime => "InstallRuntime",
                InstallStage::ExtractNatives => "ExtractNatives",
                InstallStage::LoaderInstall => "LoaderInstall",
                InstallStage::Verify => "Verify",
            };
            (stage.to_string(), None, None, None)
        }
        ProgressEvent::TaskStarted { label, .. } => {
            ("TaskStarted".to_string(), Some(label), None, None)
        }
        ProgressEvent::TaskSkipped { label, .. } => {
            ("TaskSkipped".to_string(), Some(label), None, None)
        }
        ProgressEvent::TaskFinished { label } => {
            ("TaskFinished".to_string(), Some(label), None, None)
        }
        ProgressEvent::BytesReceived {
            label,
            received,
            total,
        } => (
            "BytesReceived".to_string(),
            Some(label),
            Some(received),
            total,
        ),
    };

    InstallProgressUpdate {
        profile_id: profile_id.to_string(),
        version_id: version_id.to_string(),
        stage,
        task_label,
        received,
        total,
        percent: None,
    }
}

#[tauri::command]
async fn install_minecraft_profile(
    app: AppHandle,
    profile_id: String,
    version_id: String,
    loader: Option<String>,
) -> Result<InstallProfileResult, String> {
    validate_profile_id(&profile_id)?;
    validate_version_id(&version_id)?;
    let loader_spec = parse_loader(loader.as_deref())?;
    let minecraft_version = version_id.clone();
    let minecraft_dir = app
        .path()
        .app_data_dir()
        .map_err(|error| format!("Impossible d’accéder au dossier de l’application : {error}"))?
        .join("minecraft");
    let launcher = Launcher::new(minecraft_dir);
    let event_app = app.clone();
    let event_profile_id = profile_id.clone();
    let event_version_id = version_id.clone();

    let result = tauri::async_runtime::spawn_blocking(move || {
        let mut tracker = InstallTracker::new(
            launcher.minecraft_dir().to_path_buf(),
            event_version_id.clone(),
        );
        let mut reporter = |event: ProgressEvent| {
            let percent = tracker.observe(&launcher, &event);
            let mut update = progress_update(&event_profile_id, &event_version_id, event);
            update.percent = percent;
            if let Err(error) = event_app.emit("minecraft-install-progress", update) {
                eprintln!("Impossible d’envoyer la progression d’installation : {error}");
            }
        };

        let java_loader = match &loader_spec {
            Some(LoaderSpec::Forge { .. }) => Some(LoaderKind::Forge),
            Some(LoaderSpec::NeoForge { .. }) => Some(LoaderKind::NeoForge),
            _ => None,
        };
        let install_result = if let Some(loader) = java_loader {
            launcher
                .install_with_progress(
                    InstallRequest {
                        minecraft_version: version_id.clone(),
                        loader: None,
                        java: JavaInstallPolicy::Auto,
                    },
                    &mut reporter,
                )
                .map_err(|error| format!("Échec de l’installation de Minecraft : {error}"))?;
            let vanilla = launcher.load_version(&version_id).map_err(|error| {
                format!("Impossible de charger les métadonnées Minecraft : {error}")
            })?;
            let java = ensure_java_runtime(launcher.minecraft_dir(), &vanilla, || {
                reporter(ProgressEvent::StageStarted {
                    stage: InstallStage::InstallRuntime,
                });
            })?
            .ok_or_else(|| "Runtime Java introuvable pour l’installeur.".to_string())?;
            ensure_launcher_profiles(launcher.minecraft_dir())?;
            install_java_loader(&launcher, &version_id, loader, java, &mut reporter)?
        } else {
            launcher
                .install_with_progress(
                    InstallRequest {
                        minecraft_version: version_id,
                        loader: loader_spec,
                        java: JavaInstallPolicy::Auto,
                    },
                    &mut reporter,
                )
                .map_err(|error| format!("Échec de l’installation de Minecraft : {error}"))?
        };

        let installed_version =
            launcher
                .load_version(&install_result.version_id)
                .map_err(|error| {
                    format!("Impossible de charger les métadonnées Minecraft : {error}")
                })?;
        let runtime_version_id = install_result.version_id.clone();
        ensure_java_runtime(launcher.minecraft_dir(), &installed_version, || {
            let update = progress_update(
                &event_profile_id,
                &runtime_version_id,
                ProgressEvent::StageStarted {
                    stage: InstallStage::InstallRuntime,
                },
            );
            if let Err(error) = event_app.emit("minecraft-install-progress", update) {
                eprintln!("Impossible d’envoyer la progression d’installation : {error}");
            }
        })?;

        Ok::<_, String>(install_result)
    })
    .await
    .map_err(|error| format!("La tâche d’installation a échoué : {error}"))?
    .map_err(|error| format!("Échec de l’installation de Minecraft : {error}"))?;

    Ok(InstallProfileResult {
        profile_id,
        version_id: minecraft_version,
        launch_version_id: result.version_id,
    })
}

#[tauri::command]
async fn launch_minecraft_profile(
    app: AppHandle,
    auth_state: tauri::State<'_, microsoft_auth::MicrosoftAuthState>,
    launch_state: tauri::State<'_, MinecraftLaunchState>,
    profile_id: String,
    version_id: String,
    offline_username: Option<String>,
    server: Option<String>,
) -> Result<(), String> {
    validate_profile_id(&profile_id)?;
    validate_version_id(&version_id)?;
    let server = server.as_deref().map(parse_server_address).transpose()?;
    let account = match offline_username {
        Some(username) => {
            validate_offline_username(&username)?;
            Account::offline(username)
        }
        None => {
            let credentials = microsoft_auth::get_launch_credentials(&auth_state)?;
            Account::Microsoft {
                username: credentials.username,
                uuid: credentials.uuid,
                access_token: credentials.access_token,
            }
        }
    };
    let minecraft_dir = app
        .path()
        .app_data_dir()
        .map_err(|error| format!("Impossible d’accéder au dossier de l’application : {error}"))?
        .join("minecraft");
    let event_app = app.clone();

    if launch_state
        .is_running
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Err("Minecraft est déjà en cours d’exécution.".to_string());
    }

    let active_launch = launch_state.is_running.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let _reset_launch_state = ResetMinecraftLaunchState(active_launch);
        let launcher = Launcher::new(&minecraft_dir);
        let version = launcher
            .load_version(&version_id)
            .map_err(|error| format!("Impossible de charger Minecraft {version_id} : {error}"))?;
        let java_executable = match ensure_java_runtime(&minecraft_dir, &version, || {
            let update = progress_update(
                &profile_id,
                &version_id,
                ProgressEvent::StageStarted {
                    stage: InstallStage::InstallRuntime,
                },
            );
            if let Err(error) = event_app.emit("minecraft-install-progress", update) {
                eprintln!("Impossible d’envoyer la progression d’installation : {error}");
            }
        })? {
            Some(executable) => prefer_windowless_java(executable),
            None => find_java_executable(None)?,
        };
        let game_directory = minecraft_dir.join("profiles").join(&profile_id);
        fs::create_dir_all(&game_directory).map_err(|error| {
            format!("Impossible de préparer le dossier du profil Minecraft : {error}")
        })?;
        // Les versions récentes déclarent --quickPlayMultiplayer ; les anciennes utilisent --server.
        let supports_quick_play =
            format!("{:?}", version.arguments.game).contains("quickPlayMultiplayer");
        let legacy_server = match (&server, supports_quick_play) {
            (Some((host, port)), false) => Some((host.clone(), Some(*port))),
            _ => None,
        };
        let mut launch_command = launcher
            .build_launch_command_from_version(
                &version,
                LaunchOptions {
                    account,
                    java_executable: Some(java_executable.clone()),
                    game_directory: Some(game_directory),
                    launcher_name: "NekhiaLauncher".to_string(),
                    launcher_version: env!("CARGO_PKG_VERSION").to_string(),
                    server: legacy_server,
                    ..LaunchOptions::default()
                },
            )
            .map_err(|error| format!("Impossible de préparer le lancement : {error}"))?;
        if let (Some((host, port)), true) = (&server, supports_quick_play) {
            launch_command.args.extend([
                "--quickPlayMultiplayer".to_string(),
                format!("{host}:{port}"),
            ]);
        }
        let mut process = Command::new(&launch_command.executable);
        process
            .args(&launch_command.args)
            .current_dir(&launch_command.working_dir)
            .envs(launch_command.env.iter().map(|(key, value)| (key, value)));
        let mut child = process.spawn().map_err(|error| {
            format!(
                "Impossible de démarrer Java depuis {} : {error}",
                java_executable.display()
            )
        })?;
        if let Err(error) = event_app.emit(
            "minecraft-process-started",
            MinecraftProcessStarted {
                profile_id,
                version_id,
            },
        ) {
            eprintln!("Impossible de notifier le démarrage de Minecraft : {error}");
        }
        let status = child.wait().map_err(|error| {
            format!("Impossible d’attendre la fermeture de Minecraft : {error}")
        })?;

        if status.success() {
            Ok(())
        } else if let Some(code) = status.code() {
            Err(format!("Minecraft s’est fermé avec le code {code}."))
        } else {
            Err("Le processus Minecraft a été interrompu.".to_string())
        }
    })
    .await;

    result.map_err(|error| format!("La tâche de lancement a échoué : {error}"))?
}

#[tauri::command]
fn open_profile_folder(app: AppHandle, profile_id: String) -> Result<(), String> {
    validate_profile_id(&profile_id)?;
    let game_directory = app
        .path()
        .app_data_dir()
        .map_err(|error| format!("Impossible d’accéder au dossier de l’application : {error}"))?
        .join("minecraft")
        .join("profiles")
        .join(&profile_id);
    fs::create_dir_all(game_directory.join("mods"))
        .map_err(|error| format!("Impossible de préparer le dossier du profil : {error}"))?;
    app.opener()
        .open_path(game_directory.to_string_lossy(), None::<&str>)
        .map_err(|error| format!("Impossible d’ouvrir le dossier du profil : {error}"))
}

fn remove_profile_directory(minecraft_dir: &Path, profile_id: &str) -> Result<(), String> {
    validate_profile_id(profile_id)?;
    let profiles_dir = minecraft_dir.join("profiles");
    let profile_dir = profiles_dir.join(profile_id);
    for path in [&profiles_dir, &profile_dir] {
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(format!(
                    "Impossible de vérifier {} : {error}",
                    path.display()
                ));
            }
        };
        #[cfg(windows)]
        let is_link = {
            use std::os::windows::fs::MetadataExt;
            metadata.file_attributes() & 0x400 != 0
        };
        #[cfg(not(windows))]
        let is_link = metadata.file_type().is_symlink();
        if is_link || !metadata.is_dir() {
            return Err(format!(
                "Suppression refusée : {} n’est pas un dossier ordinaire.",
                path.display()
            ));
        }
    }
    fs::remove_dir_all(&profile_dir)
        .map_err(|error| format!("Impossible de supprimer les fichiers du profil : {error}"))
}

#[tauri::command]
async fn remove_profile_files(
    app: AppHandle,
    launch_state: tauri::State<'_, MinecraftLaunchState>,
    profile_id: String,
) -> Result<(), String> {
    validate_profile_id(&profile_id)?;
    let minecraft_dir = app
        .path()
        .app_data_dir()
        .map_err(|error| format!("Impossible d’accéder au dossier de l’application : {error}"))?
        .join("minecraft");
    if launch_state
        .is_running
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Err("Ferme Minecraft avant de supprimer les fichiers d’un profil.".to_string());
    }
    let active = launch_state.is_running.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = ResetMinecraftLaunchState(active);
        remove_profile_directory(&minecraft_dir, &profile_id)
    })
    .await
    .map_err(|error| format!("La suppression des fichiers a échoué : {error}"))?
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(microsoft_auth::MicrosoftAuthState::default())
        .manage(MinecraftLaunchState::default())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![
            install_minecraft_profile,
            launch_minecraft_profile,
            open_profile_folder,
            remove_profile_files,
            modrinth::search_modrinth_mods,
            modrinth::install_modrinth_mod,
            modrinth::list_profile_mods,
            modrinth::remove_profile_mod,
            microsoft_auth::begin_microsoft_login,
            microsoft_auth::complete_microsoft_login,
            microsoft_auth::cancel_microsoft_login,
            microsoft_auth::get_minecraft_account,
            microsoft_auth::logout_minecraft
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::{
        parse_java_major_version, parse_loader, parse_server_address, remove_profile_directory,
        supports_mojang_java_runtime, validate_java_component, validate_offline_username,
        validate_profile_id, validate_version_id,
    };

    #[test]
    fn parses_server_addresses() {
        assert_eq!(
            parse_server_address("play.exemple.fr").unwrap(),
            ("play.exemple.fr".to_string(), 25565)
        );
        assert_eq!(
            parse_server_address(" 192.168.1.5:25566 ").unwrap(),
            ("192.168.1.5".to_string(), 25566)
        );
        for invalid in [
            "", "a b", "host:0", "host:abc", "--demo", "host:1:2", ":25565",
        ] {
            assert!(parse_server_address(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn removes_only_the_requested_profile_directory() {
        let root = std::env::temp_dir().join(format!(
            "nekhia-profile-delete-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let profile_id = "123e4567-e89b-12d3-a456-426614174000";
        let other_id = "123e4567-e89b-12d3-a456-426614174001";
        let profile = root.join("profiles").join(profile_id);
        let other = root.join("profiles").join(other_id);
        std::fs::create_dir_all(profile.join("saves")).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(profile.join("saves").join("world.dat"), b"world").unwrap();
        std::fs::write(other.join("keep.txt"), b"keep").unwrap();
        std::fs::write(root.join("shared.txt"), b"shared").unwrap();

        assert!(remove_profile_directory(&root, "../outside").is_err());
        assert!(profile.exists());
        remove_profile_directory(&root, profile_id).unwrap();
        assert!(!profile.exists());
        assert!(other.join("keep.txt").is_file());
        assert!(root.join("shared.txt").is_file());
        remove_profile_directory(&root, profile_id).unwrap();

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn profile_id_must_be_a_uuid() {
        assert!(validate_profile_id("123e4567-e89b-12d3-a456-426614174000").is_ok());
        assert!(validate_profile_id("../../outside").is_err());
    }

    #[test]
    fn version_id_cannot_be_a_path() {
        assert!(validate_version_id("1.21.11").is_ok());
        assert!(validate_version_id("../outside").is_err());
    }

    #[test]
    fn offline_username_follows_minecraft_rules() {
        assert!(validate_offline_username("Steve_01").is_ok());
        assert!(validate_offline_username("ab").is_err());
        assert!(validate_offline_username("name with space").is_err());
    }

    #[test]
    fn loader_names_are_whitelisted() {
        assert!(matches!(parse_loader(None), Ok(None)));
        assert!(matches!(parse_loader(Some("fabric")), Ok(Some(_))));
        assert!(matches!(
            parse_loader(Some("forge")),
            Ok(Some(super::LoaderSpec::Forge { .. }))
        ));
        assert!(matches!(
            parse_loader(Some("neoforge")),
            Ok(Some(super::LoaderSpec::NeoForge { .. }))
        ));
        assert!(parse_loader(Some("../evil")).is_err());
    }

    #[test]
    fn parses_legacy_and_modern_java_versions() {
        assert_eq!(
            parse_java_major_version("openjdk version \"21.0.5\" 2024-10-15"),
            Some(21)
        );
        assert_eq!(
            parse_java_major_version("java version \"1.8.0_452\""),
            Some(8)
        );
        assert_eq!(parse_java_major_version("version unavailable"), None);
    }

    #[test]
    fn java_runtime_component_cannot_escape_its_directory() {
        assert!(validate_java_component("java-runtime-gamma").is_ok());
        assert!(validate_java_component("../outside").is_err());
    }

    #[test]
    fn mojang_runtime_platforms_are_limited_to_supported_architectures() {
        assert!(supports_mojang_java_runtime("windows", "x86_64"));
        assert!(supports_mojang_java_runtime("linux", "x86_64"));
        assert!(!supports_mojang_java_runtime("linux", "aarch64"));
    }
}
