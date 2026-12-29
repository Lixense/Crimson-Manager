//! Short-lived, on-demand view of the local Manager workspace.
use crate::{
    connection::{Api, Client, Grant, data_dir},
    profiles::{AVATARS, Profile},
    runtime::Runtime,
};
use rand::{RngCore, rngs::OsRng};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

const LIFETIME: Duration = Duration::from_secs(15 * 60);
const START_WINDOW: Duration = Duration::from_secs(60);
const RATE_WINDOW: Duration = Duration::from_secs(60);
const MAX_BODY: usize = 2048;
const CLOSED: &str = "web_view_unavailable";

/// Dropping the view revokes access, including on sign-out and desktop exit.
pub struct WebView {
    stop: Arc<AtomicBool>,
    done: mpsc::Sender<()>,
    worker: Option<thread::JoinHandle<()>>,
    end: Instant,
}

impl WebView {
    pub fn open() -> Result<Self, String> {
        let mut runtime = Runtime::new(Api::new(Client::Manager), data_dir()?);
        let session = Session::new(&mut runtime)?;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| CLOSED)?;
        let address = listener.local_addr().map_err(|_| CLOSED)?;
        let url = Zeroizing::new(format!("http://{address}/#{}", session.key.as_str()));
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = Arc::clone(&stop);
        let end = session.end;
        let (done, wake) = mpsc::channel();
        // No periodic polling while a tab is idle. Wake the blocking accept on stop or expiry.
        thread::Builder::new()
            .spawn(move || {
                let _ = wake.recv_timeout(end.saturating_duration_since(Instant::now()));
                cancelled.store(true, Ordering::Release);
                let _ = TcpStream::connect_timeout(&address, Duration::from_millis(100));
            })
            .map_err(|_| CLOSED)?;
        let closed = Arc::clone(&stop);
        let worker = thread::Builder::new()
            .spawn(move || {
                session.serve(listener, runtime, &closed);
            })
            .map_err(|_| CLOSED)?;
        let view = Self {
            stop,
            done,
            worker: Some(worker),
            end,
        };
        webbrowser::open(&url).map_err(|_| "web_browser_unavailable")?;
        Ok(view)
    }

    pub fn remaining(&self) -> Duration {
        if self
            .worker
            .as_ref()
            .is_none_or(thread::JoinHandle::is_finished)
            || self.stop.load(Ordering::Acquire)
        {
            return Duration::ZERO;
        }
        self.end.saturating_duration_since(Instant::now())
    }

    pub fn wait(mut self) {
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for WebView {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.done.send(());
    }
}

fn key() -> Result<Zeroizing<String>, String> {
    let mut bytes = Zeroizing::new([0u8; 32]);
    OsRng.try_fill_bytes(bytes.as_mut()).map_err(|_| CLOSED)?;
    Ok(Zeroizing::new(
        bytes.iter().map(|b| format!("{b:02x}")).collect(),
    ))
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
enum Command {
    Open,
    List {
        search: String,
        offset: u32,
    },
    Create {
        name: String,
        avatar: String,
        locale: String,
        headless: bool,
    },
    Edit {
        id: String,
        updated_at: i64,
        name: String,
        avatar: String,
        locale: String,
        headless: bool,
    },
    End,
}

struct Session {
    binding: (String, String),
    key: Zeroizing<String>,
    opened: bool,
    end: Instant,
    window: Instant,
    calls: u8,
}

impl Session {
    fn new(runtime: &mut Runtime) -> Result<Self, String> {
        let grant = runtime.authorized()?;
        if grant.client != Client::Manager.name() || !grant.allows("profiles.read") {
            return Err("permission_denied".into());
        }
        let now = Instant::now();
        Ok(Self {
            binding: (grant.id, grant.namespace),
            key: key()?,
            opened: false,
            end: now + LIFETIME,
            window: now,
            calls: 0,
        })
    }

    fn valid(&self, stop: &AtomicBool) -> bool {
        !stop.load(Ordering::Acquire) && Instant::now() < self.end
    }

    fn serve(mut self, listener: TcpListener, mut runtime: Runtime, stop: &AtomicBool) {
        let Ok(address) = listener.local_addr() else {
            return;
        };
        let host = address.to_string();
        for socket in listener.incoming() {
            let Ok(mut socket) = socket else { break };
            if !self.valid(stop) {
                break;
            }
            let result = read_request(&mut socket, &host, &self.key);
            match result {
                Ok(Request::Asset(mime, bytes)) => {
                    let _ = respond(&mut socket, "200 OK", mime, bytes);
                }
                Ok(Request::Action(Command::End)) if self.opened => {
                    let _ = reply(&mut socket, "200 OK", json!({"ended":true}));
                    break;
                }
                Ok(Request::Action(command)) if self.valid(stop) => {
                    match self.process(&mut runtime, command, stop) {
                        Ok(data) if self.valid(stop) => {
                            let _ = reply(&mut socket, "200 OK", data);
                        }
                        Err(code)
                            if matches!(
                                code.as_str(),
                                "invalid_locale"
                                    | "invalid_avatar"
                                    | "invalid_profile_name"
                                    | "profile_changed"
                                    | "close_sessions_first"
                                    | "permission_denied"
                                    | "rate_limited"
                                    | "network_unavailable"
                                    | "sdk_busy"
                            ) =>
                        {
                            let _ = reply(&mut socket, "400 Bad Request", json!({"error":code}));
                        }
                        _ => {
                            let _ = reply(&mut socket, "403 Forbidden", json!({"error":"closed"}));
                            break;
                        }
                    }
                }
                _ => {
                    let _ = reply(&mut socket, "403 Forbidden", json!({"error":"closed"}));
                }
            }
        }
    }

    fn process(
        &mut self,
        rt: &mut Runtime,
        command: Command,
        stop: &AtomicBool,
    ) -> Result<Value, String> {
        let open = matches!(command, Command::Open);
        if self.opened == open
            || (!self.opened && self.window.elapsed() >= START_WINDOW)
            || !self.valid(stop)
        {
            return Err(CLOSED.into());
        }
        if self.window.elapsed() >= RATE_WINDOW {
            self.calls = 0;
            self.window = Instant::now();
        }
        if self.calls >= 30 {
            return Err("rate_limited".into());
        }
        self.calls += 1;
        // Every action must still be approved for the exact pairing that opened the view.
        let grant = rt.authorized()?;
        if grant.id != self.binding.0
            || grant.namespace != self.binding.1
            || !grant.allows("profiles.read")
            || !self.valid(stop)
        {
            return Err(CLOSED.into());
        }
        match command {
            Command::Open => {
                let mut view = self.page(rt, &grant, "", 0)?;
                self.key = key()?;
                self.opened = true;
                view["session"] = json!(self.key.as_str());
                view["avatars"] = json!(AVATARS);
                view["remaining"] =
                    json!(self.end.saturating_duration_since(Instant::now()).as_secs());
                Ok(view)
            }
            Command::List { search, offset } if offset <= 1_000_000 => {
                self.page(rt, &grant, &search, offset)
            }
            Command::Create {
                name,
                avatar,
                locale,
                headless,
            } if grant.allows("profiles.write") => {
                let db = rt.db(&grant)?;
                if !self.valid(stop) {
                    return Err(CLOSED.into());
                }
                db.create(&name, &avatar, &locale, headless)?;
                Ok(json!({"saved":true}))
            }
            Command::Edit {
                id,
                updated_at,
                name,
                avatar,
                locale,
                headless,
            } if grant.allows("profiles.write") => {
                // A different process can own a browser. Use its existing shared SDK lock.
                let _guard = rt.sdk_access(true)?;
                let db = rt.db(&grant)?;
                if !self.valid(stop) {
                    return Err(CLOSED.into());
                }
                db.update_revision(&Profile {
                    id,
                    updated_at,
                    name,
                    avatar,
                    locale,
                    headless,
                })?;
                Ok(json!({"saved":true}))
            }
            _ => Err("permission_denied".into()),
        }
    }

    fn page(
        &self,
        rt: &mut Runtime,
        grant: &Grant,
        search: &str,
        offset: u32,
    ) -> Result<Value, String> {
        let data = rt.snapshot_for(grant, search, offset)?;
        let mut view = json!({"profiles":data["profiles"], "count":data["count"], "write":grant.allows("profiles.write")});
        if grant.allows("account.read") {
            view["plan"] = data["account"]["plan"].clone();
            view["active"] = json!(grant.active);
        }
        if grant.allows("usage.read") {
            view["usage"] = data["usage"].clone()
        }
        if grant.allows("sdk.read") {
            view["configured"] = data["configured"].clone()
        }
        Ok(view)
    }
}

enum Request {
    Asset(&'static str, &'static [u8]),
    Action(Command),
}

fn asset(path: &str) -> Option<Request> {
    macro_rules! files {
        ($($name:literal),+) => { match path {
            $(concat!("/avatars/", $name, ".svg") => include_bytes!(concat!("../assets/avatars/", $name, ".svg")).as_slice(),)+
            _ => return None,
        }};
    }
    let (mime, bytes): (&str, &[u8]) = match path {
        "/" => (
            "text/html; charset=utf-8",
            include_bytes!("../web/index.html"),
        ),
        "/style.css" => ("text/css", include_bytes!("../web/style.css")),
        "/app.js" => ("text/javascript", include_bytes!("../web/app.js")),
        "/camellia.svg" => ("image/svg+xml", include_bytes!("../assets/camellia.svg")),
        "/regular.ttf" => ("font/ttf", include_bytes!("../assets/fonts/Geist-450.ttf")),
        "/medium.ttf" => ("font/ttf", include_bytes!("../assets/fonts/Geist-620.ttf")),
        _ => (
            "image/svg+xml",
            files!(
                "hood", "cat", "ghost", "owl", "robot", "rabbit", "fox", "frog", "penguin", "wolf",
                "skull", "octopus"
            ),
        ),
    };
    Some(Request::Asset(mime, bytes))
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidInput.into()
}

fn read_request(stream: &mut TcpStream, host: &str, key: &str) -> io::Result<Request> {
    let deadline = Instant::now() + Duration::from_secs(2);
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    let mut buffer = Zeroizing::new([0u8; 8192]);
    let mut used = 0;
    loop {
        stream.set_read_timeout(Some(deadline.saturating_duration_since(Instant::now())))?;
        let n = stream.read(&mut buffer[used..])?;
        if n == 0 {
            return Err(invalid());
        }
        used += n;
        let mut headers = [httparse::EMPTY_HEADER; 48];
        let mut req = httparse::Request::new(&mut headers);
        let httparse::Status::Complete(start) =
            req.parse(&buffer[..used]).map_err(|_| invalid())?
        else {
            continue;
        };
        let header = |name: &str| -> io::Result<&[u8]> {
            let mut matches = req
                .headers
                .iter()
                .filter(|h| h.name.eq_ignore_ascii_case(name));
            let value = matches.next().map(|h| h.value).unwrap_or_default();
            if matches.next().is_some() {
                return Err(invalid());
            }
            Ok(value)
        };
        if req.version != Some(1)
            || req
                .headers
                .iter()
                .any(|h| h.name.eq_ignore_ascii_case("Transfer-Encoding"))
        {
            return Err(invalid());
        }
        let path = req.path.ok_or_else(invalid)?;
        if req.method == Some("GET")
            && header("Content-Length")?.is_empty()
            && header("Host")? == host.as_bytes()
        {
            return asset(path).ok_or_else(invalid);
        }
        if req.method != Some("POST") || path != "/view" {
            return Err(invalid());
        }
        // Read the bounded body before responding. Closing with unread bytes can
        // reset a split request on Windows and lose the error response.
        let size = std::str::from_utf8(header("Content-Length")?)
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|n| (1..=MAX_BODY).contains(n))
            .ok_or_else(invalid)?;
        if start + size > buffer.len() || used > start + size {
            return Err(invalid());
        }
        if used < start + size {
            continue;
        }
        if header("Host")? != host.as_bytes()
            || header("Origin")? != format!("http://{host}").as_bytes()
            || !matches!(header("Sec-Fetch-Site")?, b"" | b"same-origin")
            || header("Content-Type")? != b"application/json"
            || !bool::from(header("X-Crimson-View")?.ct_eq(key.as_bytes()))
        {
            return Err(invalid());
        }
        return serde_json::from_slice(&buffer[start..used])
            .map(Request::Action)
            .map_err(|_| invalid());
    }
}

fn reply(stream: &mut TcpStream, status: &str, value: Value) -> io::Result<()> {
    respond(
        stream,
        status,
        "application/json",
        &serde_json::to_vec(&value)?,
    )
}

fn respond(stream: &mut TcpStream, status: &str, mime: &str, body: &[u8]) -> io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\
        Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n\
        Cross-Origin-Resource-Policy: same-origin\r\nCross-Origin-Opener-Policy: same-origin\r\n\
        Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; \
        connect-src 'self'; font-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'\r\n\r\n",
        body.len()
    )?;
    stream.write_all(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profiles::tests::Workspace;

    fn runtime(dir: &Workspace, write: bool) -> Runtime {
        let mut api = Api::new(Client::Manager);
        api.local_entry = Some("a".repeat(64));
        let mut scopes = vec!["profiles.read"];
        if write {
            scopes.push("profiles.write")
        }
        api.status_reply = json!({
            "client":"manager", "id":"c".repeat(32), "namespace":"b".repeat(64),
            "expires_at":u64::MAX, "scopes":scopes,
            "account":{"avatar":"fox","plan":"Solo","state":"active"},
            "usage":{"browsers":1,"max_browsers":3,"contexts":2,"max_contexts":6}
        });
        Runtime::new(api, dir.0.clone())
    }

    fn create() -> Command {
        Command::Create {
            name: "Storefront QA".into(),
            avatar: "fox".into(),
            locale: "en-US".into(),
            headless: false,
        }
    }

    fn listing() -> Command {
        Command::List {
            search: "storefront".into(),
            offset: 0,
        }
    }

    #[test]
    fn web_identity_and_permissions_are_checked_on_every_request() {
        let dir = Workspace::new();
        let mut rt = runtime(&dir, false);
        let mut view = Session::new(&mut rt).unwrap();
        let stop = AtomicBool::new(false);
        let data = view.process(&mut rt, Command::Open, &stop).unwrap();
        assert_eq!(data["write"], false);
        assert!(
            [
                "plan",
                "usage",
                "active",
                "configured",
                "namespace",
                "scopes",
                "account",
                "id",
                "expires_at"
            ]
            .iter()
            .all(|k| data.get(k).is_none())
        );
        assert_eq!(
            view.process(&mut rt, create(), &stop).unwrap_err(),
            "permission_denied"
        );
        view.binding.0 = "d".repeat(32);
        assert_eq!(view.process(&mut rt, listing(), &stop).unwrap_err(), CLOSED);
        view.binding.0 = "c".repeat(32);
        view.calls = 30;
        assert_eq!(
            view.process(&mut rt, listing(), &stop).unwrap_err(),
            "rate_limited"
        );
        view.end = Instant::now();
        assert_eq!(view.process(&mut rt, listing(), &stop).unwrap_err(), CLOSED);
    }

    #[test]
    fn web_profile_edits_respect_active_sessions_and_saved_revisions() {
        let dir = Workspace::new();
        let mut rt = runtime(&dir, true);
        let mut view = Session::new(&mut rt).unwrap();
        let stop = AtomicBool::new(false);
        view.process(&mut rt, Command::Open, &stop).unwrap();
        view.process(&mut rt, create(), &stop).unwrap();
        let page = view.process(&mut rt, listing(), &stop).unwrap();
        assert_eq!(page["count"], 1);
        let item = &page["profiles"][0];
        let edit = || Command::Edit {
            id: item["id"].as_str().unwrap().into(),
            updated_at: item["updated_at"].as_i64().unwrap(),
            name: "Storefront QA".into(),
            avatar: "cat".into(),
            locale: "".into(),
            headless: true,
        };
        let active = rt.sdk_access(false).unwrap();
        assert_eq!(
            view.process(&mut rt, edit(), &stop).unwrap_err(),
            "close_sessions_first"
        );
        drop(active);
        view.process(&mut rt, edit(), &stop).unwrap();
        assert_eq!(
            view.process(&mut rt, edit(), &stop).unwrap_err(),
            "profile_changed"
        );
        let saved = view.process(&mut rt, listing(), &stop).unwrap();
        assert_eq!(saved["profiles"][0]["avatar"], "cat");
        assert_eq!(saved["profiles"][0]["headless"], true);
        assert!(saved.get("session").is_none());
    }

    #[test]
    fn web_loopback_requires_same_origin_and_rotates_the_launch_key() {
        let dir = Workspace::new();
        let mut rt = runtime(&dir, true);
        let view = Session::new(&mut rt).unwrap();
        let first = view.key.clone();
        let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = socket.local_addr().unwrap();
        let host = addr.to_string();
        let origin = format!("http://{host}");
        let server = thread::spawn(move || view.serve(socket, rt, &AtomicBool::new(false)));
        let post = |authority: &str, source: &str, k: &str, body: &str| {
            let mut conn = TcpStream::connect(addr).unwrap();
            conn.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let headers = format!(
                "POST /view HTTP/1.1\r\nHost: {authority}\r\nOrigin: {source}\r\n\
                 Content-Type: application/json\r\nX-Crimson-View: {k}\r\nContent-Length: {}\r\n\r\n",
                body.len()
            );
            conn.write_all(headers.as_bytes()).unwrap();
            conn.write_all(body.as_bytes()).unwrap();
            let mut reply = String::new();
            conn.read_to_string(&mut reply).unwrap();
            let (header, bytes) = reply.split_once("\r\n\r\n").unwrap();
            assert!(header.contains("Cache-Control: no-store"));
            assert!(header.contains("frame-ancestors 'none'"));
            assert!(!header.contains("Access-Control-Allow-Origin"));
            (
                header.contains("200 OK"),
                serde_json::from_str::<Value>(bytes).unwrap(),
            )
        };
        let open = r#"{"action":"open"}"#;
        assert!(!post("localhost", &origin, &first, open).0);
        assert!(!post(&host, "https://example.org", &first, open).0);
        assert!(!post(&host, &origin, "", open).0);
        assert!(!post(&host, &origin, &first, r#"{"action":"session_start"}"#).0);
        let (ok, data) = post(&host, &origin, &first, open);
        assert!(ok);
        let next = data["session"].as_str().unwrap();
        assert!(next != first.as_str());
        assert!(!post(&host, &origin, &first, open).0);
        assert!(post(&host, &origin, next, r#"{"action":"end"}"#).0);
        server.join().unwrap();
        for name in AVATARS {
            assert!(asset(&format!("/avatars/{name}.svg")).is_some());
        }
        assert!(asset("/Cargo.toml").is_none());
    }
}
