use egui::*;
use std::collections::BTreeMap;

pub const WHITE: Color32 = Color32::WHITE;
pub const PANEL: Color32 = Color32::from_rgb(249, 249, 250);
pub const LINE: Color32 = Color32::from_rgb(231, 231, 234);
pub const EDGE: Color32 = Color32::from_rgb(218, 219, 224);
pub const INK: Color32 = Color32::from_rgb(25, 24, 30);
pub const SUB: Color32 = Color32::from_rgb(100, 100, 112);
pub const GRAY: Color32 = Color32::from_rgb(137, 138, 149);
pub const ROSE: Color32 = Color32::from_rgb(255, 240, 244);
pub const RED: Color32 = Color32::from_rgb(220, 0, 52);
pub const GREEN: Color32 = Color32::from_rgb(3, 129, 96);
pub const SOFT: Color32 = Color32::from_rgb(240, 240, 243);
pub const CLEAR: Color32 = Color32::TRANSPARENT;

pub fn box_at(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w.max(1.), h.max(1.)))
}

fn strong() -> FontFamily {
    FontFamily::Name("Geist Semibold".into())
}
pub fn font(size: f32, bold: bool) -> FontId {
    FontId::new(
        size,
        if bold {
            strong()
        } else {
            FontFamily::Proportional
        },
    )
}
pub fn setup(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "Geist".into(),
        FontData::from_static(include_bytes!("../../assets/fonts/Geist-450.ttf")).into(),
    );
    fonts.font_data.insert(
        "Geist Semibold".into(),
        FontData::from_static(include_bytes!("../../assets/fonts/Geist-620.ttf")).into(),
    );
    let mut family = fonts.families[&FontFamily::Proportional].clone();
    family.insert(0, "Geist".into());
    fonts
        .families
        .insert(FontFamily::Proportional, family.clone());
    family.insert(0, "Geist Semibold".into());
    fonts.families.insert(strong(), family);
    ctx.set_fonts(fonts);
    ctx.set_theme(Theme::Light);
    ctx.all_styles_mut(|style| {
        style.visuals.panel_fill = WHITE;
        style.visuals.override_text_color = Some(INK);
        style.visuals.selection.bg_fill = ROSE;
        style.visuals.selection.stroke = Stroke::new(1.0, RED);
        style.visuals.text_cursor.stroke = Stroke::new(1.5, RED);
        style.animation_time = 0.09;
    });
}

pub const BLUSH: Color32 = Color32::from_rgb(255, 225, 232);
pub const MINT: Color32 = Color32::from_rgb(230, 248, 241);

pub fn apply_feedback(ui: &mut Ui, micro: bool, motion: bool) {
    ui.style_mut().animation_time = if motion { 0.15 } else { 0. };
    ui.data_mut(|data| data.insert_temp(Id::unique("microinteractions"), micro));
}

pub fn transition(ui: &Ui, id: Id, on: bool) -> f32 {
    let duration = ui.style().animation_time;
    if duration == 0. {
        if on { 1. } else { 0. }
    } else {
        ui.ctx().animate_bool_with_time(id, on, duration)
    }
}

fn micro(ui: &Ui) -> bool {
    ui.data(|data| {
        data.get_temp(Id::unique("microinteractions"))
            .unwrap_or(true)
    })
}

pub fn hover(ui: &Ui, resp: &Response) -> f32 {
    if micro(ui) {
        transition(ui, resp.id.with("over"), resp.hovered())
    } else if resp.hovered() {
        1.
    } else {
        0.
    }
}

pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let a = a.to_array();
    let b = b.to_array();
    let c: [u8; 4] = std::array::from_fn(|i| lerp((a[i] as f32)..=(b[i] as f32), t).round() as u8);
    Color32::from_rgba_premultiplied(c[0], c[1], c[2], c[3])
}

pub struct Art {
    icons: BTreeMap<&'static str, TextureHandle>,
    arrival: Option<TextureHandle>,
    empty: Option<TextureHandle>,
    backdrop: Option<TextureHandle>,
}

impl Art {
    pub fn new(ctx: &egui::Context) -> Self {
        let mut icons = BTreeMap::new();
        let logo: &'static [u8] = include_bytes!(concat!(env!("OUT_DIR"), "/camellia.rgba"));
        for &(id, pixels) in crate::AVATAR_PIXELS
            .iter()
            .chain(std::iter::once(&("camellia", logo)))
        {
            let img = ColorImage::from_rgba_premultiplied([96, 96], pixels);
            icons.insert(id, ctx.load_texture(id, img, TextureOptions::LINEAR));
        }
        Self {
            icons,
            arrival: None,
            empty: None,
            backdrop: None,
        }
    }

    pub fn draw(&self, ui: &Ui, id: &str, x: f32, y: f32, size: f32) {
        if let Some(tex) = self.icons.get(id) {
            ui.painter().image(
                tex.id(),
                box_at(x, y, size, size),
                box_at(0., 0., 1., 1.),
                WHITE,
            );
        }
    }

    // Keep the illustration out of the profile manager's retained texture cache.
    pub fn dismiss_arrival(&mut self) {
        self.arrival = None;
        self.backdrop = None;
    }

    pub fn empty_profiles(&mut self, ui: &Ui, center: Pos2) {
        let tex = self.empty.get_or_insert_with(|| {
            let img = ColorImage::from_rgba_premultiplied(
                [crate::EMPTY_WIDTH, crate::EMPTY_HEIGHT],
                crate::EMPTY_PIXELS,
            );
            ui.ctx().load_texture("empty", img, TextureOptions::LINEAR)
        });
        let size = vec2(
            222.,
            222. * crate::EMPTY_HEIGHT as f32 / crate::EMPTY_WIDTH as f32,
        );
        ui.painter().image(
            tex.id(),
            Rect::from_center_size(center, size),
            box_at(0., 0., 1., 1.),
            WHITE,
        );
    }

    pub fn dismiss_empty(&mut self) {
        self.empty = None;
    }

    pub fn draw_arrival(&mut self, ui: &Ui, panel: Rect) {
        let backdrop = self.backdrop.get_or_insert_with(|| {
            let mut pixels = Vec::with_capacity(128 * 128);
            for row in 0..128 {
                for col in 0..128 {
                    let x = col as f32 / 127.;
                    let y = row as f32 / 127.;
                    let light = ((x - 0.18).powi(2) + (y - 0.12).powi(2)).sqrt().min(1.);
                    let top = mix(
                        Color32::from_rgb(255, 248, 250),
                        Color32::from_rgb(255, 201, 212),
                        light,
                    );
                    let bottom = mix(
                        Color32::from_rgb(210, 8, 53),
                        Color32::from_rgb(255, 104, 137),
                        x,
                    );
                    pixels.push(mix(top, bottom, y.powf(1.6)));
                }
            }
            ui.ctx().load_texture(
                "arrival-sky",
                ColorImage::new([128, 128], pixels),
                TextureOptions::LINEAR,
            )
        });
        let uv = box_at(0., 0., 1., 1.);
        ui.painter()
            .add(egui::epaint::RectShape::filled(panel, 24, WHITE).with_texture(backdrop.id(), uv));
        let arrival = self.arrival.get_or_insert_with(|| {
            let img = ColorImage::from_rgba_premultiplied(
                [crate::ARRIVAL_WIDTH, crate::ARRIVAL_HEIGHT],
                crate::ARRIVAL_PIXELS,
            );
            ui.ctx()
                .load_texture("arrival", img, TextureOptions::LINEAR)
        });
        let ratio = crate::ARRIVAL_HEIGHT as f32 / crate::ARRIVAL_WIDTH as f32;
        let width = panel.width().min(panel.height() / ratio);
        let art = Rect::from_center_size(panel.center(), vec2(width, width * ratio));
        ui.painter().image(arrival.id(), art, uv, WHITE);
    }
}
// A painter draws glyphs without creating a node for the screen reader.
pub fn accessible_label(ui: &Ui, rect: Rect, text: &str) {
    if !text.is_empty() && ui.is_rect_visible(rect) {
        let id = ui.make_persistent_id(("text", rect.left().to_bits(), rect.top().to_bits()));
        ui.interact(rect, id, Sense::hover())
            .widget_info(|| WidgetInfo::labeled(Role::Label, ui.is_enabled(), text));
    }
}
pub fn label(ui: &Ui, x: f32, y: f32, text: &str, size: f32, bold: bool, color: Color32) -> Rect {
    let rect = ui.painter().text(
        pos2(x, y),
        Align2::LEFT_CENTER,
        text,
        font(size, bold),
        color,
    );
    accessible_label(ui, rect, text);
    rect
}
pub fn center(ui: &Ui, rect: Rect, text: &str, size: f32, bold: bool, color: Color32) {
    accessible_label(ui, rect, text);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        font(size, bold),
        color,
    );
}
pub fn fit(ui: &Ui, rect: Rect, text: &str, size: f32, bold: bool, color: Color32) {
    accessible_label(ui, rect, text);
    let mut job =
        egui::text::LayoutJob::simple_singleline(text.to_owned(), font(size, bold), color);
    job.wrap.max_width = rect.width();
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(
        pos2(rect.left(), rect.center().y - galley.size().y * 0.5),
        galley,
        color,
    );
}
pub fn paragraph(ui: &Ui, at: Pos2, width: f32, text: &str, size: f32, color: Color32) {
    let galley = ui
        .painter()
        .layout(text.to_owned(), font(size, false), color, width);
    accessible_label(ui, Rect::from_min_size(at, galley.size()), text);
    ui.painter().galley(at, galley, color);
}
pub fn line(ui: &Ui, x: f32, y: f32, right: f32, bottom: f32, color: Color32) {
    ui.painter()
        .line_segment([pos2(x, y), pos2(right, bottom)], Stroke::new(1., color));
}
pub fn tile(ui: &Ui, rect: Rect, fill: Color32, edge: Color32, r: u8) {
    ui.painter()
        .rect(rect, r, fill, Stroke::new(1., edge), StrokeKind::Inside);
}

#[derive(Copy, Clone)]
pub enum Icon {
    Profiles,
    Running,
    Box,
    Link,
    Search,
    Plus,
    Chevron,
    Left,
    Play,
    Stop,
    Reset,
    X,
    Check,
    Arrow,
    Copy,
    Edit,
    Download,
    Settings,
    Shield,
    Speaker,
    Forward,
    Display,
    Down,
    Billing,
}

pub fn icon(ui: &Ui, kind: Icon, c: Pos2, size: f32, color: Color32) {
    let p = ui.painter();
    let k = size / 20.;
    let pt = |x: f32, y: f32| c + vec2((x - 10.) * k, (y - 10.) * k);
    let stroke = Stroke::new((size / 12.).max(1.3), color);
    let path = |pts: &[(f32, f32)]| {
        p.add(Shape::line(
            pts.iter().map(|&(x, y)| pt(x, y)).collect(),
            stroke,
        ));
    };
    let rect = |x, y, w: f32, h: f32, r| {
        p.rect_stroke(
            Rect::from_min_size(pt(x, y), vec2(w * k, h * k)),
            r,
            stroke,
            StrokeKind::Middle,
        );
    };
    match kind {
        Icon::Profiles => {
            rect(2., 2., 16., 16., 3);
            path(&[(7., 2.), (7., 18.)]);
            path(&[(10., 7.), (15., 7.)]);
            path(&[(10., 11.), (13., 11.)]);
        }
        Icon::Running => {
            p.circle_stroke(c, k * 8.1, stroke);
            path(&[(7.7, 6.5), (13.3, 10.), (7.7, 13.5), (7.7, 6.5)]);
        }
        Icon::Box => {
            path(&[
                (10., 1.5),
                (17.5, 5.5),
                (17.5, 14.5),
                (10., 18.5),
                (2.5, 14.5),
                (2.5, 5.5),
                (10., 1.5),
            ]);
            path(&[(2.5, 5.5), (10., 9.5), (17.5, 5.5)]);
            path(&[(10., 9.5), (10., 18.5)]);
            path(&[(6.1, 3.4), (13.9, 7.4)]);
        }
        Icon::Link => {
            path(&[(8., 12.), (12., 8.)]);
            for dir in [1., -1.] {
                let points = [
                    (6., 9.),
                    (3.9, 11.1),
                    (2.8, 12.9),
                    (2.8, 14.7),
                    (3.7, 16.3),
                    (5.3, 17.2),
                    (7.1, 17.2),
                    (8.9, 16.1),
                    (11., 14.),
                ];
                path(&points.map(|(x, y)| (10. + dir * (x - 10.), 10. + dir * (y - 10.))));
            }
        }
        Icon::Search => {
            p.circle_stroke(pt(8.7, 8.7), 6.1 * k, stroke);
            path(&[(13., 13.), (18., 18.)]);
        }
        Icon::Plus => {
            path(&[(3., 10.), (17., 10.)]);
            path(&[(10., 3.), (10., 17.)]);
        }
        Icon::Chevron => path(&[(8., 5.), (13., 10.), (8., 15.)]),
        Icon::Left => path(&[(12., 5.), (7., 10.), (12., 15.)]),
        Icon::Play => {
            p.add(Shape::convex_polygon(
                vec![pt(5., 2.6), pt(17., 10.), pt(5., 17.4)],
                color,
                Stroke::NONE,
            ));
        }
        Icon::Stop => {
            p.rect_filled(Rect::from_two_pos(pt(4., 4.), pt(16., 16.)), 2, color);
        }
        Icon::Reset => {
            let points = (0..24)
                .map(|i| {
                    let a = 0.15 + i as f32 * 5.35 / 23.;
                    pt(10. + a.cos() * 7., 10. + a.sin() * 7.)
                })
                .collect();
            p.add(Shape::line(points, stroke));
            path(&[(11., 5.3), (15.5, 5.3), (15.5, 0.8)]);
        }
        Icon::X => {
            path(&[(5., 5.), (15., 15.)]);
            path(&[(5., 15.), (15., 5.)]);
        }
        Icon::Check => path(&[(3., 10.), (8., 15.), (17., 5.)]),
        Icon::Arrow => {
            path(&[(4., 16.), (16., 4.)]);
            path(&[(5., 4.), (16., 4.), (16., 15.)]);
        }
        Icon::Copy => {
            rect(7., 7., 10., 11., 2);
            path(&[(12., 5.), (12., 2.), (3., 2.), (3., 13.), (5., 13.)]);
        }
        Icon::Edit => {
            path(&[
                (3., 13.),
                (13.8, 2.2),
                (17.8, 6.2),
                (7., 17.),
                (2., 18.),
                (3., 13.),
            ]);
            path(&[(11., 5.), (15., 9.)]);
        }
        Icon::Download => {
            path(&[(10., 2.), (10., 13.)]);
            path(&[(5., 8.), (10., 13.), (15., 8.)]);
            path(&[(3., 13.), (3., 17.), (17., 17.), (17., 13.)]);
        }
        Icon::Settings => {
            for (y, x) in [(5., 7.), (10., 13.), (15., 8.)] {
                path(&[(2., y), (x - 2., y)]);
                path(&[(x + 2., y), (18., y)]);
                p.circle_stroke(pt(x, y), k * 2., stroke);
            }
        }
        Icon::Shield => {
            path(&[
                (10., 1.8),
                (17., 4.5),
                (17., 9.),
                (16., 12.8),
                (13., 16.),
                (10., 18.),
                (7., 16.),
                (4., 12.8),
                (3., 9.),
                (3., 4.5),
                (10., 1.8),
            ]);
            path(&[(7., 9.5), (9.3, 12.), (13.3, 7.7)]);
        }
        Icon::Speaker => {
            path(&[
                (2., 7.),
                (5., 7.),
                (10., 3.),
                (10., 17.),
                (5., 13.),
                (2., 13.),
                (2., 7.),
            ]);
            path(&[(13., 7.), (14., 8.5), (14., 11.5), (13., 13.)]);
            path(&[
                (15.5, 4.5),
                (17., 6.5),
                (18., 10.),
                (17., 13.5),
                (15.5, 15.5),
            ]);
        }
        Icon::Forward => {
            path(&[(2., 10.), (17., 10.)]);
            path(&[(11., 4.), (17., 10.), (11., 16.)]);
        }
        Icon::Display => {
            rect(1.5, 2.5, 17., 12., 2);
            path(&[(10., 14.5), (10., 18.)]);
            path(&[(6., 18.), (14., 18.)]);
        }
        Icon::Down => path(&[(5., 8.), (10., 13.), (15., 8.)]),
        Icon::Billing => {
            rect(1.5, 3., 17., 14., 2);
            path(&[(2., 7.), (18., 7.)]);
            path(&[(5., 13.), (9., 13.)]);
        }
    }
}

pub fn hit(
    ui: &Ui,
    rect: Rect,
    id: impl std::hash::Hash + std::fmt::Debug,
    title: &str,
) -> Response {
    let response = ui.interact(rect, ui.make_persistent_id(id), Sense::click());
    if response.clicked() {
        ui.data_mut(|data| data.insert_temp(Id::unique("ui-click"), true));
    }
    response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), title));
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(2.),
            7,
            Stroke::new(1.6, RED),
            StrokeKind::Outside,
        );
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

#[derive(Clone, Copy)]
pub enum Kind {
    Primary,
    Normal,
    Ghost,
    Soft,
}
fn button_frame(ui: &Ui, rect: Rect, resp: &Response, kind: Kind) -> (Rect, Color32) {
    let over = hover(ui, resp);
    let down = resp.is_pointer_button_down_on();
    let (fill, edge, ink) = match kind {
        Kind::Primary => (
            mix(RED, Color32::from_rgb(186, 1, 47), over),
            Color32::from_rgb(199, 5, 50),
            WHITE,
        ),
        Kind::Normal => (mix(WHITE, PANEL, over), mix(EDGE, GRAY, over * 0.5), INK),
        Kind::Ghost => (mix(CLEAR, SOFT, over), CLEAR, mix(SUB, INK, over)),
        Kind::Soft => (mix(ROSE, BLUSH, over), CLEAR, RED),
    };
    let rect = if down && micro(ui) {
        rect.shrink(0.6).translate(vec2(0., 0.6))
    } else {
        rect
    };
    let radius = if rect.height() >= 43. { 11 } else { 8 };
    if matches!(kind, Kind::Primary) && !down {
        tile(
            ui,
            rect.translate(vec2(0., 2.)),
            Color32::from_rgba_unmultiplied(157, 4, 42, 30),
            CLEAR,
            radius,
        );
    }
    tile(ui, rect, fill, edge, radius);
    (rect, ink)
}

pub fn icon_button(
    ui: &Ui,
    rect: Rect,
    id: impl std::hash::Hash + std::fmt::Debug,
    title: &str,
    mark: Icon,
    kind: Kind,
) -> bool {
    let resp = hit(ui, rect, id, title);
    let (rect, ink) = button_frame(ui, rect, &resp, kind);
    let size = if micro(ui) {
        15. + hover(ui, &resp)
    } else {
        15.
    };
    icon(ui, mark, rect.center(), size, ink);
    resp.on_hover_text(title).clicked()
}

pub fn button(
    ui: &Ui,
    rect: Rect,
    id: impl std::hash::Hash + std::fmt::Debug,
    title: &str,
    mark: Option<Icon>,
    kind: Kind,
) -> bool {
    let resp = hit(ui, rect, id, title);
    let (rect, ink) = button_frame(ui, rect, &resp, kind);
    let size = if rect.height() >= 43. { 15. } else { 13. };
    let text = ui
        .painter()
        .layout_no_wrap(title.to_owned(), font(size, true), ink);
    let gap = if mark.is_some() { size + 10. } else { 0. };
    let start = rect.center() - text.size() * 0.5 + vec2(gap * 0.5, 0.);
    if let Some(i) = mark {
        icon(
            ui,
            i,
            pos2(start.x - gap + (size + 2.) / 2., rect.center().y),
            size + 2.,
            ink,
        );
    }
    ui.painter().galley(start, text, ink);
    resp.clicked()
}

pub fn primary(ui: &Ui, rect: Rect, title: &str, enabled: bool) -> bool {
    if !enabled {
        tile(ui, rect, SOFT, LINE, 10);
        ui.interact(rect, ui.make_persistent_id("pending"), Sense::hover())
            .widget_info(|| WidgetInfo::labeled(Role::Button, false, title));
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            title,
            font(15., true),
            SUB,
        );
        return false;
    }
    let resp = hit(ui, rect, ("primary", title), title);
    let (rect, ink) = button_frame(ui, rect, &resp, Kind::Primary);
    let dx = if micro(ui) { hover(ui, &resp) * 3. } else { 0. };
    ui.painter().text(
        rect.center() - vec2(7., 0.),
        Align2::CENTER_CENTER,
        title,
        font(15., true),
        ink,
    );
    icon(
        ui,
        Icon::Forward,
        rect.right_center() + vec2(-26. + dx, 0.),
        18.,
        ink,
    );
    resp.clicked()
}

pub fn switch(ui: &Ui, rect: Rect, id: &str, title: &str, value: &mut bool) {
    let toggle = hit(ui, rect.expand2(vec2(5., 7.)), id, title);
    if toggle.clicked() {
        *value = !*value;
    }
    ui.ctx().accesskit_node_builder(toggle.id, |node| {
        node.set_role(Role::Switch);
        node.set_toggled((*value).into());
    });
    let t = transition(ui, toggle.id.with("on"), *value);
    let over = hover(ui, &toggle);
    let off = mix(Color32::from_rgb(183, 182, 192), GRAY, over);
    let on = mix(RED, Color32::from_rgb(191, 2, 46), over);
    tile(ui, rect, mix(off, on, t), CLEAR, 12);
    let r = rect.height() / 2.;
    let c = rect.left_center() + vec2(r + (rect.width() - 2. * r) * t, 0.);
    ui.painter().circle_filled(c, r - 3., WHITE);
}
pub fn input(
    ui: &mut Ui,
    rect: Rect,
    id: &str,
    value: &mut String,
    hint: &str,
    search: bool,
) -> Response {
    let uid = ui.make_persistent_id(id);
    let focus = ui.memory(|m| m.has_focus(uid));
    tile(ui, rect, WHITE, if focus { RED } else { EDGE }, 7);
    if search {
        icon(
            ui,
            Icon::Search,
            rect.left_center() + vec2(17., 0.),
            16.,
            SUB,
        );
    }
    let mut inner = rect.shrink2(vec2(11., 0.));
    if search {
        inner.min.x += 21.;
    }
    let edit = TextEdit::singleline(value)
        .id(uid)
        .font(font(13., false))
        .hint_text(hint)
        .text_color(INK)
        .margin(0)
        .frame(Frame::NONE)
        .desired_width(inner.width())
        .align(Align2::LEFT_CENTER);
    ui.place(inner, edit)
}
