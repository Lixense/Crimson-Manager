//! Private, bounded request/reply channel to one manager-owned SDK companion.

use crate::connection::{Authorization, Operation};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

const COMPANION: &str = include_str!("../sdk/bridge.py");
const CHECK: Duration = Duration::from_secs(30);
const INSTALL: Duration = Duration::from_secs(15 * 60);
const LAUNCH: Duration = Duration::from_secs(120);
const CLOSE: Duration = Duration::from_secs(10);
const CANCEL_GRACE: Duration = Duration::from_secs(2);
const MAX_REPLY: u64 = 1024;
const MAX_SESSIONS: usize = 16;

pub struct SdkBridge {
    python: PathBuf,
    profiles_root: PathBuf,
    delegated: Option<Authorization>,
    #[cfg(feature = "test-fixtures")]
    pub(crate) fixture_catalog: Option<(String, String)>,
}

pub(crate) fn python_command(python: &std::path::Path) -> Command {
    let mut cmd = Command::new(python);
    cmd.env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // Resolve the signed-in user's normal SDK storage without inheriting auth,
    // catalog overrides, Python hooks or the manager's own credentials.
    for name in [
        "PATH",
        "HOME",
        "USERPROFILE",
        "HOMEDRIVE",
        "HOMEPATH",
        "APPDATA",
        "LOCALAPPDATA",
        "SYSTEMROOT",
        "WINDIR",
        "PROGRAMFILES",
        "PROGRAMFILES(X86)",
        "TEMP",
        "TMP",
        "TMPDIR",
        "LANG",
        "LC_ALL",
        "XDG_CACHE_HOME",
        "XDG_DATA_HOME",
        "XDG_CONFIG_HOME",
        "XDG_RUNTIME_DIR",
        "DISPLAY",
        "WAYLAND_DISPLAY",
        "XAUTHORITY",
        "DBUS_SESSION_BUS_ADDRESS",
    ] {
        if let Some(value) = std::env::var_os(name) {
            cmd.env(name, value);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd
}

impl SdkBridge {
    pub fn new(python: PathBuf, profiles_root: PathBuf) -> Self {
        Self {
            python,
            profiles_root,
            delegated: None,
            #[cfg(feature = "test-fixtures")]
            fixture_catalog: None,
        }
    }

    pub(crate) fn delegate(mut self, authorization: Authorization) -> Self {
        self.delegated = Some(authorization);
        self
    }

    fn authorization(&self, purpose: Operation) -> Result<&str, String> {
        self.delegated
            .as_ref()
            .ok_or("license_mismatch")?
            .for_operation(purpose)
    }

    fn start(
        &self,
        program: &str,
        operation: Option<Operation>,
        lock: Option<File>,
    ) -> Result<Process, String> {
        if !self.python.is_absolute() || !self.profiles_root.is_absolute() {
            return Err("invalid_sdk_path".into());
        }
        let mut cmd = python_command(&self.python);
        cmd.args(["-I", "-u", "-c", program, "--profiles-dir"])
            .arg(&self.profiles_root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());

        // Scoped SDK activation is limited to the designated install or launch.
        // The OS keyring's pairing token never enters the SDK process.
        let mut binding = None;
        if let Some(purpose) = operation {
            let value = self.authorization(purpose)?;
            cmd.env("CRIMSON_MANAGER_OPERATION", purpose.name())
                .env("CRIMSON_LICENSE_KEY", value);
            #[cfg(feature = "test-fixtures")]
            if let Some((origin, public_key)) = &self.fixture_catalog {
                cmd.arg("--test-catalog").arg(origin).arg(public_key);
            }
            binding = Some(Sha256::digest(value).into());
        }
        let mut child = cmd.spawn().map_err(|_| "sdk_unavailable")?;
        // No SDK command is sent until the process has been placed in its job.
        #[cfg(windows)]
        let job = match contain(&child) {
            Ok(job) => job,
            Err(()) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("containment_failed".into());
            }
        };
        let input = child.stdin.take().expect("piped stdin");
        let mut output = BufReader::new(child.stdout.take().expect("piped stdout"));
        let (sender, frames) = mpsc::sync_channel(MAX_SESSIONS + 1);
        let child = Arc::new(ChildOwner(Mutex::new(Some(Companion {
            child,
            #[cfg(windows)]
            job,
            _lock: lock,
        }))));
        let owner = Process {
            child: Arc::clone(&child),
            input: Some(input),
            frames,
            live: BTreeMap::new(),
            serial: 0,
            python: self.python.clone(),
            root: self.profiles_root.clone(),
            binding,
        };
        // Read idle disconnect events without polling the SDK or holding the UI worker.
        thread::Builder::new()
            .spawn(move || {
                loop {
                    let result = read_reply(&mut output);
                    let terminal = result.is_err();
                    if sender.send(result).is_err() {
                        break;
                    }
                    if terminal {
                        // The last window can close while an MCP client is idle on stdin.
                        let _ = child.finish(Instant::now() + CLOSE);
                        break;
                    }
                }
            })
            .map_err(|_| "sdk_unavailable")?;
        Ok(owner)
    }

    fn once(
        &self,
        request: Value,
        timeout: Duration,
        cancel: Option<&AtomicBool>,
    ) -> Result<Value, String> {
        let mut sdk = self.start(
            COMPANION,
            (request["op"] == "install").then_some(Operation::Download),
            None,
        )?;
        let reply = sdk.request_cancellable(request, timeout, cancel)?;
        sdk.shutdown()?;
        Ok(reply)
    }

    pub fn version(&self) -> Result<String, String> {
        let reply = self.once(json!({"op":"version"}), CHECK, None)?;
        if reply["protocol"] != 2 {
            return Err("unsupported_sdk_protocol".into());
        }
        version_field(&reply["sdk_version"])
    }

    pub fn browser_info(&self) -> Result<Value, String> {
        browser_info(self.once(json!({"op":"browser_info"}), CHECK, None)?)
    }

    pub fn sdk_status(&self) -> Result<Value, String> {
        let reply = self.once(json!({"op":"sdk_status"}), CHECK, None)?;
        sdk_status_reply(reply)
    }

    pub fn install(&self) -> Result<Value, String> {
        self.install_cancellable(&AtomicBool::new(false))
    }

    pub fn install_cancellable(&self, cancel: &AtomicBool) -> Result<Value, String> {
        if cancel.load(Ordering::Acquire) {
            return Err("operation_cancelled".into());
        }
        let reply = self.once(json!({"op":"install"}), INSTALL, Some(cancel))?;
        browser_info(reply)
    }
}

fn version_field(value: &Value) -> Result<String, String> {
    let s = value.as_str().ok_or("invalid_sdk_reply")?;
    if s.len() > 80
        || !s.contains('.')
        || !s.as_bytes().first().is_some_and(u8::is_ascii_digit)
        || !s
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".+-".contains(&b))
    {
        return Err("invalid_sdk_reply".into());
    }
    Ok(s.into())
}

fn browser_info(reply: Value) -> Result<Value, String> {
    let installed = reply["installed"].as_bool().ok_or("invalid_sdk_reply")?;
    let running = reply["running"].as_bool().ok_or("invalid_sdk_reply")?;
    let version = installed
        .then(|| version_field(&reply["browser_version"]))
        .transpose()?;
    Ok(json!({"installed":installed, "browser_version":version, "running":running}))
}

fn sdk_status_reply(reply: Value) -> Result<Value, String> {
    if reply["protocol"] != 2 {
        return Err("unsupported_sdk_protocol".into());
    }
    let version = version_field(&reply["sdk_version"])?;
    let paired = match &reply["paired_browser_version"] {
        Value::Null => None,
        spec => Some(version_field(spec)?),
    };
    let browser = browser_info(reply)?;
    Ok(
        json!({"python_sdk":version, "paired_browser_version":paired, "browser":{
            "installed":browser["installed"], "browser_version":browser["browser_version"]
        }}),
    )
}

#[derive(Debug)]
enum Frame {
    Closed(u64),
    Reply(Value),
    Rejected(&'static str),
}

fn read_reply(input: &mut impl BufRead) -> Result<Frame, &'static str> {
    let mut line = Vec::new();
    input
        .take(MAX_REPLY + 1)
        .read_until(b'\n', &mut line)
        .map_err(|_| "sdk_disconnected")?;
    if line.is_empty() {
        return Err("sdk_disconnected");
    }
    if line.len() > MAX_REPLY as usize || !line.ends_with(b"\n") {
        return Err("invalid_sdk_reply");
    }
    let reply: Value = serde_json::from_slice(&line).map_err(|_| "invalid_sdk_reply")?;
    if let Some(serial) = reply["closed"].as_u64()
        && serial > 0
        && reply.as_object().is_some_and(|object| object.len() == 1)
    {
        return Ok(Frame::Closed(serial));
    }
    if reply["ok"] == true {
        return Ok(Frame::Reply(reply));
    }
    if reply["ok"] != false {
        return Err("invalid_sdk_reply");
    }
    // Do not forward arbitrary error text or extra data from the configured interpreter.
    let code = reply["error"].as_str().unwrap_or_default();
    for known in [
        "invalid_request",
        "sdk_unavailable",
        "browser_not_installed",
        "profile_unavailable",
        "profile_busy",
        "already_running",
        "local_session_limit",
        "sdk_status_failed",
        "launch_failed",
        "seat_limit_reached",
        "seat_churn_limit_reached",
        "rate_limited",
        "license_revoked",
        "license_expired",
        "license_suspended",
        "device_limit_reached",
        "network_error",
        "account_inactive",
        "subscription_expired",
        "install_failed",
        "browser_info_failed",
        "close_failed",
        "license_mismatch",
    ] {
        if code == known {
            return Ok(Frame::Rejected(known));
        }
    }
    Err("invalid_sdk_reply")
}

struct Companion {
    child: Child,
    #[cfg(windows)]
    job: std::os::windows::io::OwnedHandle,
    _lock: Option<File>,
}

// The stdout reader and request owner can both observe exit. Only one may reap
// the child and release its shared installation lock.
struct ChildOwner(Mutex<Option<Companion>>);

impl ChildOwner {
    fn pid(&self) -> Option<u32> {
        self.0
            .lock()
            .unwrap()
            .as_ref()
            .map(|owned| owned.child.id())
    }

    fn running(&self) -> bool {
        let mut slot = self.0.lock().unwrap();
        let Some(owned) = slot.as_mut() else {
            return false;
        };
        match owned.child.try_wait() {
            Ok(None) => true,
            Ok(Some(_)) => {
                slot.take();
                false
            }
            Err(_) => false,
        }
    }

    fn stop(&self) {
        let mut slot = self.0.lock().unwrap();
        let Some(mut owned) = slot.take() else { return };
        #[cfg(windows)]
        drop(owned.job);
        if matches!(owned.child.try_wait(), Ok(None)) {
            #[cfg(unix)]
            // SAFETY: process_group(0) gives our live child its own group with its PID.
            unsafe {
                libc::kill(-(owned.child.id() as i32), libc::SIGKILL);
            }
            let _ = owned.child.kill();
        }
        let _ = owned.child.wait();
    }

    fn finish(&self, deadline: Instant) -> Result<(), String> {
        while self.running() {
            if Instant::now() >= deadline {
                self.stop();
                return Err("close_failed".into());
            }
            thread::sleep(Duration::from_millis(10));
        }
        Ok(())
    }
}

struct Process {
    child: Arc<ChildOwner>,
    input: Option<ChildStdin>,
    frames: mpsc::Receiver<Result<Frame, &'static str>>,
    live: BTreeMap<String, u64>,
    serial: u64,
    python: PathBuf,
    root: PathBuf,
    binding: Option<[u8; 32]>,
}

impl Process {
    fn request(&mut self, request: Value, timeout: Duration) -> Result<Value, String> {
        self.request_cancellable(request, timeout, None)
    }

    fn request_cancellable(
        &mut self,
        request: Value,
        timeout: Duration,
        cancel: Option<&AtomicBool>,
    ) -> Result<Value, String> {
        match self.exchange(request, timeout, cancel) {
            Ok(Frame::Reply(value)) => Ok(value),
            // A complete server rejection leaves the stream and siblings intact.
            Ok(Frame::Rejected(code)) => Err(code.into()),
            Err("operation_cancelled") => {
                // Let a cooperative installer finish on EOF before retiring its process group.
                let _ = self.finish(Instant::now() + CANCEL_GRACE);
                Err("operation_cancelled".into())
            }
            result => {
                self.stop();
                Err(result.err().unwrap_or("invalid_sdk_reply").into())
            }
        }
    }

    fn exchange(
        &mut self,
        request: Value,
        timeout: Duration,
        cancel: Option<&AtomicBool>,
    ) -> Result<Frame, &'static str> {
        if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
            return Err("operation_cancelled");
        }
        let deadline = Instant::now() + timeout;
        let mut data = serde_json::to_vec(&request).map_err(|_| "invalid_request")?;
        data.push(b'\n');
        if data.len() > 4096 {
            return Err("invalid_request");
        }
        let mut input = self.input.take().ok_or("sdk_disconnected")?;
        let (tx, rx) = mpsc::sync_channel(1);
        thread::Builder::new()
            .spawn(move || {
                if input.write_all(&data).is_ok() {
                    let _ = tx.send(input);
                }
            })
            .map_err(|_| "sdk_unavailable")?;
        self.input = Some(receive_until(&rx, deadline, cancel)?);
        for _ in 0..=MAX_SESSIONS {
            let frame = receive_until(&self.frames, deadline, cancel)??;
            if let Frame::Closed(serial) = frame {
                self.disconnected(serial)?;
            } else {
                return Ok(frame);
            }
        }
        Err("invalid_sdk_reply")
    }

    fn disconnected(&mut self, serial: u64) -> Result<(), &'static str> {
        if serial > self.serial {
            return Err("invalid_sdk_reply");
        }
        self.live.retain(|_, current| *current != serial);
        Ok(())
    }

    fn refresh(&mut self) -> bool {
        for _ in 0..=MAX_SESSIONS {
            match self.frames.try_recv() {
                Ok(Ok(Frame::Closed(serial))) if self.disconnected(serial).is_ok() => (),
                Err(mpsc::TryRecvError::Empty) => return self.is_running(),
                _ => break,
            }
        }
        false
    }

    fn is_running(&self) -> bool {
        self.child.running()
    }

    fn stop(&mut self) {
        self.live.clear();
        self.input.take();
        self.child.stop();
    }

    fn finish(&mut self, deadline: Instant) -> Result<(), String> {
        self.input.take();
        self.child.finish(deadline)
    }

    fn shutdown(&mut self) -> Result<(), String> {
        if !self.is_running() {
            return Ok(());
        }
        // Each SDK close hook can synchronously join a refresher and release a lease.
        let timeout = CLOSE + Duration::from_secs(5 * self.live.len().saturating_sub(1) as u64);
        let deadline = Instant::now() + timeout;
        let reply = self.request(json!({"op":"close"}), timeout)?;
        if reply["running"] != false {
            return Err("close_failed".into());
        }
        self.finish(deadline)
    }
}

fn receive_until<T>(
    channel: &mpsc::Receiver<T>,
    deadline: Instant,
    cancel: Option<&AtomicBool>,
) -> Result<T, &'static str> {
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let wait = if let Some(flag) = cancel {
            if flag.load(Ordering::Acquire) {
                return Err("operation_cancelled");
            }
            remaining.min(Duration::from_millis(100))
        } else {
            remaining
        };
        match channel.recv_timeout(wait) {
            Ok(value) => return Ok(value),
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err("sdk_disconnected"),
            Err(mpsc::RecvTimeoutError::Timeout) if wait == remaining => return Err("sdk_timeout"),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.stop();
    }
}

/// One private driver per Runtime. Grants are supplied afresh for every launch.
#[derive(Default)]
pub struct SharedSessions {
    worker: Option<Process>,
}

impl SharedSessions {
    pub fn pid(&self) -> Option<u32> {
        self.worker.as_ref().and_then(|worker| worker.child.pid())
    }

    pub fn running(&mut self) -> Vec<String> {
        if let Some(worker) = &mut self.worker {
            if worker.refresh() {
                return worker.live.keys().cloned().collect();
            }
            self.worker = None;
        }
        Vec::new()
    }

    pub fn launch(
        &mut self,
        bridge: &SdkBridge,
        profile_id: &str,
        headless: bool,
        locale: &str,
        lock: File,
    ) -> Result<(), String> {
        let live = self.running();
        if live.len() >= MAX_SESSIONS {
            return Err("local_session_limit".into());
        }
        if live.iter().any(|id| id == profile_id) {
            return Err("profile_running".into());
        }
        if live.is_empty() {
            if let Some(mut idle) = self.worker.take() {
                idle.finish(Instant::now() + CLOSE)?;
            }
            self.worker = Some(bridge.start(COMPANION, Some(Operation::Run), Some(lock))?);
        }
        let worker = self.worker.as_mut().ok_or("sdk_disconnected")?;
        if worker.root != bridge.profiles_root
            || worker.binding != Some(Sha256::digest(bridge.authorization(Operation::Run)?).into())
        {
            return Err("license_mismatch".into());
        }
        if worker.python != bridge.python {
            return Err("close_sessions_first".into());
        }
        worker.serial += 1;
        let request = json!({
            "op":"launch", "session":worker.serial, "profile_id":profile_id, "headless":headless,
            "locale":(!locale.is_empty()).then_some(locale),
        });
        match worker.request(request, LAUNCH) {
            Ok(reply) if reply["running"] == true => {
                worker.live.insert(profile_id.to_owned(), worker.serial);
                Ok(())
            }
            Ok(_) => {
                self.stop_all();
                Err("invalid_sdk_reply".into())
            }
            Err(code) => {
                if worker.live.is_empty() {
                    let _ = worker.finish(Instant::now() + CLOSE);
                    self.worker = None;
                }
                Err(code)
            }
        }
    }

    pub fn close(&mut self, profile_id: &str) -> Result<(), String> {
        self.running();
        let worker = self.worker.as_mut().ok_or("session_not_found")?;
        let serial = *worker.live.get(profile_id).ok_or("session_not_found")?;
        if worker.live.len() == 1 {
            return self.worker.take().expect("live worker").shutdown();
        }
        let reply = worker.request(json!({"op":"stop","session":serial}), CLOSE)?;
        if reply["running"] != false {
            self.stop_all();
            return Err("invalid_sdk_reply".into());
        }
        worker.live.remove(profile_id);
        Ok(())
    }

    pub fn stop_all(&mut self) {
        if let Some(mut worker) = self.worker.take() {
            let _ = worker.shutdown();
        }
    }
}

impl Drop for SharedSessions {
    fn drop(&mut self) {
        self.stop_all();
    }
}

#[cfg(windows)]
pub(crate) fn contain(child: &Child) -> Result<std::os::windows::io::OwnedHandle, ()> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::JobObjects::*;

    // SAFETY: the kernel copies the initialized limits before returning. OwnedHandle
    // closes the sole job handle, including when assignment or setup fails.
    unsafe {
        let raw = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if raw.is_null() {
            return Err(());
        }
        let job = OwnedHandle::from_raw_handle(raw);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            raw,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            std::mem::size_of_val(&limits) as u32,
        ) == 0
            || AssignProcessToJobObject(raw, child.as_raw_handle()) == 0
        {
            return Err(());
        }
        Ok(job)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    #[test]
    fn an_unapproved_install_cannot_create_a_worker() {
        let unapproved = SdkBridge::new(test_python(), std::env::temp_dir());
        assert!(matches!(
            unapproved.start(FIXTURE, Some(Operation::Download), None),
            Err(code) if code == "license_mismatch"
        ));
    }

    #[test]
    fn activation_is_opaque_and_confined_to_its_operation() {
        for invalid in [
            String::new(),
            "a".repeat(513),
            format!("{}\\n", "a".repeat(50)),
            "a ".repeat(20),
        ] {
            assert!(Authorization::new(Operation::Run, zeroize::Zeroizing::new(invalid)).is_err());
        }
        let run = bridge();
        assert!(run.authorization(Operation::Run).is_ok());
        assert!(run.authorization(Operation::Download).is_err());
        let install = approved(Operation::Download, "test".repeat(12));
        assert!(install.authorization(Operation::Download).is_ok());
        assert!(install.authorization(Operation::Run).is_err());
    }

    use super::*;

    // No SDK import or browser. This Python process speaks only the private pipe protocol.
    const FIXTURE: &str = r#"
import json, os, sys, time
assert not any(name.startswith("CRIMSON_") for name in os.environ)
for line in sys.stdin:
    request = json.loads(line)
    op = request["op"]
    if op == "hang":
        time.sleep(60)
    if op == "exit":
        break
    if op == "last_window_closed":
        print(json.dumps({"ok":True}))
        print(json.dumps({"closed":1}))
        break
    if op == "install":
        with open(request["started"], "xb"):
            pass
        if request["stalled"]:
            time.sleep(60)
        sys.stdin.read()
        with open(request["finished"], "xb"):
            pass
        break
    if op == "oversize":
        print("x" * 2000)
        continue
    if request.get("profile_id") == "denied":
        print(json.dumps({"ok":False,"error":"seat_limit_reached"}))
        continue
    if request.get("profile_id") == "manual":
        print(json.dumps({"closed":1}))
    if op == "idle":
        print(json.dumps({"ok":True}))
        print(json.dumps({"closed":request["session"]}))
        continue
    print("fixture diagnostic", file=sys.stderr)
    print(json.dumps({"ok": True, "running": op not in ("close", "stop")}))
    if op == "close":
        break
"#;

    pub(crate) fn test_python() -> PathBuf {
        let name = if cfg!(windows) {
            "python.exe"
        } else {
            "python3"
        };
        std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|dir| dir.join(name))
            .find(|path| path.is_absolute() && path.is_file())
            .expect("Python is required for the stdio fixture")
    }

    fn approved(purpose: Operation, value: String) -> SdkBridge {
        let approval = Authorization::new(purpose, zeroize::Zeroizing::new(value)).unwrap();
        SdkBridge::new(test_python(), std::env::temp_dir()).delegate(approval)
    }

    fn bridge() -> SdkBridge {
        approved(Operation::Run, "local-fixture".repeat(4))
    }

    fn fixture() -> Process {
        bridge().start(FIXTURE, None, None).unwrap()
    }

    fn fixture_guard() -> File {
        File::open(std::env::current_exe().unwrap()).unwrap()
    }

    pub(crate) fn sessions(id: &str) -> SharedSessions {
        sessions_with_lock(id, None)
    }

    fn sessions_with_lock(id: &str, lock: Option<File>) -> SharedSessions {
        let approved = bridge();
        let mut worker = approved.start(FIXTURE, None, lock).unwrap();
        worker.binding =
            Some(Sha256::digest(approved.authorization(Operation::Run).unwrap()).into());
        worker.serial = 1;
        worker.live.insert(id.to_owned(), 1);
        worker
            .request(json!({"op":"launch","session":1}), CHECK)
            .unwrap();
        SharedSessions {
            worker: Some(worker),
        }
    }

    #[test]
    fn siblings_survive_close_and_rejection_and_stale_notifications() {
        let mut group = sessions("first");
        let sdk = bridge();
        let pid = group.pid().unwrap();
        group
            .launch(&sdk, "second", true, "", fixture_guard())
            .unwrap();
        group
            .launch(&sdk, "manual", true, "", fixture_guard())
            .unwrap();
        assert_eq!(group.running(), ["manual", "second"]);
        group
            .launch(&sdk, "first", true, "", fixture_guard())
            .unwrap();
        assert_eq!(
            group
                .launch(&sdk, "denied", true, "", fixture_guard())
                .unwrap_err(),
            "seat_limit_reached"
        );
        group.close("manual").unwrap();
        let worker = group.worker.as_mut().unwrap();
        worker
            .request(json!({"op":"idle","session":1}), CHECK)
            .unwrap();
        worker.request(json!({"op":"ready"}), CHECK).unwrap();
        assert_eq!(group.running(), ["first", "second"]);
        assert_eq!(group.pid(), Some(pid));
        group.close("first").unwrap();
        group.close("second").unwrap();
        assert_eq!(group.pid(), None);
    }

    #[test]
    fn last_manual_close_is_reaped_while_the_client_stays_idle() {
        let temp = crate::profiles::tests::Workspace::new();
        let path = temp.0.join("sdk.lock");
        let lock = File::create_new(&path).unwrap();
        let installer = File::options().read(true).write(true).open(path).unwrap();
        lock.try_lock_shared().unwrap();
        let mut group = sessions_with_lock("last", Some(lock));
        assert!(matches!(
            installer.try_lock(),
            Err(std::fs::TryLockError::WouldBlock)
        ));
        let worker = group.worker.as_mut().unwrap();
        worker
            .request(json!({"op":"last_window_closed"}), CHECK)
            .unwrap();
        assert!(matches!(
            worker.frames.recv_timeout(CHECK),
            Ok(Ok(Frame::Closed(1)))
        ));
        assert!(matches!(
            worker.frames.recv_timeout(CHECK),
            Ok(Err("sdk_disconnected"))
        ));
        assert!(matches!(
            worker.frames.recv_timeout(CHECK),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
        // No call to running(), close(), or Drop should be needed to reap the worker.
        assert_eq!(group.pid(), None);
        installer.try_lock().unwrap();
    }

    #[test]
    fn idle_events_are_drained_without_a_new_request() {
        let mut group = sessions("first");
        group
            .launch(&bridge(), "second", true, "", fixture_guard())
            .unwrap();
        group
            .worker
            .as_mut()
            .unwrap()
            .request(json!({"op":"idle","session":1}), CHECK)
            .unwrap();
        let deadline = Instant::now() + CHECK;
        while group.running().len() == 2 && Instant::now() < deadline {
            thread::yield_now();
        }
        assert_eq!(group.running(), ["second"]);
    }

    #[test]
    fn running_worker_rejects_replacement_namespace_and_interpreter() {
        let mut group = sessions("first");
        let changed = approved(Operation::Run, "replaced".repeat(6));
        assert_eq!(
            group
                .launch(&changed, "other", true, "", fixture_guard())
                .unwrap_err(),
            "license_mismatch"
        );
        let mut sdk = bridge();
        sdk.profiles_root.push("different");
        assert_eq!(
            group
                .launch(&sdk, "other", true, "", fixture_guard())
                .unwrap_err(),
            "license_mismatch"
        );
        let mut sdk = bridge();
        sdk.python.set_extension("other");
        assert_eq!(
            group
                .launch(&sdk, "other", true, "", fixture_guard())
                .unwrap_err(),
            "close_sessions_first"
        );
        assert_eq!(group.running(), ["first"]);
    }

    #[test]
    fn drives_and_reaps_companion() {
        let mut session = fixture();
        assert_ne!(session.child.pid().unwrap(), 0);
        assert_eq!(
            session.request(json!({"op":"launch"}), CHECK).unwrap()["running"],
            true
        );
        assert!(session.is_running());
        session.shutdown().unwrap();
        assert!(!session.is_running());
        session.shutdown().unwrap();
    }

    #[test]
    fn handles_idle_disconnect_and_bounded_output() {
        let mut session = fixture();
        assert_eq!(
            session
                .request(json!({"op":"oversize"}), CHECK)
                .unwrap_err(),
            "invalid_sdk_reply"
        );
        assert!(!session.is_running());
        let mut session = fixture();
        assert_eq!(
            session.request(json!({"op":"exit"}), CHECK).unwrap_err(),
            "sdk_disconnected"
        );
        assert!(!session.is_running());
    }

    #[test]
    fn already_cancelled_install_never_starts_the_interpreter() {
        let mut sdk = bridge();
        sdk.python.clear();
        assert_eq!(
            sdk.install_cancellable(&AtomicBool::new(true)).unwrap_err(),
            "operation_cancelled"
        );
    }

    #[test]
    fn cancelling_an_installer_allows_clean_eof_and_reaps_a_stalled_child() {
        for stalled in [false, true] {
            let temp = crate::profiles::tests::Workspace::new();
            let started = temp.0.join("started");
            let finished = temp.0.join("finished");
            let cancel = AtomicBool::new(false);
            let mut installer = fixture();
            installer.request(json!({"op":"ready"}), CHECK).unwrap();
            let request = json!({"op":"install","stalled":stalled,
                "started":started,"finished":finished});
            thread::scope(|scope| {
                scope.spawn(|| {
                    let until = Instant::now() + Duration::from_secs(5);
                    while !started.is_file() && Instant::now() < until {
                        thread::sleep(Duration::from_millis(10));
                    }
                    cancel.store(true, Ordering::Release);
                    assert!(started.is_file());
                });
                assert_eq!(
                    installer
                        .request_cancellable(request, Duration::from_secs(6), Some(&cancel))
                        .unwrap_err(),
                    "operation_cancelled"
                );
            });
            assert!(!installer.is_running());
            assert_eq!(finished.is_file(), !stalled);
        }
    }

    #[test]
    fn stalled_companion_is_reaped() {
        let mut session = fixture();
        session.request(json!({"op":"ready"}), CHECK).unwrap();
        assert_eq!(
            session
                .request(json!({"op":"hang"}), Duration::from_millis(100))
                .unwrap_err(),
            "sdk_timeout"
        );
        assert!(!session.is_running());
    }

    #[test]
    fn sdk_status_filters_and_checks_the_paired_version() {
        let mut reply = json!({"protocol":2,"sdk_version":"0.2.0.dev3","installed":false,
            "running":false,"paired_browser_version":"159.0.8154.112-alpha.5","extra":"private"});
        let status = sdk_status_reply(reply.clone()).unwrap();
        assert_eq!(status["paired_browser_version"], "159.0.8154.112-alpha.5");
        assert!(status.get("extra").is_none());
        reply["paired_browser_version"] = Value::Null;
        assert!(sdk_status_reply(reply.clone()).unwrap()["paired_browser_version"].is_null());
        for bad in [json!("159.1 private"), json!(3), json!("123")] {
            reply["paired_browser_version"] = bad;
            assert_eq!(
                sdk_status_reply(reply.clone()).unwrap_err(),
                "invalid_sdk_reply"
            );
        }
    }

    #[test]
    fn replies_are_filtered() {
        let mut line = br#"{"ok":false,"error":"private diagnostic"}
"#
        .as_slice();
        assert_eq!(read_reply(&mut line).unwrap_err(), "invalid_sdk_reply");
        let result = browser_info(json!({
            "browser_version": "159.0.8154.112-alpha.2", "installed":true,
            "running":false, "extra":"private diagnostic"
        }))
        .unwrap();
        assert!(result.get("extra").is_none());
        assert!(version_field(&json!("not a version")).is_err());
    }
}
