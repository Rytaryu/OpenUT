use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, Context, ViewportCommand, ViewportId};
use eframe::{EframeWinitApplication, UserEvent};
use openut_core::display::Overall;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use winit::application::ApplicationHandler;
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::platform::pump_events::{EventLoopExtPumpEvents, PumpStatus};
use winit::platform::run_on_demand::EventLoopExtRunOnDemand;
use winit::window::WindowId;

use crate::ui::probe_state::{OpenWindow, ProbeState};

use super::{fonts, frame};
use crate::ui::exit::QuitOrigin;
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
    pub(in crate::ui) tooltip: String,
    pub(in crate::ui) open_window: bool,
}

#[derive(Clone, Copy)]
enum TrayAction {
    Open,
    Quit(QuitOrigin),
}

pub(super) struct TrialHooks {
    pub(super) action: Box<dyn FnMut(Request, WindowVisibility) -> Response>,
    pub(super) state: Box<dyn FnMut() -> TrialState>,
}

struct TrayMenu {
    quit: MenuItem,
}

#[derive(Default)]
struct Window {
    context: OnceCell<Context>,
    state: RefCell<ProbeState>,
    overall: Cell<Option<Overall>>,
    native: OnceCell<Arc<winit::window::Window>>,
}

impl Window {
    fn visibility(&self, origin: QuitOrigin) -> WindowVisibility {
        let native = self.native.get();
        origin.visibility(
            self.state.borrow().visible()
                && native.and_then(|window| window.is_visible()) != Some(false),
            native.and_then(|window| window.is_minimized()),
        )
    }
}

struct WindowApp<F> {
    window: Rc<Window>,
    draw: F,
    frame: frame::Frame,
    send: Sender<TrayAction>,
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
                self.activation.show(native);
            }
            self.frame.reserve(ui);
            (self.draw)(ui, openings);
            if self
                .frame
                .show(ui, self.window.overall.get().unwrap_or(Overall::Waiting))
                && self.send.send(TrayAction::Quit(QuitOrigin::Window)).is_ok()
            {
                let _ = self.proxy.send_event(UserEvent::RequestRepaint {
                    viewport_id: tray_wake_id(),
                    when: Instant::now(),
                    cumulative_pass_nr: 0,
                });
            }
        }
    }
}

struct TrayWindow {
    app: EframeWinitApplication<'static>,
    window: Rc<Window>,
    tray: Option<TrayIcon>,
    menu: Option<TrayMenu>,
    trial: Option<TrialHooks>,
    send: Sender<TrayAction>,
    actions: Receiver<TrayAction>,
    proxy: EventLoopProxy<UserEvent>,
    refresh: Option<Box<dyn FnMut() -> Option<Refresh>>>,
    finished: Option<Box<dyn Fn() -> bool>>,
    refresh_at: Instant,
    scale: Option<f64>,
    overall: Overall,
    tooltip: String,
    icon: Arc<egui::IconData>,
    end: Option<End>,
    tray_error: Option<String>,
}

impl TrayWindow {
    fn hide(&mut self) {
        self.window.state.borrow_mut().hide();
        if let Some(ctx) = self.window.context.get() {
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        }
    }

    fn respond(&mut self, event_loop: &ActiveEventLoop, response: Response) {
        match response {
            Response::None => {}
            Response::Show => self.open(event_loop),
            Response::Hide => self.hide(),
            Response::Minimize => {
                if let Some(ctx) = self.window.context.get() {
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                }
            }
            Response::End(end) => {
                if end == End::Restart {
                    openut::restart::foreground::prepare_restart();
                }
                self.end = Some(end);
                self.tray.take();
                if let Some(ctx) = self.window.context.get() {
                    ctx.send_viewport_cmd(ViewportCommand::Visible(false));
                }
                event_loop.exit();
            }
        }
    }

    fn request(&mut self, event_loop: &ActiveEventLoop, request: Request, origin: QuitOrigin) {
        // Read the OS before Show restores the window. Resize events also occur
        // during minimization and cannot represent its current native state.
        let visibility = self.window.visibility(origin);
        let response = self.trial.as_mut().map_or_else(
            || crate::ui::exit::watcher_request(request),
            |trial| (trial.action)(request, visibility),
        );
        self.respond(event_loop, response);
    }

    fn open(&mut self, event_loop: &ActiveEventLoop) {
        let opening = self.window.state.borrow_mut().open();
        match opening {
            OpenWindow::Create => self.app.resumed(event_loop),
            OpenWindow::Show => {
                if let Some(ctx) = self.window.context.get() {
                    ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(ViewportCommand::Focus);
                }
            }
        }
        if let Some(ctx) = self.window.context.get() {
            ctx.send_viewport_cmd(ViewportCommand::Icon(Some(self.icon.clone())));
            ctx.request_repaint();
        }
    }

    fn refresh(&mut self, event_loop: &ActiveEventLoop) -> Result<(), String> {
        let Some(update) = self.refresh.as_mut().and_then(|refresh| refresh()) else {
            return Ok(());
        };
        self.window.overall.set(Some(update.overall));
        let icon_changed = update.overall != self.overall;
        if let Some(tray) = &self.tray {
            if update.tooltip != self.tooltip {
                tray.set_tooltip(Some(&update.tooltip))
                    .map_err(|error| error.to_string())?;
                self.tooltip = update.tooltip;
            }
            if icon_changed {
                let icon = image(update.overall, self.scale)?;
                tray.set_icon(Some(tray_icon(&icon)?))
                    .map_err(|error| error.to_string())?;
                self.icon = Arc::new(icon);
                self.overall = update.overall;
            }
        }
        if update.open_window {
            self.open(event_loop);
        } else if self.window.state.borrow().visible()
            && let Some(ctx) = self.window.context.get()
        {
            if icon_changed {
                ctx.send_viewport_cmd(ViewportCommand::Icon(Some(self.icon.clone())));
            }
            ctx.request_repaint();
        }
        Ok(())
    }
}

impl ApplicationHandler<UserEvent> for TrayWindow {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.tray.is_none() {
            self.scale = event_loop
                .primary_monitor()
                .map(|monitor| monitor.scale_factor());
            let tray = image(Overall::Waiting, self.scale).and_then(|icon| {
                let (tray, menu) = create_tray(&icon, self.send.clone(), self.proxy.clone())?;
                self.menu = Some(menu);
                self.icon = Arc::new(icon);
                Ok(tray)
            });
            match tray {
                Ok(tray) => self.tray = Some(tray),
                Err(error) => {
                    self.tray_error = Some(error);
                    event_loop.exit();
                }
            }
        } else if self.window.context.get().is_some() {
            self.app.resumed(event_loop);
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        if event_loop.exiting() {
            return;
        }
        if matches!(event, UserEvent::RequestRepaint { viewport_id, .. } if viewport_id == tray_wake_id())
        {
            while let Ok(action) = self.actions.try_recv() {
                match action {
                    TrayAction::Open => self.open(event_loop),
                    TrayAction::Quit(origin) => self.request(event_loop, Request::Quit, origin),
                }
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
            if matches!(event, WindowEvent::CloseRequested) {
                self.request(event_loop, Request::Quit, QuitOrigin::Window);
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
        if let Some(trial) = &mut self.trial {
            let state = (trial.state)();
            if let Some(menu) = &self.menu {
                menu.quit.set_enabled(state.quit_enabled);
            }
            self.respond(event_loop, state.response);
            if event_loop.exiting() {
                return;
            }
        }
        if self.end.is_none() && self.finished.as_ref().is_some_and(|finished| finished()) {
            self.end = Some(End::RuntimeFinished);
            event_loop.exit();
            return;
        }
        if self.refresh.is_some() && Instant::now() >= self.refresh_at {
            self.refresh_at = Instant::now() + REFRESH_INTERVAL;
            if let Err(error) = self.refresh(event_loop) {
                self.tray_error = Some(error);
                event_loop.exit();
            }
        }
        if self.window.context.get().is_some() {
            self.app.about_to_wait(event_loop);
        }
        if self.refresh.is_some() {
            match event_loop.control_flow() {
                ControlFlow::Wait => {
                    event_loop.set_control_flow(ControlFlow::WaitUntil(self.refresh_at));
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
        if self.window.context.get().is_some() {
            self.app.exiting(event_loop);
        }
        self.tray.take();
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
    run_inner(title, viewport, draw, refresh, finished, None).result
}

pub(super) fn run_report(
    title: &str,
    viewport: egui::ViewportBuilder,
    draw: impl FnMut(&mut egui::Ui, u32) + 'static,
    refresh: Option<Box<dyn FnMut() -> Option<Refresh>>>,
) -> crate::ui::exit::ShellOutcome {
    run_inner(title, viewport, draw, refresh, None, None)
}

pub(super) fn run_trial_until(
    title: &str,
    viewport: egui::ViewportBuilder,
    draw: impl FnMut(&mut egui::Ui, u32) + 'static,
    refresh: Option<Box<dyn FnMut() -> Option<Refresh>>>,
    finished: Option<Box<dyn Fn() -> bool>>,
    trial: TrialHooks,
) -> crate::ui::exit::ShellOutcome {
    run_inner(title, viewport, draw, refresh, finished, Some(trial))
}

fn run_inner(
    title: &str,
    viewport: egui::ViewportBuilder,
    draw: impl FnMut(&mut egui::Ui, u32) + 'static,
    refresh: Option<Box<dyn FnMut() -> Option<Refresh>>>,
    finished: Option<Box<dyn Fn() -> bool>>,
    trial: Option<TrialHooks>,
) -> crate::ui::exit::ShellOutcome {
    crate::ui::exit::capture_shell(|state| {
        run_inner_result(title, viewport, draw, refresh, finished, trial, state)
    })
}

fn run_inner_result(
    title: &str,
    viewport: egui::ViewportBuilder,
    draw: impl FnMut(&mut egui::Ui, u32) + 'static,
    refresh: Option<Box<dyn FnMut() -> Option<Refresh>>>,
    finished: Option<Box<dyn Fn() -> bool>>,
    trial: Option<TrialHooks>,
    state: &mut openut::early_error::DesktopState,
) -> Result<End, String> {
    let activation = openut::restart::foreground::startup();
    let font_definitions = fonts::load()?;
    let mut event_loop = EventLoop::<UserEvent>::with_user_event()
        .build()
        .map_err(|error| format!("イベントループを開始できませんでした。{error}"))?;
    let window = Rc::new(Window::default());
    let window_for_app = Rc::clone(&window);
    let icon = Arc::new(image(Overall::Waiting, None)?);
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
    let mut desktop = TrayWindow {
        app,
        window,
        tray: None,
        menu: None,
        trial,
        send,
        actions,
        proxy: event_loop.create_proxy(),
        refresh,
        finished,
        refresh_at: Instant::now(),
        scale: None,
        overall: Overall::Waiting,
        tooltip: "待機中".to_owned(),
        icon,
        end: None,
        tray_error: None,
    };
    let run_result = event_loop.run_app_on_demand(&mut desktop);
    let tray_error = desktop.tray_error.take();
    let end = desktop.end;
    let end_choice = desktop
        .trial
        .as_mut()
        .and_then(|trial| (trial.state)().end_choice);
    state.window_opened = desktop.window.state.borrow().openings > 0;
    state.end = end_choice.or(end).unwrap_or_default();
    finish_native_desktop(desktop, &mut event_loop, &mut DesktopCleanup::default())?;
    run_result.map_err(|error| format!("ウィンドウとトレイを実行できませんでした。{error}"))?;
    if let Some(error) = tray_error {
        return Err(format!("トレイを表示できませんでした。{error}"));
    }
    end.ok_or_else(|| "ウィンドウとトレイの処理が途中で終了しました。".to_owned())
}

fn tray_wake_id() -> ViewportId {
    // eframe fixes the event loop's event type. Reserve a non-root ID for tray wakeups.
    ViewportId::from_hash_of("OpenUT tray")
}

fn icon_png(overall: Overall, scale: Option<f64>) -> &'static [u8] {
    macro_rules! icons {
        ($name:literal) => {
            match scale {
                Some(1.0) => include_bytes!(concat!(
                    "../../../docs/design/ui/icons/tray-",
                    $name,
                    "-16.png"
                )),
                Some(1.25) => include_bytes!(concat!(
                    "../../../docs/design/ui/icons/tray-",
                    $name,
                    "-20.png"
                )),
                Some(1.5) => include_bytes!(concat!(
                    "../../../docs/design/ui/icons/tray-",
                    $name,
                    "-24.png"
                )),
                _ => include_bytes!(concat!(
                    "../../../docs/design/ui/icons/tray-",
                    $name,
                    "-32.png"
                )),
            }
        };
    }
    match overall {
        Overall::Ok => icons!("ok"),
        Overall::Waiting => icons!("wait"),
        Overall::Fault => icons!("fault"),
    }
}

pub(super) fn image(overall: Overall, scale: Option<f64>) -> Result<egui::IconData, String> {
    eframe::icon_data::from_png_bytes(icon_png(overall, scale)).map_err(|error| error.to_string())
}

fn tray_icon(icon: &egui::IconData) -> Result<Icon, String> {
    Icon::from_rgba(icon.rgba.clone(), icon.width, icon.height).map_err(|error| error.to_string())
}

fn create_tray(
    icon: &egui::IconData,
    send: Sender<TrayAction>,
    proxy: EventLoopProxy<UserEvent>,
) -> Result<(TrayIcon, TrayMenu), String> {
    let open = MenuItem::new("OpenUTを開く", true, None);
    let quit = MenuItem::new("終了", true, None);
    let separator = PredefinedMenuItem::separator();
    let menu = Menu::with_items(&[&open, &separator, &quit]).map_err(|error| error.to_string())?;
    let tray = TrayIconBuilder::new()
        .with_icon(tray_icon(icon)?)
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_tooltip("待機中")
        .build()
        .map_err(|error| error.to_string())?;

    let proxy = Arc::new(Mutex::new(proxy));
    let notify = move |action| {
        if send.send(action).is_ok()
            && let Ok(proxy) = proxy.lock()
        {
            let _ = proxy.send_event(UserEvent::RequestRepaint {
                viewport_id: tray_wake_id(),
                when: Instant::now(),
                cumulative_pass_nr: 0,
            });
        }
    };
    let open_id = open.id().clone();
    let quit_id = quit.id().clone();
    let menu_notify = notify.clone();
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        if event.id == open_id {
            menu_notify(TrayAction::Open);
        } else if event.id == quit_id {
            menu_notify(TrayAction::Quit(QuitOrigin::Tray));
        }
    })));

    let tray_id = tray.id().clone();
    TrayIconEvent::set_event_handler(Some(move |event| {
        if matches!(
            event,
            TrayIconEvent::Click {
                id,
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } if id == tray_id
        ) {
            notify(TrayAction::Open);
        }
    }));
    Ok((tray, TrayMenu { quit }))
}

#[cfg(test)]
mod tests {
    use super::{Overall, image};

    #[test]
    fn notification_icons_use_three_design_assets_at_supported_scales() {
        for (scale, size) in [
            (Some(1.0), 16),
            (Some(1.25), 20),
            (Some(1.5), 24),
            (Some(2.0), 32),
            (None, 32),
        ] {
            let [ok, wait, fault] = [Overall::Ok, Overall::Waiting, Overall::Fault]
                .map(|state| image(state, scale).unwrap());
            for icon in [&ok, &wait, &fault] {
                assert_eq!((icon.width, icon.height), (size, size));
                assert!(
                    icon.rgba
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .any(|pixel| pixel[3] == 0)
                );
                assert!(
                    icon.rgba
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .any(|pixel| pixel[3] == 255)
                );
            }
            assert_ne!(ok.rgba, wait.rgba);
            assert_ne!(wait.rgba, fault.rgba);
            assert_ne!(fault.rgba, ok.rgba);
        }
    }
}
