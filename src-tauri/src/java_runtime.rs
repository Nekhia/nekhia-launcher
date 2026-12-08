use mc_launcher_core::{
    runtime::get_executable_path,
    types::runtime_types::{PlatformManifestJson, RuntimeListJson},
};
use reqwest::blocking::Client;
use sha1::{Digest, Sha1};
use std::{
    fs,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    time::Duration,
};
use url::Url;

const MOJANG_RUNTIME_MANIFEST_URL: &str = "https://launchermeta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json";
const MAX_MANIFEST_SIZE: u64 = 32 * 1024 * 1024;
const MAX_RUNTIME_FILE_SIZE: u64 = 2 * 1024 * 1024 * 1024;

fn runtime_platform(os: &str, arch: &str) -> Option<&'static str> {
    match (os, arch) {
        ("windows", "x86") => Some("windows-x86"),
        ("windows", "x86_64") => Some("windows-x64"),
        ("windows", "aarch64") => Some("windows-arm64"),
        ("linux", "x86") => Some("linux-i386"),
        ("linux", "x86_64") => Some("linux"),
        ("macos", "x86_64") => Some("mac-os"),
        ("macos", "aarch64") => Some("mac-os-arm64"),
        _ => None,
    }
}

pub(super) fn supports_platform(os: &str, arch: &str) -> bool {
    runtime_platform(os, arch).is_some()
}

fn validate_relative_path(value: &str) -> Result<PathBuf, String> {
    if value.is_empty()
        || value.starts_with('/')
        || value.starts_with('\\')
        || value.contains('\\')
        || value.contains(':')
        || value.contains('\0')
        || value
            .split('/')
            .any(|component| component.is_empty() || component == "." || component == "..")
    {
        return Err("Chemin de fichier Java invalide reçu des métadonnées Mojang.".to_string());
    }

    Ok(PathBuf::from(value))
}

fn ensure_runtime_directory(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => Err(format!(
            "Un élément inattendu bloque le dossier du runtime Java : {}",
            path.display()
        )),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir(path)
                .map_err(|error| format!("Impossible de créer le dossier Java : {error}"))?;
            ensure_runtime_directory(path)
        }
        Err(error) => Err(format!(
            "Impossible de vérifier le dossier Java {} : {error}",
            path.display()
        )),
    }
}

fn ensure_runtime_parent_directories(
    runtime_root: &Path,
    relative_path: &Path,
) -> Result<(), String> {
    let mut directory = runtime_root.to_path_buf();
    ensure_runtime_directory(&directory)?;
    if let Some(parent) = relative_path.parent() {
        for component in parent.components() {
            match component {
                Component::Normal(value) => {
                    directory.push(value);
                    ensure_runtime_directory(&directory)?;
                }
                _ => return Err("Chemin de fichier Java invalide.".to_string()),
            }
        }
    }
    Ok(())
}

fn resolve_link_target(
    runtime_root: &Path,
    relative_link: &Path,
    target: &str,
) -> Result<PathBuf, String> {
    if target.is_empty()
        || target.starts_with('/')
        || target.starts_with('\\')
        || target.contains('\\')
        || target.contains(':')
        || target.contains('\0')
    {
        return Err("Cible de lien Java invalide reçue des métadonnées Mojang.".to_string());
    }

    let mut resolved = runtime_root.to_path_buf();
    if let Some(parent) = relative_link.parent() {
        for component in parent.components() {
            match component {
                Component::Normal(value) => resolved.push(value),
                _ => return Err("Chemin de lien Java invalide.".to_string()),
            }
        }
    }

    for component in Path::new(target).components() {
        match component {
            Component::Normal(value) => resolved.push(value),
            Component::CurDir => {}
            Component::ParentDir if resolved != runtime_root => {
                resolved.pop();
            }
            _ => return Err("Cible de lien Java invalide.".to_string()),
        }
    }

    if resolved.starts_with(runtime_root) {
        Ok(resolved)
    } else {
        Err("La cible d’un lien Java sort du dossier du runtime.".to_string())
    }
}

fn validate_https_url(value: &str) -> Result<(), String> {
    let url = Url::parse(value)
        .map_err(|error| format!("URL de téléchargement Mojang invalide : {error}"))?;
    if url.scheme() != "https" || url.host_str().is_none() {
        return Err("Les fichiers Java doivent être téléchargés en HTTPS.".to_string());
    }
    Ok(())
}

fn validate_sha1(value: &str) -> Result<(), String> {
    if value.len() != 40 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("Une empreinte SHA-1 du runtime Java est invalide.".to_string());
    }
    Ok(())
}

fn sha1_file(path: &Path) -> Result<String, String> {
    let mut file = fs::File::open(path)
        .map_err(|error| format!("Impossible de lire {} : {error}", path.display()))?;
    let mut hasher = Sha1::new();
    let mut buffer = [0_u8; 64 * 1024];

    loop {
        let bytes_read = file
            .read(&mut buffer)
            .map_err(|error| format!("Impossible de vérifier {} : {error}", path.display()))?;
        if bytes_read == 0 {
            break;
        }
        hasher.update(&buffer[..bytes_read]);
    }

    Ok(format!("{:x}", hasher.finalize()))
}

fn runtime_file_matches(
    path: &Path,
    expected_size: u64,
    expected_sha1: &str,
) -> Result<bool, String> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(format!(
                "Impossible de vérifier le fichier Java {} : {error}",
                path.display()
            ));
        }
    };
    if metadata.file_type().is_symlink() {
        return Err(format!(
            "Un fichier inattendu est présent dans le runtime Java : {}",
            path.display()
        ));
    }
    if !metadata.is_file() || metadata.len() != expected_size {
        return Ok(false);
    }

    Ok(sha1_file(path)?.eq_ignore_ascii_case(expected_sha1))
}

fn download_runtime_file(
    client: &Client,
    url: &str,
    runtime_root: &Path,
    destination: &Path,
    expected_size: u64,
    expected_sha1: &str,
) -> Result<(), String> {
    validate_https_url(url)?;
    validate_sha1(expected_sha1)?;
    if destination.strip_prefix(runtime_root).is_err() {
        return Err("Le chemin du runtime Java sort de son dossier prévu.".to_string());
    }
    if expected_size > MAX_RUNTIME_FILE_SIZE {
        return Err("Un fichier du runtime Java dépasse la taille autorisée.".to_string());
    }
    if runtime_file_matches(destination, expected_size, expected_sha1)? {
        return Ok(());
    }
    if destination.parent().is_some() {
        ensure_runtime_parent_directories(
            runtime_root,
            destination
                .strip_prefix(runtime_root)
                .map_err(|_| "Chemin de fichier Java invalide.".to_string())?,
        )?;
    }

    let mut response = client
        .get(url)
        .send()
        .map_err(|error| format!("Impossible de télécharger le runtime Java : {error}"))?;
    if response.url().scheme() != "https" || !response.status().is_success() {
        return Err(format!(
            "Le serveur Mojang n’a pas fourni le fichier Java attendu : {}.",
            response.status()
        ));
    }

    let mut file = fs::File::create(destination).map_err(|error| {
        format!(
            "Impossible d’écrire le runtime Java {} : {error}",
            destination.display()
        )
    })?;
    let mut hasher = Sha1::new();
    let mut downloaded = 0_u64;
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let bytes_read = response
            .read(&mut buffer)
            .map_err(|error| format!("Le téléchargement du runtime Java a échoué : {error}"))?;
        if bytes_read == 0 {
            break;
        }
        downloaded = downloaded
            .checked_add(bytes_read as u64)
            .ok_or_else(|| "Taille de téléchargement Java invalide.".to_string())?;
        if downloaded > expected_size {
            return Err("Un fichier téléchargé dépasse la taille annoncée par Mojang.".to_string());
        }
        file.write_all(&buffer[..bytes_read])
            .map_err(|error| format!("Impossible d’écrire le runtime Java : {error}"))?;
        hasher.update(&buffer[..bytes_read]);
    }

    if downloaded != expected_size {
        return Err(format!(
            "Taille incorrecte pour un fichier Java : {downloaded} octets reçus, {expected_size} attendus."
        ));
    }
    let actual_sha1 = format!("{:x}", hasher.finalize());
    if !actual_sha1.eq_ignore_ascii_case(expected_sha1) {
        return Err("L’empreinte d’un fichier Java téléchargé ne correspond pas.".to_string());
    }
    file.sync_all()
        .map_err(|error| format!("Impossible de finaliser le fichier Java : {error}"))?;
    Ok(())
}

#[cfg(unix)]
fn mark_runtime_file_executable(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;

    let mut permissions = fs::metadata(path)
        .map_err(|error| format!("Impossible de lire les permissions Java : {error}"))?
        .permissions();
    permissions.set_mode(permissions.mode() | 0o111);
    fs::set_permissions(path, permissions)
        .map_err(|error| format!("Impossible de rendre Java exécutable : {error}"))
}

#[cfg(not(unix))]
fn mark_runtime_file_executable(_path: &Path) -> Result<(), String> {
    Ok(())
}

fn create_runtime_link(
    runtime_root: &Path,
    relative_link: &Path,
    target: &str,
) -> Result<(), String> {
    let link_path = runtime_root.join(relative_link);
    let target_path = resolve_link_target(runtime_root, relative_link, target)?;
    ensure_runtime_parent_directories(runtime_root, relative_link)?;

    match fs::symlink_metadata(&link_path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            if fs::read_link(&link_path)
                .map_err(|error| format!("Impossible de lire un lien Java : {error}"))?
                == Path::new(target)
            {
                return Ok(());
            }
            #[cfg(windows)]
            if link_path.is_dir() {
                fs::remove_dir(&link_path)
                    .map_err(|error| format!("Impossible de remplacer un lien Java : {error}"))?;
            } else {
                fs::remove_file(&link_path)
                    .map_err(|error| format!("Impossible de remplacer un lien Java : {error}"))?;
            }
            #[cfg(not(windows))]
            fs::remove_file(&link_path)
                .map_err(|error| format!("Impossible de remplacer un lien Java : {error}"))?;
        }
        Ok(metadata) if cfg!(windows) && metadata.is_file() && target_path.is_file() => {
            fs::copy(&target_path, &link_path).map_err(|error| {
                format!("Impossible de mettre à jour un fichier Java : {error}")
            })?;
            return Ok(());
        }
        Ok(_) => {
            return Err(format!(
                "Un fichier inattendu bloque un lien du runtime Java : {}",
                link_path.display()
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("Impossible de vérifier un lien Java : {error}")),
    }

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, &link_path)
            .map_err(|error| format!("Impossible de créer un lien Java : {error}"))
    }

    #[cfg(windows)]
    {
        let create_link = if target_path.is_dir() {
            std::os::windows::fs::symlink_dir(target, &link_path)
        } else {
            std::os::windows::fs::symlink_file(target, &link_path)
        };
        match create_link {
            Ok(()) => Ok(()),
            Err(link_error) if target_path.is_file() => {
                fs::copy(&target_path, &link_path)
                    .map(|_| ())
                    .map_err(|copy_error| {
                        format!(
                            "Impossible de créer ou de copier un fichier Java (lien : {link_error}; copie : {copy_error})."
                        )
                    })
            }
            Err(error) => Err(format!("Impossible de créer un lien Java : {error}")),
        }
    }

    #[cfg(not(any(unix, windows)))]
    {
        let _ = target_path;
        Err(
            "Les liens du runtime Java ne sont pas pris en charge sur cette plateforme."
                .to_string(),
        )
    }
}

pub(super) fn install_mojang_java_runtime(
    component: &str,
    minecraft_dir: &Path,
) -> Result<PathBuf, String> {
    let platform = runtime_platform(std::env::consts::OS, std::env::consts::ARCH)
        .ok_or_else(|| "Cette plateforme ne possède pas de runtime Java Mojang.".to_string())?;
    let client = Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(300))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.url().scheme() == "https" {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .user_agent("NekhiaLauncher/0.1")
        .build()
        .map_err(|error| format!("Impossible de préparer le téléchargement Java : {error}"))?;
    let runtime_list: RuntimeListJson = client
        .get(MOJANG_RUNTIME_MANIFEST_URL)
        .send()
        .map_err(|error| format!("Impossible de récupérer les runtimes Mojang : {error}"))?
        .error_for_status()
        .map_err(|error| format!("Mojang a refusé le manifeste des runtimes : {error}"))?
        .json()
        .map_err(|error| format!("Le manifeste des runtimes Mojang est invalide : {error}"))?;
    let manifest_entry = runtime_list
        .get(platform)
        .and_then(|runtimes| runtimes.get(component))
        .and_then(|entries| entries.first())
        .ok_or_else(|| {
            format!("Le runtime Java {component} n’est pas disponible pour {platform}.")
        })?;
    validate_https_url(&manifest_entry.manifest.url)?;
    validate_sha1(&manifest_entry.manifest.sha1)?;
    let manifest_size = u64::try_from(manifest_entry.manifest.size)
        .map_err(|_| "La taille du manifeste Java est invalide.".to_string())?;
    if manifest_size > MAX_MANIFEST_SIZE {
        return Err("Le manifeste Java dépasse la taille autorisée.".to_string());
    }

    let response = client
        .get(&manifest_entry.manifest.url)
        .send()
        .map_err(|error| format!("Impossible de récupérer le manifeste Java : {error}"))?;
    if response.url().scheme() != "https" || !response.status().is_success() {
        return Err(format!(
            "Mojang n’a pas fourni le manifeste Java attendu : {}.",
            response.status()
        ));
    }
    let mut manifest_bytes = Vec::new();
    response
        .take(MAX_MANIFEST_SIZE + 1)
        .read_to_end(&mut manifest_bytes)
        .map_err(|error| format!("Impossible de lire le manifeste Java : {error}"))?;
    if manifest_bytes.len() as u64 != manifest_size {
        return Err("La taille du manifeste Java ne correspond pas.".to_string());
    }
    let manifest_sha1 = format!("{:x}", Sha1::digest(&manifest_bytes));
    if !manifest_sha1.eq_ignore_ascii_case(&manifest_entry.manifest.sha1) {
        return Err("L’empreinte du manifeste Java ne correspond pas.".to_string());
    }
    let manifest: PlatformManifestJson = serde_json::from_slice(&manifest_bytes)
        .map_err(|error| format!("Le manifeste Java est invalide : {error}"))?;

    fs::create_dir_all(minecraft_dir)
        .map_err(|error| format!("Impossible de préparer le dossier Minecraft : {error}"))?;
    let runtime_base = minecraft_dir.join("runtime");
    ensure_runtime_directory(&runtime_base)?;
    let runtime_root = runtime_base.join(component).join(platform).join(component);
    let mut current = runtime_base.clone();
    for part in [component, platform, component] {
        current.push(part);
        ensure_runtime_directory(&current)?;
    }
    let mut links = Vec::new();

    for (relative_path, entry) in manifest.files {
        let relative_path = validate_relative_path(&relative_path)?;
        let destination = runtime_root.join(&relative_path);
        match entry.r#type.as_deref() {
            Some("directory") => {
                ensure_runtime_parent_directories(&runtime_root, &relative_path)?;
                ensure_runtime_directory(&destination)?;
            }
            Some("file") => {
                ensure_runtime_parent_directories(&runtime_root, &relative_path)?;
                let download = entry
                    .downloads
                    .as_ref()
                    .and_then(|downloads| downloads.get("raw"))
                    .ok_or_else(|| {
                        format!(
                            "Le fichier Java {} n’a pas de version raw.",
                            destination.display()
                        )
                    })?;
                let expected_size = u64::try_from(download.size)
                    .map_err(|_| "La taille d’un fichier Java est invalide.".to_string())?;
                download_runtime_file(
                    &client,
                    &download.url,
                    &runtime_root,
                    &destination,
                    expected_size,
                    &download.sha1,
                )?;
                if entry.executable == Some(true) {
                    mark_runtime_file_executable(&destination)?;
                }
            }
            Some("link") => {
                let target = entry.target.ok_or_else(|| {
                    format!("Le lien Java {} n’a pas de cible.", destination.display())
                })?;
                resolve_link_target(&runtime_root, &relative_path, &target)?;
                links.push((relative_path, target));
            }
            Some(other) => return Err(format!("Type de fichier Java inconnu : {other}.")),
            None => {
                return Err(format!(
                    "Type de fichier Java manquant pour {}.",
                    destination.display()
                ));
            }
        }
    }

    for (relative_link, target) in links {
        create_runtime_link(&runtime_root, &relative_link, &target)?;
    }

    get_executable_path(component, minecraft_dir)
        .filter(|path| path.is_file())
        .ok_or_else(|| {
            "Le runtime Java a été téléchargé, mais son exécutable est introuvable.".to_string()
        })
}

#[cfg(test)]
mod tests {
    use super::{
        resolve_link_target, runtime_file_matches, runtime_platform, validate_relative_path,
    };
    use std::path::Path;
    use std::{env, fs};

    #[test]
    fn maps_only_supported_runtime_platforms() {
        assert_eq!(runtime_platform("windows", "x86_64"), Some("windows-x64"));
        assert_eq!(runtime_platform("linux", "x86_64"), Some("linux"));
        assert_eq!(runtime_platform("linux", "aarch64"), None);
    }

    #[test]
    fn rejects_paths_that_escape_the_runtime() {
        assert!(validate_relative_path("bin/java").is_ok());
        assert!(validate_relative_path("../outside").is_err());
        assert!(validate_relative_path("bin/../../outside").is_err());
        assert!(validate_relative_path("C:/outside").is_err());
    }

    #[test]
    fn link_targets_must_remain_inside_the_runtime() {
        let root = Path::new("runtime/component");
        let link = Path::new("lib/example");
        assert!(resolve_link_target(root, link, "../bin/java").is_ok());
        assert!(resolve_link_target(root, link, "../../outside").is_err());
        assert!(resolve_link_target(root, link, "/outside").is_err());
    }

    #[test]
    fn cached_runtime_files_require_the_expected_size_and_checksum() {
        let file_path =
            env::temp_dir().join(format!("nekhia-runtime-test-{}-sha1", std::process::id()));
        fs::write(&file_path, b"abc").unwrap();

        assert!(
            runtime_file_matches(&file_path, 3, "a9993e364706816aba3e25717850c26c9cd0d89d")
                .unwrap()
        );
        assert!(
            !runtime_file_matches(&file_path, 4, "a9993e364706816aba3e25717850c26c9cd0d89d")
                .unwrap()
        );
        assert!(
            !runtime_file_matches(&file_path, 3, "0000000000000000000000000000000000000000")
                .unwrap()
        );
        fs::remove_file(file_path).unwrap();
    }
}
