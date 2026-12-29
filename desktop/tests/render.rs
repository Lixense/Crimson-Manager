//! Exercise the actual desktop widgets without opening a window. Use only example names.
use crimson_desktop::view::{Action, AssistantStatus, SetupStep, Tab, Workspace};
use egui::{Context, RawInput, Rect, pos2, vec2};
use egui_software_backend::{BufferMutRef, ColorFieldOrder, EguiSoftwareRender};
use serde_json::{Value, json};

fn sample() -> Value {
    let profiles:Vec<_>=[
        ("Storefront QA","fox","en-US",false),("Checkout flow","penguin","fr-FR",true),
        ("Support portal","cat","en-GB",true),("Product catalog","frog","",true),
        ("Search preview","owl","de-DE",false),("Mobile layout","robot","en-US",true),
        ("Inventory sync","octopus","it-IT",true),("Account recovery","rabbit","",false),
        ("Orders · Staging","ghost","es-ES",false),("Accessibility","wolf","",false),
        ("Demo workspace","hood","en-CA",false),("Returns","skull","",true)]
        .into_iter().enumerate().map(|(i,(name,avatar,locale,headless))|
            json!({"id":i.to_string(),"name":name,"avatar":avatar,"locale":locale,"headless":headless})).collect();
    json!({"account":{"plan":"Solo","avatar":"wolf","state":"active"},"active":true,"configured":true,
        "profiles":profiles,"count":profiles.len(),"sessions":["0","2"],
        "usage":{"browsers":2,"contexts":3,"max_browsers":3,"max_contexts":6,"starts":4,"max_starts":9,"starts_reset_at":1800000000,"starts_window_seconds":900},"scopes":crimson_manager::connection::MANAGER_SCOPES})
}

fn render(w: usize, h: usize, name: &str, paired: bool) {
    render_scaled(w, h, name, paired, 1.0);
}

fn render_scaled(w: usize, h: usize, name: &str, paired: bool, scale: f32) {
    render_scene(w, h, name, scale, |workspace| {
        if paired {
            workspace.update(sample());
        }
    });
}

fn render_scene(w: usize, h: usize, name: &str, scale: f32, prepare: impl FnOnce(&mut Workspace)) {
    let ctx = Context::default();
    let mut workspace = Workspace::new(&ctx);
    prepare(&mut workspace);
    let mut backend = EguiSoftwareRender::new(ColorFieldOrder::Rgba);
    let mut pixels = vec![[255; 4]; w * h];
    let mut painter = crimson_desktop::CpuPainter::default();
    let mut native = vec![0u32; w * h];
    for _ in 0..3 {
        let mut raw = RawInput {
            screen_rect: Some(Rect::from_min_size(
                pos2(0., 0.),
                vec2(w as f32 / scale, h as f32 / scale),
            )),
            ..Default::default()
        };
        raw.viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(scale);
        let mut frame = ctx.run_ui(raw, |ui| {
            assert!(workspace.ui(ui).is_none());
        });
        assert_eq!(frame.pixels_per_point, scale);
        let jobs = ctx.tessellate(frame.shapes, frame.pixels_per_point);
        backend.render(
            &mut BufferMutRef::new(&mut pixels, w, h),
            &jobs,
            &frame.textures_delta,
            frame.pixels_per_point,
        );
        painter.paint(&mut native, w, h, &jobs, &frame.textures_delta, scale);
        frame.textures_delta.clear();
    }
    let mismatches = pixels
        .iter()
        .zip(native)
        .filter(|(p, n)| *n != u32::from_le_bytes([p[2], p[1], p[0], 0]))
        .count();
    assert_eq!(mismatches, 0, "Native pixels differ for {name}");
    assert!(pixels.iter().filter(|p| p[0] < 140).count() > 1200);
    assert!(pixels.iter().filter(|p| p[0] > 180 && p[1] < 60).count() > 500);
    if scale == 1.0
        && let Some(dir) = std::env::var_os("CRIMSON_PREVIEW_DIR")
    {
        let target = std::path::PathBuf::from(dir).join(format!("{name}.png"));
        let mut encoder =
            png::Encoder::new(std::fs::File::create(target).unwrap(), w as u32, h as u32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(pixels.as_flattened())
            .unwrap();
    }
}

fn step(
    ctx: &Context,
    app: &mut Workspace,
    events: Vec<egui::Event>,
) -> Option<crimson_desktop::view::Action> {
    frame(ctx, app, events).0
}

fn frame(
    ctx: &Context,
    app: &mut Workspace,
    events: Vec<egui::Event>,
) -> (Option<Action>, egui::FullOutput) {
    let mut action = None;
    let mut frame = ctx.run_ui(
        RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(1256., 782.))),
            events,
            ..Default::default()
        },
        |ui| {
            let result = app.ui(ui);
            if result.is_some() {
                action = result;
            }
        },
    );
    frame.textures_delta.clear();
    (action, frame)
}
fn click(
    ctx: &Context,
    app: &mut Workspace,
    x: f32,
    y: f32,
) -> Option<crimson_desktop::view::Action> {
    click_frame(ctx, app, x, y).0
}

fn click_frame(
    ctx: &Context,
    app: &mut Workspace,
    x: f32,
    y: f32,
) -> (Option<Action>, egui::FullOutput) {
    use egui::{Event, Modifiers, PointerButton};
    let p = pos2(x, y);
    step(ctx, app, vec![Event::PointerMoved(p)]);
    let press = |pressed| Event::PointerButton {
        pos: p,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    step(ctx, app, vec![press(true)]);
    frame(ctx, app, vec![press(false)])
}

// Offscreen tests inspect commands without ever forwarding them to a system browser.
fn links(output: &egui::FullOutput) -> Vec<&str> {
    output
        .platform_output
        .commands
        .iter()
        .filter_map(|command| match command {
            egui::OutputCommand::OpenUrl(url) => Some(url.url.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn pointer_actions_target_the_visible_profile() {
    use crimson_desktop::view::Action;
    let ctx = Context::default();
    let mut app = Workspace::new(&ctx);
    app.update(sample());
    for _ in 0..2 {
        step(&ctx, &mut app, vec![]);
    }
    let Some(Action::Call("session_stop", a)) = click(&ctx, &mut app, 934., 234.) else {
        panic!("stop action")
    };
    assert_eq!(a["id"], "0");
    let Some(Action::Call("session_start", b)) = click(&ctx, &mut app, 934., 292.) else {
        panic!("start action")
    };
    assert_eq!(b["id"], "1");
    click(&ctx, &mut app, 1170., 43.);
    click(&ctx, &mut app, 1070., 198.);
    step(
        &ctx,
        &mut app,
        vec![egui::Event::Text("Review profile".to_string())],
    );
    click(&ctx, &mut app, 1004., 326.);
    let Some(Action::Call("profile_create", arg)) = click(&ctx, &mut app, 1105., 536.) else {
        panic!("profile form")
    };
    assert_eq!(arg["name"], "Review profile");
    assert_eq!(arg["avatar"], "fox");
    assert_eq!(arg["headless"], true);
}

#[test]
fn desktop_views() {
    render(1256, 782, "manager-preview", true);
    render(880, 656, "manager-compact", true);
    render(925, 640, "manager-connect", false);
}

#[test]
fn onboarding_and_settings_views() {
    render(1256, 782, "manager-welcome", false);
    render_scene(840, 630, "manager-approval", 1., |view| {
        view.pairing = Some("DEMO-CODE".into());
    });
    render_scene(1256, 782, "manager-setup", 1., |view| {
        view.update(sample());
        view.setup_step = Some(SetupStep::Browser);
    });
    render_scene(840, 630, "manager-inactive", 1., |view| {
        view.update(json!({"active":false}));
        view.begin_setup();
        view.setup_issue = Some("active_license_required".into());
    });
    render_scene(1256, 782, "manager-empty", 1., |view| {
        view.update(json!({"profiles":[],"count":0,"scopes":["profiles.read","profiles.write"]}));
    });
    for (tab, name) in [
        (Tab::Settings, "manager-settings"),
        (Tab::Account, "manager-account"),
        (Tab::Assistant, "manager-assistant"),
        (Tab::Browser, "manager-sdk"),
    ] {
        render_scene(1040, 630, name, 1., |view| {
            view.update(sample());
            view.setup_complete(
                json!({"python_sdk":"0.2.0.dev3", "latest_public_release":"159.0.8154.112-alpha.5",
                "browser":{"installed":true,"browser_version":"159.0.8154.112-alpha.5"}}),
            );
            view.select(tab);
        });
    }
    render_scene(840, 630, "manager-assistant-approval", 1., |view| {
        view.update(sample());
        view.select(Tab::Assistant);
        view.assistant = AssistantStatus::Waiting {
            code: "DEMO-CODE".into(),
            open: false,
        };
    });
}

#[test]
fn only_user_initiated_pairing_and_billing_offer_website_commands() {
    let ctx = Context::default();
    let mut app = Workspace::new(&ctx);
    assert!(links(&frame(&ctx, &mut app, vec![]).1).is_empty());
    let (action, first) = click_frame(&ctx, &mut app, 928., 404.);
    assert!(matches!(action, Some(Action::Authenticate)));
    assert!(links(&first).is_empty());
    app.pairing = Some("DEMO-CODE".into());
    app.open_pairing = true;
    let (_, approval) = frame(&ctx, &mut app, vec![]);
    assert_eq!(
        links(&approval),
        ["https://www.crimsonbrowser.com/dashboard#access?pair=DEMO-CODE"]
    );
    assert!(links(&frame(&ctx, &mut app, vec![]).1).is_empty());
    let (_, reopen) = click_frame(&ctx, &mut app, 849., 500.);
    assert_eq!(links(&reopen), links(&approval));
    assert!(links(&frame(&ctx, &mut app, vec![]).1).is_empty());
    assert!(matches!(
        click(&ctx, &mut app, 1066., 500.),
        Some(Action::CancelPair)
    ));
    app.update(json!({"active":false}));
    app.begin_setup();
    app.setup_issue = Some("active_license_required".into());
    assert!(links(&frame(&ctx, &mut app, vec![]).1).is_empty());
    let (action, plans) = click_frame(&ctx, &mut app, 858., 536.);
    assert!(action.is_none());
    assert_eq!(
        links(&plans),
        ["https://www.crimsonbrowser.com/dashboard#billing"]
    );
    assert!(app.check_plan);
}

#[test]
fn permission_recovery_does_not_sign_out_over_running_sessions() {
    let ctx = Context::default();
    ctx.enable_accesskit();
    let mut app = Workspace::new(&ctx);
    let mut data = sample();
    data["scopes"] = json!(["profiles.read", "sessions.read"]);
    app.update(data);
    app.begin_setup();
    app.setup_issue = Some("permission_denied".into());
    step(&ctx, &mut app, vec![]);
    let (action, access) = click_frame(&ctx, &mut app, 851., 536.);
    assert!(action.is_none());
    assert_eq!(
        links(&access),
        ["https://www.crimsonbrowser.com/dashboard#access"]
    );
    assert!(click(&ctx, &mut app, 1066., 536.).is_none());
    assert!(app.setup_step.is_none());
    assert!(
        accessible_nodes(&ctx, &mut app)
            .iter()
            .any(|node| node.value() == Some("Running"))
    );
}

#[test]
fn settings_are_available_before_pairing_and_manual_download_is_one_time() {
    let ctx = Context::default();
    let mut app = Workspace::new(&ctx);
    step(&ctx, &mut app, vec![]);
    click(&ctx, &mut app, 1164., 46.);
    assert!(!app.settings.sounds);
    let Some(Action::SaveSettings(changed)) = click(&ctx, &mut app, 692., 324.) else {
        panic!("slider saves the selected volume")
    };
    assert!((0.7..=0.8).contains(&changed.volume));
    assert!(!changed.sounds);
    assert!(click(&ctx, &mut app, 895., 322.).is_none());
    assert_eq!(app.cue.take(), Some("preview"));
    for y in [161., 219., 277., 433., 489., 545.] {
        let Some(Action::SaveSettings(snapshot)) = click(&ctx, &mut app, 928., y) else {
            panic!("settings change at {y}")
        };
        assert_eq!(snapshot, app.settings);
    }
    assert!(!app.settings.microinteractions && !app.settings.motion && app.settings.sounds);
    assert!(!app.settings.auto_download && !app.settings.auto_update && !app.settings.headless);
    app.update(sample());
    app.begin_setup();
    app.setup_issue = Some("sdk_install_required".into());
    step(&ctx, &mut app, vec![]);
    let Some(Action::Onboard(once, None)) = click(&ctx, &mut app, 900., 532.) else {
        panic!("explicit download")
    };
    assert!(once.auto_download && !once.auto_update);
    assert!(!app.settings.auto_download && !app.settings.auto_update);
    app.setup_complete(json!({"browser":{"installed":true}}));
    app.select(Tab::Browser);
    let Some(Action::Onboard(update, None)) = click(&ctx, &mut app, 320., 365.) else {
        panic!("explicit update")
    };
    assert!(update.auto_download && update.auto_update);
    assert!(!app.settings.auto_download && !app.settings.auto_update);
}

#[test]
fn read_only_accounts_are_not_prompted_to_create_a_profile() {
    let ctx = Context::default();
    ctx.enable_accesskit();
    let mut app = Workspace::new(&ctx);
    app.update(json!({"profiles":[], "scopes":["profiles.read"]}));
    let nodes = accessible_nodes(&ctx, &mut app);
    assert!(
        nodes
            .iter()
            .any(|node| node.value() == Some("No profiles yet"))
    );
    assert!(
        !nodes
            .iter()
            .any(|node| node.label() == Some("Create profile"))
    );
}

#[test]
fn successful_setup_notification_clears_without_more_user_input() {
    let ctx = Context::default();
    let mut app = Workspace::new(&ctx);
    app.update(sample());
    app.setup_complete(json!({}));
    for time in [1., 8., 15., 22.] {
        if time == 15. {
            app.error = Some("Setup failed.".into());
        }
        let mut output = ctx.run_ui(
            RawInput {
                time: Some(time),
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(1256., 782.))),
                ..Default::default()
            },
            |ui| {
                app.ui(ui);
            },
        );
        output.textures_delta.clear();
        assert_eq!(app.message.is_empty(), time >= 8.);
        assert_eq!(app.error.is_some(), time >= 15.);
    }
}

#[test]
fn profile_defaults_do_not_rewrite_existing_profiles() {
    let ctx = Context::default();
    ctx.enable_accesskit();
    let mut app = Workspace::new(&ctx);
    app.settings.headless = false;
    app.update(sample());
    step(&ctx, &mut app, vec![]);
    click(&ctx, &mut app, 1170., 43.);
    let nodes = accessible_nodes(&ctx, &mut app);
    assert!(nodes.iter().any(|node| node.role() == egui::Role::Switch
        && node.toggled() == Some(egui::accesskit::Toggled::False)));
    assert_eq!(
        app.snapshot.as_ref().unwrap()["profiles"][1]["headless"],
        true
    );
}

#[test]
fn hover_effects_settle_without_idle_frame_requests() {
    let ctx = Context::default();
    let mut app = Workspace::new(&ctx);
    app.update(sample());
    step(&ctx, &mut app, vec![]);
    step(
        &ctx,
        &mut app,
        vec![egui::Event::PointerMoved(pos2(1154., 42.))],
    );
    for _ in 0..24 {
        step(&ctx, &mut app, vec![]);
    }
    let output = frame(&ctx, &mut app, vec![]).1;
    assert!(
        output.viewport_output[&egui::ViewportId::ROOT].repaint_delay
            > std::time::Duration::from_secs(1)
    );
}
#[test]
fn native_pixels_match_at_high_dpi() {
    render_scaled(1620, 1080, "scaled", true, 1.5);
    render_scaled(2688, 1650, "large", true, 2.0);
}

#[test]
fn keyboard_search_accepts_clipboard_input() {
    use egui::{Event, Key, Modifiers};
    let ctx = Context::default();
    let mut app = Workspace::new(&ctx);
    app.update(sample());
    step(&ctx, &mut app, vec![]);
    let press = |key, modifiers| Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    };
    step(&ctx, &mut app, vec![press(Key::K, Modifiers::COMMAND)]);
    step(&ctx, &mut app, vec![Event::Paste("Storefront QA".into())]);
    let action = step(&ctx, &mut app, vec![press(Key::Enter, Modifiers::NONE)]);
    assert!(matches!(
        action,
        Some(crimson_desktop::view::Action::Refresh(query, 0)) if query == "Storefront QA"
    ));
    assert_eq!(app.query, "");
    app.query = "Storefront QA".into();
    app.busy = true;
    assert!(click(&ctx, &mut app, 585., 123.).is_none());
    app.busy = false;
    let clear = click(&ctx, &mut app, 585., 123.);
    assert!(
        matches!(clear, Some(crimson_desktop::view::Action::Refresh(query, 0)) if query.is_empty())
    );
    assert_eq!(app.query, "Storefront QA");
}

#[test]
fn page_numbers_stay_with_visible_rows_until_refresh_succeeds() {
    let ctx = Context::default();
    let mut app = Workspace::new(&ctx);
    let mut data = sample();
    data["count"] = json!(250);
    app.update(data);
    step(&ctx, &mut app, vec![]);
    let action = click(&ctx, &mut app, 940., 755.);
    assert!(matches!(
        action,
        Some(crimson_desktop::view::Action::Refresh(_, 100))
    ));
    assert_eq!(app.offset, 0);
    app.busy = true;
    assert!(click(&ctx, &mut app, 940., 755.).is_none());
    assert_eq!(app.offset, 0);
}

#[test]
fn first_run_offers_website_approval_and_keeps_terminal_commands_out_of_setup() {
    let ctx = Context::default();
    ctx.enable_accesskit();
    let mut app = Workspace::new(&ctx);
    let welcome = accessible_nodes(&ctx, &mut app);
    assert!(
        welcome
            .iter()
            .any(|node| node.label() == Some("Continue with Crimson"))
    );
    app.update(json!({"scopes":["sdk.write"],"configured":true}));
    step(&ctx, &mut app, vec![]);
    click(&ctx, &mut app, 90., 220.);
    let browser = accessible_nodes(&ctx, &mut app);
    assert!(
        !browser
            .iter()
            .any(|node| node.label() == Some("Copy login command"))
    );
    assert!(
        browser
            .iter()
            .any(|node| node.label() == Some("Advanced setup"))
    );
}

fn accessible_nodes(ctx: &Context, app: &mut Workspace) -> Vec<egui::accesskit::Node> {
    let mut output = ctx.run_ui(
        RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(1256., 782.))),
            ..Default::default()
        },
        |ui| {
            app.ui(ui);
        },
    );
    output.textures_delta.clear();
    output
        .platform_output
        .accesskit_update
        .unwrap()
        .nodes
        .into_iter()
        .map(|(_, node)| node)
        .collect()
}

#[test]
fn accessibility_exposes_pairing_code_and_action_names() {
    let ctx = Context::default();
    ctx.enable_accesskit();
    let mut app = Workspace::new(&ctx);
    app.pairing = Some("DEMO-CODE".into());
    let welcome = accessible_nodes(&ctx, &mut app);
    assert!(welcome.iter().any(|node| node.value() == Some("DEMO-CODE")));
    let mut data = sample();
    data["count"] = json!(250);
    app.update(data);
    let profiles = accessible_nodes(&ctx, &mut app);
    let buttons: Vec<_> = profiles
        .iter()
        .filter(|node| node.role() == egui::Role::Button)
        .map(|node| node.label().unwrap_or_default())
        .collect();
    assert!(!buttons.contains(&""));
    assert!(buttons.contains(&"Next page"));
    assert!(buttons.contains(&"Stop Storefront QA"));
    assert!(buttons.contains(&"Start Checkout flow"));
}

#[test]
fn accessibility_exposes_editor_fields_and_toggle_state() {
    let ctx = Context::default();
    ctx.enable_accesskit();
    let mut app = Workspace::new(&ctx);
    app.update(sample());
    step(&ctx, &mut app, vec![]);
    click(&ctx, &mut app, 1170., 43.);
    let editor = accessible_nodes(&ctx, &mut app);
    for title in ["Profile name", "Locale", "Search profiles"] {
        assert!(editor.iter().any(|node| node.label() == Some(title)));
    }
    let toggle = editor
        .iter()
        .find(|node| node.role() == egui::Role::Switch)
        .unwrap();
    assert_eq!(toggle.label(), Some("Headless browser"));
    assert_eq!(toggle.toggled(), Some(egui::accesskit::Toggled::True));
    click(&ctx, &mut app, 1004., 326.);
    click(&ctx, &mut app, 1210., 459.);
    let updated = accessible_nodes(&ctx, &mut app);
    assert!(updated.iter().any(|node| node.role() == egui::Role::Switch
        && node.toggled() == Some(egui::accesskit::Toggled::False)));
    assert!(
        updated
            .iter()
            .any(|node| node.role() == egui::Role::RadioButton
                && node.label() == Some("fox")
                && node.toggled() == Some(egui::accesskit::Toggled::True))
    );
}

#[test]
fn accessibility_exposes_granted_and_denied_permissions() {
    let ctx = Context::default();
    ctx.enable_accesskit();
    let mut app = Workspace::new(&ctx);
    app.update(json!({"scopes":["profiles.read"]}));
    step(&ctx, &mut app, vec![]);
    click(&ctx, &mut app, 90., 263.);
    let access = accessible_nodes(&ctx, &mut app);
    for value in [
        "View local profiles, granted",
        "Edit local profiles, not granted",
    ] {
        assert!(access.iter().any(|node| node.value() == Some(value)));
    }
}
