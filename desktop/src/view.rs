use super::design::*;
use crimson_manager::{connection::PAIR_URL, profiles::AVATARS, settings::Settings};
use egui::*;
use serde_json::{Value, json};

#[derive(Debug)]
pub enum Action {
    LoadSettings,
    SaveSettings(Settings),
    Onboard(Settings, Option<String>),
    Refresh(String, u32),
    Authenticate,
    Poll,
    CancelPair,
    ConnectAssistant,
    PollAssistant,
    CancelAssistant,
    CopyMcpConfig,
    OpenWeb,
    Forget,
    Call(&'static str, Value),
    CheckLocal,
}

const BILLING_URL: &str = "https://www.crimsonbrowser.com/dashboard#billing";

pub(crate) enum SetupRequest {
    Automatic,
    Download,
    Update,
    Python(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupStep {
    Subscription,
    Sdk,
    Activation,
    Browser,
    Ready,
}

impl SetupStep {
    pub fn from_progress(step: &str) -> Option<Self> {
        match step {
            "subscription" => Some(Self::Subscription),
            "sdk" => Some(Self::Sdk),
            "activation" => Some(Self::Activation),
            "browser" => Some(Self::Browser),
            "ready" => Some(Self::Ready),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Profiles,
    Running,
    Browser,
    Account,
    Assistant,
    Settings,
}

#[derive(Default)]
pub enum AssistantStatus {
    #[default]
    Idle,
    Waiting {
        code: String,
        open: bool,
    },
    Approved,
    Failed(&'static str),
}

#[derive(Default)]
struct Editor {
    id: Option<String>,
    name: String,
    avatar: String,
    locale: String,
    headless: bool,
}

pub struct Workspace {
    art: Art,
    tab: Tab,
    pub snapshot: Option<Value>,
    pub busy: bool,
    pub error: Option<String>,
    pub pairing: Option<String>,
    pub assistant: AssistantStatus,
    pub(crate) config_to_copy: Option<String>,
    pub(crate) web: Option<crimson_manager::web::WebView>,
    pub message: String,
    message_until: Option<f64>,
    pub settings: Settings,
    pub settings_unavailable: bool,
    pub setup_step: Option<SetupStep>,
    pub setup_issue: Option<String>,
    pub cue: Option<&'static str>,
    pub open_pairing: bool,
    pub check_plan: bool,
    show_advanced: bool,
    dirty: bool,
    pub query: String,
    pub offset: u32,
    search: String,
    selected: String,
    editor: Option<Editor>,
    interpreter: String,
    pub sdk: Value,
    pub latest: String,
    command: Option<Action>,
}

impl Workspace {
    pub fn new(ctx: &egui::Context) -> Self {
        setup(ctx);
        Self {
            art: Art::new(ctx),
            tab: Tab::Profiles,
            snapshot: None,
            busy: false,
            error: None,
            pairing: None,
            assistant: AssistantStatus::Idle,
            config_to_copy: None,
            web: None,
            query: String::new(),
            offset: 0,
            search: String::new(),
            selected: String::new(),
            editor: None,
            interpreter: String::new(),
            sdk: Value::Null,
            latest: String::new(),
            command: None,
            message: String::new(),
            message_until: None,
            settings: Settings::default(),
            settings_unavailable: false,
            setup_step: None,
            setup_issue: None,
            cue: None,
            open_pairing: false,
            check_plan: false,
            show_advanced: false,
            dirty: false,
        }
    }
    pub fn update(&mut self, snapshot: Value) {
        self.snapshot = Some(snapshot);
        self.pairing = None;
        self.open_pairing = false;
        self.error = None;
    }
    pub fn reset(&mut self) {
        self.art.dismiss_empty();
        self.assistant = AssistantStatus::Idle;
        self.config_to_copy = None;
        self.web = None;
        self.snapshot = None;
        self.query.clear();
        self.offset = 0;
        self.message.clear();
        self.latest.clear();
        self.sdk = Value::Null;
        self.interpreter.clear();
        self.open_pairing = false;
        self.setup_step = None;
        self.setup_issue = None;
        self.show_advanced = false;
        self.error = None;
        self.pairing = None;
        self.saved("");
    }
    pub fn saved(&mut self, id: &str) {
        self.tab = Tab::Profiles;
        self.selected = id.to_owned();
        self.search.clear();
        self.editor = None;
    }
    pub fn select(&mut self, tab: Tab) {
        self.tab = tab;
        self.editor = None;
        self.error = None;
        self.message.clear();
    }
    fn new_profile(&mut self) {
        self.editor = Some(Editor {
            headless: self.settings.headless,
            avatar: crimson_manager::profiles::random_avatar().to_string(),
            ..Default::default()
        });
    }
    pub fn refresh(&self) -> Action {
        Action::Refresh(self.query.clone(), self.offset)
    }
    pub(crate) fn setup_action(&self, request: SetupRequest) -> Action {
        let mut settings = self.settings.clone();
        match request {
            SetupRequest::Automatic => {}
            SetupRequest::Download => settings.auto_download = true,
            SetupRequest::Update => {
                settings.auto_download = true;
                settings.auto_update = true;
            }
            SetupRequest::Python(path) => return Action::Onboard(settings, Some(path)),
        }
        Action::Onboard(settings, None)
    }

    pub fn begin_setup(&mut self) {
        self.setup_step = Some(SetupStep::Subscription);
        self.setup_issue = None;
        self.error = None;
        self.message.clear();
    }

    pub fn setup_complete(&mut self, sdk: Value) {
        self.latest = sdk["latest_public_release"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        self.sdk = sdk;
        self.setup_step = None;
        self.setup_issue = None;
        self.show_advanced = false;
        self.interpreter.clear();
        if self.sdk["sdk_update_required"] == true {
            self.notify("Update the SDK to install the latest browser.");
        } else if self.sdk["catalog_unavailable"] == true {
            self.notify("Local browser ready. Latest public build unavailable.");
        } else {
            self.notify("Crimson Browser is ready.");
            self.cue = Some("success");
        }
        if let Some(snapshot) = &mut self.snapshot {
            snapshot["configured"] = json!(true);
            snapshot["sdk_warning"] = Value::Null;
        }
    }
    pub fn session_started(&mut self, id: &str) {
        // Stop must work even when the usage refresh immediately after launch fails.
        let Some(view) = self.snapshot.as_mut() else {
            return;
        };
        if let Some(ids) = view["sessions"].as_array_mut() {
            ids.push(json!(id));
            ids.sort_unstable_by(|a, b| a.as_str().cmp(&b.as_str()));
        }
        let profile = view["profiles"]
            .as_array()
            .and_then(|rows| rows.iter().find(|row| row["id"] == id))
            .cloned();
        if let (Some(row), Some(open)) = (profile, view["open_profiles"].as_array_mut()) {
            open.push(row);
        }
    }
    pub(crate) fn notify(&mut self, message: &str) {
        self.message = message.to_owned();
        self.message_until = None;
    }
    pub(crate) fn take_settings_write(&mut self) -> Option<Action> {
        std::mem::take(&mut self.dirty).then(|| Action::SaveSettings(self.settings.clone()))
    }
    fn send(&mut self, cmd: Action) {
        if !self.busy && self.command.is_none() {
            self.command = Some(cmd);
            self.error = None;
            self.message.clear();
        }
    }
    pub fn allowed(data: &Value, scope: &str) -> bool {
        data["scopes"]
            .as_array()
            .is_some_and(|s| s.iter().any(|n| n == scope))
    }
    fn active(data: &Value, id: &str) -> bool {
        data["sessions"]
            .as_array()
            .is_some_and(|s| s.iter().any(|n| n == id))
    }
    pub fn ui(&mut self, ui: &mut Ui) -> Option<Action> {
        apply_feedback(ui, self.settings.microinteractions, self.settings.motion);
        if let Some(config) = self.config_to_copy.take() {
            ui.ctx().copy_text(config);
            self.notify("MCP configuration copied.");
        }
        let rect = ui.max_rect();
        let w = rect.width();
        let h = rect.height();
        ui.painter().rect_filled(rect, 0, WHITE);
        if self.setup_step.is_some() {
            self.welcome(ui, w, h);
        } else if let Some(data) = self.snapshot.take() {
            self.art.dismiss_arrival();
            let side = if w < 1040. { 71. } else { 207. };
            self.sidebar(ui, &data, side, h);
            match self.tab {
                Tab::Profiles | Tab::Running => self.profiles(ui, &data, side, w, h),
                Tab::Browser => self.browser(ui, &data, side, w),
                Tab::Account => self.account(ui, &data, side, w),
                Tab::Assistant => self.assistant_setup(ui, side, w),
                Tab::Settings => self.preferences(ui, side, w),
            }
            self.snapshot = Some(data);
        } else if self.tab == Tab::Settings {
            self.preferences(ui, 0., w);
        } else {
            self.welcome(ui, w, h);
        }
        if !self.message.is_empty() {
            let now = ui.input(|i| i.time);
            let remaining = *self.message_until.get_or_insert(now + 4.) - now;
            if remaining > 0. {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs_f64(remaining));
            } else {
                self.message.clear();
            }
        }
        if self.setup_step.is_none() && (self.error.is_some() || !self.message.is_empty()) {
            let f = self.error.is_some();
            let notice = self.error.as_deref().unwrap_or(&self.message);
            let left = (w - 530.).max(10.);
            let panel = box_at(left, h - 65., w - left - 20., 46.);
            tile(ui, panel, INK, CLEAR, 10);
            fit(
                ui,
                panel
                    .shrink2(vec2(14., 0.))
                    .shrink2(vec2(16., 0.))
                    .translate(vec2(-16., 0.)),
                notice,
                13.,
                false,
                WHITE,
            );
            let close = box_at(w - 60., h - 61., 36., 36.);
            icon(ui, Icon::X, close.center(), 18., WHITE);
            if hit(ui, close, "close-message", "Dismiss").clicked() {
                if f {
                    self.error = None;
                } else {
                    self.message.clear();
                }
            }
        }
        if self.busy && self.pairing.is_none() && self.setup_step.is_none() {
            let top = box_at(0., 0., w, 2.);
            tile(ui, top, RED, CLEAR, 0);
        }
        if ui.data_mut(|data| {
            data.remove_temp::<bool>(Id::unique("ui-click"))
                .unwrap_or(false)
        }) {
            self.cue.get_or_insert("click");
        }
        if !self.busy
            && self.command.is_none()
            && !ui.input(|i| i.pointer.any_down())
            && let Some(save) = self.take_settings_write()
        {
            self.send(save);
        }
        self.command.take()
    }
    fn sidebar(&mut self, ui: &Ui, data: &Value, width: f32, h: f32) {
        let full = width > 100.;
        tile(ui, box_at(0., 0., width, h), PANEL, CLEAR, 0);
        line(ui, width - 1., 0., width - 1., h, LINE);
        self.art
            .draw(ui, "camellia", if full { 22. } else { 21. }, 24., 28.);
        if full {
            label(ui, 58., 38., "Crimson", 22., true, INK);
            label(ui, 24., 95., "Workspace", 12., true, SUB);
        }
        let live = data["sessions"].as_array().map_or(0, Vec::len);
        for (index, (tab, title, mark)) in [
            (Tab::Profiles, "Profiles", Icon::Profiles),
            (Tab::Running, "Running", Icon::Running),
            (Tab::Browser, "Browser & SDK", Icon::Box),
            (Tab::Account, "Access & apps", Icon::Link),
            (Tab::Settings, "Settings", Icon::Settings),
        ]
        .iter()
        .enumerate()
        {
            let y = 116. + index as f32 * 43.;
            let r = box_at(13., y, width - 26., 38.);
            let resp = hit(ui, r, ("nav", index), title);
            let on = self.tab == *tab || (self.tab == Tab::Assistant && *tab == Tab::Account);
            let over = hover(ui, &resp);
            let active = transition(ui, resp.id.with("active"), on);
            let color = mix(INK, RED, active);
            tile(ui, r, mix(mix(PANEL, SOFT, over), ROSE, active), CLEAR, 8);
            ui.ctx()
                .accesskit_node_builder(resp.id, |node| node.set_selected(on));
            icon(ui, *mark, pos2(35., y + 19.), 18., color);
            if full {
                label(ui, 55., y + 19., title, 14., on, color);
                if index == 1 && live > 0 {
                    let b = box_at(width - 49., y + 9., 24., 20.);
                    tile(ui, b, if on { WHITE } else { SOFT }, CLEAR, 6);
                    center(ui, b, &live.to_string(), 12., true, color);
                }
            }
            if resp.clicked() {
                self.select(*tab);
                if *tab != Tab::Settings {
                    self.send(self.refresh());
                }
            }
            if !full {
                resp.on_hover_text(*title);
            }
        }
        if full && data["usage"].is_object() {
            let show_starts = data["usage"]["max_starts"].as_u64().unwrap_or(0) > 0;
            let y = h - if show_starts { 272. } else { 224. };
            label(ui, 24., y, "Plan usage", 13., true, INK);
            let refresh = box_at(width - 50., y - 13., 32., 28.);
            let resp = hit(ui, refresh, "reload-usage", "Refresh usage");
            icon(
                ui,
                Icon::Reset,
                refresh.center(),
                14.,
                if resp.hovered() { RED } else { SUB },
            );
            if resp.clicked() {
                self.send(self.refresh());
            }
            for (i, (field, name)) in [
                ("browsers", "Browsers"),
                ("contexts", "Contexts"),
                ("starts", "Starts"),
            ]
            .iter()
            .enumerate()
            {
                if *field == "starts" && !show_starts {
                    break;
                }
                let u = &data["usage"];
                let a = u[*field].as_u64().unwrap_or(0);
                let b = u[format!("max_{field}")].as_u64().unwrap_or(0);
                let y = y + 32. + i as f32 * 46.;
                if *field == "starts" {
                    let span = u["starts_window_seconds"].as_u64().unwrap_or(0) / 60;
                    let until = u["starts_reset_at"].as_u64().unwrap_or(0);
                    let label_rect =
                        label(ui, 24., y, &format!("Starts · {span} min"), 12., false, SUB);
                    ui.interact(label_rect,ui.make_persistent_id("start-info"),Sense::hover())
                        .on_hover_text(format!("New grants reset at {:02}:{:02} UTC. A launch can use two when the SDK starts a temporary helper.",until/3600%24,until/60%60));
                } else {
                    label(ui, 24., y, name, 12., false, SUB);
                }
                let total = format!("{a} / {b}");
                let value_rect = ui.painter().text(
                    pos2(width - 24., y),
                    Align2::RIGHT_CENTER,
                    &total,
                    font(12., true),
                    INK,
                );
                accessible_label(ui, value_rect, &total);
                let width = width - 48.;
                tile(ui, box_at(24., y + 15., width, 4.), LINE, CLEAR, 2);
                if a > 0 && b > 0 {
                    tile(
                        ui,
                        box_at(24., y + 15., width * (a as f32 / b as f32).min(1.), 4.),
                        RED,
                        CLEAR,
                        2,
                    );
                }
            }
        }
        line(ui, 15., h - 83., width - 15., h - 83., LINE);
        let account = box_at(12., h - 68., width - 24., 54.);
        let resp = hit(ui, account, "profile-owner", "Account settings");
        if resp.hovered() {
            tile(ui, account, SOFT, CLEAR, 8);
        }
        self.art.draw(
            ui,
            data["account"]["avatar"].as_str().unwrap_or("camellia"),
            if full { 21. } else { 18. },
            h - 59.,
            35.,
        );
        if full {
            label(
                ui,
                66.,
                h - 51.,
                data["account"]["plan"].as_str().unwrap_or("Account"),
                14.,
                true,
                INK,
            );
            label(ui, 66., h - 32., "This device", 12., false, SUB);
            icon(ui, Icon::Chevron, pos2(width - 33., h - 42.), 16., SUB);
        }
        if resp.clicked() {
            self.tab = Tab::Account;
        }
    }

    fn profiles(&mut self, ui: &mut Ui, data: &Value, x: f32, w: f32, h: f32) {
        let left = x + 30.;
        let running = self.tab == Tab::Running;
        let can_edit = Self::allowed(data, "profiles.write");
        let items = data["profiles"].as_array().map_or(&[][..], Vec::as_slice);
        let items = if running {
            data["open_profiles"]
                .as_array()
                .map_or(items, Vec::as_slice)
        } else {
            items
        };
        let rows: Vec<_> = items
            .iter()
            .filter(|p| !running || Self::active(data, s(&p["id"])))
            .collect();
        let count = if running {
            rows.len() as u64
        } else {
            data["count"].as_u64().unwrap_or(0)
        };
        let title = label(
            ui,
            left,
            43.,
            if running { "Running" } else { "Profiles" },
            27.,
            true,
            INK,
        );
        let count_text = count.to_string();
        let b = box_at(
            title.right() + 11.,
            32.,
            22. + (count_text.len() as f32 * 6.),
            23.,
        );
        tile(ui, b, SOFT, CLEAR, 7);
        center(ui, b, &count_text, 12., true, SUB);
        if can_edit
            && button(
                ui,
                box_at(w - 159., 24., 130., 37.),
                "create",
                "New profile",
                Some(Icon::Plus),
                Kind::Primary,
            )
        {
            self.new_profile();
        }
        let refresh = box_at(if can_edit { w - 208. } else { w - 66. }, 24., 37., 37.);
        if icon_button(
            ui,
            refresh,
            "refresh",
            "Refresh profiles",
            Icon::Reset,
            Kind::Normal,
        ) {
            self.send(self.refresh());
        }
        line(ui, x, 84., w, 84., LINE);
        let details = if self.editor.is_some() {
            293.
        } else if w - x > 810. && !rows.is_empty() {
            269.
        } else {
            0.
        };
        let right = w - details;
        let end = right - 26.;
        let body_w = end - left;
        let table_y = if running { 107. } else { 167. };
        if !running {
            let search = box_at(left, 106., body_w.min(365.), 37.);
            let response = input(
                ui,
                search,
                "profile-search",
                &mut self.search,
                "Search profiles",
                true,
            )
            .accessible_name("Search profiles");
            if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::K)) {
                response.request_focus();
            }
            let can_clear = !self.search.is_empty() || !self.query.is_empty();
            if !can_clear && !response.has_focus() {
                let cap = box_at(search.right() - 52., 114., 43., 21.);
                tile(ui, cap, PANEL, LINE, 5);
                center(
                    ui,
                    cap,
                    if cfg!(target_os = "macos") {
                        "Cmd K"
                    } else {
                        "Ctrl K"
                    },
                    11.,
                    false,
                    SUB,
                );
            }
            if can_clear {
                let clear = box_at(search.right() - 31., 109., 28., 30.);
                if hit(ui, clear, "clear", "Clear search").clicked() && !self.busy {
                    self.search.clear();
                    self.send(Action::Refresh(String::new(), 0));
                }
                icon(ui, Icon::X, clear.center(), 16., SUB);
            }
            if response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                self.send(Action::Refresh(self.search.trim().into(), 0));
            }
            if body_w > 504.
                && self.search != self.query
                && button(
                    ui,
                    box_at(left + 373., 106., 82., 37.),
                    "apply-search",
                    "Search",
                    None,
                    Kind::Normal,
                )
            {
                self.send(Action::Refresh(self.search.trim().into(), 0));
            }
        }
        let table = box_at(left, table_y, body_w, 35.);
        let status = if body_w < 465. {
            end - 110.
        } else {
            left + body_w * 0.48
        };
        let show_locale = body_w > 515.;
        let locale = left + body_w * 0.71;
        tile(ui, table, PANEL, CLEAR, 6);
        label(ui, left + 13., table_y + 17., "Profile", 12., true, SUB);
        label(ui, status, table_y + 17., "Status", 12., true, SUB);
        if show_locale {
            label(ui, locale, table_y + 17., "Locale", 12., true, SUB);
        }
        let area = box_at(left, table.bottom() + 4., body_w, h - table.bottom() - 61.);
        if rows.is_empty() {
            let title = if !Self::allowed(data, "profiles.read") {
                "Profile access is off"
            } else if running {
                "No browsers running"
            } else if !self.query.is_empty() {
                "No matching profiles"
            } else if !can_edit {
                "No profiles yet"
            } else {
                "Create your first profile"
            };
            let onboard = !running && self.query.is_empty() && Self::allowed(data, "profiles.read");
            let y = area.center().y + if onboard { 22. } else { 0. };
            if onboard {
                self.art.empty_profiles(ui, pos2(area.center().x, y - 79.));
            } else {
                self.art
                    .draw(ui, "camellia", area.center().x - 17., y - 49., 34.);
            }
            center(ui, box_at(left, y, body_w, 24.), title, 19., true, INK);
            let detail = if !Self::allowed(data, "profiles.read") {
                "Review permissions in Access & apps."
            } else if running {
                "Start a browser from Profiles."
            } else if !self.query.is_empty() {
                "Clear the search or try a shorter name."
            } else if !can_edit {
                "Review permissions in Access & apps."
            } else {
                "Profiles keep local browser data separate."
            };
            center(
                ui,
                box_at(left, y + 29., body_w, 22.),
                detail,
                13.,
                false,
                SUB,
            );
            if onboard
                && can_edit
                && self.editor.is_none()
                && button(
                    ui,
                    box_at(area.center().x - 78., y + 72., 156., 39.),
                    "create-first",
                    "Create profile",
                    Some(Icon::Plus),
                    Kind::Primary,
                )
            {
                self.new_profile();
            }
        } else {
            self.art.dismiss_empty();
            if !rows.iter().any(|p| p["id"] == self.selected) {
                self.selected = s(&rows[0]["id"]).into();
            }
            let mut panel = ui.new_child(
                UiBuilder::new()
                    .max_rect(area)
                    .layout(Layout::top_down(Align::Min)),
            );
            panel.shrink_clip_rect(area);
            panel.spacing_mut().item_spacing.y = 0.;
            ScrollArea::vertical()
                .id_salt(("profile-list", running, &self.query, self.offset))
                .auto_shrink([false, false])
                .show_rows(&mut panel, 57., rows.len(), |panel, range| {
                    for i in range {
                        let profile = rows[i];
                        let id = s(&profile["id"]);
                        let row = panel
                            .allocate_exact_size(vec2(body_w, 57.), Sense::hover())
                            .0;
                        let row_hit = hit(
                            panel,
                            Rect::from_min_max(row.min, pos2(end - 55., row.bottom())),
                            ("profile", id),
                            s(&profile["name"]),
                        );
                        let chosen = id == self.selected && details > 0.;
                        let highlight = hover(panel, &row_hit);
                        if chosen || highlight > 0. {
                            tile(
                                panel,
                                row.shrink2(vec2(0., 2.)),
                                if chosen {
                                    Color32::from_rgb(255, 245, 247)
                                } else {
                                    mix(WHITE, PANEL, highlight)
                                },
                                CLEAR,
                                8,
                            );
                        }
                        if row_hit.clicked() {
                            self.selected = id.to_owned();
                            if details == 0. && can_edit && !Self::active(data, id) {
                                self.editor = Some(Editor::edit(profile));
                            } else {
                                self.editor = None;
                            }
                        }
                        let y = row.center().y;
                        let live = Self::active(data, id);
                        self.art
                            .draw(panel, s(&profile["avatar"]), left + 12., y - 16., 32.);
                        fit(
                            panel,
                            box_at(left + 56., y - 14., status - left - 68., 28.),
                            s(&profile["name"]),
                            14.,
                            true,
                            INK,
                        );
                        let color = if live { GREEN } else { GRAY };
                        panel
                            .painter()
                            .circle_filled(pos2(status + 4., y), 3.5, color);
                        label(
                            panel,
                            status + 16.,
                            y,
                            if live { "Running" } else { "Idle" },
                            13.,
                            false,
                            if live { GREEN } else { SUB },
                        );
                        if show_locale {
                            label(panel, locale, y, locale_name(profile), 13., false, SUB);
                        }
                        if Self::allowed(data, "sessions.read")
                            && Self::allowed(data, "sessions.manage")
                            && icon_button(
                                panel,
                                box_at(end - 43., y - 15., 31., 30.),
                                ("launch", id),
                                &format!(
                                    "{} {}",
                                    if live { "Stop" } else { "Start" },
                                    s(&profile["name"])
                                ),
                                if live { Icon::Stop } else { Icon::Play },
                                if live { Kind::Soft } else { Kind::Normal },
                            )
                        {
                            self.run_profile(data, id);
                        }
                        line(panel, left + 8., row.bottom(), end - 9., row.bottom(), LINE);
                    }
                });
        }
        if count > 0 {
            let paging = if running {
                format!("{count} open in Manager")
            } else {
                format!(
                    "{}–{} of {count}",
                    self.offset + 1,
                    self.offset as usize + rows.len()
                )
            };
            label(ui, left, h - 28., &paging, 12., false, SUB);
            if !running
                && self.offset > 0
                && icon_button(
                    ui,
                    box_at(end - 75., h - 44., 32., 30.),
                    "prev",
                    "Previous page",
                    Icon::Left,
                    Kind::Normal,
                )
            {
                self.send(Action::Refresh(
                    self.query.clone(),
                    self.offset.saturating_sub(100),
                ));
            }
            if !running
                && u64::from(self.offset) + 100 < count
                && icon_button(
                    ui,
                    box_at(end - 36., h - 44., 32., 30.),
                    "next",
                    "Next page",
                    Icon::Chevron,
                    Kind::Normal,
                )
            {
                self.send(Action::Refresh(self.query.clone(), self.offset + 100));
            }
        }
        if details > 0. {
            line(ui, right, 84., right, h, LINE);
            if self.editor.is_some() {
                self.edit_panel(ui, right, w);
            } else if let Some(p) = rows.iter().find(|r| r["id"] == self.selected) {
                self.details(ui, data, p, right, w);
            }
        }
    }

    fn run_profile(&mut self, data: &Value, id: &str) {
        if Self::active(data, id) {
            self.send(Action::Call("session_stop", json!({"id":id})));
        } else if data["active"] == false
            || data["configured"] == false
            || self.setup_issue.is_some()
            || !Self::allowed(data, "sdk.activate")
        {
            self.send(self.setup_action(SetupRequest::Automatic));
        } else {
            self.send(Action::Call("session_start", json!({"id":id})));
        }
    }

    fn details(&mut self, ui: &Ui, data: &Value, p: &Value, left: f32, w: f32) {
        let x = left + 24.;
        let width = w - x - 25.;
        let live = Self::active(data, s(&p["id"]));
        label(ui, x, 124., "Profile details", 14., true, INK);
        if !live && Self::allowed(data, "profiles.write") {
            let r = box_at(w - 53., 108., 32., 32.);
            if icon_button(ui, r, "edit", "Edit profile", Icon::Edit, Kind::Ghost) {
                self.editor = Some(Editor::edit(p));
            }
        }
        self.art.draw(ui, s(&p["avatar"]), x, 169., 66.);
        fit(
            ui,
            box_at(x, 251., width, 30.),
            s(&p["name"]),
            20.,
            true,
            INK,
        );
        let color = if live { GREEN } else { GRAY };
        ui.painter().circle_filled(pos2(x + 4., 293.), 3.5, color);
        label(
            ui,
            x + 15.,
            293.,
            if live { "Running" } else { "Idle" },
            13.,
            false,
            if live { GREEN } else { SUB },
        );
        if Self::allowed(data, "sessions.read") && Self::allowed(data, "sessions.manage") {
            let r = box_at(x, 324., width, 38.);
            let stop = if live {
                "Stop browser"
            } else {
                "Start browser"
            };
            let clicked = button(
                ui,
                r,
                "open",
                stop,
                None,
                if live { Kind::Normal } else { Kind::Primary },
            );
            if clicked {
                self.run_profile(data, s(&p["id"]));
            }
        } else {
            label(ui, x, 333., "Browser controls are off", 13., true, SUB);
            label(ui, x, 355., "Review Access & apps.", 13., false, SUB);
        }
        line(ui, x, 389., x + width, 389., LINE);
        for (i, (k, v)) in [
            ("Locale", locale_name(p)),
            (
                "Mode",
                if p["headless"] == true {
                    "Headless"
                } else {
                    "Windowed"
                },
            ),
            ("Storage", "On this device"),
        ]
        .iter()
        .enumerate()
        {
            let y = 418. + i as f32 * 37.;
            label(ui, x, y, k, 13., false, SUB);
            let value_rect = ui.painter().text(
                pos2(x + width, y),
                Align2::RIGHT_CENTER,
                v,
                font(13., false),
                INK,
            );
            accessible_label(ui, value_rect, v);
        }
        line(ui, x, 524., x + width, 524., LINE);
        let copy = box_at(x, 545., width, 32.);
        let response = hit(ui, copy, "copy-id", "Copy profile ID");
        let color = if response.hovered() { RED } else { SUB };
        icon(ui, Icon::Copy, pos2(x + 8., 561.), 16., color);
        label(ui, x + 25., 561., "Copy profile ID", 13., false, color);
        if response.clicked() {
            ui.ctx().copy_text(s(&p["id"]).into());
            self.notify("Profile ID copied.");
        }
    }

    fn edit_panel(&mut self, ui: &mut Ui, left: f32, w: f32) {
        let mut form = self.editor.take().unwrap();
        let create = form.id.is_none();
        let x = left + 23.;
        let width = w - x - 23.;
        label(
            ui,
            x,
            123.,
            if create {
                "New profile"
            } else {
                "Edit profile"
            },
            17.,
            true,
            INK,
        );
        if icon_button(
            ui,
            box_at(w - 49., 107., 31., 30.),
            "cancel-edit",
            "Cancel editing",
            Icon::X,
            Kind::Ghost,
        ) || ui.input(|i| i.key_pressed(Key::Escape))
        {
            return;
        }
        label(ui, x, 165., "Profile name", 13., true, INK);
        input(
            ui,
            box_at(x, 181., width, 36.),
            "name",
            &mut form.name,
            "e.g. Storefront QA",
            false,
        )
        .accessible_name("Profile name");
        label(ui, x, 247., "Avatar", 13., true, INK);
        for (i, avatar) in AVATARS.iter().enumerate() {
            let rect = box_at(
                x + (i % 6) as f32 * 42.,
                265. + (i / 6) as f32 * 43.,
                36.,
                36.,
            );
            let resp = hit(ui, rect, ("avatar", i), avatar);
            if form.avatar == *avatar || resp.hovered() {
                ui.painter().circle_stroke(
                    rect.center(),
                    18.5,
                    Stroke::new(1.8, if form.avatar == *avatar { RED } else { EDGE }),
                );
            }
            self.art
                .draw(ui, avatar, rect.left() + 3., rect.top() + 3., 30.);
            if resp.clicked() {
                form.avatar = (*avatar).to_owned();
            }
            ui.ctx().accesskit_node_builder(resp.id, |node| {
                node.set_role(Role::RadioButton);
                node.set_toggled((form.avatar == *avatar).into());
            });
        }
        label(ui, x, 376., "Locale", 13., true, INK);
        input(
            ui,
            box_at(x, 393., width, 36.),
            "locale",
            &mut form.locale,
            "Automatic",
            false,
        )
        .accessible_name("Locale");
        label(ui, x, 460., "Headless browser", 13., true, INK);
        let r = box_at(w - 62., 449., 38., 22.);
        switch(ui, r, "headless", "Headless browser", &mut form.headless);
        label(
            ui,
            x,
            482.,
            "Run without a browser window.",
            12.,
            false,
            SUB,
        );
        if button(
            ui,
            box_at(x, 519., width, 39.),
            "save",
            if create {
                "Create profile"
            } else {
                "Save changes"
            },
            None,
            Kind::Primary,
        ) {
            let mut args = json!({"name":form.name.trim(),"locale":form.locale.trim(),"avatar":form.avatar,"headless":form.headless});
            if let Some(id) = &form.id {
                args["id"] = json!(id);
            }
            if form.name.trim().is_empty() {
                self.error = Some("Enter a profile name.".into());
            } else {
                self.send(Action::Call(
                    if create {
                        "profile_create"
                    } else {
                        "profile_update"
                    },
                    args,
                ));
            }
        }
        self.editor = Some(form);
    }

    fn preferences(&mut self, ui: &mut Ui, side: f32, w: f32) {
        let x = if side == 0. {
            ((w - 680.) * 0.5).max(32.)
        } else {
            side + 34.
        };
        let width = (w - x - 34.).min(700.);
        let old = self.settings.clone();
        label(ui, x, 43., "Settings", 27., true, INK);
        line(ui, side, 84., w, 84., LINE);
        if side == 0.
            && button(
                ui,
                box_at(x + width - 100., 24., 100., 36.),
                "settings-back",
                "Back",
                Some(Icon::Left),
                Kind::Normal,
            )
        {
            self.tab = Tab::Profiles;
        }
        label(ui, x, 111., "Interface", 16., true, INK);
        let status = if self.settings_unavailable {
            "Save failed"
        } else if self.dirty || self.busy {
            "Saving…"
        } else {
            "Saved on this device"
        };
        let area = box_at(x + width - 154., 100., 154., 22.);
        let color = if self.settings_unavailable { RED } else { SUB };
        let rect = ui.painter().text(
            area.right_center(),
            Align2::RIGHT_CENTER,
            status,
            font(12., false),
            color,
        );
        accessible_label(ui, rect, status);
        icon(
            ui,
            Icon::Display,
            rect.left_center() - vec2(14., 0.),
            15.,
            color,
        );
        tile(ui, box_at(x, 132., width, 224.), WHITE, LINE, 13);
        preference(
            ui,
            x,
            161.,
            width,
            "Microinteractions",
            "Highlight controls as you point and press.",
            &mut self.settings.microinteractions,
        );
        preference(
            ui,
            x,
            219.,
            width,
            "Motion",
            "Animate selection and switch changes.",
            &mut self.settings.motion,
        );
        preference(
            ui,
            x,
            277.,
            width,
            "Sound effects",
            "Play cues for actions, completion and errors.",
            &mut self.settings.sounds,
        );
        for y in [190., 248.] {
            line(ui, x + 18., y, x + width - 18., y, LINE);
        }
        icon(ui, Icon::Speaker, pos2(x + 29., 324.), 18., SUB);
        label(ui, x + 48., 324., "Volume", 13., false, INK);
        let slider = box_at(x + 109., 306., width - 313., 36.);
        ui.scope(|ui| {
            let style = ui.style_mut();
            style.spacing.slider_width = slider.width();
            style.visuals.selection.bg_fill = RED;
            style.visuals.widgets.inactive.bg_fill = EDGE;
            style.visuals.widgets.inactive.fg_stroke = Stroke::new(1.5, RED);
            style.visuals.widgets.hovered.bg_fill = ROSE;
            style.visuals.widgets.hovered.fg_stroke = Stroke::new(1.5, RED);
            style.visuals.widgets.active.bg_fill = ROSE;
            style.visuals.widgets.active.fg_stroke = Stroke::new(1.5, RED);
            ui.place(
                slider,
                Slider::new(&mut self.settings.volume, 0.0..=1.0)
                    .smart_aim(false)
                    .step_by(0.01)
                    .show_value(false)
                    .trailing_fill(true),
            )
            .accessible_name("Sound volume");
        });
        label(
            ui,
            x + width - 188.,
            324.,
            &format!("{:.0}%", self.settings.volume * 100.),
            13.,
            true,
            INK,
        );
        if button(
            ui,
            box_at(x + width - 129., 306., 111., 35.),
            "sound-preview",
            "Preview",
            Some(Icon::Play),
            Kind::Normal,
        ) {
            self.cue = Some("preview");
        }
        label(ui, x, 385., "Browser defaults", 16., true, INK);
        tile(ui, box_at(x, 405., width, 168.), WHITE, LINE, 13);
        preference(
            ui,
            x,
            433.,
            width,
            "Automatic downloads",
            "Install the SDK and verified browser when missing.",
            &mut self.settings.auto_download,
        );
        preference(
            ui,
            x,
            489.,
            width,
            "Automatic updates",
            "Use signed browser updates supported by your SDK.",
            &mut self.settings.auto_update,
        );
        preference(
            ui,
            x,
            545.,
            width,
            "Headless by default",
            "Start new profiles without a browser window.",
            &mut self.settings.headless,
        );
        for y in [461., 517.] {
            line(ui, x + 18., y, x + width - 18., y, LINE);
        }
        if button(
            ui,
            box_at(x, 582., 146., 32.),
            "restore-defaults",
            "Restore defaults",
            Some(Icon::Reset),
            Kind::Ghost,
        ) {
            self.settings = Settings::default();
            self.dirty = true;
        }
        if self.settings_unavailable
            && button(
                ui,
                box_at(x + 164., 582., 118., 32.),
                "retry-save",
                "Retry saving",
                None,
                Kind::Normal,
            )
        {
            self.dirty = true;
        }
        self.dirty |= self.settings != old;
    }

    fn browser(&mut self, ui: &mut Ui, data: &Value, side: f32, w: f32) {
        let x = side + 34.;
        let width = (w - x - 34.).min(700.);
        let right = x + width;
        let configured = data["configured"] == true;
        let moved = data["sdk_warning"] == "invalid_python_path";
        let can_write = Self::allowed(data, "sdk.write");
        let can_activate = Self::allowed(data, "sdk.activate");
        let installed = self.sdk["browser"]["installed"] == true;
        let ready = installed
            && configured
            && can_activate
            && data["active"] == true
            && self.setup_issue.is_none();
        let needs_sdk = ready && self.sdk["sdk_update_required"] == true;
        label(ui, x, 43., "Browser & SDK", 27., true, INK);
        line(ui, side, 84., w, 84., LINE);
        if configured
            && Self::allowed(data, "sdk.read")
            && button(
                ui,
                box_at(right - 151., 24., 151., 36.),
                "sdk-info",
                "Check versions",
                Some(Icon::Reset),
                Kind::Normal,
            )
        {
            self.send(Action::Call("sdk_status", json!({})));
        }
        tile(ui, box_at(x, 112., width, 213.), WHITE, LINE, 15);
        tile(ui, box_at(x + 20., 131., 50., 50.), ROSE, CLEAR, 12);
        self.art.draw(ui, "camellia", x + 29., 140., 32.);
        label(ui, x + 85., 144., "Crimson Browser", 19., true, INK);
        let status = if moved {
            "Python moved or was removed"
        } else if data["active"] == false {
            "Active subscription required"
        } else if !can_activate {
            "Activation permission required"
        } else if needs_sdk {
            "SDK update required for the latest browser"
        } else if self.sdk["update_available"] == true {
            "Update available"
        } else if ready {
            "Ready on this device"
        } else {
            "Setup required"
        };
        label(
            ui,
            x + 85.,
            168.,
            status,
            13.,
            false,
            if ready && !needs_sdk { GREEN } else { SUB },
        );
        line(ui, x + 20., 200., right - 20., 200., LINE);
        let python = if moved {
            "Location missing"
        } else {
            self.sdk["python_sdk"].as_str().unwrap_or(if configured {
                "Configured"
            } else {
                "Not selected"
            })
        };
        let browser = self.sdk["browser"]["browser_version"].as_str().unwrap_or(
            if self.sdk["browser"]["installed"] == false {
                "Not installed"
            } else {
                "Unchecked"
            },
        );
        let latest = if self.sdk["catalog_unavailable"] == true {
            "Unavailable"
        } else if self.latest.is_empty() {
            "Unchecked"
        } else {
            &self.latest
        };
        for (i, (title, value)) in [
            ("Python SDK", python),
            ("Installed browser", browser),
            ("Latest public build", latest),
        ]
        .into_iter()
        .enumerate()
        {
            let y = 225. + i as f32 * 36.;
            label(ui, x + 22., y, title, 14., false, SUB);
            fit(
                ui,
                box_at(x + 210., y - 12., width - 232., 24.),
                value,
                14.,
                true,
                INK,
            );
        }
        let action = if !(can_write && can_activate) {
            "Review access"
        } else if needs_sdk {
            "Check again"
        } else if ready {
            "Verify and update"
        } else {
            "Set up browser"
        };
        if button(
            ui,
            box_at(x, 347., 181., 40.),
            "browser-prepare",
            action,
            Some(if needs_sdk {
                Icon::Reset
            } else if can_write && can_activate {
                Icon::Download
            } else {
                Icon::Link
            }),
            Kind::Primary,
        ) {
            if can_write && can_activate {
                self.send(self.setup_action(if ready {
                    SetupRequest::Update
                } else {
                    SetupRequest::Download
                }));
            } else {
                self.tab = Tab::Account;
            }
        }
        let note = if needs_sdk {
            format!(
                "This SDK is paired with {}. Use a Manager release with a compatible SDK to update.",
                s(&self.sdk["paired_browser_version"])
            )
        } else {
            "Manager verifies downloads against the signed release paired with your SDK.".to_owned()
        };
        paragraph(ui, pos2(x + 201., 348.), width - 201., &note, 13., SUB);
        if can_write {
            line(ui, x, 416., right, 416., LINE);
            let r = box_at(x, 431., width, 40.);
            let resp = hit(ui, r, "advanced", "Advanced setup");
            ui.ctx()
                .accesskit_node_builder(resp.id, |node| node.set_expanded(self.show_advanced));
            label(
                ui,
                x,
                451.,
                "Advanced setup",
                16.,
                true,
                if resp.hovered() { RED } else { INK },
            );
            icon(
                ui,
                if self.show_advanced {
                    Icon::Down
                } else {
                    Icon::Chevron
                },
                pos2(right - 12., 451.),
                20.,
                SUB,
            );
            if resp.clicked() {
                self.show_advanced = !self.show_advanced;
            }
            if self.show_advanced {
                label(
                    ui,
                    x,
                    491.,
                    "Choose a trusted Python 3.11 or 3.12 interpreter.",
                    14.,
                    false,
                    SUB,
                );
                self.python_input(ui, x, 514., width);
            }
        }
    }

    fn python_input(&mut self, ui: &mut Ui, x: f32, y: f32, width: f32) {
        input(
            ui,
            box_at(x, y, width - 121., 38.),
            "python-path",
            &mut self.interpreter,
            "Absolute path to Python",
            false,
        )
        .accessible_name("Absolute path to Python");
        if button(
            ui,
            box_at(x + width - 110., y, 110., 38.),
            "select-python",
            "Use Python",
            None,
            Kind::Normal,
        ) {
            let path = self.interpreter.trim();
            if !std::path::Path::new(path).is_absolute() {
                self.error = Some("Enter the full path to a trusted Python executable.".into());
            } else {
                self.send(self.setup_action(SetupRequest::Python(path.to_owned())));
            }
        }
    }

    fn account(&mut self, ui: &Ui, data: &Value, side: f32, w: f32) {
        let x = side + 34.;
        let width = (w - x - 34.).min(700.);
        label(ui, x, 43., "Access & apps", 27., true, INK);
        if let Some(view) = &self.web {
            let remaining = view.remaining();
            if remaining.is_zero() {
                self.web = None;
            } else {
                ui.ctx().request_repaint_after(remaining);
            }
        }
        if button(
            ui,
            box_at(x + width - 172., 24., 172., 37.),
            "web-view",
            if self.web.is_some() {
                "End web view"
            } else {
                "Open web view"
            },
            Some(Icon::Arrow),
            Kind::Normal,
        ) {
            if self.web.take().is_some() {
                self.notify("Web view closed. Refresh profiles to see saved changes.");
            } else {
                self.send(Action::OpenWeb);
            }
        }
        line(ui, side, 84., w, 84., LINE);
        self.art.draw(
            ui,
            data["account"]["avatar"].as_str().unwrap_or("camellia"),
            x,
            114.,
            53.,
        );
        label(
            ui,
            x + 70.,
            128.,
            data["account"]["plan"]
                .as_str()
                .unwrap_or("Connected account"),
            19.,
            true,
            INK,
        );
        let active = data["active"] == true;
        let status = if data["active"].is_null() {
            "Connected"
        } else if active {
            "Subscription active"
        } else {
            "No active subscription"
        };
        label(
            ui,
            x + 70.,
            153.,
            status,
            14.,
            false,
            if active { GREEN } else { SUB },
        );
        if button(
            ui,
            box_at(x, 190., 161., 37.),
            "portal",
            "Manage access",
            Some(Icon::Arrow),
            Kind::Normal,
        ) {
            ui.ctx().open_url(OpenUrl::new_tab(PAIR_URL));
        }
        if button(
            ui,
            box_at(x + 174., 190., 161., 37.),
            "billing",
            "Plans & billing",
            Some(Icon::Billing),
            Kind::Normal,
        ) {
            ui.ctx().open_url(OpenUrl::new_tab(BILLING_URL));
        }
        if button(
            ui,
            box_at(x + 348., 190., 172., 37.),
            "assistant-setup",
            "Set up assistant",
            Some(Icon::Link),
            Kind::Normal,
        ) {
            self.select(Tab::Assistant);
        }
        line(ui, x, 250., x + width, 250., LINE);
        label(ui, x, 282., "Manager permissions", 17., true, INK);
        for (i, (scope, name)) in [
            ("account.read", "Plan and status"),
            ("usage.read", "Usage and limits"),
            ("profiles.read", "View local profiles"),
            ("profiles.write", "Edit local profiles"),
            ("sessions.read", "View running browsers"),
            ("sessions.manage", "Start and stop browsers"),
            ("sdk.read", "View installed versions"),
            ("sdk.write", "Configure SDK and updates"),
            ("sdk.activate", "Activate the browser"),
        ]
        .iter()
        .enumerate()
        {
            let granted = Self::allowed(data, scope);
            let x = x + (i % 2) as f32 * width * 0.5;
            let y = 322. + (i / 2) as f32 * 33.;
            icon(
                ui,
                if granted { Icon::Check } else { Icon::X },
                pos2(x + 9., y),
                16.,
                if granted { GREEN } else { GRAY },
            );
            let rect = ui.painter().text(
                pos2(x + 27., y),
                Align2::LEFT_CENTER,
                name,
                font(14., false),
                if granted { INK } else { SUB },
            );
            let grant = if granted { "granted" } else { "not granted" };
            accessible_label(ui, rect, &format!("{name}, {grant}"));
        }
        label(
            ui,
            x,
            505.,
            "To change access, revoke this connection on the website and sign in again.",
            14.,
            false,
            SUB,
        );
        if button(
            ui,
            box_at(x, 535., 198., 38.),
            "forget",
            "Sign out on this device",
            None,
            Kind::Normal,
        ) {
            if data["sessions"].as_array().is_some_and(|a| !a.is_empty()) {
                self.error = Some("Stop running browsers before signing out.".into());
            } else {
                self.send(Action::Forget);
            }
        }
    }

    fn assistant_setup(&mut self, ui: &Ui, side: f32, w: f32) {
        let x = side + 34.;
        let width = (w - x - 34.).min(700.);
        let right = x + width;
        label(ui, x, 43., "Assistant setup", 27., true, INK);
        if button(
            ui,
            box_at(right - 111., 24., 111., 36.),
            "assistant-back",
            "Back",
            Some(Icon::Left),
            Kind::Normal,
        ) {
            self.select(Tab::Account);
        }
        line(ui, side, 84., w, 84., LINE);
        tile(ui, box_at(x, 110., width, 245.), WHITE, LINE, 15);
        let text_x = x + 23.;
        let body = width - 46.;
        let approved = matches!(self.assistant, AssistantStatus::Approved);
        let badge = box_at(text_x, 131., 41., 41.);
        tile(ui, badge, if approved { MINT } else { ROSE }, CLEAR, 11);
        icon(
            ui,
            if approved { Icon::Check } else { Icon::Shield },
            badge.center(),
            22.,
            if approved { GREEN } else { RED },
        );
        label(
            ui,
            text_x + 55.,
            151.,
            "1. Approve assistant access",
            19.,
            true,
            INK,
        );
        paragraph(
            ui,
            pos2(text_x, 188.),
            body,
            "Your assistant connects separately from Manager. Choose only the permissions it needs on the Crimson website. All permissions start off.",
            14.,
            SUB,
        );
        let action = box_at(text_x, 291., 205., 41.);
        if let AssistantStatus::Waiting { code, open } = &mut self.assistant {
            let panel = box_at(text_x, 232., 169., 44.);
            tile(ui, panel, PANEL, LINE, 9);
            center(ui, panel, code, 20., true, INK);
            label(
                ui,
                text_x + 184.,
                244.,
                "Compare the code before approving.",
                14.,
                true,
                INK,
            );
            label(
                ui,
                text_x + 184.,
                264.,
                "Waiting for approval. Codes expire in five minutes.",
                13.,
                false,
                SUB,
            );
            let first = std::mem::take(open);
            if button(
                ui,
                action,
                "assistant-open",
                "Open website again",
                Some(Icon::Arrow),
                Kind::Normal,
            ) || first
            {
                ui.ctx()
                    .open_url(OpenUrl::new_tab(format!("{PAIR_URL}?assistant={code}")));
            }
            if self.busy {
                label(ui, text_x + 230., 312., "Checking…", 13., false, SUB);
            } else if button(
                ui,
                box_at(text_x + 218., 291., 91., 41.),
                "assistant-cancel",
                "Cancel",
                None,
                Kind::Ghost,
            ) {
                self.send(Action::CancelAssistant);
            }
        } else {
            let (hint, color, call) = match self.assistant {
                AssistantStatus::Approved => (
                    "Approval saved on this device. Restart your assistant after adding Crimson.",
                    GREEN,
                    "Connect again",
                ),
                AssistantStatus::Failed(message) => (message, RED, "Try again"),
                _ => (
                    "For read-only access, choose usage and profile viewing only.",
                    SUB,
                    "Connect assistant",
                ),
            };
            fit(ui, box_at(text_x, 239., body, 28.), hint, 13., true, color);
            if button(
                ui,
                action,
                "assistant-connect",
                call,
                Some(Icon::Arrow),
                if approved {
                    Kind::Normal
                } else {
                    Kind::Primary
                },
            ) {
                self.send(Action::ConnectAssistant);
            }
        }
        label(
            ui,
            x,
            398.,
            "2. Add Crimson to your assistant",
            19.,
            true,
            INK,
        );
        paragraph(
            ui,
            pos2(x, 420.),
            width,
            "Paste the configuration into your assistant’s MCP settings. It contains the local program path and the MCP command. No keys or passwords are included.",
            14.,
            SUB,
        );
        if button(
            ui,
            box_at(x, 478., 227., 40.),
            "copy-mcp",
            "Copy MCP configuration",
            Some(Icon::Copy),
            Kind::Normal,
        ) {
            self.send(Action::CopyMcpConfig);
        }
        line(ui, x, 545., right, 545., LINE);
        icon(ui, Icon::Link, pos2(x + 10., 574.), 18., SUB);
        paragraph(
            ui,
            pos2(x + 30., 564.),
            width - 30.,
            "Your assistant may send returned profile names and settings to its provider. You can revoke assistant access separately in Access & apps on the website.",
            13.,
            SUB,
        );
    }

    fn welcome(&mut self, ui: &mut Ui, w: f32, h: f32) {
        let pad = (w * 0.022).clamp(18., 32.);
        let frame = Rect::from_center_size(
            pos2(w * 0.5, h * 0.5),
            vec2((w - 2. * pad).min(1340.), (h - 2. * pad).min(850.)),
        );
        let panel = box_at(
            frame.left(),
            frame.top(),
            frame.width() * 0.49,
            frame.height(),
        );
        self.art.draw_arrival(ui, panel);
        let brand = panel.left() + pad;
        let top = panel.top() + pad + 14.;
        self.art.draw(ui, "camellia", brand, top - 16., 32.);
        label(ui, brand + 40., top, "Crimson", 23., true, INK);
        label(ui, brand + 135., top + 1., "Manager", 21., false, INK);
        let space = frame.right() - panel.right();
        let width = (space - 52.).min(385.);
        let x = panel.right() + (space - width) * 0.5;
        let center_y = frame.center().y;
        if let Some(stage) = self.setup_step {
            self.setup_progress(ui, stage, x, center_y, width);
        } else if let Some(code) = &self.pairing {
            let y = center_y - 145.;
            label(ui, x, y, "Approve this device", 32., true, INK);
            paragraph(
                ui,
                pos2(x, y + 34.),
                width,
                "Compare this code with the one on the Crimson website. Approve only if they match.",
                15.,
                SUB,
            );
            let card = box_at(x, y + 102., width, 75.);
            tile(ui, card, PANEL, LINE, 13);
            center(ui, card, code, 30., true, INK);
            label(
                ui,
                x,
                y + 201.,
                "Waiting for approval. Codes expire in five minutes.",
                13.,
                false,
                SUB,
            );
            let auto_open = std::mem::take(&mut self.open_pairing);
            if button(
                ui,
                box_at(x, y + 232., width - 109., 42.),
                "pair-link",
                "Open website again",
                Some(Icon::Arrow),
                Kind::Normal,
            ) || auto_open
            {
                ui.ctx()
                    .open_url(OpenUrl::new_tab(format!("{PAIR_URL}?pair={code}")));
            }
            if button(
                ui,
                box_at(x + width - 97., y + 232., 97., 42.),
                "cancel",
                "Cancel",
                None,
                Kind::Ghost,
            ) {
                self.send(Action::CancelPair);
            }
        } else {
            if button(
                ui,
                box_at(frame.right() - 112., frame.top() + 3., 112., 35.),
                "welcome-settings",
                "Settings",
                Some(Icon::Settings),
                Kind::Ghost,
            ) && !self.busy
            {
                self.tab = Tab::Settings;
            }
            let y = center_y - 129.;
            label(
                ui,
                x,
                y,
                "Welcome to Crimson",
                if width < 370. { 31. } else { 35. },
                true,
                INK,
            );
            paragraph(
                ui,
                pos2(x, y + 37.),
                width,
                "Sign in on the Crimson website to connect your account and manage profiles on this device.",
                16.,
                SUB,
            );
            let title = if self.busy {
                "Checking your connection…"
            } else {
                "Continue with Crimson"
            };
            if primary(ui, box_at(x, y + 115., width, 50.), title, !self.busy) {
                self.send(Action::Authenticate);
            }
            icon(ui, Icon::Shield, pos2(x + 10., y + 199.), 18., SUB);
            let note = if self.settings.auto_download {
                "Once you approve this device, Manager installs the SDK and verified browser if needed."
            } else {
                "Once you approve this device, Manager checks your plan. Downloads require your confirmation."
            };
            paragraph(ui, pos2(x + 28., y + 190.), width - 28., note, 13., SUB);
            if !self.busy
                && button(
                    ui,
                    box_at(x, y + 254., width, 37.),
                    "restore",
                    "Check existing connection",
                    None,
                    Kind::Ghost,
                )
            {
                self.send(self.refresh());
            }
        }
    }

    fn setup_progress(&mut self, ui: &mut Ui, stage: SetupStep, x: f32, middle: f32, width: f32) {
        let y = middle - 207.;
        let pending = self.setup_issue.clone();
        let issue = pending.as_deref();
        let title = if issue.is_some() {
            "Finish setup"
        } else {
            "Preparing Crimson"
        };
        label(ui, x, y, title, 31., true, INK);
        let plan = self
            .snapshot
            .as_ref()
            .and_then(|v| v["account"]["plan"].as_str());
        let caption = match plan {
            Some(plan) => format!("Connected to Crimson  ·  {plan}"),
            None => "Connected to Crimson".into(),
        };
        fit(
            ui,
            box_at(x, y + 29., width, 22.),
            &caption,
            14.,
            false,
            SUB,
        );
        for (i, (step, name)) in [
            (SetupStep::Subscription, "Subscription"),
            (SetupStep::Sdk, "Python SDK"),
            (SetupStep::Activation, "Device activation"),
            (SetupStep::Browser, "Verified browser"),
        ]
        .into_iter()
        .enumerate()
        {
            let done = (stage as usize) > i;
            let active = stage == step;
            let color = if done {
                GREEN
            } else if active {
                RED
            } else {
                SUB
            };
            let at = pos2(x + 14., y + 88. + i as f32 * 44.);
            if i < 3 {
                line(ui, at.x, at.y + 15., at.x, at.y + 29., LINE);
            }
            let circle = Rect::from_center_size(at, vec2(26., 26.));
            tile(
                ui,
                circle,
                if done {
                    MINT
                } else if active {
                    ROSE
                } else {
                    SOFT
                },
                CLEAR,
                13,
            );
            if done {
                icon(ui, Icon::Check, at, 16., color);
            } else {
                center(ui, circle, &(i + 1).to_string(), 12., true, color);
            }
            label(
                ui,
                x + 39.,
                at.y,
                name,
                15.,
                active,
                if active || done { INK } else { SUB },
            );
            let state = if done {
                "Ready"
            } else if active && issue.is_some() {
                "Action needed"
            } else if active {
                "In progress"
            } else {
                "Pending"
            };
            let state_rect = ui.painter().text(
                pos2(x + width, at.y),
                Align2::RIGHT_CENTER,
                state,
                font(12., true),
                color,
            );
            accessible_label(ui, state_rect, state);
        }
        line(ui, x, y + 251., x + width, y + 251., LINE);
        let Some(code) = issue else {
            let detail = match stage {
                SetupStep::Subscription => "Checking your plan and approved permissions…",
                SetupStep::Sdk => "Preparing your local Python environment…",
                SetupStep::Activation => "Authorizing this device with your account…",
                SetupStep::Browser => {
                    "Checking the signed browser release and installing any required files…"
                }
                SetupStep::Ready => "Opening your workspace…",
            };
            paragraph(ui, pos2(x, y + 274.), width, detail, 14., SUB);
            return;
        };
        let detail = match code {
            "active_license_required" => {
                "Choose or renew a plan on the Crimson website, then check your subscription again."
            }
            "permission_denied" => {
                "Setup needs permission to configure the SDK and activate this device. Review access on the website."
            }
            "sdk_install_required" => {
                "Automatic downloads are off. Install the SDK and verified browser for this device?"
            }
            "browser_install_required" => {
                "The signed browser is missing. Download it now for this device?"
            }
            _ => self
                .error
                .as_deref()
                .unwrap_or("Setup paused. Try again when ready."),
        };
        paragraph(ui, pos2(x, y + 266.), width, detail, 14., SUB);
        let row = y + 332.;
        let action = box_at(x, row, width - 128., 41.);
        let other = box_at(x + width - 118., row, 118., 41.);
        match code {
            "active_license_required" => {
                if button(
                    ui,
                    action,
                    "plans",
                    "View plans on Crimson",
                    Some(Icon::Arrow),
                    Kind::Primary,
                ) {
                    ui.ctx().open_url(OpenUrl::new_tab(BILLING_URL));
                    self.check_plan = true;
                }
                if button(ui, other, "check-plan", "Check again", None, Kind::Normal) {
                    self.send(self.refresh());
                }
            }
            "permission_denied" => {
                if button(
                    ui,
                    action,
                    "permissions",
                    "Review access",
                    Some(Icon::Arrow),
                    Kind::Primary,
                ) {
                    ui.ctx().open_url(OpenUrl::new_tab(PAIR_URL));
                }
                if self
                    .snapshot
                    .as_ref()
                    .and_then(|view| view["sessions"].as_array())
                    .is_some_and(|ids| !ids.is_empty())
                {
                    if button(
                        ui,
                        other,
                        "view-running",
                        "View running",
                        None,
                        Kind::Normal,
                    ) {
                        self.setup_step = None;
                        self.select(Tab::Running);
                    }
                } else if button(ui, other, "reconnect", "Sign out", None, Kind::Normal) {
                    self.send(Action::Forget);
                }
            }
            "invalid_python_path"
            | "invalid_sdk_path"
            | "python_311_with_venv_required"
            | "sdk_interpreter_unavailable"
            | "sdk_environment_invalid"
            | "sdk_update_required" => {
                self.python_input(ui, x, row, width);
            }
            _ => {
                let manual = matches!(code, "sdk_install_required" | "browser_install_required");
                if primary(
                    ui,
                    box_at(x, row, width, 43.),
                    if manual {
                        "Download and verify"
                    } else {
                        "Try again"
                    },
                    !self.busy,
                ) {
                    self.send(self.setup_action(if manual {
                        SetupRequest::Download
                    } else {
                        SetupRequest::Automatic
                    }));
                }
            }
        }
        if button(
            ui,
            box_at(x, row + 56., width, 36.),
            "later",
            "Open profiles for now",
            None,
            Kind::Ghost,
        ) && !self.busy
        {
            self.setup_step = None;
            self.error = None;
            self.tab = Tab::Profiles;
        }
    }
}

fn preference(ui: &Ui, x: f32, y: f32, width: f32, title: &str, note: &str, value: &mut bool) {
    label(ui, x + 19., y - 10., title, 14., true, INK);
    fit(
        ui,
        box_at(x + 19., y + 1., width - 102., 19.),
        note,
        13.,
        false,
        SUB,
    );
    switch(
        ui,
        box_at(x + width - 60., y - 11., 40., 22.),
        title,
        title,
        value,
    );
}
fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn locale_name(p: &Value) -> &str {
    if s(&p["locale"]).is_empty() {
        "Auto"
    } else {
        s(&p["locale"])
    }
}
impl Editor {
    fn edit(profile: &Value) -> Self {
        Self {
            id: Some(s(&profile["id"]).into()),
            name: s(&profile["name"]).into(),
            avatar: s(&profile["avatar"]).into(),
            locale: s(&profile["locale"]).into(),
            headless: profile["headless"] == true,
        }
    }
}
