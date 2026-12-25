use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use eframe::egui::{self, Context, ViewportCommand, ViewportId};
use eframe::{EframeWinitApplication, UserEvent};
use openut_core::display::Overall;
use winit::application::ApplicationHandler;
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::platform::pump_events::{EventLoopExtPumpEvents, PumpStatus};
use winit::platform::run_on_demand::EventLoopExtRunOnDemand;
use winit::window::WindowId;

use crate::ui::probe_state::ProbeState;

use super::{fonts, frame};
pub(super) use crate::ui::exit::{End, Request, Response, TrialState, WindowVisibility};
use crate::ui::window_frame::WindowFrame;

const REFRESH_INTERVAL: Duration = Duration::from_millis(200);

#[cfg(test)]
#[path = "cleanup_tests.rs"]
mod cleanup_tests;

struct DesktopCleanup {
    marker_at: Instant,
    complete: bool,
    #[cfg(test)]
    destroyed: Vec<WindowId>,
}

impl Default for DesktopCleanup {
    fn default() -> Self {
        Self {
            marker_at: Instant::now(),
            complete: false,
            #[cfg(test)]
            destroyed: Vec::new(),
        }
    }
}

impl ApplicationHandler<UserEvent> for DesktopCleanup {
    fn resumed(&mut self, _event_loop: &ActiveEventLoop) {}

    fn window_event(&mut self, _event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        #[cfg(test)]
        if matches!(event, WindowEvent::Destroyed) {
            self.destroyed.push(id);
        }
        #[cfg(not(test))]
        let _ = (id, event);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        if matches!(event, UserEvent::RequestRepaint { viewport_id, when, .. }
            if viewport_id == cleanup_id() && when == self.marker_at)
        {
            self.complete = true;
            event_loop.exit();
        }
    }
}

fn cleanup_id() -> ViewportId {
    ViewportId::from_hash_of("OpenUT desktop cleanup")
}

fn finish_native_desktop<T>(
    desktop: T,
    event_loop: &mut EventLoop<UserEvent>,
    cleanup: &mut DesktopCleanup,
) -> Result<(), String> {
    let proxy = event_loop.create_proxy();
    let marker = UserEvent::RequestRepaint {
        viewport_id: cleanup_id(),
        when: cleanup.marker_at,
        cumulative_pass_nr: 0,
    };
    // Windows Window::drop posts its DestroyWindow request. Keep the loop alive
    // and process through a later FIFO message before spawning or waiting for
    // a child. A single zero-duration pump can stop early after a redraw.
    let result = openut::restart::desktop::finish_desktop(
        desktop,
        Duration::from_millis(openut_runtime::exit::RESTART_CLOSE_MS),
        || proxy.send_event(marker).map_err(|_| ()),
        |wait| match event_loop.pump_app_events(Some(wait), cleanup) {
            PumpStatus::Continue => Ok(cleanup.complete),
            PumpStatus::Exit(0) if cleanup.complete => Ok(true),
            PumpStatus::Exit(_) => Err(()),
        },
    );
    openut::early_error::native_cleanup(result)
}

pub(in crate::ui) struct Refresh {
    pub(in crate::ui) overall: Overall,
}

pub(super) struct TrialHooks {
    pub(super) action: Box<dyn FnMut(Request, WindowVisibility) -> Response>,
    pub(super) state: Box<dyn FnMut() -> TrialState>,
}

#[derive(Default)]
struct Window {
    context: OnceCell<Context>,
    state: RefCell<ProbeState>,
    overall: Cell<Option<Overall>>,
    native: OnceCell<Arc<winit::window::Window>>,
}

impl Window {
    fn visibility(&self) -> WindowVisibility {
        if self.native.get().and_then(|window| window.is_minimized()) == Some(true) {
            WindowVisibility::Minimized
        } else {
            WindowVisibility::Visible
        }
    }
}

struct WindowApp<F> {
    window: Rc<Window>,
    draw: F,
    frame: frame::Frame,
    send: Sender<Request>,
    proxy: EventLoopProxy<UserEvent>,
    activation: openut::restart::foreground::Activation,
}

impl<F: FnMut(&mut egui::Ui, u32)> eframe::App for WindowApp<F> {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let openings = {
            let window = self.window.state.borrow();
            window.visible().then_some(window.openings)
        };
        if let Some(openings) = openings {
            if let Some(native) = frame.winit_window() {
                self.window.native.get_or_init(|| Arc::clone(native));
                let _ = self.activation.show(native);
            }
            self.frame.reserve(ui);
            (self.draw)(ui, openings);
            if self.frame.show(
                ui,
                openut::language::current(),
                self.window.overall.get().unwrap_or(Overall::Waiting),
            ) && self.send.send(Request::Quit).is_ok()
            {
                let _ = self.proxy.send_event(UserEvent::RequestRepaint {
                    viewport_id: shell_wake_id(),
                    when: Instant::now(),
                    cumulative_pass_nr: 0,
                });
            }
        }
    }
}

struct DesktopWindow<'a> {
    app: EframeWinitApplication<'static>,
    window: Rc<Window>,
    trial: Option<TrialHooks>,
    actions: Receiver<Request>,
    proxy: EventLoopProxy<UserEvent>,
    instance: Option<&'a openut::single_instance::DesktopGuard>,
    listener: Option<openut::single_instance::Listener>,
    listener_started: bool,
    refresh: Option<Box<dyn FnMut() -> Option<Refresh>>>,
    finished: Option<Box<dyn Fn() -> bool>>,
    refresh_at: Instant,
    window_icon: Arc<egui::IconData>,
    end: Option<End>,
    window_error: Option<String>,
}

impl DesktopWindow<'_> {
    fn stop_listener(&mut self) {
        if let Some(mut listener) = self.listener.take() {
            listener.stop();
        }
    }

    fn start_listener(&mut self) {
        if self.listener_started || self.window.native.get().is_none() {
            return;
        }
        self.listener_started = true;
        if let Some(instance) = self.instance {
            let proxy = self.proxy.clone();
            self.listener = instance.listen(move || {
                proxy
                    .send_event(UserEvent::RequestRepaint {
                        viewport_id: activation_wake_id(),
                        when: Instant::now(),
                        cumulative_pass_nr: 0,
                    })
                    .is_ok()
            });
        }
    }

    fn activate(&mut self) {
        let Some(native) = self.window.native.get() else {
            return;
        };
        if self.end.is_some()
            || !self
                .listener
                .as_ref()
                .is_some_and(|listener| listener.take_activation())
        {
            return;
        }
        let _ = openut::single_instance::reveal_with(
            self.end.is_none(),
            native.is_minimized() == Some(true),
            || {
                if let Some(ctx) = self.window.context.get() {
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                }
                // Restore synchronously before the one foreground attempt. The
                // viewport command keeps egui's managed state in agreement.
                native.set_minimized(false);
            },
            || openut::restart::foreground::activate_window(native),
        );
    }

    fn restore(&self) {
        if let Some(ctx) = self.window.context.get() {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.request_repaint();
        }
    }

    fn end(&mut self, event_loop: &ActiveEventLoop, end: End) {
        self.stop_listener();
        if end == End::Restart {
            openut::restart::foreground::prepare_restart();
        }
        self.end = Some(end);
        if let Some(ctx) = self.window.context.get() {
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        }
        event_loop.exit();
    }

    fn fail(&mut self, event_loop: &ActiveEventLoop, error: String) {
        self.stop_listener();
        self.window_error = Some(error);
        event_loop.exit();
    }

    fn respond(&mut self, event_loop: &ActiveEventLoop, response: Response) {
        match response {
            Response::None => {}
            Response::Show => self.restore(),
            Response::Minimize => {
                if let Some(ctx) = self.window.context.get() {
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                }
            }
            Response::End(end) => self.end(event_loop, end),
        }
    }

    fn request(&mut self, event_loop: &ActiveEventLoop, request: Request) {
        // Sample native minimization before restoring an exit dialog.
        let visibility = self.window.visibility();
        let response = self.trial.as_mut().map_or_else(
            || crate::ui::exit::watcher_request(request),
            |trial| (trial.action)(request, visibility),
        );
        self.respond(event_loop, response);
        if let Some(ctx) = self.window.context.get() {
            ctx.request_repaint();
        }
    }

    fn refresh(&mut self) {
        let Some(update) = self.refresh.as_mut().and_then(|refresh| refresh()) else {
            return;
        };
        self.window.overall.set(Some(update.overall));
        if let Some(ctx) = self.window.context.get() {
            ctx.request_repaint();
        }
    }

    fn update_window_icon(&mut self, scale: Option<f64>) -> Result<(), String> {
        self.window_icon = Arc::new(window_image(scale)?);
        if let Some(ctx) = self.window.context.get() {
            ctx.send_viewport_cmd(ViewportCommand::Icon(Some(self.window_icon.clone())));
        }
        Ok(())
    }
}

impl Drop for DesktopWindow<'_> {
    fn drop(&mut self) {
        // Also cover event-loop errors and unwinding before native window drop.
        self.stop_listener();
    }
}

impl ApplicationHandler<UserEvent> for DesktopWindow<'_> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let scale = event_loop
            .primary_monitor()
            .map(|monitor| monitor.scale_factor());
        if let Err(error) = self.update_window_icon(scale) {
            self.fail(event_loop, error);
            return;
        }
        self.window.state.borrow_mut().open();
        self.app.resumed(event_loop);
        self.start_listener();
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        if event_loop.exiting() {
            return;
        }
        if matches!(event, UserEvent::RequestRepaint { viewport_id, .. } if viewport_id == activation_wake_id())
        {
            self.activate();
        } else if matches!(event, UserEvent::RequestRepaint { viewport_id, .. } if viewport_id == shell_wake_id())
        {
            while let Ok(request) = self.actions.try_recv() {
                self.request(event_loop, request);
                if event_loop.exiting() {
                    break;
                }
            }
        } else if self.window.context.get().is_some() {
            self.app.user_event(event_loop, event);
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if self.window.context.get().is_some() {
            if let WindowEvent::ScaleFactorChanged { scale_factor, .. } = &event
                && let Err(error) = self.update_window_icon(Some(*scale_factor))
            {
                self.fail(event_loop, error);
                return;
            }
            if matches!(event, WindowEvent::CloseRequested) {
                self.request(event_loop, Request::Quit);
            } else {
                self.app.window_event(event_loop, id, event);
            }
        }
    }

    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: StartCause) {
        if self.window.context.get().is_some() {
            self.app.new_events(event_loop, cause);
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.start_listener();
        if let Some(trial) = &mut self.trial {
            let state = (trial.state)();
            self.respond(event_loop, state.response);
            if event_loop.exiting() {
                return;
            }
        }
        if self.end.is_none() && self.finished.as_ref().is_some_and(|finished| finished()) {
            self.end(event_loop, End::RuntimeFinished);
            return;
        }
        if self.refresh.is_some() && Instant::now() >= self.refresh_at {
            self.refresh_at = Instant::now() + REFRESH_INTERVAL;
            self.refresh();
        }
        if self.window.context.get().is_some() {
            self.app.about_to_wait(event_loop);
        }
        if self.refresh.is_some() {
            match event_loop.control_flow() {
                ControlFlow::Wait => {
                    event_loop.set_control_flow(ControlFlow::WaitUntil(self.refresh_at))
                }
                ControlFlow::WaitUntil(until) if until > self.refresh_at => {
                    event_loop.set_control_flow(ControlFlow::WaitUntil(self.refresh_at));
                }
                _ => {}
            }
        }
    }

    fn suspended(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.context.get().is_some() {
            self.app.suspended(event_loop);
        }
    }

    fn exiting(&mut self, event_loop: &ActiveEventLoop) {
        self.stop_listener();
        if self.window.context.get().is_some() {
            self.app.exiting(event_loop);
        }
    }
}

#[cfg(feature = "ui-probe")]
pub(in crate::ui) fn run(
    title: &str,
    viewport: egui::ViewportBuilder,
    draw: impl FnMut(&mut egui::Ui, u32) + 'static,
    refresh: Option<Box<dyn FnMut() -> Option<Refresh>>>,
) -> Result<(), String> {
    run_until(title, viewport, draw, refresh, None).map(|_| ())
}

#[cfg(feature = "ui-probe")]
pub(super) fn run_until(
    title: &str,
    viewport: egui::ViewportBuilder,
    draw: impl FnMut(&mut egui::Ui, u32) + 'static,
    refresh: Option<Box<dyn FnMut() -> Option<Refresh>>>,
    finished: Option<Box<dyn Fn() -> bool>>,
) -> Result<End, String> {
    run_inner(title, viewport, draw, refresh, finished, None, None).result
}

pub(super) fn run_report(
    title: &str,
    viewport: egui::ViewportBuilder,
    draw: impl FnMut(&mut egui::Ui, u32) + 'static,
    refresh: Option<Box<dyn FnMut() -> Option<Refresh>>>,
    instance: Option<&openut::single_instance::DesktopGuard>,
) -> crate::ui::exit::ShellOutcome {
    run_inner(title, viewport, draw, refresh, None, None, instance)
}

pub(super) fn run_trial_until(
    title: &str,
    viewport: egui::ViewportBuilder,
    draw: impl FnMut(&mut egui::Ui, u32) + 'static,
    refresh: Option<Box<dyn FnMut() -> Option<Refresh>>>,
    finished: Option<Box<dyn Fn() -> bool>>,
    trial: TrialHooks,
    instance: Option<&openut::single_instance::DesktopGuard>,
) -> crate::ui::exit::ShellOutcome {
    run_inner(
        title,
        viewport,
        draw,
        refresh,
        finished,
        Some(trial),
        instance,
    )
}

fn run_inner(
    title: &str,
    viewport: egui::ViewportBuilder,
    draw: impl FnMut(&mut egui::Ui, u32) + 'static,
    refresh: Option<Box<dyn FnMut() -> Option<Refresh>>>,
    finished: Option<Box<dyn Fn() -> bool>>,
    trial: Option<TrialHooks>,
    instance: Option<&openut::single_instance::DesktopGuard>,
) -> crate::ui::exit::ShellOutcome {
    crate::ui::exit::capture_shell(|state| {
        run_inner_result(
            title,
            viewport,
            draw,
            refresh,
            finished,
            (trial, instance),
            state,
        )
    })
}

fn run_inner_result(
    title: &str,
    viewport: egui::ViewportBuilder,
    draw: impl FnMut(&mut egui::Ui, u32) + 'static,
    refresh: Option<Box<dyn FnMut() -> Option<Refresh>>>,
    finished: Option<Box<dyn Fn() -> bool>>,
    runtime: (
        Option<TrialHooks>,
        Option<&openut::single_instance::DesktopGuard>,
    ),
    state: &mut openut::early_error::DesktopState,
) -> Result<End, String> {
    let (trial, instance) = runtime;
    let activation = openut::restart::foreground::startup();
    let font_definitions = fonts::load()?;
    let mut event_loop = EventLoop::<UserEvent>::with_user_event()
        .build()
        .map_err(|error| format!("ウィンドウを表示できませんでした。{error}"))?;
    let window = Rc::new(Window::default());
    let window_for_app = Rc::clone(&window);
    let icon = Arc::new(window_image(None)?);
    let window_frame = WindowFrame::default();
    let (send, actions) = mpsc::channel();
    let frame_send = send.clone();
    let frame_proxy = event_loop.create_proxy();
    let viewport = if openut::restart::is_restarted() {
        viewport.with_active(false)
    } else {
        viewport
    };
    let options = eframe::NativeOptions {
        viewport: frame::viewport(viewport, window_frame).with_icon(icon.clone()),
        ..Default::default()
    };
    let app = eframe::create_native(
        title,
        options,
        Box::new(move |creation| {
            let ctx = &creation.egui_ctx;
            ctx.set_fonts(font_definitions);
            ctx.set_theme(egui::Theme::Dark);
            ctx.set_visuals(super::render::visuals());
            ctx.global_style_mut(|style| style.spacing.scroll.bar_width = 4.0);
            window_for_app.context.get_or_init(|| ctx.clone());
            if let Some(native) = creation.winit_window() {
                window_for_app.native.get_or_init(|| Arc::clone(native));
            }
            Ok(Box::new(WindowApp {
                window: window_for_app,
                draw,
                frame: frame::Frame::new(window_frame),
                send: frame_send,
                proxy: frame_proxy,
                activation,
            }))
        }),
        &event_loop,
    );
    let mut desktop = DesktopWindow {
        app,
        window,
        trial,
        actions,
        proxy: event_loop.create_proxy(),
        refresh,
        finished,
        refresh_at: Instant::now(),
        window_icon: icon,
        end: None,
        window_error: None,
        instance,
        listener: None,
        listener_started: false,
    };
    let run_result = event_loop.run_app_on_demand(&mut desktop);
    desktop.stop_listener();
    let window_error = desktop.window_error.take();
    let end = desktop.end;
    let end_choice = desktop
        .trial
        .as_mut()
        .and_then(|trial| (trial.state)().end_choice);
    state.window_opened = desktop.window.state.borrow().openings > 0;
    state.end = end_choice.or(end).unwrap_or_default();
    finish_native_desktop(desktop, &mut event_loop, &mut DesktopCleanup::default())?;
    run_result.map_err(|error| format!("ウィンドウを表示できませんでした。{error}"))?;
    if let Some(error) = window_error {
        return Err(format!("ウィンドウを表示できませんでした。{error}"));
    }
    end.ok_or_else(|| "ウィンドウの処理が途中で終了しました。".to_owned())
}

fn shell_wake_id() -> ViewportId {
    ViewportId::from_hash_of("OpenUT window close")
}

fn activation_wake_id() -> ViewportId {
    ViewportId::from_hash_of("OpenUT window activation")
}

fn window_image(scale: Option<f64>) -> Result<egui::IconData, String> {
    let png = crate::ui::icons::select(Overall::Ok, scale).window;
    eframe::icon_data::from_png_bytes(png.bytes).map_err(|error| error.to_string())
}
