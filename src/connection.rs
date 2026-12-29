//! The web login and billing session never enter this process.
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;
use zeroize::Zeroizing;

const ORIGIN: &str = "https://license.crimsonbrowser.com";
pub const PAIR_URL: &str = "https://www.crimsonbrowser.com/dashboard#access";
pub const SCOPES: [&str; 8] = [
    "account.read",
    "usage.read",
    "profiles.read",
    "profiles.write",
    "sessions.read",
    "sessions.manage",
    "sdk.read",
    "sdk.write",
];

pub const MANAGER_SCOPES: [&str; 9] = [
    SCOPES[0],
    SCOPES[1],
    SCOPES[2],
    SCOPES[3],
    SCOPES[4],
    SCOPES[5],
    SCOPES[6],
    SCOPES[7],
    "sdk.activate",
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Client {
    Manager,
    Mcp,
}
impl Client {
    pub fn scopes(self) -> &'static [&'static str] {
        match self {
            Self::Manager => &MANAGER_SCOPES,
            Self::Mcp => &SCOPES,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Manager => "manager",
            Self::Mcp => "mcp",
        }
    }

    fn key(self) -> Result<keyring::Entry, String> {
        self.entry("com.crimsonbrowser.desktop")
    }

    fn entry(self, service: &str) -> Result<keyring::Entry, String> {
        keyring::Entry::new(service, self.name()).map_err(|_| "secure_storage_unavailable".into())
    }

    pub fn forget(self) -> Result<(), String> {
        match self.key()?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(_) => Err("secure_storage_unavailable".into()),
        }
    }
}

pub fn data_dir() -> Result<PathBuf, String> {
    let root = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        if cfg!(target_os = "macos") {
            home.map(|p| p.join("Library/Application Support"))
        } else {
            std::env::var_os("XDG_DATA_HOME")
                .map(PathBuf::from)
                .or_else(|| home.map(|p| p.join(".local/share")))
        }
    };
    root.filter(|p| p.is_absolute())
        .map(|p| p.join("CrimsonManager"))
        .ok_or_else(|| "private_storage_unavailable".into())
}

// Device credentials are opaque. Only the issuer can authorize the requested operation.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Operation {
    Download,
    Run,
}

impl Operation {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Download => "download",
            Self::Run => "run",
        }
    }
}

fn bearer(value: &str) -> bool {
    (32..=512).contains(&value.len())
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-._~+/=".contains(&c))
}

pub(crate) struct Authorization {
    purpose: Operation,
    value: Zeroizing<String>,
}

impl Authorization {
    pub(crate) fn new(purpose: Operation, value: Zeroizing<String>) -> Result<Self, String> {
        if !bearer(&value) {
            return Err("activation_denied".into());
        }
        Ok(Self { purpose, value })
    }

    pub(crate) fn for_operation(&self, purpose: Operation) -> Result<&str, String> {
        if self.purpose != purpose {
            return Err("license_mismatch".into());
        }
        Ok(&self.value)
    }
}

#[derive(Deserialize)]
pub struct Grant {
    pub id: String,
    pub client: String,
    pub namespace: String,
    pub scopes: Vec<String>,
    pub expires_at: u64,
    #[serde(default)]
    pub active: bool,
    pub account: Option<Account>,
    pub usage: Option<Usage>,
}

#[derive(Deserialize, serde::Serialize, Clone)]
pub struct Account {
    pub avatar: String,
    pub plan: Option<String>,
    pub state: String,
    pub expires_at: Option<u64>,
}
#[derive(Deserialize, serde::Serialize, Clone)]
pub struct Usage {
    pub browsers: u32,
    pub contexts: u32,
    pub max_browsers: u32,
    pub max_contexts: u32,
    #[serde(default)]
    pub starts: u32,
    #[serde(default)]
    pub max_starts: u32,
    #[serde(default)]
    pub starts_reset_at: u64,
    #[serde(default)]
    pub starts_window_seconds: u64,
}

pub fn hex(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

impl Grant {
    pub fn allows(&self, scope: &str) -> bool {
        self.scopes.iter().any(|p| p == scope)
    }

    fn expired(expires_at: u64) -> Result<bool, String> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| "check_system_clock")?;
        Ok(expires_at <= now.as_secs())
    }

    fn validate(self, client: Client) -> Result<Self, String> {
        if self.client != client.name()
            || !hex(&self.id, 32)
            || !hex(&self.namespace, 64)
            || self.scopes.is_empty()
            || self.scopes.len() > client.scopes().len()
            || self
                .scopes
                .iter()
                .any(|s| !client.scopes().contains(&s.as_str()))
            || Self::expired(self.expires_at)?
        {
            return Err("invalid_connection".into());
        }
        Ok(self)
    }
}

pub struct Pairing {
    device: Zeroizing<String>,
    pub code: String,
    pub interval: Duration,
    pub deadline: std::time::Instant,
}

pub struct Api {
    agent: ureq::Agent,
    origin: String,
    client: Client,
    token: Option<Zeroizing<String>>,
    #[cfg(test)]
    pub(crate) local_entry: Option<String>,
    #[cfg(test)]
    pub(crate) status_reply: Value,
}

fn read_json(result: Result<ureq::Response, ureq::Error>, max: u64) -> Result<Value, String> {
    let response = match result {
        Ok(r) | Err(ureq::Error::Status(_, r)) => r,
        Err(_) => return Err("network_unavailable".into()),
    };
    let status = response.status();
    if status == 429 {
        return Err("rate_limited".into());
    }
    if status == 401 {
        return Err("pairing_required".into());
    }
    if status >= 500 {
        return Err("service_unavailable".into());
    }
    let mut bytes = Zeroizing::new(Vec::new());
    response
        .into_reader()
        .take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "network_unavailable")?;
    if bytes.len() as u64 > max {
        return Err("invalid_response".into());
    }
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| "invalid_response")?;
    match (status, value.get("error").and_then(Value::as_str)) {
        (200 | 201, None) => Ok(value),
        (403, Some("activation_denied")) => Err("activation_denied".into()),
        (400, Some(code @ ("authorization_pending" | "expired_token" | "access_denied"))) => {
            Err(code.to_owned())
        }
        _ => Err("request_denied".into()),
    }
}

impl Api {
    pub fn new(client: Client) -> Self {
        let agent = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout_connect(Duration::from_secs(5))
            .timeout(Duration::from_secs(15))
            .max_idle_connections_per_host(1)
            .build();
        Self {
            client,
            agent,
            origin: ORIGIN.into(),
            token: None,
            #[cfg(test)]
            local_entry: None,
            #[cfg(test)]
            status_reply: Value::Null,
        }
    }

    #[cfg(feature = "test-fixtures")]
    pub fn fixture(port: u16, client: Client) -> Self {
        let mut api = Self::new(client);
        api.origin = format!("http://127.0.0.1:{port}");
        api
    }

    // The disposable Worker signs its own test catalog. Only its paired client
    // may send an installation request back to that same loopback issuer.
    #[cfg(feature = "test-fixtures")]
    pub(crate) fn fixture_catalog(&self) -> Result<Option<(String, String)>, String> {
        if self.origin == ORIGIN {
            return Ok(None);
        }
        let key = std::env::var("CRIMSON_TEST_RELEASE_PUBLIC_KEY")
            .map_err(|_| "test_catalog_required")?;
        if !self.origin.starts_with("http://127.0.0.1:") || !hex(&key, 64) {
            return Err("invalid_test_catalog".into());
        }
        Ok(Some((self.origin.clone(), key)))
    }

    pub fn pair(&self, requested: &[&str]) -> Result<Pairing, String> {
        if requested.is_empty() || requested.iter().any(|s| !self.client.scopes().contains(s)) {
            return Err("invalid_permissions".into());
        }
        let url = format!("{}/v1/connections/device", self.origin);
        let mut value = read_json(
            self.agent
                .post(&url)
                .send_json(json!({"client":self.client.name(),"scopes":requested})),
            4096,
        )?;
        let Some(Value::String(secret)) = value.get_mut("device_code").map(Value::take) else {
            return Err("invalid_response".into());
        };
        let device = Zeroizing::new(secret);
        let code = value["user_code"].as_str().ok_or("invalid_response")?;
        if !hex(&device, 64)
            || code.len() != 9
            || !code.bytes().enumerate().all(|(i, c)| {
                if i == 4 {
                    c == b'-'
                } else {
                    c.is_ascii_uppercase() || c.is_ascii_digit()
                }
            })
            || value["verification_uri"] != PAIR_URL
            || value["expires_in"] != 300
            || value["interval"] != 5
        {
            return Err("invalid_response".into());
        }
        Ok(Pairing {
            device,
            code: code.to_owned(),
            interval: Duration::from_secs(5),
            deadline: std::time::Instant::now() + Duration::from_secs(300),
        })
    }

    pub fn poll(&mut self, pairing: &Pairing) -> Result<bool, String> {
        if std::time::Instant::now() >= pairing.deadline {
            return Err("expired_token".into());
        }
        let url = format!("{}/v1/connections/token", self.origin);
        let result = read_json(
            self.agent
                .post(&url)
                .send_json(json!({"device_code":pairing.device.as_str()})),
            4096,
        );
        let mut value = match result {
            Err(code) if code == "authorization_pending" => return Ok(false),
            other => other?,
        };
        let Some(Value::String(raw)) = value.get_mut("access_token").map(Value::take) else {
            return Err("invalid_response".into());
        };
        let token = Zeroizing::new(raw);
        self.status_with(&token)?;
        #[cfg(not(test))]
        if self.origin == ORIGIN {
            self.client
                .key()?
                .set_password(&token)
                .map_err(|_| "secure_storage_unavailable")?;
        }
        self.token = Some(token);
        Ok(true)
    }

    fn local_credential(&self) -> Result<Zeroizing<String>, String> {
        #[cfg(test)]
        let value = self.local_entry.clone().ok_or("pairing_required")?;
        #[cfg(not(test))]
        let value = self.client.key()?.get_password().map_err(|e| match e {
            keyring::Error::NoEntry => "pairing_required",
            _ => "secure_storage_unavailable",
        })?;
        Ok(Zeroizing::new(value))
    }

    fn refresh_pairing(&mut self) -> Result<(), String> {
        // An independent CLI can forget or replace the pairing while this app is open.
        let current = self.local_credential().inspect_err(|code| {
            if code == "pairing_required" {
                self.token = None;
            }
        })?;
        if self
            .token
            .as_ref()
            .is_some_and(|previous| previous != &current)
        {
            self.token = None;
            return Err("pairing_required".into());
        }
        self.token = Some(current);
        Ok(())
    }

    pub(crate) fn check_desktop_pairing(&mut self, expires_at: u64) -> Result<(), String> {
        if self.client != Client::Manager || self.origin != ORIGIN {
            return Err("permission_denied".into());
        }
        if self.token.is_none() || Grant::expired(expires_at)? {
            return Err("pairing_required".into());
        }
        self.refresh_pairing()
    }

    pub fn status(&mut self) -> Result<Grant, String> {
        if self.origin == ORIGIN {
            self.refresh_pairing()?;
        }
        let response = self.status_with(self.token.as_deref().ok_or("pairing_required")?);
        if response
            .as_ref()
            .is_err_and(|code| code == "pairing_required")
        {
            self.token = None;
        }
        response
    }

    fn status_with(&self, token: &str) -> Result<Grant, String> {
        if !bearer(token) {
            return Err("pairing_required".into());
        }
        #[cfg(test)]
        let value = if self.status_reply.is_null() {
            return Err("network_unavailable".into());
        } else {
            self.status_reply.clone()
        };
        #[cfg(not(test))]
        let url = format!("{}/v1/connections/status", self.origin);
        #[cfg(not(test))]
        let value = read_json(
            self.agent
                .get(&url)
                .set("Authorization", &format!("Bearer {token}"))
                .call(),
            16384,
        )?;
        serde_json::from_value::<Grant>(value)
            .map_err(|_| "invalid_response")?
            .validate(self.client)
    }

    pub(crate) fn activation(
        &mut self,
        grant: &Grant,
        purpose: Operation,
    ) -> Result<Authorization, String> {
        if !grant.active || grant.client != self.client.name() {
            return Err("activation_denied".into());
        }
        if self.origin == ORIGIN {
            self.refresh_pairing()?;
        }
        let token = self.token.as_deref().ok_or("pairing_required")?;
        let url = format!("{}/v1/connections/activate", self.origin);
        let mut result = read_json(
            self.agent
                .post(&url)
                .set("Authorization", &format!("Bearer {token}"))
                .send_json(json!({"purpose":purpose.name()})),
            1024,
        )?;
        let Value::String(raw) = result["activation"].take() else {
            return Err("invalid_response".into());
        };
        let value = Zeroizing::new(raw);
        let expires = result["expires_at"].as_u64().ok_or("invalid_response")?;
        if expires > grant.expires_at
            || Grant::expired(expires)?
            || value.as_str() == token.as_str()
        {
            return Err("activation_denied".into());
        }
        Authorization::new(purpose, value)
    }

    pub fn latest(&self) -> Result<String, String> {
        let url = format!("{}/v1/releases/public", self.origin);
        let value = read_json(self.agent.get(&url).call(), 131072)?;
        value[0]["tag_name"]
            .as_str()
            .and_then(|s| s.strip_prefix('v'))
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 64
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b".-+".contains(&b))
            })
            .map(str::to_owned)
            .ok_or_else(|| "catalog_unavailable".into())
    }
}

#[cfg(all(test, windows, feature = "test-fixtures"))]
#[test]
fn windows_native_store_separates_clients_and_removes_both_markers() {
    struct Markers([keyring::Entry; 2]);
    impl Drop for Markers {
        fn drop(&mut self) {
            for entry in &self.0 {
                let _ = entry.delete_credential();
            }
        }
    }
    let service = format!("com.crimsonbrowser.qa.{:032x}", rand::random::<u128>());
    let clients = [Client::Manager, Client::Mcp];
    let entries = clients.map(|client| client.entry(&service).unwrap());
    for entry in &entries {
        assert!(matches!(entry.get_password(), Err(keyring::Error::NoEntry)));
    }
    let markers = Markers(entries);
    for (client, key) in clients.iter().zip(&markers.0) {
        key.set_password(client.name()).unwrap();
    }
    for client in clients {
        let reopened = client.entry(&service).unwrap();
        assert!(reopened.get_password().is_ok_and(|s| s == client.name()));
        reopened.delete_credential().unwrap();
    }
    for key in &markers.0 {
        assert!(matches!(key.get_password(), Err(keyring::Error::NoEntry)));
    }
}
