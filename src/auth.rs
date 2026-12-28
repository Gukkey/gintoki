use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::Mutex;

const RESOURCE: &str = "https://getrefract.app/v1";
const SCOPES: &str = "profile:read library:read history:write offline_access";
const AUTHORIZE_URL: &str = "https://getrefract.app/api/auth/oauth2/authorize";
const TOKEN_URL: &str = "https://getrefract.app/api/auth/oauth2/token";
const DEVICE_CODE_URL: &str = "https://getrefract.app/api/auth/device/code";
const DEVICE_VERIFY_URL: &str = "https://getrefract.app/device";

/// Returned when Refract rejects a refresh token with `invalid_grant`, meaning
/// the user must sign in again.
#[derive(Debug)]
pub struct AuthExpiredError;

impl std::fmt::Display for AuthExpiredError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Refract session expired. Sign in again in Settings.")
    }
}

impl std::error::Error for AuthExpiredError {}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OAuthTokens {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AuthStore {
    #[serde(default)]
    pub personal_key: Option<String>,
    #[serde(default)]
    pub oauth: Option<OAuthTokens>,
    #[serde(default)]
    pub client_id: Option<String>,
    #[serde(default = "default_port")]
    pub loopback_port: u16,
    #[serde(default)]
    pub username: Option<String>,
}

fn default_port() -> u16 {
    49180
}

impl Default for AuthStore {
    fn default() -> Self {
        Self {
            personal_key: None,
            oauth: None,
            client_id: None,
            loopback_port: default_port(),
            username: None,
        }
    }
}

impl AuthStore {
    pub fn path() -> PathBuf {
        let base = directories::ProjectDirs::from("com", "gintoki", "gintoki")
            .map(|d| d.data_dir().to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("auth.json")
    }

    pub fn load() -> Self {
        std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let p = Self::path();
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&p, serde_json::to_string_pretty(self)?)?;
        Ok(())
    }

    pub fn has_credentials(&self) -> bool {
        self.personal_key.as_ref().is_some_and(|k| !k.is_empty()) || self.oauth.is_some()
    }

    pub fn signed_in_summary(&self) -> String {
        if let Some(ref o) = self.oauth {
            match &self.username {
                Some(u) => format!("Signed in with Refract as {} (OAuth)", u),
                None => "Signed in with Refract (OAuth)".to_string(),
            }
        } else if self.personal_key.as_ref().is_some_and(|k| !k.is_empty()) {
            match &self.username {
                Some(u) => format!("Signed in with personal API key ({})", u),
                None => "Signed in with personal API key".to_string(),
            }
        } else {
            "Not signed in".to_string()
        }
    }
}

#[derive(Clone)]
pub struct RefractAuth {
    pub store: Arc<Mutex<AuthStore>>,
}

impl RefractAuth {
    pub fn new(store: AuthStore) -> Self {
        Self { store: Arc::new(Mutex::new(store)) }
    }

    pub async fn snapshot(&self) -> AuthStore {
        self.store.lock().await.clone()
    }

    /// Returns a usable bearer token, refreshing OAuth tokens when they are about to expire.
    pub async fn bearer(&self) -> anyhow::Result<String> {
        let mut s = self.store.lock().await;
        if let Some(ref k) = s.personal_key {
            if !k.is_empty() {
                return Ok(k.clone());
            }
        }
        let Some(o) = s.oauth.clone() else {
            anyhow::bail!("not signed in to Refract");
        };
        if o.expires_at > now_unix() + 60 {
            return Ok(o.access_token);
        }
        if let Some(rt) = o.refresh_token.clone() {
            let client_id = s.client_id.clone().ok_or_else(|| anyhow::anyhow!("missing client id"))?;
            let new = match refresh_token(&client_id, &rt).await {
                Ok(tokens) => tokens,
                Err(e) if e.downcast_ref::<AuthExpiredError>().is_some() => {
                    // Clear the revoked/expired OAuth token while preserving client_id & port.
                    s.oauth = None;
                    s.username = None;
                    s.save().ok();
                    return Err(e);
                }
                Err(e) => return Err(e),
            };
            s.oauth = Some(new.clone());
            s.save().ok();
            return Ok(new.access_token);
        }
        Ok(o.access_token)
    }

    /// Forces a refresh on the next `bearer` call (used after a 401).
    pub async fn invalidate_access_token(&self) {
        let mut s = self.store.lock().await;
        if let Some(ref mut o) = s.oauth {
            o.expires_at = 0;
        }
    }

    /// Fetches the signed-in member's profile (for the username display).
    pub async fn whoami(&self) -> anyhow::Result<String> {
        let token = self.bearer().await?;
        let resp = reqwest::Client::new()
            .get(format!("{RESOURCE}/me"))
            .bearer_auth(token)
            .send()
            .await?;
        if !resp.status().is_success() {
            anyhow::bail!("profile request failed: {}", resp.status());
        }
        let v: serde_json::Value = resp.json().await?;
        Ok(v.get("username").and_then(|u| u.as_str()).unwrap_or("unknown").to_string())
    }
}

fn now_unix() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn random_string(len: usize) -> String {
    use rand::Rng;
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~";
    let mut rng = rand::thread_rng();
    (0..len).map(|_| CHARS[rng.gen_range(0..CHARS.len())] as char).collect()
}

pub fn pkce_challenge(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest)
}

pub fn redirect_uri(port: u16) -> String {
    format!("http://127.0.0.1:{}/callback", port)
}

fn parse_tokens(v: &serde_json::Value) -> anyhow::Result<OAuthTokens> {
    let access = v
        .get("access_token")
        .and_then(|t| t.as_str())
        .ok_or_else(|| anyhow::anyhow!("token response missing access_token: {}", v))?;
    let refresh = v.get("refresh_token").and_then(|t| t.as_str()).map(|s| s.to_string());
    let expires_in = v.get("expires_in").and_then(|e| e.as_i64()).unwrap_or(3600);
    Ok(OAuthTokens {
        access_token: access.to_string(),
        refresh_token: refresh,
        expires_at: now_unix() + expires_in,
    })
}

pub async fn exchange_code(
    client_id: &str,
    code: &str,
    verifier: &str,
    redirect: &str,
) -> anyhow::Result<OAuthTokens> {
    let client = reqwest::Client::new();
    let resp = client
        .post(TOKEN_URL)
        .form(&[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", redirect),
            ("client_id", client_id),
            ("code_verifier", verifier),
            ("resource", RESOURCE),
        ])
        .send()
        .await?;
    let status = resp.status();
    let v: serde_json::Value = resp.json().await?;
    if !status.is_success() {
        anyhow::bail!("token exchange failed: {}", v);
    }
    parse_tokens(&v)
}

pub async fn refresh_token(client_id: &str, refresh: &str) -> anyhow::Result<OAuthTokens> {
    let client = reqwest::Client::new();
    let resp = client
        .post(TOKEN_URL)
        .form(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh),
            ("client_id", client_id),
            ("resource", RESOURCE),
        ])
        .send()
        .await?;
    let status = resp.status();
    let v: serde_json::Value = resp.json().await?;
    if !status.is_success() {
        if v.get("error").and_then(|e| e.as_str()) == Some("invalid_grant") {
            return Err(AuthExpiredError.into());
        }
        anyhow::bail!("token refresh failed: {}", v);
    }
    let mut tokens = parse_tokens(&v)?;
    // Some servers omit the rotated refresh token on refresh; keep the old one then.
    if tokens.refresh_token.is_none() {
        tokens.refresh_token = Some(refresh.to_string());
    }
    Ok(tokens)
}

pub struct DeviceStart {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub interval: u64,
    pub expires_in: u64,
}

pub async fn device_start(client_id: &str) -> anyhow::Result<DeviceStart> {
    let client = reqwest::Client::new();
    let resp = client
        .post(DEVICE_CODE_URL)
        .form(&[("client_id", client_id), ("scope", SCOPES), ("resource", RESOURCE)])
        .send()
        .await?;
    let status = resp.status();
    let v: serde_json::Value = resp.json().await?;
    if !status.is_success() {
        anyhow::bail!("device code request failed: {}", v);
    }
    Ok(DeviceStart {
        device_code: v.get("device_code").and_then(|d| d.as_str()).unwrap_or("").to_string(),
        user_code: v.get("user_code").and_then(|d| d.as_str()).unwrap_or("").to_string(),
        verification_uri: v
            .get("verification_uri_complete")
            .and_then(|d| d.as_str())
            .or_else(|| v.get("verification_uri").and_then(|d| d.as_str()))
            .unwrap_or(DEVICE_VERIFY_URL)
            .to_string(),
        interval: v.get("interval").and_then(|d| d.as_u64()).unwrap_or(5).max(1),
        expires_in: v.get("expires_in").and_then(|d| d.as_u64()).unwrap_or(600),
    })
}

pub enum DevicePoll {
    Pending,
    SlowDown(u64),
    Done(OAuthTokens),
    Failed(String),
}

pub async fn device_poll(client_id: &str, device_code: &str) -> anyhow::Result<DevicePoll> {
    let client = reqwest::Client::new();
    let resp = client
        .post(TOKEN_URL)
        .form(&[
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ("device_code", device_code),
            ("client_id", client_id),
        ])
        .send()
        .await?;
    let status = resp.status();
    let v: serde_json::Value = resp.json().await?;
    if status.is_success() {
        return Ok(DevicePoll::Done(parse_tokens(&v)?));
    }
    let err = v.get("error").and_then(|e| e.as_str()).unwrap_or("");
    Ok(match err {
        "authorization_pending" => DevicePoll::Pending,
        "slow_down" => DevicePoll::SlowDown(
            v.get("interval").and_then(|i| i.as_u64()).unwrap_or(10).max(5),
        ),
        other => DevicePoll::Failed(format!(
            "{} {}",
            other,
            v.get("error_description").and_then(|d| d.as_str()).unwrap_or("")
        )),
    })
}

/// Runs the loopback PKCE flow: opens the browser, waits for the redirect on
/// 127.0.0.1:{port}/callback, then exchanges the code. Blocking; call from a worker thread.
pub fn pkce_login_blocking(client_id: &str, port: u16) -> anyhow::Result<OAuthTokens> {
    let verifier = random_string(64);
    let state = random_string(32);
    let challenge = pkce_challenge(&verifier);
    let redirect = redirect_uri(port);
    let url = format!(
        "{AUTHORIZE_URL}?response_type=code&client_id={}&redirect_uri={}&scope={}&state={}&code_challenge={}&code_challenge_method=S256&resource={}",
        urlencode(client_id),
        urlencode(&redirect),
        urlencode(SCOPES),
        urlencode(&state),
        urlencode(&challenge),
        urlencode(RESOURCE),
    );
    let listener = std::net::TcpListener::bind(("127.0.0.1", port))
        .map_err(|e| anyhow::anyhow!("cannot listen on 127.0.0.1:{}: {}", port, e))?;
    listener.set_nonblocking(true)?;
    if let Err(e) = open::that(&url) {
        anyhow::bail!("failed to open browser: {}", e);
    }

    let deadline = std::time::Instant::now() + Duration::from_secs(300);
    let (code, got_state) = loop {
        if std::time::Instant::now() > deadline {
            anyhow::bail!("timed out waiting for Refract approval");
        }
        match listener.accept() {
            Ok((mut stream, _)) => {
                use std::io::{Read, Write};
                stream.set_nonblocking(false).ok();
                stream.set_read_timeout(Some(Duration::from_secs(2))).ok();
                let mut buf = [0u8; 8192];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let line = req.lines().next().unwrap_or("");
                let target = line.split_whitespace().nth(1).unwrap_or("");
                let query = target.split_once('?').map(|(_, q)| q).unwrap_or("");
                let mut code = None;
                let mut got_state = None;
                let mut error = None;
                for pair in query.split('&') {
                    let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
                    let v = urldecode(v);
                    match k {
                        "code" => code = Some(v),
                        "state" => got_state = Some(v),
                        "error" => error = Some(v),
                        _ => {}
                    }
                }
                let body = if code.is_some() {
                    "<html><body><h3>Gintoki is signed in. You can close this tab.</h3></body></html>"
                } else {
                    "<html><body><h3>Sign in failed. You can close this tab.</h3></body></html>"
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
                if target.starts_with("/callback") || code.is_some() || error.is_some() {
                    if let Some(e) = error {
                        anyhow::bail!("Refract authorization error: {}", e);
                    }
                    break (code.unwrap_or_default(), got_state.unwrap_or_default());
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => anyhow::bail!("loopback accept failed: {}", e),
        }
    };
    if got_state != state {
        anyhow::bail!("state mismatch in Refract redirect");
    }
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(exchange_code(client_id, &code, &verifier, &redirect))
}

fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

fn urldecode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                    out.push(v);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}
