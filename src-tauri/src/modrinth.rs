use super::validate_profile_id;
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use tauri::{AppHandle, Manager};

const API_BASE: &str = "https://api.modrinth.com/v2";
const CDN_HOST: &str = "cdn.modrinth.com";
const MAX_DEPENDENCY_DEPTH: u8 = 2;
const MAX_MOD_SIZE: u64 = 256 * 1024 * 1024;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModHit {
    project_id: String,
    title: String,
    description: String,
    icon_url: Option<String>,
    downloads: u64,
    author: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledMod {
    file_name: String,
    size: u64,
}

#[derive(Deserialize)]
struct SearchResponse {
    hits: Vec<SearchHit>,
}

#[derive(Deserialize)]
struct SearchHit {
    project_id: String,
    title: String,
    description: String,
    icon_url: Option<String>,
    downloads: u64,
    author: String,
}

#[derive(Deserialize)]
struct ModVersion {
    version_type: String,
    files: Vec<ModFile>,
    dependencies: Vec<ModDependency>,
}

#[derive(Deserialize)]
struct ModFile {
    url: String,
    filename: String,
    primary: bool,
    size: u64,
    hashes: ModHashes,
}

#[derive(Deserialize)]
struct ModHashes {
    sha1: String,
}

#[derive(Deserialize)]
struct ModDependency {
    project_id: Option<String>,
    dependency_type: String,
}

fn http_client() -> Result<Client, String> {
    Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(120))
        .user_agent("Nekhia/nekhia-launcher/0.1.0")
        .build()
        .map_err(|error| format!("Impossible de préparer la connexion à Modrinth : {error}"))
}

// Quilt can load Fabric mods, so both families are accepted for it.
fn loader_categories(loader: &str) -> Result<Vec<&'static str>, String> {
    match loader {
        "fabric" => Ok(vec!["fabric"]),
        "quilt" => Ok(vec!["quilt", "fabric"]),
        "forge" => Ok(vec!["forge"]),
        "neoforge" => Ok(vec!["neoforge"]),
        _ => Err("Choisis un loader (Fabric, Quilt, Forge ou NeoForge) sur ce profil pour installer des mods.".into()),
    }
}

fn validate_project_id(project_id: &str) -> Result<(), String> {
    if !project_id.is_empty()
        && project_id.len() <= 32
        && project_id
            .chars()
            .all(|character| character.is_ascii_alphanumeric())
    {
        Ok(())
    } else {
        Err("Identifiant de projet Modrinth invalide.".to_string())
    }
}

fn validate_mod_file_name(file_name: &str) -> Result<(), String> {
    let is_plain_name = Path::new(file_name)
        .file_name()
        .and_then(|name| name.to_str())
        == Some(file_name);
    let is_valid = is_plain_name
        && file_name.len() <= 128
        && file_name.to_ascii_lowercase().ends_with(".jar")
        && !file_name.contains(['/', '\\', ':']);
    if is_valid {
        Ok(())
    } else {
        Err("Nom de fichier de mod invalide.".to_string())
    }
}

fn validate_cdn_url(url: &str) -> Result<(), String> {
    let parsed = url::Url::parse(url).map_err(|_| "URL de téléchargement invalide.".to_string())?;
    if parsed.scheme() == "https" && parsed.host_str() == Some(CDN_HOST) {
        Ok(())
    } else {
        Err("Le fichier n’est pas hébergé par le CDN officiel de Modrinth.".to_string())
    }
}

fn mods_directory(app: &AppHandle, profile_id: &str) -> Result<PathBuf, String> {
    validate_profile_id(profile_id)?;
    let directory = app
        .path()
        .app_data_dir()
        .map_err(|error| format!("Impossible d’accéder au dossier de l’application : {error}"))?
        .join("minecraft")
        .join("profiles")
        .join(profile_id)
        .join("mods");
    fs::create_dir_all(&directory)
        .map_err(|error| format!("Impossible de préparer le dossier des mods : {error}"))?;
    Ok(directory)
}

fn search(query: &str, minecraft_version: &str, loader: &str) -> Result<Vec<ModHit>, String> {
    let categories = loader_categories(loader)?
        .iter()
        .map(|category| format!("categories:{category}"))
        .collect::<Vec<_>>();
    let facets = serde_json::json!([
        ["project_type:mod"],
        [format!("versions:{minecraft_version}")],
        categories,
        ["client_side:required", "client_side:optional"],
    ])
    .to_string();

    let response: SearchResponse = http_client()?
        .get(format!("{API_BASE}/search"))
        .query(&[
            ("query", query),
            ("facets", facets.as_str()),
            ("limit", "20"),
        ])
        .send()
        .and_then(|response| response.error_for_status())
        .map_err(|error| format!("La recherche Modrinth a échoué : {error}"))?
        .json()
        .map_err(|error| format!("Réponse Modrinth illisible : {error}"))?;

    Ok(response
        .hits
        .into_iter()
        .map(|hit| ModHit {
            project_id: hit.project_id,
            title: hit.title,
            description: hit.description,
            icon_url: hit.icon_url,
            downloads: hit.downloads,
            author: hit.author,
        })
        .collect())
}

fn pick_version(
    client: &Client,
    project_id: &str,
    minecraft_version: &str,
    loaders: &[&str],
) -> Result<ModVersion, String> {
    let loaders_json = serde_json::to_string(loaders).map_err(|error| error.to_string())?;
    let game_versions_json =
        serde_json::to_string(&[minecraft_version]).map_err(|error| error.to_string())?;
    let versions: Vec<ModVersion> = client
        .get(format!("{API_BASE}/project/{project_id}/version"))
        .query(&[
            ("loaders", loaders_json.as_str()),
            ("game_versions", game_versions_json.as_str()),
        ])
        .send()
        .and_then(|response| response.error_for_status())
        .map_err(|error| format!("Impossible de récupérer les versions du mod : {error}"))?
        .json()
        .map_err(|error| format!("Réponse Modrinth illisible : {error}"))?;

    let mut versions = versions.into_iter();
    let first = versions.next();
    // The API lists the newest first; prefer the newest stable release.
    let release = first
        .as_ref()
        .filter(|version| version.version_type == "release")
        .is_some();
    if release {
        return first.ok_or_else(no_compatible_version);
    }
    versions
        .find(|version| version.version_type == "release")
        .or(first)
        .ok_or_else(no_compatible_version)
}

fn no_compatible_version() -> String {
    "Aucune version de ce mod n’est compatible avec ce profil.".to_string()
}

fn download_file(client: &Client, file: &ModFile, destination: &Path) -> Result<(), String> {
    validate_mod_file_name(&file.filename)?;
    validate_cdn_url(&file.url)?;
    if file.size > MAX_MOD_SIZE {
        return Err("Le fichier du mod est anormalement volumineux.".to_string());
    }

    let bytes = client
        .get(&file.url)
        .send()
        .and_then(|response| response.error_for_status())
        .map_err(|error| format!("Le téléchargement du mod a échoué : {error}"))?
        .bytes()
        .map_err(|error| format!("Le téléchargement du mod a échoué : {error}"))?;
    if bytes.len() as u64 != file.size
        || !format!("{:x}", Sha1::digest(&bytes)).eq_ignore_ascii_case(&file.hashes.sha1)
    {
        return Err(format!(
            "Le fichier {} est corrompu (somme de contrôle invalide).",
            file.filename
        ));
    }

    let partial = destination.with_extension("jar.part");
    fs::write(&partial, &bytes)
        .and_then(|_| fs::rename(&partial, destination))
        .map_err(|error| {
            let _ = fs::remove_file(&partial);
            format!("Impossible d’enregistrer le mod : {error}")
        })
}

fn install(
    client: &Client,
    mods_dir: &Path,
    project_id: &str,
    minecraft_version: &str,
    loaders: &[&str],
    depth: u8,
    visited: &mut HashSet<String>,
    installed: &mut Vec<String>,
) -> Result<(), String> {
    validate_project_id(project_id)?;
    if !visited.insert(project_id.to_string()) {
        return Ok(());
    }

    let version = pick_version(client, project_id, minecraft_version, loaders)?;
    let file = version
        .files
        .iter()
        .find(|file| file.primary)
        .or(version.files.first())
        .ok_or_else(no_compatible_version)?;
    validate_mod_file_name(&file.filename)?;
    download_file(client, file, &mods_dir.join(&file.filename))?;
    installed.push(file.filename.clone());

    if depth < MAX_DEPENDENCY_DEPTH {
        for dependency in version
            .dependencies
            .iter()
            .filter(|dependency| dependency.dependency_type == "required")
        {
            if let Some(dependency_id) = &dependency.project_id {
                install(
                    client,
                    mods_dir,
                    dependency_id,
                    minecraft_version,
                    loaders,
                    depth + 1,
                    visited,
                    installed,
                )?;
            }
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn search_modrinth_mods(
    query: String,
    minecraft_version: String,
    loader: String,
) -> Result<Vec<ModHit>, String> {
    super::validate_version_id(&minecraft_version)?;
    tauri::async_runtime::spawn_blocking(move || search(query.trim(), &minecraft_version, &loader))
        .await
        .map_err(|error| format!("La recherche a échoué : {error}"))?
}

#[tauri::command]
pub async fn install_modrinth_mod(
    app: AppHandle,
    profile_id: String,
    project_id: String,
    minecraft_version: String,
    loader: String,
) -> Result<Vec<String>, String> {
    super::validate_version_id(&minecraft_version)?;
    let mods_dir = mods_directory(&app, &profile_id)?;
    tauri::async_runtime::spawn_blocking(move || {
        let loaders = loader_categories(&loader)?;
        let client = http_client()?;
        let mut installed = Vec::new();
        install(
            &client,
            &mods_dir,
            &project_id,
            &minecraft_version,
            &loaders,
            0,
            &mut HashSet::new(),
            &mut installed,
        )?;
        Ok(installed)
    })
    .await
    .map_err(|error| format!("L’installation du mod a échoué : {error}"))?
}

#[tauri::command]
pub fn list_profile_mods(app: AppHandle, profile_id: String) -> Result<Vec<InstalledMod>, String> {
    let mods_dir = mods_directory(&app, &profile_id)?;
    let mut mods = fs::read_dir(&mods_dir)
        .map_err(|error| format!("Impossible de lire le dossier des mods : {error}"))?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let file_name = entry.file_name().to_string_lossy().into_owned();
            validate_mod_file_name(&file_name).ok()?;
            let size = entry.metadata().ok()?.len();
            Some(InstalledMod { file_name, size })
        })
        .collect::<Vec<_>>();
    mods.sort_by_key(|installed| installed.file_name.to_ascii_lowercase());
    Ok(mods)
}

#[tauri::command]
pub fn remove_profile_mod(
    app: AppHandle,
    profile_id: String,
    file_name: String,
) -> Result<(), String> {
    validate_mod_file_name(&file_name)?;
    let mods_dir = mods_directory(&app, &profile_id)?;
    fs::remove_file(mods_dir.join(file_name))
        .map_err(|error| format!("Impossible de supprimer le mod : {error}"))
}

#[cfg(test)]
mod tests {
    use super::{loader_categories, validate_cdn_url, validate_mod_file_name};

    #[test]
    fn mod_file_names_cannot_escape_the_mods_folder() {
        assert!(validate_mod_file_name("sodium-fabric-0.6.jar").is_ok());
        assert!(validate_mod_file_name("../evil.jar").is_err());
        assert!(validate_mod_file_name("sub\\evil.jar").is_err());
        assert!(validate_mod_file_name("payload.exe").is_err());
    }

    #[test]
    fn downloads_are_limited_to_the_modrinth_cdn() {
        assert!(validate_cdn_url("https://cdn.modrinth.com/data/a/versions/b/mod.jar").is_ok());
        assert!(validate_cdn_url("http://cdn.modrinth.com/mod.jar").is_err());
        assert!(validate_cdn_url("https://cdn.modrinth.com.evil.test/mod.jar").is_err());
    }

    #[test]
    fn mods_require_a_supported_loader() {
        assert!(loader_categories("fabric").is_ok());
        assert_eq!(loader_categories("forge").unwrap(), vec!["forge"]);
        assert_eq!(loader_categories("neoforge").unwrap(), vec!["neoforge"]);
        assert!(loader_categories("vanilla").is_err());
    }
}
