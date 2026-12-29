#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use crimson_desktop::CpuPainter;
use crimson_desktop::worker::Desktop;
use egui::{Context, IconData, ViewportBuilder, ViewportId};
use egui_winit::{
    State, accesskit_winit,
    winit::{
        application::ApplicationHandler,
        event::WindowEvent,
        event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
        window::{Window, WindowId},
    },
};
use std::{error::Error, num::NonZeroU32, sync::Arc, time::Instant};

enum Event {
    Repaint(Instant),
    Worker,
    Accessibility(accesskit_winit::Event),
}

impl From<accesskit_winit::Event> for Event {
    fn from(event: accesskit_winit::Event) -> Self {
        Self::Accessibility(event)
    }
}

struct Frame {
    desktop: Desktop,
    state: State,
    renderer: CpuPainter,
    occluded: bool,
    surface: softbuffer::Surface<Arc<Window>, Arc<Window>>,
    window: Arc<Window>,
    size: (u32, u32),
}

impl Frame {
    fn new(events: &ActiveEventLoop, proxy: EventLoopProxy<Event>) -> Result<Self, Box<dyn Error>> {
        let ctx = Context::default();
        let pixels = include_bytes!(concat!(env!("OUT_DIR"), "/camellia.rgba"));
        let icon = IconData {
            rgba: pixels.to_vec(),
            width: 96,
            height: 96,
        };
        let viewport = ViewportBuilder::default()
            .with_title("Crimson Manager")
            .with_inner_size([1220., 764.])
            .with_min_inner_size([840., 630.])
            .with_icon(icon)
            .with_visible(false);
        let window = Arc::new(egui_winit::create_window(&ctx, events, &viewport)?);
        // The retained canvas grows with physical pixels, including on high-DPI screens.
        window.set_max_inner_size(Some(egui_winit::winit::dpi::PhysicalSize::new(
            5120u32, 4096u32,
        )));
        let mut state = State::new(
            ctx.clone(),
            ViewportId::ROOT,
            &*window,
            Some(window.scale_factor() as f32),
            window.theme(),
            None,
        );
        state.init_accesskit(events, &window, proxy.clone());
        let paint_proxy = proxy.clone();
        ctx.set_request_repaint_callback(move |req| {
            if let Some(instant) = Instant::now().checked_add(req.delay) {
                let _ = paint_proxy.send_event(Event::Repaint(instant));
            }
        });
        let display = softbuffer::Context::new(window.clone())?;
        let surface = softbuffer::Surface::new(&display, window.clone())?;
        let desktop = Desktop::new(&ctx, move || {
            let _ = proxy.send_event(Event::Worker);
        });
        let renderer = CpuPainter::default();
        Ok(Self {
            desktop,
            state,
            renderer,
            surface,
            window,
            occluded: false,
            size: (0, 0),
        })
    }

    fn paint(&mut self, events: &ActiveEventLoop) -> Result<(), Box<dyn Error>> {
        let ctx = self.state.egui_ctx().clone();
        if self.occluded || self.window.is_minimized() == Some(true) {
            return Ok(());
        }
        let win = &*self.window;
        let size = win.inner_size();
        let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else {
            return Ok(());
        };
        let first = self.size == (0, 0);
        if self.size != (w.get(), h.get()) {
            self.surface.resize(w, h)?;
            self.size = (w.get(), h.get());
        }
        let mut raw = self.state.take_egui_input(win);
        egui_winit::update_viewport_info(
            raw.viewports.entry(ViewportId::ROOT).or_default(),
            &ctx,
            win,
            first,
        );
        let mut output = ctx.run_ui(raw, |ui| self.desktop.ui(ui));
        self.state
            .handle_platform_output_with_event_loop(win, events, output.platform_output);
        if let Some(root) = output.viewport_output.remove(&ViewportId::ROOT) {
            let info = self
                .state
                .egui_input_mut()
                .viewports
                .entry(ViewportId::ROOT)
                .or_default();
            let mut actions = vec![];
            egui_winit::process_viewport_commands(&ctx, info, root.commands, win, &mut actions);
            for action in actions {
                use egui_winit::ActionRequested;
                let event = match action {
                    ActionRequested::Copy => egui::Event::Copy,
                    ActionRequested::Cut => egui::Event::Cut,
                    ActionRequested::Paste => match self.state.clipboard_text() {
                        Some(text) => egui::Event::Paste(text),
                        None => continue,
                    },
                    _ => continue,
                };
                self.state.egui_input_mut().events.push(event);
                win.request_redraw();
            }
        }
        let jobs = ctx.tessellate(output.shapes, output.pixels_per_point);
        let mut buffer = self.surface.buffer_mut()?;
        self.renderer.paint(
            &mut buffer[..],
            w.get() as usize,
            h.get() as usize,
            &jobs,
            &output.textures_delta,
            output.pixels_per_point,
        );
        win.pre_present_notify();
        buffer.present()?;
        if first {
            win.set_visible(true);
        }
        Ok(())
    }
}

struct App {
    frame: Option<Frame>,
    proxy: EventLoopProxy<Event>,
    repaint: Option<Instant>,
    failure: Option<Box<dyn Error>>,
}

fn request_exit(events: &ActiveEventLoop) {
    // On Windows winit waits once after AboutToWait before observing the exit flag.
    events.set_control_flow(ControlFlow::Poll);
    events.exit();
}

impl ApplicationHandler<Event> for App {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        if self.frame.is_some() {
            return;
        }
        match Frame::new(events, self.proxy.clone()).and_then(|mut frame| {
            frame.paint(events)?;
            Ok(frame)
        }) {
            Ok(frame) => self.frame = Some(frame),
            Err(err) => {
                self.failure = Some(err);
                request_exit(events);
            }
        }
    }

    fn window_event(&mut self, events: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(frame) = &mut self.frame else {
            return;
        };
        if id != frame.window.id() {
            return;
        }
        let response = frame.state.on_window_event(&frame.window, &event);
        match event {
            WindowEvent::CloseRequested => {
                frame.desktop.begin_close();
                frame.window.request_redraw();
            }
            WindowEvent::Destroyed => request_exit(events),
            WindowEvent::RedrawRequested => {
                if let Err(e) = frame.paint(events) {
                    self.failure = Some(e);
                    request_exit(events);
                }
            }
            WindowEvent::Occluded(hidden) => {
                frame.occluded = hidden;
                if !hidden {
                    frame.window.request_redraw();
                }
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                frame.window.request_redraw()
            }
            _ if response.repaint => frame.window.request_redraw(),
            _ => {}
        }
    }

    fn user_event(&mut self, _: &ActiveEventLoop, event: Event) {
        let Some(frame) = &mut self.frame else {
            return;
        };
        match event {
            Event::Worker => {
                frame.desktop.advance(Instant::now());
                frame.window.request_redraw();
            }
            Event::Repaint(at) => self.repaint = Some(self.repaint.map_or(at, |old| old.min(at))),
            Event::Accessibility(req) if req.window_id == frame.window.id() => {
                use accesskit_winit::WindowEvent::*;
                match req.window_event {
                    InitialTreeRequested => frame.state.egui_ctx().enable_accesskit(),
                    ActionRequested(action) => frame.state.on_accesskit_action_request(action),
                    AccessibilityDeactivated => frame.state.egui_ctx().disable_accesskit(),
                }
                frame.window.request_redraw();
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        if events.exiting() {
            return;
        }
        let Some(frame) = self.frame.as_mut() else {
            return;
        };
        let now = Instant::now();
        if frame.desktop.closing() {
            // Keep the window responsive until the worker has released every owned session.
            if frame.desktop.finished() {
                request_exit(events);
            } else {
                events.set_control_flow(ControlFlow::WaitUntil(
                    now + std::time::Duration::from_millis(50),
                ));
            }
            return;
        }
        if frame.desktop.deadline().is_some_and(|at| at <= now) {
            frame.desktop.advance(now);
            frame.window.request_redraw();
        }
        if self.repaint.is_some_and(|at| at <= now) {
            self.repaint = None;
            frame.window.request_redraw();
        }
        let next = self
            .repaint
            .into_iter()
            .chain(frame.desktop.deadline())
            .min();
        events.set_control_flow(next.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let events = EventLoop::<Event>::with_user_event().build()?;
    let mut app = App {
        frame: None,
        proxy: events.create_proxy(),
        repaint: None,
        failure: None,
    };
    events.run_app(&mut app)?;
    if let Some(err) = app.failure {
        return Err(err);
    }
    Ok(())
}

#[cfg(all(test, windows))]
#[test]
fn idle_exit_needs_no_follow_up_windows_message() {
    use egui_winit::winit::platform::{
        pump_events::{EventLoopExtPumpEvents, PumpStatus},
        windows::EventLoopBuilderExtWindows,
    };
    struct Probe(Option<ControlFlow>);
    impl ApplicationHandler for Probe {
        fn resumed(&mut self, _: &ActiveEventLoop) {}
        fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
        fn about_to_wait(&mut self, events: &ActiveEventLoop) {
            if !events.exiting() {
                request_exit(events);
                self.0 = Some(events.control_flow());
            }
        }
    }
    let mut events = EventLoop::builder().with_any_thread(true).build().unwrap();
    events.set_control_flow(ControlFlow::Wait);
    let mut app = Probe(None);
    // Bound even a regressed infinite wait without creating a desktop window.
    let status = events.pump_app_events(Some(std::time::Duration::from_millis(250)), &mut app);
    assert!(matches!(status, PumpStatus::Exit(0)));
    assert_eq!(app.0, Some(ControlFlow::Poll));
}
