//! A bounded queue keeps SDK calls and account checks off the event thread.
use crate::view::{Action, AssistantStatus, SetupRequest, SetupStep, Workspace};
use crimson_manager::connection::{Api, Client, MANAGER_SCOPES, Pairing, SCOPES, data_dir};
use crimson_manager::runtime::{Runtime, record_release};
use crimson_manager::settings::{self, Settings};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::{Duration, Instant};

// One normal request may still be queued when close adds the final preferences.
const REQUEST_CAPACITY: usize = 2;

pub struct Desktop {
    workspace: Workspace,
    channel: Option<SyncSender<Action>>,
    results: Receiver<Result<Reply, String>>,
    thread: Option<thread::JoinHandle<()>>,
    cancel: Arc<AtomicBool>,
    progress: Arc<Mutex<Option<SetupStep>>>,
    subscription_until: Option<Instant>,
    poll: Option<Instant>,
    assistant_poll: Option<Instant>,
    local: Instant,
    auth: Instant,
}
enum Reply {
    Snapshot(Value, String, u32),
    Pair(String),
    Pending,
    Assistant(Result<AssistantReply, String>),
    McpConfig(Option<String>),
    Web(crimson_manager::web::WebView),
    SignedOut,
    Changed(Value),
    Versions(Value, Result<String, String>),
    Preferences(Result<Settings, String>),
    Saved(Result<(), String>),
    Ready(Value),
    Running(Vec<String>),
}

enum AssistantReply {
    Code(String),
    Pending,
    Approved,
    Cancelled,
}

fn mcp_config(desktop: &Path) -> Option<String> {
    if !desktop.is_absolute() {
        return None;
    }
    let cli = desktop.with_file_name(format!("crimson-manager{}", std::env::consts::EXE_SUFFIX));
    let meta = cli.symlink_metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 {
            return None;
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return None;
        }
    }
    serde_json::to_string_pretty(&json!({
        "mcpServers":{"crimson":{"command": cli.to_str()?, "args":["mcp"]}}
    }))
    .ok()
}

struct Local {
    api: Api,
    pair: Option<Pairing>,
    assistant: Option<(Api, Pairing)>,
    runtime: Runtime,
}
impl Local {
    fn new() -> Result<Self, String> {
        Ok(Self {
            api: Api::new(Client::Manager),
            pair: None,
            assistant: None,
            runtime: Runtime::new(Api::new(Client::Manager), data_dir()?),
        })
    }
    fn process(
        &mut self,
        action: Action,
        cancel: &AtomicBool,
        progress: impl FnMut(&str),
    ) -> Result<Reply, String> {
        match action {
            Action::LoadSettings => Ok(Reply::Preferences(settings::load())),
            Action::SaveSettings(settings) => Ok(Reply::Saved(settings::save(&settings))),
            Action::Onboard(settings, python) => self
                .runtime
                .onboard(
                    &settings,
                    python.as_deref().map(Path::new),
                    cancel,
                    progress,
                )
                .map(Reply::Ready),
            Action::Refresh(query, offset) => Ok(Reply::Snapshot(
                self.runtime.snapshot(&query, offset)?,
                query,
                offset,
            )),
            Action::CheckLocal => Ok(Reply::Running(self.runtime.running())),
            Action::OpenWeb => crimson_manager::web::WebView::open().map(Reply::Web),
            Action::Authenticate => {
                let pair = self.api.pair(&MANAGER_SCOPES)?;
                let code = pair.code.clone();
                self.pair = Some(pair);
                Ok(Reply::Pair(code))
            }
            Action::Poll => {
                let pair = self.pair.as_ref().ok_or("expired_token")?;
                if self.api.poll(pair)? {
                    self.pair = None;
                    self.runtime = Runtime::new(Api::new(Client::Manager), data_dir()?);
                    Ok(Reply::Snapshot(
                        self.runtime.snapshot("", 0)?,
                        String::new(),
                        0,
                    ))
                } else {
                    Ok(Reply::Pending)
                }
            }
            Action::CancelPair => {
                self.pair = None;
                Ok(Reply::SignedOut)
            }
            Action::ConnectAssistant => {
                self.assistant = None;
                let api = Api::new(Client::Mcp);
                let result = api.pair(&SCOPES).map(|pair| {
                    let code = pair.code.clone();
                    self.assistant = Some((api, pair));
                    AssistantReply::Code(code)
                });
                Ok(Reply::Assistant(result))
            }
            Action::PollAssistant => {
                let Some((mut api, pair)) = self.assistant.take() else {
                    return Ok(Reply::Assistant(Err("expired_token".into())));
                };
                let result = api.poll(&pair).map(|approved| {
                    if approved {
                        AssistantReply::Approved
                    } else {
                        self.assistant = Some((api, pair));
                        AssistantReply::Pending
                    }
                });
                Ok(Reply::Assistant(result))
            }
            Action::CancelAssistant => {
                self.assistant = None;
                Ok(Reply::Assistant(Ok(AssistantReply::Cancelled)))
            }
            Action::CopyMcpConfig => Ok(Reply::McpConfig(
                std::env::current_exe()
                    .ok()
                    .and_then(|path| mcp_config(&path)),
            )),
            Action::Forget => {
                Client::Manager.forget()?;
                *self = Self::new()?;
                Ok(Reply::SignedOut)
            }
            Action::Call("session_stop", args) => {
                self.runtime
                    .stop_desktop_session(args["id"].as_str().ok_or("missing_profile")?)?;
                Ok(Reply::Running(self.runtime.running()))
            }
            Action::Call(name, args) => {
                let value = self.runtime.call_cancellable(name, &args, cancel)?;
                if name == "sdk_status" {
                    if cancel.load(Ordering::Acquire) {
                        return Err("operation_cancelled".into());
                    }
                    let latest = self
                        .runtime
                        .call("browser_release", &json!({}))
                        .and_then(|v| {
                            v["latest_public_release"]
                                .as_str()
                                .map(str::to_owned)
                                .ok_or_else(|| "catalog_unavailable".to_owned())
                        });
                    Ok(Reply::Versions(value, latest))
                } else {
                    Ok(Reply::Changed(value))
                }
            }
        }
    }
}

impl Desktop {
    pub fn new(ctx: &egui::Context, wake: impl Fn() + Send + 'static) -> Self {
        let (tx, rx) = mpsc::sync_channel::<Action>(REQUEST_CAPACITY);
        let (result, results) = mpsc::sync_channel(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let closing = cancel.clone();
        let progress = Arc::new(Mutex::new(None));
        let current = Arc::clone(&progress);
        let thread = thread::spawn(move || {
            let mut state = Local::new();
            while let Ok(job) = rx.recv() {
                if closing.load(Ordering::Acquire) && !matches!(job, Action::SaveSettings(_)) {
                    continue;
                }
                let reply = match &mut state {
                    Ok(s) => s.process(job, &closing, |step| {
                        if let Some(stage) = SetupStep::from_progress(step) {
                            *current.lock().unwrap() = Some(stage);
                            wake();
                        }
                    }),
                    Err(code) if matches!(job, Action::LoadSettings) => {
                        Ok(Reply::Preferences(Err(code.clone())))
                    }
                    Err(code) => Err(code.clone()),
                };
                if closing.load(Ordering::Acquire) {
                    continue;
                }
                if result.try_send(reply).is_err() {
                    break;
                }
                wake();
            }
        });
        let mut app = Self {
            workspace: Workspace::new(ctx),
            channel: Some(tx),
            results,
            thread: Some(thread),
            cancel,
            progress,
            subscription_until: None,
            poll: None,
            assistant_poll: None,
            local: Instant::now(),
            auth: Instant::now(),
        };
        app.submit(Action::LoadSettings);
        app
    }
    fn submit(&mut self, action: Action) {
        let Some(tx) = &self.channel else { return };
        if self.workspace.busy {
            return;
        }
        if matches!(action, Action::Poll | Action::CancelPair) {
            self.poll = None;
        }
        if matches!(
            action,
            Action::PollAssistant | Action::ConnectAssistant | Action::CancelAssistant
        ) {
            self.assistant_poll = None;
        }
        if matches!(action, Action::Onboard(_, _)) {
            self.subscription_until = None;
            self.workspace.begin_setup();
        }
        if tx.try_send(action).is_ok() {
            self.workspace.busy = true;
        } else {
            self.channel.take();
            self.workspace.error = Some("The local service is unavailable. Reopen Manager.".into());
        }
    }
    fn receive(&mut self, reply: Result<Reply, String>) {
        self.workspace.busy = false;
        match reply {
            Ok(Reply::Preferences(Ok(prefs))) => {
                self.workspace.settings = prefs;
                self.workspace.settings_unavailable = false;
                self.submit(self.workspace.refresh());
            }
            Ok(Reply::Preferences(Err(_))) => {
                self.workspace.settings_unavailable = true;
                self.workspace.settings.auto_download = false;
                self.workspace.settings.auto_update = false;
                self.workspace.error = Some(
                    "Settings could not be loaded. Automatic downloads and updates are off.".into(),
                );
            }
            Ok(Reply::Saved(result)) => {
                self.workspace.settings_unavailable = result.is_err();
                if let Err(code) = result {
                    self.workspace.error = Some(explain(&code));
                }
            }
            Ok(Reply::Ready(info)) => {
                self.workspace.setup_complete(info);
                self.submit(self.workspace.refresh());
            }
            Ok(Reply::Snapshot(value, query, offset)) => {
                let first = self.workspace.snapshot.is_none();
                let waiting = self.waiting_for_plan();
                let active = value["active"] == true;
                self.auth = Instant::now() + Duration::from_secs(90);
                self.workspace.query = query;
                self.workspace.offset = offset;
                self.workspace.update(value);
                if first || waiting {
                    if active {
                        self.submit(self.workspace.setup_action(SetupRequest::Automatic));
                    } else {
                        self.workspace.begin_setup();
                        self.workspace.setup_issue = Some("active_license_required".into());
                        self.auth = Instant::now() + Duration::from_secs(15);
                    }
                }
            }
            Ok(Reply::Changed(value)) => {
                if let Some(id) = value["id"].as_str() {
                    self.workspace.cue = Some("success");
                    if value["created"] == true || value["updated"] == true {
                        self.workspace.saved(id);
                        self.submit(Action::Refresh(String::new(), 0));
                        return;
                    }
                    if value["running"] == true {
                        self.workspace.session_started(id);
                    }
                }
                self.submit(self.workspace.refresh());
            }
            Ok(Reply::Running(ids)) => {
                if let Some(view) = &mut self.workspace.snapshot {
                    if let Some(profiles) = view["open_profiles"].as_array_mut() {
                        profiles.retain(|profile| ids.iter().any(|id| profile["id"] == *id));
                    }
                    if view["sessions"] != json!(ids) {
                        view["sessions"] = json!(ids);
                        self.workspace.notify(
                            "Browser closed. Refresh usage to see the latest server totals.",
                        );
                    }
                }
            }
            Ok(Reply::Pair(code)) => {
                self.workspace.open_pairing = true;
                self.workspace.pairing = Some(code);
                self.poll = Some(Instant::now() + Duration::from_secs(5));
            }
            Ok(Reply::Pending) => self.poll = Some(Instant::now() + Duration::from_secs(5)),
            Ok(Reply::Assistant(reply)) => self.assistant_reply(reply),
            Ok(Reply::Web(view)) => {
                self.workspace.web = Some(view);
                self.workspace
                    .notify("Local web view opened for 15 minutes.");
            }
            Ok(Reply::McpConfig(Some(config))) => self.workspace.config_to_copy = Some(config),
            Ok(Reply::McpConfig(None)) => {
                self.workspace.error = Some(
                    "Keep both Crimson programs together in the same folder, then retry.".into(),
                );
                self.workspace.cue = Some("error");
            }
            Ok(Reply::SignedOut) => {
                self.subscription_until = None;
                self.assistant_poll = None;
                self.workspace.reset();
            }
            Ok(Reply::Versions(info, latest)) => {
                if info.get("python_sdk").is_some() {
                    self.workspace.sdk = info;
                } else {
                    self.workspace.sdk["browser"] = info["browser"].clone();
                }
                self.workspace.latest = latest.as_deref().unwrap_or_default().to_owned();
                record_release(&mut self.workspace.sdk, latest);
                if self.workspace.sdk["catalog_unavailable"] == true {
                    self.workspace
                        .notify("Local versions shown. Latest public build unavailable.");
                } else {
                    self.workspace.message.clear();
                }
            }
            Err(error) => {
                self.workspace.message.clear();
                self.poll = None;
                if matches!(error.as_str(), "pairing_required" | "invalid_connection") {
                    let was_signed_in = self.workspace.snapshot.is_some();
                    self.assistant_poll = None;
                    self.workspace.reset();
                    if !was_signed_in {
                        return;
                    }
                } else if self.workspace.setup_step.is_some() {
                    self.workspace.setup_issue = Some(error.clone());
                } else if self.workspace.pairing.is_some() {
                    self.workspace.pairing = None;
                }
                self.workspace.cue = Some("error");
                self.workspace.error = Some(explain(&error));
                self.auth = Instant::now() + Duration::from_secs(90);
            }
        }
    }
}
impl Desktop {
    // An assistant denial, including a 401, must never change the Manager session.
    fn assistant_reply(&mut self, result: Result<AssistantReply, String>) {
        self.assistant_poll = None;
        match result {
            Ok(AssistantReply::Code(code)) => {
                self.workspace.assistant = AssistantStatus::Waiting { code, open: true };
            }
            Ok(AssistantReply::Pending) => {}
            Ok(AssistantReply::Approved) => {
                self.workspace.assistant = AssistantStatus::Approved;
                self.workspace.cue = Some("success");
            }
            Ok(AssistantReply::Cancelled) => {
                self.workspace.assistant = AssistantStatus::Idle;
                self.workspace.notify("Assistant setup cancelled.");
            }
            Err(code) => {
                self.workspace.assistant = AssistantStatus::Failed(match code.as_str() {
                    "access_denied" => {
                        "Assistant access was declined. Start again to review permissions."
                    }
                    "expired_token" => "This code expired. Start again to get a new one.",
                    "secure_storage_unavailable" => "Unlock your system keyring, then try again.",
                    "rate_limited" => "Too many attempts. Wait a minute before trying again.",
                    "network_unavailable" | "service_unavailable" => {
                        "Could not reach Crimson. Check your connection and try again."
                    }
                    _ => "Assistant access could not be confirmed. Try again.",
                });
                self.workspace.cue = Some("error");
            }
        }
        if matches!(self.workspace.assistant, AssistantStatus::Waiting { .. }) {
            self.assistant_poll = Some(Instant::now() + Duration::from_secs(5));
        }
    }

    fn waiting_for_plan(&self) -> bool {
        self.workspace.setup_step.is_some()
            && self.workspace.setup_issue.as_deref() == Some("active_license_required")
    }

    // Deadlines stay live while the OS suppresses paint events on a minimized window.
    pub fn deadline(&self) -> Option<Instant> {
        if self.channel.is_none() || self.workspace.busy {
            return None;
        }
        let check = if self.waiting_for_plan()
            && self
                .subscription_until
                .is_some_and(|until| self.auth < until)
        {
            Some(self.auth)
        } else {
            self.workspace
                .snapshot
                .as_ref()
                .and_then(|v| v["sessions"].as_array())
                .filter(|ids| !ids.is_empty())
                .map(|_| self.local.min(self.auth))
        };
        self.poll
            .into_iter()
            .chain(self.assistant_poll)
            .chain(check)
            .min()
    }

    pub fn advance(&mut self, now: Instant) {
        if self.closing() {
            return;
        }
        if let Some(step) = self.progress.lock().unwrap().take()
            && self.workspace.setup_step.is_some()
        {
            self.workspace.setup_step = Some(step);
        }
        if let Ok(result) = self.results.try_recv() {
            self.receive(result);
        }
        if self.deadline().is_some_and(|deadline| deadline <= now) {
            if self.poll.is_some_and(|at| at <= now) {
                self.submit(Action::Poll);
            } else if self.assistant_poll.is_some_and(|at| at <= now) {
                self.submit(Action::PollAssistant);
            } else if self.auth <= now {
                self.submit(self.workspace.refresh());
            } else {
                self.local = now + Duration::from_secs(4);
                self.submit(Action::CheckLocal);
            }
        }
    }

    pub fn begin_close(&mut self) {
        self.workspace.web = None;
        self.cancel.store(true, Ordering::Release);
        if let Some(tx) = self.channel.take()
            && let Some(save) = self.workspace.take_settings_write()
        {
            let _ = tx.send(save);
        }
    }

    pub fn closing(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }

    pub fn finished(&self) -> bool {
        self.thread
            .as_ref()
            .is_none_or(thread::JoinHandle::is_finished)
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        if self.closing() {
            ui.centered_and_justified(|ui| {
                ui.label(
                    "Closing Crimson Manager. Finishing browser changes and releasing sessions…",
                );
            });
        } else {
            if let Some(action) = self.workspace.ui(ui) {
                self.submit(action);
            }
            if std::mem::take(&mut self.workspace.check_plan) {
                let now = Instant::now();
                self.subscription_until = Some(now + Duration::from_secs(300));
                self.auth = now + Duration::from_secs(15);
            }
            if let Some(cue) = self.workspace.cue.take()
                && (cue == "preview" || self.workspace.settings.sounds)
            {
                crimson_manager::sound::play(cue, self.workspace.settings.volume);
            }
        }
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        self.begin_close();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn explain(code: &str) -> String {
    match code {
        "pairing_required" | "invalid_connection" => "Connection ended. Pair this device again.",
        "expired_token" => "The code expired. Start a new connection.",
        "access_denied" => "Connection declined in the dashboard.",
        "permission_denied" => "This app needs additional permission in Access & apps.",
        "web_browser_unavailable" => "Check your default browser and try Open web view again.",
        "web_view_unavailable" => "Unable to start the local web view.",
        "configure_python_first" => "Set up the browser under Browser & SDK.",
        "preferences_unavailable" | "invalid_preferences" => {
            "Settings are unavailable. Check local storage or restore defaults."
        }
        "python_311_with_venv_required" | "sdk_interpreter_unavailable" => {
            "Choose Python 3.11 or 3.12 with venv and ensurepip on this device."
        }
        "sdk_environment_invalid" => "Select a working Python 3.11 or 3.12 installation.",
        "sdk_update_required" => "Choose a Python environment with a compatible Crimson SDK.",
        "sdk_wheel_install_failed" => {
            "Could not install the SDK. Check your connection to PyPI and try again."
        }
        "operation_cancelled" => "Setup cancelled. Try again when ready.",
        "runtime_download_failed" => {
            "The Python download did not finish. Check your connection and available disk space."
        }
        "runtime_verification_failed" => {
            "Python verification failed. Setup stopped before installation."
        }
        "activation_denied" => {
            "Device activation was declined. Review your subscription and approved access."
        }
        "activation_unavailable" => {
            "Activation is temporarily unavailable. Check your connection and try again."
        }
        "install_failed" | "browser_not_installed" => {
            "Browser installation did not finish. Check your connection and available disk space."
        }
        "network_unavailable" => "Could not reach Crimson. Check your connection and refresh.",
        "secure_storage_unavailable" => "Unlock your system keyring and try again.",
        "seat_limit_reached" => "All browser slots are in use. Stop one to open another.",
        "seat_churn_limit_reached" => "Start limit reached. Refresh usage to see when it resets.",
        "device_limit_reached" => "Remove an unused device from the dashboard.",
        "license_expired" | "license_revoked" | "license_suspended" | "subscription_expired" => {
            "Check the active license in your dashboard."
        }
        "network_error" => "The license service could not be reached. Check your connection.",
        "rate_limited" => "Too many requests. Wait one minute before trying again.",
        "active_license_required" => "An active license is required. Review your dashboard.",
        "close_sessions_first" => "Close browsers in Manager and MCP, then try again.",
        "sdk_busy" => "Wait for SDK setup or browser installation to finish.",
        "invalid_locale" => "Use a locale such as en-US, or leave it blank.",
        "profile_running" => "Stop this browser before editing its profile.",
        "local_session_limit" => "Close a browser before opening another.",
        "invalid_python_path" | "invalid_sdk_path" => {
            "Choose the absolute path to a trusted Python executable."
        }
        _ => {
            return format!(
                "Could not complete the request ({})",
                code.replace('_', " ")
            );
        }
    }
    .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crimson_manager::profiles::Store;
    use egui::{Context, Event, Key, Modifiers, OutputCommand, RawInput, accesskit, pos2, vec2};

    fn offline_desktop(
        now: Instant,
    ) -> (Desktop, Receiver<Action>, SyncSender<Result<Reply, String>>) {
        offline_desktop_in(now, &Context::default())
    }

    fn offline_desktop_in(
        now: Instant,
        ctx: &Context,
    ) -> (Desktop, Receiver<Action>, SyncSender<Result<Reply, String>>) {
        let (tx, jobs) = mpsc::sync_channel(REQUEST_CAPACITY);
        let (replies, results) = mpsc::sync_channel(1);
        let app = Desktop {
            workspace: Workspace::new(ctx),
            channel: Some(tx),
            results,
            thread: None,
            cancel: Arc::default(),
            progress: Arc::default(),
            subscription_until: None,
            poll: None,
            assistant_poll: None,
            local: now,
            auth: now + Duration::from_secs(90),
        };
        (app, jobs, replies)
    }

    // Exercise the same event and reply queues as the native window. Only the
    // service boundary supplies fixtures. Commands never reach the operating system.
    struct UiSession {
        app: Desktop,
        ctx: Context,
        now: Instant,
        jobs: Receiver<Action>,
        replies: SyncSender<Result<Reply, String>>,
        size: egui::Vec2,
        nodes: Vec<accesskit::Node>,
        focus: Option<String>,
        commands: Vec<OutputCommand>,
    }

    impl UiSession {
        fn new() -> Self {
            let ctx = Context::default();
            ctx.enable_accesskit();
            let now = Instant::now();
            let (mut app, jobs, replies) = offline_desktop_in(now, &ctx);
            app.submit(Action::LoadSettings);
            let mut ui = Self {
                app,
                ctx,
                now,
                jobs,
                replies,
                size: vec2(1256., 782.),
                nodes: vec![],
                focus: None,
                commands: vec![],
            };
            assert!(matches!(ui.job(), Action::LoadSettings));
            assert!(!Settings::default().sounds);
            ui.answer(Ok(Reply::Preferences(Ok(Settings::default()))));
            ui.refresh_request("");
            ui.answer(Err("pairing_required".into()));
            ui
        }

        fn paint(&mut self, events: Vec<Event>) {
            let input = RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.size)),
                events,
                ..Default::default()
            };
            let mut frame = self.ctx.run_ui(input, |ui| self.app.ui(ui));
            frame.textures_delta.clear();
            self.commands.extend(frame.platform_output.commands);
            let tree = frame.platform_output.accesskit_update.unwrap();
            self.focus = tree
                .nodes
                .iter()
                .find(|(id, _)| *id == tree.focus)
                .and_then(|(_, node)| node.label())
                .map(str::to_owned);
            self.nodes = tree.nodes.into_iter().map(|(_, node)| node).collect();
        }

        fn visible(&self, text: &str) -> bool {
            self.nodes
                .iter()
                .any(|n| n.value() == Some(text) || n.label() == Some(text))
        }

        #[track_caller]
        fn click(&mut self, title: &str) {
            self.paint(vec![]);
            let rect = self
                .nodes
                .iter()
                .find(|node| node.label() == Some(title))
                .and_then(|node| node.bounds())
                .unwrap_or_else(|| panic!("missing control {title}"));
            let pos = pos2(
                (rect.x0 + rect.x1) as f32 / 2.,
                (rect.y0 + rect.y1) as f32 / 2.,
            );
            assert!(egui::Rect::from_min_size(egui::Pos2::ZERO, self.size).contains(pos));
            self.paint(vec![Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                self.paint(vec![Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }]);
            }
            self.paint(vec![]);
        }

        fn key(&mut self, key: Key, modifiers: Modifiers) {
            for pressed in [true, false] {
                self.paint(vec![Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers,
                }]);
            }
        }

        fn replace(&mut self, field: &str, value: &str) {
            self.click(field);
            self.key(Key::A, Modifiers::COMMAND);
            self.paint(vec![Event::Text(value.to_owned())]);
        }

        #[track_caller]
        fn job(&self) -> Action {
            self.jobs.try_recv().expect("expected a desktop request")
        }

        #[track_caller]
        fn call(&self, method: &str) -> Value {
            let Action::Call(action, args) = self.job() else {
                panic!("expected {method}")
            };
            assert_eq!(action, method);
            args
        }

        #[track_caller]
        fn refresh_request(&self, search: &str) {
            assert!(matches!(self.job(), Action::Refresh(text, 0) if text == search));
        }

        fn answer(&mut self, reply: Result<Reply, String>) {
            assert!(self.app.workspace.busy);
            assert!(self.replies.try_send(reply).is_ok());
            self.app.advance(self.now);
            self.paint(vec![]);
        }

        fn progress(&mut self, stage: SetupStep) {
            *self.app.progress.lock().unwrap() = Some(stage);
            self.app.advance(self.now);
            self.paint(vec![]);
            assert_eq!(self.app.workspace.setup_step, Some(stage));
            assert!(self.visible("In progress"));
        }

        fn pair(&mut self) {
            self.click("Continue with Crimson");
            assert!(matches!(self.job(), Action::Authenticate));
            assert!(self.commands.is_empty());
            self.answer(Ok(Reply::Pair("ABCD-EFGH".into())));
            assert!(self.visible("ABCD-EFGH"));
            assert!(
                matches!(self.commands.as_slice(), [OutputCommand::OpenUrl(url)]
                if url.url == "https://www.crimsonbrowser.com/dashboard#access?pair=ABCD-EFGH")
            );
            self.commands.clear();
            for pending in [true, false] {
                self.app.advance(self.app.deadline().unwrap());
                assert!(matches!(self.job(), Action::Poll));
                if pending {
                    self.answer(Ok(Reply::Pending));
                    assert!(self.visible("Approve this device"));
                }
            }
            assert!(self.commands.is_empty());
        }

        fn approve(&mut self, db: &Store) {
            self.answer(Ok(Reply::Snapshot(
                json!({"active":true,"scopes":MANAGER_SCOPES}),
                String::new(),
                0,
            )));
            assert!(matches!(self.job(), Action::Onboard(_, None)));
            self.answer(Ok(Reply::Ready(installed())));
            self.snapshot(db, "", None);
        }

        fn snapshot(&mut self, db: &Store, query: &str, open: Option<&str>) {
            self.refresh_request(query);
            let sessions: Vec<_> = open.into_iter().collect();
            let rows: Vec<_> = sessions.iter().map(|id| db.get(id).unwrap()).collect();
            let reply = json!({
                "active":true, "configured":true, "scopes":MANAGER_SCOPES,
                "account":{"plan":"Solo", "avatar":"fox"},
                "profiles":db.list(query,0,100).unwrap(), "count":db.count(query).unwrap(),
                "sessions":sessions, "open_profiles":rows,
                "usage":{"browsers":sessions.len(), "max_browsers":3,"contexts":sessions.len(),"max_contexts":6}
            });
            self.answer(Ok(Reply::Snapshot(reply, query.into(), 0)));
        }
    }

    #[test]
    fn keyboard_and_pointer_drive_setup_without_unrequested_downloads() {
        let mut ui = UiSession::new();
        ui.key(Key::Tab, Modifiers::NONE);
        assert_eq!(ui.focus.as_deref(), Some("Settings"));
        ui.key(Key::Enter, Modifiers::NONE);
        assert!(ui.visible("Automatic downloads"));
        for name in [
            "Microinteractions",
            "Motion",
            "Automatic downloads",
            "Automatic updates",
            "Headless by default",
        ] {
            ui.click(name);
            let Action::SaveSettings(settings) = ui.job() else {
                panic!("expected preference save")
            };
            assert_eq!(settings, ui.app.workspace.settings);
            assert!(!settings.sounds);
            if name == "Automatic downloads" {
                ui.answer(Ok(Reply::Saved(Err("preferences_unavailable".into()))));
                assert!(ui.visible("Save failed"));
                ui.click("Retry saving");
                assert!(matches!(ui.job(), Action::SaveSettings(ref p) if p == &settings));
            }
            ui.answer(Ok(Reply::Saved(Ok(()))));
        }
        ui.click("Back");
        let prefs = ui.app.workspace.settings.clone();
        assert!(!prefs.auto_download && !prefs.auto_update && !prefs.headless);
        assert!(!prefs.microinteractions && !prefs.motion);
        ui.pair();
        ui.answer(Ok(Reply::Snapshot(
            json!({"active":true,"scopes":MANAGER_SCOPES}),
            String::new(),
            0,
        )));
        assert!(matches!(ui.job(), Action::Onboard(ref p,None) if p == &prefs));
        assert!(ui.visible("Preparing Crimson"));
        ui.progress(SetupStep::Sdk);
        ui.answer(Err("sdk_install_required".into()));
        assert!(ui.visible("Download and verify"));
        assert!(ui.jobs.try_recv().is_err());
        ui.click("Download and verify");
        assert!(matches!(ui.job(), Action::Onboard(p,None) if p.auto_download && !p.auto_update));
        ui.progress(SetupStep::Activation);
        ui.progress(SetupStep::Browser);
        let root = ProfileDir::new();
        let db = Store::open(&root.0, &"a".repeat(64)).unwrap();
        ui.answer(Ok(Reply::Ready(installed())));
        ui.snapshot(&db, "", None);
        assert!(ui.visible("Crimson Browser is ready."));
        ui.click("New profile");
        assert!(
            ui.nodes
                .iter()
                .any(|node| node.label() == Some("Headless browser")
                    && node.toggled() == Some(accesskit::Toggled::False))
        );
        ui.key(Key::Escape, Modifiers::NONE);
        assert!(ui.visible("Create your first profile") && !ui.visible("Cancel editing"));
        assert_eq!(ui.app.workspace.settings, prefs);
    }

    struct ProfileDir(std::path::PathBuf);

    impl ProfileDir {
        fn new() -> Self {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            // Resolve the system temp alias before creating the SQLite test home.
            let parent = std::env::temp_dir().canonicalize().unwrap();
            let dir = parent.join(format!("crimson-ui-{}-{stamp}", std::process::id()));
            std::fs::create_dir(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for ProfileDir {
        fn drop(&mut self) {
            let root = self.0.canonicalize().unwrap();
            assert_eq!(
                root.parent().unwrap(),
                std::env::temp_dir().canonicalize().unwrap()
            );
            assert_eq!(root.file_name(), self.0.file_name());
            assert!(self.0.symlink_metadata().unwrap().is_dir());
            fn remove_fixture(dir: &Path) {
                for entry in std::fs::read_dir(dir).unwrap() {
                    let path = entry.unwrap().path();
                    let meta = path.symlink_metadata().unwrap();
                    if meta.is_dir() {
                        assert_eq!(path.canonicalize().unwrap(), path);
                        remove_fixture(&path);
                    } else {
                        assert!(meta.is_file());
                        std::fs::remove_file(path).unwrap();
                    }
                }
                std::fs::remove_dir(dir).unwrap();
            }
            remove_fixture(&root);
            assert!(!root.exists());
        }
    }

    fn installed() -> Value {
        json!({"python_sdk":"0.2.0.dev3", "browser":{"installed":true, "browser_version":"1.2.3"},
            "latest_public_release":"1.2.3"})
    }
    #[test]
    fn profiles_roundtrip_through_the_editor_search_and_session_controls() {
        let root = ProfileDir::new();
        let db = Store::open(&root.0, &"a".repeat(64)).unwrap();
        let mut ui = UiSession::new();
        ui.pair();
        ui.approve(&db);
        assert!(ui.visible("Create your first profile"));
        ui.click("Create profile");
        ui.click("Create profile");
        assert!(ui.visible("Enter a profile name."));
        assert!(ui.jobs.try_recv().is_err());
        ui.click("Dismiss");
        ui.replace("Profile name", "  Checkout QA  ");
        ui.click("fox");
        ui.replace("Locale", "en-GB");
        ui.click("Headless browser");
        ui.click("Create profile");
        let args = ui.call("profile_create");
        assert_eq!(
            args,
            json!({"name":"Checkout QA","avatar":"fox","locale":"en-GB","headless":false})
        );
        let id = db
            .create(
                args["name"].as_str().unwrap(),
                args["avatar"].as_str().unwrap(),
                args["locale"].as_str().unwrap(),
                args["headless"].as_bool().unwrap(),
            )
            .unwrap()
            .id;
        ui.answer(Ok(Reply::Changed(json!({"created":true,"id":id}))));
        ui.snapshot(&db, "", None);
        assert!(ui.visible("Checkout QA") && ui.visible("Windowed") && ui.visible("1–1 of 1"));
        ui.click("Copy profile ID");
        assert!(matches!(ui.commands.as_slice(), [OutputCommand::CopyText(text)] if text == &id));
        ui.commands.clear();
        ui.click("Edit profile");
        ui.replace("Profile name", "Cancelled");
        ui.key(Key::Escape, Modifiers::NONE);
        assert!(ui.visible("Checkout QA") && !ui.visible("Save changes"));
        assert!(ui.jobs.try_recv().is_err());

        ui.size = vec2(840., 630.);
        ui.click("Checkout QA");
        ui.replace("Profile name", "Billing QA");
        ui.click("owl");
        ui.replace("Locale", "bad_locale");
        ui.click("Headless browser");
        for locale in ["bad_locale", "fr-FR"] {
            if locale == "fr-FR" {
                ui.replace("Locale", locale);
            }
            ui.click("Save changes");
            let args = ui.call("profile_update");
            assert_eq!(
                args,
                json!({"id":id,"name":"Billing QA","avatar":"owl","locale":locale,"headless":true})
            );
            let result = db.update(
                args["id"].as_str().unwrap(),
                args["name"].as_str().unwrap(),
                args["avatar"].as_str().unwrap(),
                args["locale"].as_str().unwrap(),
                args["headless"].as_bool().unwrap(),
            );
            ui.answer(result.map(|row| Reply::Changed(json!({"updated":true,"id":row.id}))));
            if locale == "bad_locale" {
                assert!(ui.visible("Use a locale such as en-US, or leave it blank."));
                assert_eq!(db.get(&id).unwrap().name, "Checkout QA");
                ui.click("Dismiss");
            }
        }
        ui.snapshot(&db, "", None);
        assert!(ui.visible("Billing QA") && ui.visible("fr-FR") && !ui.visible("Checkout QA"));
        let saved = db.get(&id).unwrap();
        assert_eq!(saved.avatar, "owl");
        assert!(saved.headless);
        ui.key(Key::K, Modifiers::COMMAND);
        ui.paint(vec![Event::Paste("missing".into())]);
        ui.key(Key::Enter, Modifiers::NONE);
        ui.snapshot(&db, "missing", None);
        assert!(ui.visible("No matching profiles"));
        ui.click("Clear search");
        ui.snapshot(&db, "", None);
        ui.click("Start Billing QA");
        assert_eq!(ui.call("session_start"), json!({"id":id}));
        ui.answer(Err("seat_limit_reached".into()));
        assert!(ui.visible("All browser slots are in use. Stop one to open another."));
        assert!(ui.visible("Start Billing QA") && !ui.visible("Stop Billing QA"));
        ui.click("Dismiss");
        ui.click("Start Billing QA");
        assert_eq!(ui.call("session_start"), json!({"id":id}));
        ui.answer(Ok(Reply::Changed(json!({"running":true,"id":id}))));
        assert!(ui.visible("Stop Billing QA"));
        ui.snapshot(&db, "", Some(&id));
        assert!(matches!(ui.job(), Action::CheckLocal));
        ui.answer(Ok(Reply::Running(vec![id.clone()])));
        ui.click("Running");
        ui.snapshot(&db, "", Some(&id));
        assert!(ui.visible("1 open in Manager"));
        ui.size = vec2(1256., 782.);
        ui.paint(vec![]);
        assert!(ui.visible("1 / 3") && ui.visible("Stop browser") && !ui.visible("Edit profile"));
        ui.click("Access & apps");
        ui.snapshot(&db, "", Some(&id));
        ui.click("Sign out on this device");
        assert!(ui.visible("Stop running browsers before signing out."));
        assert!(ui.jobs.try_recv().is_err());
        ui.click("Running");
        ui.snapshot(&db, "", Some(&id));
        ui.click("Stop browser");
        assert_eq!(ui.call("session_stop"), json!({"id":id}));
        ui.answer(Ok(Reply::Running(vec![])));
        assert!(ui.visible("No browsers running"));
        ui.click("Refresh usage");
        ui.snapshot(&db, "", None);
        assert!(ui.visible("0 / 3"));
        // Select-all reports the previous field contents for Linux's primary selection.
        assert_eq!(
            ui.commands,
            ["Checkout QA", "Checkout QA", "en-GB", "bad_locale"]
                .map(|text| OutputCommand::TextSelectionSettled(text.to_owned()))
        );
    }

    #[test]
    fn account_approval_version_refresh_and_reconnect_follow_the_visible_session() {
        let root = ProfileDir::new();
        let first = Store::open(&root.0, &"a".repeat(64)).unwrap();
        let second = Store::open(&root.0, &"b".repeat(64)).unwrap();
        first.create("Local project", "cat", "en-GB", true).unwrap();
        let mut ui = UiSession::new();
        ui.size = vec2(840., 630.);
        ui.pair();
        ui.answer(Err("access_denied".into()));
        assert!(ui.visible("Connection declined in the dashboard."));
        assert!(ui.app.deadline().is_none() && !ui.visible("ABCD-EFGH"));
        ui.pair();
        ui.answer(Ok(Reply::Snapshot(
            json!({"active":false,"scopes":MANAGER_SCOPES}),
            String::new(),
            0,
        )));
        assert!(ui.visible("View plans on Crimson"));
        assert!(
            ui.app.deadline().is_none() && ui.commands.is_empty() && ui.jobs.try_recv().is_err()
        );
        ui.click("View plans on Crimson");
        assert!(
            matches!(ui.commands.as_slice(), [OutputCommand::OpenUrl(url)]
            if url.url == "https://www.crimsonbrowser.com/dashboard#billing")
        );
        ui.commands.clear();
        assert!(ui.app.deadline().is_some());
        ui.click("Check again");
        ui.refresh_request("");
        ui.approve(&first);
        assert!(ui.visible("Local project"));
        ui.click("Browser & SDK");
        ui.snapshot(&first, "", None);
        assert!(ui.visible("Ready on this device"));
        ui.click("Check versions");
        assert_eq!(ui.call("sdk_status"), json!({}));
        ui.answer(Ok(Reply::Versions(
            installed(),
            Err("catalog_unavailable".into()),
        )));
        assert!(ui.visible("Local versions shown. Latest public build unavailable."));
        assert!(ui.visible("1.2.3") && ui.visible("0.2.0.dev3"));
        ui.click("Check versions");
        assert_eq!(ui.call("sdk_status"), json!({}));
        ui.answer(Ok(Reply::Versions(installed(), Ok("1.2.4".into()))));
        assert!(ui.visible("Update available") && ui.visible("1.2.4"));
        assert!(ui.jobs.try_recv().is_err());
        ui.click("Access & apps");
        ui.snapshot(&first, "", None);
        ui.click("Sign out on this device");
        assert!(matches!(ui.job(), Action::Forget));
        ui.answer(Ok(Reply::SignedOut));
        assert!(ui.visible("Welcome to Crimson") && ui.app.workspace.sdk.is_null());
        ui.pair();
        ui.approve(&first);
        assert!(ui.visible("Local project"));
        ui.click("Local project");
        ui.replace("Locale", "en-US");
        ui.click("Refresh profiles");
        ui.refresh_request("");
        ui.answer(Err("pairing_required".into()));
        assert!(ui.visible("Connection ended. Pair this device again."));
        assert!(!ui.visible("Local project") && !ui.visible("Save changes"));
        assert!(ui.app.workspace.snapshot.is_none() && ui.app.workspace.sdk.is_null());
        assert_eq!(first.list("", 0, 1).unwrap()[0].locale, "en-GB");
        assert_eq!(
            ui.commands,
            [OutputCommand::TextSelectionSettled("en-GB".into())]
        );
        ui.commands.clear();
        ui.pair();
        ui.approve(&second);
        assert!(ui.visible("Create your first profile") && !ui.visible("Local project"));
        assert!(ui.jobs.try_recv().is_err() && ui.commands.is_empty());
    }

    #[test]
    fn unavailable_preferences_require_a_new_download_choice() {
        for code in [
            "invalid_preferences",
            "preferences_unavailable",
            "private_storage_unavailable",
        ] {
            let (mut app, jobs, _) = offline_desktop(Instant::now());
            app.receive(Ok(Reply::Preferences(Err(code.into()))));
            assert!(app.workspace.settings_unavailable);
            app.receive(Ok(Reply::Snapshot(
                json!({"active":true,"sessions":[]}),
                String::new(),
                0,
            )));
            let Action::Onboard(prefs, None) = jobs.try_recv().unwrap() else {
                panic!("missing review")
            };
            assert!(!prefs.auto_download && !prefs.auto_update);
            assert!(matches!(app.workspace.setup_action(SetupRequest::Download),
                Action::Onboard(p,None) if p.auto_download && !p.auto_update));
            app.workspace.settings.auto_update = true;
            app.receive(Ok(Reply::Saved(Err(code.into()))));
            assert!(!app.workspace.settings.auto_download && app.workspace.settings.auto_update);
        }
    }

    #[test]
    fn web_view_is_requested_only_from_access_and_apps() {
        let root = ProfileDir::new();
        let db = Store::open(&root.0, &"a".repeat(64)).unwrap();
        let mut ui = UiSession::new();
        ui.pair();
        ui.approve(&db);
        assert!(ui.commands.is_empty() && ui.jobs.try_recv().is_err());
        ui.click("Access & apps");
        ui.snapshot(&db, "", None);
        ui.click("Open web view");
        assert!(matches!(ui.job(), Action::OpenWeb));
        ui.answer(Err("web_view_unavailable".into()));
        assert!(ui.visible("Unable to start the local web view."));
        assert!(ui.commands.is_empty());
    }

    #[test]
    fn manager_account_offers_optional_assistant_access() {
        let root = ProfileDir::new();
        let db = Store::open(&root.0, &"a".repeat(64)).unwrap();
        let mut ui = UiSession::new();
        ui.pair();
        ui.approve(&db);
        ui.click("Access & apps");
        ui.snapshot(&db, "", None);
        ui.click("Set up assistant");
        assert!(ui.visible("Connect assistant"));
        assert!(ui.visible("Copy MCP configuration"));
        assert!(ui.commands.is_empty() && ui.jobs.try_recv().is_err());
        let folder = root.0.join("Crimson Manager");
        std::fs::create_dir(&folder).unwrap();
        let desktop = folder.join("crimson-desktop");
        ui.click("Copy MCP configuration");
        assert!(matches!(ui.job(), Action::CopyMcpConfig));
        ui.answer(Ok(Reply::McpConfig(mcp_config(&desktop))));
        assert!(ui.visible("Keep both Crimson programs together in the same folder, then retry."));
        assert!(ui.commands.is_empty());
        let cli = folder.join(format!("crimson-manager{}", std::env::consts::EXE_SUFFIX));
        std::fs::write(&cli, b"fixture").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        ui.click("Copy MCP configuration");
        assert!(matches!(ui.job(), Action::CopyMcpConfig));
        ui.answer(Ok(Reply::McpConfig(mcp_config(&desktop))));
        ui.paint(vec![]);
        let [OutputCommand::CopyText(config)] = ui.commands.as_slice() else {
            panic!("expected a single copy command")
        };
        assert_eq!(
            serde_json::from_str::<Value>(config).unwrap(),
            json!({
                "mcpServers":{"crimson":{"command":cli.to_str().unwrap(),"args":["mcp"]}}
            })
        );
        assert!(ui.visible("MCP configuration copied."));
        assert!(mcp_config(Path::new("crimson-desktop")).is_none());
    }

    impl UiSession {
        fn request_assistant(&mut self, title: &str) {
            self.click(title);
            assert!(matches!(self.job(), Action::ConnectAssistant));
            assert!(self.commands.is_empty());
            self.answer(Ok(Reply::Assistant(Ok(AssistantReply::Code(
                "EFGH-2468".into(),
            )))));
            assert!(self.visible("EFGH-2468"));
            self.paint(vec![]);
            assert!(
                matches!(self.commands.as_slice(), [OutputCommand::OpenUrl(url)]
                if url.url == "https://www.crimsonbrowser.com/dashboard#access?assistant=EFGH-2468")
            );
            self.commands.clear();
        }

        fn poll_assistant(&mut self, result: Result<AssistantReply, String>) {
            self.app.advance(self.app.assistant_poll.unwrap());
            assert!(matches!(self.job(), Action::PollAssistant));
            self.answer(Ok(Reply::Assistant(result)));
            assert!(self.commands.is_empty());
        }
    }

    #[test]
    fn assistant_consent_is_independent_of_manager_access_and_live_sessions() {
        let root = ProfileDir::new();
        let db = Store::open(&root.0, &"a".repeat(64)).unwrap();
        let id = db.create("Working profile", "cat", "", true).unwrap().id;
        let mut ui = UiSession::new();
        ui.pair();
        ui.approve(&db);
        ui.size = vec2(840., 630.);
        ui.click("Access & apps");
        ui.snapshot(&db, "", Some(&id));
        assert!(matches!(ui.job(), Action::CheckLocal));
        ui.answer(Ok(Reply::Running(vec![id.clone()])));
        let original = ui.app.workspace.snapshot.clone();
        ui.click("Set up assistant");
        ui.request_assistant("Connect assistant");
        let first = ui.app.deadline().unwrap();
        assert_eq!(first, ui.app.local);
        ui.app.advance(first);
        assert!(matches!(ui.job(), Action::CheckLocal));
        ui.answer(Ok(Reply::Running(vec![id.clone()])));
        ui.click("Cancel");
        assert!(matches!(ui.job(), Action::CancelAssistant));
        ui.answer(Ok(Reply::Assistant(Ok(AssistantReply::Cancelled))));
        assert!(ui.visible("Assistant setup cancelled.") && !ui.visible("EFGH-2468"));
        assert!(ui.app.assistant_poll.is_none());
        assert_eq!(ui.app.workspace.snapshot, original);
        for (i, error) in [
            "access_denied",
            "expired_token",
            "pairing_required",
            "invalid_connection",
            "network_unavailable",
            "secure_storage_unavailable",
        ]
        .iter()
        .enumerate()
        {
            ui.request_assistant(if i == 0 {
                "Connect assistant"
            } else {
                "Try again"
            });
            ui.poll_assistant(Ok(AssistantReply::Pending));
            assert!(ui.visible("EFGH-2468"));
            ui.poll_assistant(Err((*error).to_owned()));
            assert!(ui.visible("Try again") && !ui.visible("EFGH-2468"));
            assert!(ui.app.assistant_poll.is_none());
            assert_eq!(ui.app.workspace.snapshot, original);
            assert_eq!(ui.app.workspace.sdk, installed());
            assert!(ui.jobs.try_recv().is_err());
        }
        ui.request_assistant("Try again");
        ui.poll_assistant(Ok(AssistantReply::Approved));
        assert!(ui.visible("Connect again") && !ui.visible("EFGH-2468"));
        assert!(ui.app.assistant_poll.is_none());
        assert_eq!(ui.app.workspace.snapshot, original);
        ui.click("Back");
        ui.click("Running");
        ui.snapshot(&db, "", Some(&id));
        assert!(ui.visible("1 open in Manager"));
        ui.click("Stop Working profile");
        assert_eq!(ui.call("session_stop"), json!({"id":id}));
        ui.answer(Ok(Reply::Running(vec![])));
        assert!(ui.visible("No browsers running"));
    }

    #[test]
    fn first_snapshot_uses_saved_defaults_and_preserves_the_approved_account() {
        let now = Instant::now();
        let (mut app, jobs, _) = offline_desktop(now);
        let prefs = Settings {
            auto_download: false,
            auto_update: false,
            ..Default::default()
        };
        app.receive(Ok(Reply::Preferences(Ok(prefs.clone()))));
        assert!(matches!(jobs.try_recv().unwrap(), Action::Refresh(_, 0)));
        app.receive(Err("pairing_required".into()));
        assert_eq!(app.workspace.settings, prefs);
        app.submit(Action::Authenticate);
        assert!(matches!(jobs.try_recv().unwrap(), Action::Authenticate));
        app.receive(Ok(Reply::Pair("DEMO-CODE".into())));
        assert!(app.workspace.open_pairing);
        app.advance(app.deadline().unwrap());
        assert!(matches!(jobs.try_recv().unwrap(), Action::Poll));
        let snapshot = json!({"active":true, "configured":false, "sessions":[]});
        app.receive(Ok(Reply::Snapshot(snapshot.clone(), String::new(), 0)));
        assert!(matches!(jobs.try_recv().unwrap(), Action::Onboard(ref s, None) if s == &prefs));
        assert!(app.workspace.pairing.is_none() && !app.workspace.open_pairing);
        assert_eq!(app.workspace.setup_step, Some(SetupStep::Subscription));
        *app.progress.lock().unwrap() = Some(SetupStep::Sdk);
        app.advance(now);
        assert!(app.workspace.busy);
        assert_eq!(app.workspace.setup_step, Some(SetupStep::Sdk));
        app.receive(Err("sdk_install_required".into()));
        assert_eq!(
            app.workspace.setup_issue.as_deref(),
            Some("sdk_install_required")
        );
        assert_eq!(app.workspace.snapshot.as_ref(), Some(&snapshot));
        assert!(jobs.try_recv().is_err());
        app.submit(app.workspace.setup_action(SetupRequest::Download));
        assert!(
            matches!(jobs.try_recv().unwrap(), Action::Onboard(ref s, None) if s.auto_download)
        );
        app.receive(Ok(Reply::Ready(json!({
            "python_sdk":"0.2.0.dev3", "browser":{"installed":true, "browser_version":"1.2.3"},
            "latest_public_release":"1.2.3"
        }))));
        assert_eq!(app.workspace.settings, prefs);
        assert!(app.workspace.setup_step.is_none() && app.workspace.setup_issue.is_none());
        assert_eq!(app.workspace.snapshot.as_ref().unwrap()["configured"], true);
        assert_eq!(app.workspace.sdk["browser"]["browser_version"], "1.2.3");
        assert!(matches!(jobs.try_recv().unwrap(), Action::Refresh(_, 0)));
        app.receive(Ok(Reply::Snapshot(snapshot, String::new(), 0)));
        assert!(
            jobs.try_recv().is_err(),
            "Normal refresh must not repeat onboarding"
        );
    }

    #[test]
    fn subscription_recheck_is_bounded_and_only_prepares_an_active_account() {
        let now = Instant::now();
        let (mut app, jobs, _) = offline_desktop(now);
        app.receive(Ok(Reply::Snapshot(
            json!({"active":false}),
            String::new(),
            0,
        )));
        assert!(app.waiting_for_plan());
        assert_eq!(app.deadline(), None);
        assert!(jobs.try_recv().is_err());
        app.subscription_until = Some(now + Duration::from_secs(300));
        app.advance(app.deadline().unwrap());
        assert!(matches!(jobs.try_recv().unwrap(), Action::Refresh(_, 0)));
        app.receive(Ok(Reply::Snapshot(
            json!({"active":true}),
            String::new(),
            0,
        )));
        assert!(matches!(jobs.try_recv().unwrap(), Action::Onboard(_, None)));
        assert!(app.subscription_until.is_none());
        app.receive(Err("permission_denied".into()));
        assert_eq!(
            app.workspace.setup_issue.as_deref(),
            Some("permission_denied")
        );
        assert!(app.deadline().is_none());
    }

    #[test]
    fn failed_page_refresh_keeps_the_committed_search_and_rows() {
        let (mut app, jobs, _) = offline_desktop(Instant::now());
        let page = json!({"profiles":[{"id":"a","name":"Example"}],"count":250});
        app.workspace.update(json!({"profiles":[]}));
        app.receive(Ok(Reply::Snapshot(page.clone(), "exam".into(), 100)));
        app.submit(Action::Refresh("exam".into(), 200));
        assert!(matches!(jobs.try_recv().unwrap(), Action::Refresh(_, 200)));
        app.receive(Err("network_unavailable".into()));
        assert_eq!(app.workspace.snapshot.as_ref().unwrap(), &page);
        assert_eq!(app.workspace.offset, 100);
        assert_eq!(app.workspace.query, "exam");
        app.receive(Ok(Reply::Snapshot(
            json!({"profiles":[]}),
            "other".into(),
            0,
        )));
        assert_eq!(app.workspace.offset, 0);
        assert_eq!(app.workspace.query, "other");
    }

    #[test]
    fn rapid_preferences_survive_close_and_reopen() {
        // A separate test process keeps the real SQLite settings path private to this test.
        const ROOT: &str = "CRIMSON_UI_SETTINGS_TEST_ROOT";
        let Some(root) = std::env::var_os(ROOT) else {
            let dir = ProfileDir::new();
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "worker::tests::rapid_preferences_survive_close_and_reopen",
                ])
                .current_dir(&dir.0)
                .env(ROOT, &dir.0)
                .env("HOME", &dir.0)
                .env("LOCALAPPDATA", &dir.0)
                .env("XDG_DATA_HOME", &dir.0)
                .status()
                .unwrap();
            assert!(status.success());
            assert!(dir.0.read_dir().unwrap().next().is_some());
            return;
        };
        let root = Path::new(&root);
        assert_eq!(
            root.canonicalize().unwrap(),
            std::env::current_dir().unwrap().canonicalize().unwrap()
        );
        assert!(data_dir().unwrap().starts_with(root));
        let mut expected = Settings::default();
        for queue_save in [true, false] {
            let mut ui = UiSession::new();
            let (resume, pause) = mpsc::channel::<()>();
            // Hold the worker after loading preferences so the first job stays queued.
            ui.app = Desktop::new(&ui.ctx, move || {
                let _ = pause.recv();
            });
            let Ok(Ok(Reply::Preferences(Ok(loaded)))) =
                ui.app.results.recv_timeout(Duration::from_secs(10))
            else {
                panic!("preferences did not load")
            };
            assert_eq!(loaded, expected);
            ui.app.workspace.settings = loaded;
            ui.app.receive(Err("pairing_required".into()));
            ui.click("Settings");
            if queue_save {
                ui.click("Motion");
            } else {
                ui.app.submit(Action::CheckLocal);
            }
            assert!(ui.app.workspace.busy);
            ui.click("Automatic downloads");
            ui.click("Automatic updates");
            ui.click("Headless by default");
            expected.motion = false;
            expected.auto_download = !queue_save;
            expected.auto_update = !queue_save;
            expected.headless = !queue_save;
            assert_eq!(ui.app.workspace.settings, expected);
            ui.app.begin_close();
            drop(resume);
            drop(ui);
            assert_eq!(settings::load().unwrap(), expected);
        }
    }

    #[test]
    fn closing_stops_new_work_and_waits_for_cleanup() {
        let (mut app, jobs, _replies) = offline_desktop(Instant::now());
        let flag = app.cancel.clone();
        let (done, cleaned) = mpsc::sync_channel(1);
        let (proceed, wait) = mpsc::sync_channel(1);
        app.thread = Some(thread::spawn(move || {
            assert!(matches!(
                jobs.recv_timeout(Duration::from_secs(5)),
                Err(mpsc::RecvTimeoutError::Disconnected)
            ));
            assert!(flag.load(Ordering::Acquire));
            wait.recv_timeout(Duration::from_secs(5)).unwrap();
            done.send(()).unwrap();
        }));
        app.begin_close();
        assert!(app.closing() && !app.finished());
        assert_eq!(app.deadline(), None);
        app.submit(Action::CheckLocal);
        assert!(!app.workspace.busy);
        proceed.send(()).unwrap();
        drop(app);
        cleaned.try_recv().unwrap();
    }

    #[test]
    fn first_launch_remains_stoppable_after_offline_refresh() {
        let now = Instant::now();
        let (mut app, jobs, _) = offline_desktop(now);
        let profile = json!({"id":"a","name":"Example"});
        app.workspace
            .update(json!({"profiles":[profile],"open_profiles":[],"sessions":[]}));
        app.receive(Ok(Reply::Changed(json!({"running":true,"id":"a"}))));
        assert!(matches!(jobs.try_recv().unwrap(), Action::Refresh(_, 0)));
        app.receive(Err("network_unavailable".into()));
        let view = app.workspace.snapshot.as_ref().unwrap();
        assert_eq!(view["sessions"], json!(["a"]));
        assert_eq!(view["open_profiles"], json!([profile]));
        assert_eq!(app.deadline(), Some(now));
        app.advance(now);
        assert!(matches!(jobs.try_recv().unwrap(), Action::CheckLocal));
    }

    #[test]
    fn manual_update_reports_incompatible_sdk_and_unavailable_catalog() {
        let root = ProfileDir::new();
        let db = Store::open(&root.0, &"a".repeat(64)).unwrap();
        let mut ui = UiSession::new();
        ui.pair();
        ui.approve(&db);
        ui.click("Settings");
        ui.click("Automatic updates");
        assert!(matches!(ui.job(),Action::SaveSettings(p) if !p.auto_update));
        ui.answer(Ok(Reply::Saved(Ok(()))));
        ui.click("Browser & SDK");
        ui.snapshot(&db, "", None);
        ui.click("Check versions");
        assert_eq!(ui.call("sdk_status"), json!({}));
        let mut info = installed();
        info["paired_browser_version"] = json!("1.2.3");
        ui.answer(Ok(Reply::Versions(info.clone(), Ok("1.2.4".into()))));
        assert!(ui.visible("SDK update required for the latest browser"));
        ui.click("Check again");
        assert!(matches!(ui.job(),Action::Onboard(p,None) if p.auto_update));
        record_release(&mut info, Ok("1.2.4".into()));
        ui.answer(Ok(Reply::Ready(info.clone())));
        ui.snapshot(&db, "", None);
        assert!(ui.visible("Update the SDK to install the latest browser."));
        assert!(!ui.visible("Crimson Browser is ready."));
        ui.click("Check versions");
        assert_eq!(ui.call("sdk_status"), json!({}));
        ui.answer(Ok(Reply::Versions(info, Err("network_unavailable".into()))));
        assert!(ui.visible("Unavailable") && ui.visible("1.2.3"));
        assert!(!ui.visible("SDK update required for the latest browser"));
        assert!(!ui.app.workspace.settings.auto_update);
    }

    #[test]
    fn version_checks_refresh_update_status_without_automatic_install() {
        let (mut app, jobs, _) = offline_desktop(Instant::now());
        let local =
            json!({"python_sdk":"1.2.3","browser":{"installed":true,"browser_version":"2.0"}});
        app.receive(Ok(Reply::Versions(local.clone(), Ok("2.1".into()))));
        assert_eq!(app.workspace.sdk["update_available"], true);
        app.receive(Ok(Reply::Versions(local, Ok("2.0".into()))));
        assert_eq!(app.workspace.sdk["update_available"], false);
        assert!(jobs.try_recv().is_err());
    }

    #[test]
    fn installed_version_survives_unavailable_public_catalog() {
        let (mut app, _, _) = offline_desktop(Instant::now());
        app.workspace.sdk = json!({"python_sdk":"1.2.3"});
        app.workspace.latest = "1.0".into();
        app.receive(Ok(Reply::Versions(
            json!({"browser":{"installed":true,"browser_version":"2.0"}}),
            Err("network_unavailable".into()),
        )));
        assert_eq!(app.workspace.sdk["browser"]["browser_version"], "2.0");
        assert_eq!(app.workspace.sdk["python_sdk"], "1.2.3");
        assert!(app.workspace.latest.is_empty());
        assert!(app.workspace.message.contains("unavailable"));
    }

    #[test]
    fn idle_deadlines_resume_pairing_and_session_updates_without_paint() {
        let now = Instant::now();
        let (mut app, jobs, replies) = offline_desktop(now);
        assert_eq!(app.deadline(), None);
        app.poll = Some(now + Duration::from_secs(5));
        app.advance(now);
        assert!(jobs.try_recv().is_err());
        app.advance(app.deadline().unwrap());
        assert!(matches!(jobs.try_recv().unwrap(), Action::Poll));
        assert_eq!(app.deadline(), None);
        assert!(replies.try_send(Ok(Reply::Pending)).is_ok());
        app.advance(now);
        assert!(app.deadline().unwrap() > now);
        app.poll = None;
        app.workspace.snapshot = Some(json!({"sessions":["a"]}));
        app.advance(now);
        assert!(matches!(jobs.try_recv().unwrap(), Action::CheckLocal));
        assert!(
            replies
                .try_send(Ok(Reply::Running(vec!["a".into()])))
                .is_ok()
        );
        app.advance(now);
        assert_eq!(app.deadline(), Some(now + Duration::from_secs(4)));
        app.advance(app.auth);
        assert!(matches!(jobs.try_recv().unwrap(), Action::Refresh(_, 0)));
        drop(jobs);
        app.workspace.busy = false;
        app.advance(app.auth);
        assert!(app.deadline().is_none());
    }
}
