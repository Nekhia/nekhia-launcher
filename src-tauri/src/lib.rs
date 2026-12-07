use mc_launcher_core::{
    prelude::{InstallRequest, Launcher, ProgressEvent},
    progress::InstallStage,
};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

mod microsoft_auth;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct InstallProgressUpdate {
    profile_id: String,
    version_id: String,
    stage: String,
    task_label: Option<String>,
    received: Option<u64>,
    total: Option<u64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InstallProfileResult {
    profile_id: String,
    version_id: String,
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
    }
}

#[tauri::command]
async fn install_minecraft_profile(
    app: AppHandle,
    profile_id: String,
    version_id: String,
) -> Result<InstallProfileResult, String> {
    validate_profile_id(&profile_id)?;
    validate_version_id(&version_id)?;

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
        let mut reporter = |event| {
            let update = progress_update(&event_profile_id, &event_version_id, event);
            if let Err(error) = event_app.emit("minecraft-install-progress", update) {
                eprintln!("Impossible d’envoyer la progression d’installation : {error}");
            }
        };

        launcher.install_with_progress(InstallRequest::vanilla(version_id), &mut reporter)
    })
    .await
    .map_err(|error| format!("La tâche d’installation a échoué : {error}"))?
    .map_err(|error| format!("Échec de l’installation de Minecraft : {error}"))?;

    Ok(InstallProfileResult {
        profile_id,
        version_id: result.version_id,
    })
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(microsoft_auth::MicrosoftAuthState::default())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![
            install_minecraft_profile,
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
    use super::{validate_profile_id, validate_version_id};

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
}
