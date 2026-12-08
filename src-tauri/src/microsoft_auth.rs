use std::{
    net::SocketAddr,
    sync::Mutex,
    time::{Duration, Instant},
};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rand::{RngCore, rngs::OsRng};
use reqwest::blocking::{Client, Response};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use tauri::State;
use tiny_http::{Header, Response as HttpResponse, Server};
use url::Url;

const CLIENT_ID: &str = "373a51ae-34c5-4bff-b945-c30b1e3fedd4";
const AUTHORIZATION_ENDPOINT: &str =
    "https://login.microsoftonline.com/consumers/oauth2/v2.0/authorize";
const TOKEN_ENDPOINT: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/token";
const MICROSOFT_SCOPE: &str = "XboxLive.signin offline_access";

#[derive(Default)]
pub struct MicrosoftAuthState {
    pending_login: Mutex<Option<PendingLogin>>,
    session: Mutex<Option<AuthSession>>,
}

struct PendingLogin {
    server: Server,
    state: String,
    code_verifier: String,
    redirect_uri: String,
    authorization_url: String,
}

struct AuthSession {
    account: MinecraftAccount,
    minecraft_access_token: String,
    _microsoft_refresh_token: Option<String>,
    expires_at: Instant,
}

pub(crate) struct MinecraftLaunchCredentials {
    pub username: String,
    pub uuid: String,
    pub access_token: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MinecraftAccount {
    id: String,
    name: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MicrosoftLoginStart {
    authorization_url: String,
}

impl PendingLogin {
    fn new() -> Result<Self, String> {
        let server = Server::http("localhost:0")
            .map_err(|error| format!("Impossible de préparer la connexion Microsoft : {error}"))?;
        let address: SocketAddr = server
            .server_addr()
            .to_ip()
            .ok_or_else(|| "Le serveur de connexion local est indisponible.".to_string())?;
        let redirect_uri = format!("http://localhost:{}", address.port());
        let state = random_url_token();
        let code_verifier = random_url_token();
        let code_challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(code_verifier.as_bytes()));

        let mut authorization_url = Url::parse(AUTHORIZATION_ENDPOINT)
            .map_err(|error| format!("URL Microsoft invalide : {error}"))?;
        authorization_url
            .query_pairs_mut()
            .append_pair("client_id", CLIENT_ID)
            .append_pair("response_type", "code")
            .append_pair("redirect_uri", &redirect_uri)
            .append_pair("response_mode", "query")
            .append_pair("scope", MICROSOFT_SCOPE)
            .append_pair("state", &state)
            .append_pair("code_challenge", &code_challenge)
            .append_pair("code_challenge_method", "S256");

        Ok(Self {
            server,
            state,
            code_verifier,
            redirect_uri,
            authorization_url: authorization_url.into(),
        })
    }
}

fn random_url_token() -> String {
    let mut bytes = [0_u8; 32];
    OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

#[tauri::command]
pub fn begin_microsoft_login(
    state: State<'_, MicrosoftAuthState>,
) -> Result<MicrosoftLoginStart, String> {
    let pending = PendingLogin::new()?;
    let response = MicrosoftLoginStart {
        authorization_url: pending.authorization_url.clone(),
    };
    let mut current = state
        .pending_login
        .lock()
        .map_err(|_| "L’état de connexion Microsoft est indisponible.".to_string())?;
    *current = Some(pending);
    Ok(response)
}

#[tauri::command]
pub async fn complete_microsoft_login(
    state: State<'_, MicrosoftAuthState>,
) -> Result<MinecraftAccount, String> {
    let pending = state
        .pending_login
        .lock()
        .map_err(|_| "L’état de connexion Microsoft est indisponible.".to_string())?
        .take()
        .ok_or_else(|| "Aucune connexion Microsoft n’est en cours.".to_string())?;

    let authenticated = tauri::async_runtime::spawn_blocking(move || authenticate(pending))
        .await
        .map_err(|error| format!("La connexion Microsoft a échoué : {error}"))??;
    let account = authenticated.account.clone();
    *state
        .session
        .lock()
        .map_err(|_| "La session Minecraft est indisponible.".to_string())? = Some(authenticated);
    Ok(account)
}

#[tauri::command]
pub fn cancel_microsoft_login(state: State<'_, MicrosoftAuthState>) -> Result<(), String> {
    state
        .pending_login
        .lock()
        .map_err(|_| "L’état de connexion Microsoft est indisponible.".to_string())?
        .take();
    Ok(())
}

#[tauri::command]
pub fn get_minecraft_account(
    state: State<'_, MicrosoftAuthState>,
) -> Result<Option<MinecraftAccount>, String> {
    Ok(state
        .session
        .lock()
        .map_err(|_| "La session Minecraft est indisponible.".to_string())?
        .as_ref()
        .map(|session| session.account.clone()))
}

pub(crate) fn get_launch_credentials(
    state: &MicrosoftAuthState,
) -> Result<MinecraftLaunchCredentials, String> {
    let session = state
        .session
        .lock()
        .map_err(|_| "La session Minecraft est indisponible.".to_string())?;
    let session = session
        .as_ref()
        .ok_or_else(|| "Connecte-toi avec Microsoft avant de lancer Minecraft.".to_string())?;

    if Instant::now() >= session.expires_at {
        return Err(
            "Ta session Minecraft a expiré. Reconnecte-toi puis relance le jeu.".to_string(),
        );
    }

    Ok(MinecraftLaunchCredentials {
        username: session.account.name.clone(),
        uuid: session.account.id.clone(),
        access_token: session.minecraft_access_token.clone(),
    })
}

#[tauri::command]
pub fn logout_minecraft(state: State<'_, MicrosoftAuthState>) -> Result<(), String> {
    *state
        .session
        .lock()
        .map_err(|_| "La session Minecraft est indisponible.".to_string())? = None;
    Ok(())
}

fn authenticate(pending: PendingLogin) -> Result<AuthSession, String> {
    let authorization_code = receive_authorization_code(&pending)?;
    let client = Client::builder()
        .timeout(Duration::from_secs(30))
        .user_agent("NekhiaLauncher/0.1")
        .build()
        .map_err(|error| format!("Impossible de préparer la connexion sécurisée : {error}"))?;
    let microsoft_tokens = exchange_authorization_code(&client, &pending, &authorization_code)?;
    let xbox_user = authenticate_xbox_user(&client, &microsoft_tokens.access_token)?;
    let xsts = authorize_xbox_xsts(&client, &xbox_user.token)?;
    let minecraft_tokens = authenticate_minecraft(&client, &xsts)?;
    verify_game_ownership(&client, &minecraft_tokens.access_token)?;
    let account = load_minecraft_profile(&client, &minecraft_tokens.access_token)?;

    Ok(AuthSession {
        account,
        minecraft_access_token: minecraft_tokens.access_token,
        _microsoft_refresh_token: microsoft_tokens.refresh_token,
        expires_at: Instant::now() + Duration::from_secs(minecraft_tokens.expires_in),
    })
}

fn receive_authorization_code(pending: &PendingLogin) -> Result<String, String> {
    let request = pending
        .server
        .recv_timeout(Duration::from_secs(300))
        .map_err(|error| format!("Erreur pendant la redirection Microsoft : {error}"))?
        .ok_or_else(|| "La connexion Microsoft a expiré. Réessaie.".to_string())?;
    let callback_url = Url::parse(&format!("http://localhost{}", request.url()))
        .map_err(|error| format!("La réponse Microsoft est invalide : {error}"))?;
    let params = callback_url.query_pairs().into_owned().collect::<Vec<_>>();

    let callback_state = params
        .iter()
        .find(|(key, _)| key == "state")
        .map(|(_, value)| value);
    if callback_state.map(String::as_str) != Some(pending.state.as_str()) {
        respond_to_browser(
            request,
            400,
            "La vérification de sécurité a échoué. Ferme cette page et réessaie.",
        )?;
        return Err(
            "La réponse de connexion n’a pas passé la vérification de sécurité.".to_string(),
        );
    }

    if let Some((_, error_description)) = params.iter().find(|(key, _)| key == "error_description")
    {
        respond_to_browser(
            request,
            400,
            "La connexion a été refusée. Tu peux fermer cette page.",
        )?;
        return Err(format!(
            "Microsoft a refusé la connexion : {error_description}"
        ));
    }

    if let Some((_, error)) = params.iter().find(|(key, _)| key == "error") {
        respond_to_browser(
            request,
            400,
            "La connexion a été refusée. Tu peux fermer cette page.",
        )?;
        return Err(format!("Microsoft a refusé la connexion ({error})."));
    }

    let authorization_code = params
        .iter()
        .find(|(key, _)| key == "code")
        .map(|(_, value)| value.clone())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "Microsoft n’a pas renvoyé de code de connexion.".to_string())?;

    respond_to_browser(
        request,
        200,
        "Connexion terminée. Tu peux revenir dans Nekhia Launcher.",
    )?;
    Ok(authorization_code)
}

fn respond_to_browser(
    request: tiny_http::Request,
    status: u16,
    message: &str,
) -> Result<(), String> {
    let header = Header::from_bytes("Content-Type", "text/html; charset=utf-8")
        .map_err(|_| "Impossible de préparer la réponse du navigateur.".to_string())?;
    let body = format!(
        "<!doctype html><html lang=\"fr\"><meta charset=\"utf-8\"><title>Nekhia Launcher</title><body><p>{message}</p></body></html>"
    );
    request
        .respond(
            HttpResponse::from_string(body)
                .with_status_code(status)
                .with_header(header),
        )
        .map_err(|error| format!("Impossible de terminer la redirection Microsoft : {error}"))
}

#[derive(Deserialize)]
struct MicrosoftTokens {
    access_token: String,
    refresh_token: Option<String>,
}

#[derive(Deserialize)]
struct MicrosoftTokenError {
    error: Option<String>,
    error_description: Option<String>,
}

fn exchange_authorization_code(
    client: &Client,
    pending: &PendingLogin,
    authorization_code: &str,
) -> Result<MicrosoftTokens, String> {
    let response = client
        .post(TOKEN_ENDPOINT)
        .form(&[
            ("client_id", CLIENT_ID),
            ("grant_type", "authorization_code"),
            ("code", authorization_code),
            ("redirect_uri", pending.redirect_uri.as_str()),
            ("scope", MICROSOFT_SCOPE),
            ("code_verifier", pending.code_verifier.as_str()),
        ])
        .send()
        .map_err(|error| format!("Impossible de joindre Microsoft : {error}"))?;

    if !response.status().is_success() {
        let status = response.status();
        let detail = response
            .json::<MicrosoftTokenError>()
            .ok()
            .and_then(|body| body.error_description.or(body.error))
            .unwrap_or_else(|| format!("HTTP {status}"));
        return Err(format!("Microsoft n’a pas validé la connexion : {detail}"));
    }

    response
        .json::<MicrosoftTokens>()
        .map_err(|error| format!("La réponse de Microsoft est invalide : {error}"))
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct XboxUserRequestProperties {
    auth_method: &'static str,
    site_name: &'static str,
    rps_ticket: String,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct XboxUserRequest {
    properties: XboxUserRequestProperties,
    relying_party: &'static str,
    token_type: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct XstsRequestProperties {
    sandbox_id: &'static str,
    user_tokens: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct XstsRequest {
    properties: XstsRequestProperties,
    relying_party: &'static str,
    token_type: &'static str,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct XboxTokens {
    token: String,
    display_claims: XboxDisplayClaims,
}

#[derive(Deserialize)]
struct XboxDisplayClaims {
    xui: Vec<XboxUserClaim>,
}

#[derive(Deserialize)]
struct XboxUserClaim {
    uhs: Option<String>,
}

fn authenticate_xbox_user(
    client: &Client,
    microsoft_access_token: &str,
) -> Result<XboxTokens, String> {
    let request = XboxUserRequest {
        properties: XboxUserRequestProperties {
            auth_method: "RPS",
            site_name: "user.auth.xboxlive.com",
            rps_ticket: format!("d={microsoft_access_token}"),
        },
        relying_party: "http://auth.xboxlive.com",
        token_type: "JWT",
    };
    post_xbox_json(
        client,
        "https://user.auth.xboxlive.com/user/authenticate",
        &request,
        "Xbox Live n’a pas pu authentifier ce compte.",
    )
}

fn authorize_xbox_xsts(client: &Client, xbox_user_token: &str) -> Result<XboxTokens, String> {
    let request = XstsRequest {
        properties: XstsRequestProperties {
            sandbox_id: "RETAIL",
            user_tokens: vec![xbox_user_token.to_string()],
        },
        relying_party: "rp://api.minecraftservices.com/",
        token_type: "JWT",
    };
    post_xbox_json(
        client,
        "https://xsts.auth.xboxlive.com/xsts/authorize",
        &request,
        "Xbox Live a refusé l’accès aux services Minecraft.",
    )
}

fn post_xbox_json<T: Serialize, R: DeserializeOwned>(
    client: &Client,
    endpoint: &str,
    body: &T,
    failure_message: &str,
) -> Result<R, String> {
    let response = client
        .post(endpoint)
        .header("x-xbl-contract-version", "1")
        .json(body)
        .send()
        .map_err(|error| format!("{failure_message} ({error})"))?;
    decode_json_response(response, failure_message)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MinecraftXboxRequest {
    identity_token: String,
}

#[derive(Deserialize)]
struct MinecraftTokens {
    access_token: String,
    expires_in: u64,
}

fn authenticate_minecraft(client: &Client, xsts: &XboxTokens) -> Result<MinecraftTokens, String> {
    let user_hash = xsts
        .display_claims
        .xui
        .first()
        .and_then(|claim| claim.uhs.as_deref())
        .ok_or_else(|| "Xbox Live n’a pas renvoyé l’identifiant du joueur.".to_string())?;
    let request = MinecraftXboxRequest {
        identity_token: format!("XBL3.0 x={user_hash};{}", xsts.token),
    };
    let response = client
        .post("https://api.minecraftservices.com/authentication/login_with_xbox")
        .json(&request)
        .send()
        .map_err(|error| format!("Impossible de joindre les services Minecraft : {error}"))?;

    if response.status().as_u16() == 403 {
        return Err(
            "Minecraft a refusé l’accès à son API Java (HTTP 403). Les nouveaux launchers doivent être approuvés par Minecraft via sa demande d’accès API."
                .to_string(),
        );
    }
    decode_json_response(
        response,
        "Minecraft n’a pas pu authentifier ce compte Xbox.",
    )
}

#[derive(Deserialize)]
struct MinecraftEntitlements {
    items: Vec<MinecraftEntitlement>,
}

#[derive(Deserialize)]
struct MinecraftEntitlement {
    name: String,
}

fn verify_game_ownership(client: &Client, minecraft_access_token: &str) -> Result<(), String> {
    let response = client
        .get("https://api.minecraftservices.com/entitlements/mcstore")
        .bearer_auth(minecraft_access_token)
        .send()
        .map_err(|error| format!("Impossible de vérifier les droits Minecraft : {error}"))?;
    let entitlements: MinecraftEntitlements = decode_json_response(
        response,
        "Les services Minecraft n’ont pas pu vérifier les droits de ce compte.",
    )?;

    if entitlements
        .items
        .iter()
        .any(|item| item.name == "game_minecraft" || item.name == "product_minecraft")
    {
        Ok(())
    } else {
        Err("Ce compte ne possède pas Minecraft: Java Edition.".to_string())
    }
}

#[derive(Deserialize)]
struct MinecraftProfileResponse {
    id: String,
    name: String,
}

fn load_minecraft_profile(
    client: &Client,
    minecraft_access_token: &str,
) -> Result<MinecraftAccount, String> {
    let response = client
        .get("https://api.minecraftservices.com/minecraft/profile")
        .bearer_auth(minecraft_access_token)
        .send()
        .map_err(|error| format!("Impossible de récupérer le profil Minecraft : {error}"))?;
    let status = response.status();
    if status.as_u16() == 404 {
        return Err("Aucun profil Minecraft Java n’est associé à ce compte Microsoft.".to_string());
    }
    let profile: MinecraftProfileResponse = decode_json_response(
        response,
        "Impossible de récupérer le profil Minecraft de ce compte.",
    )?;

    Ok(MinecraftAccount {
        id: profile.id,
        name: profile.name,
    })
}

fn decode_json_response<T: DeserializeOwned>(
    response: Response,
    failure_message: &str,
) -> Result<T, String> {
    let status = response.status();
    if !status.is_success() {
        return Err(format!("{failure_message} (HTTP {status})"));
    }
    response
        .json::<T>()
        .map_err(|error| format!("Réponse inattendue des services en ligne : {error}"))
}

#[cfg(test)]
mod tests {
    use super::{
        AuthSession, MicrosoftAuthState, MinecraftAccount, Sha256, URL_SAFE_NO_PAD,
        get_launch_credentials,
    };
    use base64::Engine;
    use sha2::Digest;
    use std::{
        sync::Mutex,
        time::{Duration, Instant},
    };

    #[test]
    fn pkce_challenge_matches_rfc_7636_example() {
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));

        assert_eq!(challenge, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }

    #[test]
    fn launch_requires_an_active_minecraft_session() {
        let state = MicrosoftAuthState::default();

        assert!(get_launch_credentials(&state).is_err());
    }

    #[test]
    fn launch_rejects_an_expired_minecraft_session() {
        let state = MicrosoftAuthState {
            pending_login: Mutex::new(None),
            session: Mutex::new(Some(AuthSession {
                account: MinecraftAccount {
                    id: "player-id".to_string(),
                    name: "Player".to_string(),
                },
                minecraft_access_token: "token".to_string(),
                _microsoft_refresh_token: None,
                expires_at: Instant::now() - Duration::from_secs(1),
            })),
        };

        assert!(get_launch_credentials(&state).is_err());
    }
}
