use std::cell::{OnceCell, RefCell};
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use eframe::egui::{self, Context, FontFamily, RichText, ViewportCommand, ViewportId};
use eframe::{EframeWinitApplication, UserEvent};
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use winit::application::ApplicationHandler;
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::window::WindowId;

use super::probe_state::{OpenWindow, ProbeState};

mod fonts;

const TITLE: &str = "OpenUT ウィンドウの試作";
const SAMPLE: &str = "待機中：トラッカーの接続を確認しています";

#[derive(Clone, Copy)]
enum TrayAction {
    Open,
    Quit,
}

#[derive(Default)]
struct ProbeWindow {
    context: OnceCell<Context>,
    state: RefCell<ProbeState>,
}

struct Probe(Rc<ProbeWindow>);

impl eframe::App for Probe {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.heading(TITLE);
            let openings = self.0.state.borrow().openings;
            ui.label(format!("ウィンドウを表示した回数：{openings}"));
            ui.separator();
            ui.label("通常");
            ui.label(RichText::new(SAMPLE).family(FontFamily::Proportional));
            ui.label("太字");
            ui.label(RichText::new(SAMPLE).family(fonts::bold_family()));
        });
    }
}

struct TrayProbe {
    app: EframeWinitApplication<'static>,
    window: Rc<ProbeWindow>,
    tray: Option<TrayIcon>,
    send: Sender<TrayAction>,
    actions: Receiver<TrayAction>,
    proxy: EventLoopProxy<UserEvent>,
    quitting: bool,
    tray_error: Option<String>,
}

impl ApplicationHandler<UserEvent> for TrayProbe {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.tray.is_none() {
            let scale = event_loop
                .primary_monitor()
                .map(|monitor| monitor.scale_factor());
            match create_tray(scale, self.send.clone(), self.proxy.clone()) {
                Ok(tray) => self.tray = Some(tray),
                Err(error) => {
                    self.tray_error = Some(format!("トレイの試作を実行できませんでした。{error}"));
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
                    TrayAction::Open => {
                        let opening = self.window.state.borrow_mut().open();
                        match opening {
                            OpenWindow::Create => {
                                // eframe shows its window on the first paint.
                                self.app.resumed(event_loop);
                            }
                            OpenWindow::Show => {
                                if let Some(ctx) = self.window.context.get() {
                                    ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                                    ctx.send_viewport_cmd(ViewportCommand::Focus);
                                }
                            }
                        }
                    }
                    TrayAction::Quit => {
                        self.quitting = true;
                        event_loop.exit();
                        break;
                    }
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
        if let Some(ctx) = self.window.context.get() {
            if matches!(event, WindowEvent::CloseRequested) {
                self.window.state.borrow_mut().hide();
                ctx.send_viewport_cmd(ViewportCommand::Visible(false));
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
        if self.window.context.get().is_some() {
            self.app.about_to_wait(event_loop);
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

pub(super) fn run() -> Result<(), String> {
    let font_definitions = fonts::load()?;
    let event_loop = EventLoop::<UserEvent>::with_user_event()
        .build()
        .map_err(|error| format!("イベントループを開始できませんでした。{error}"))?;
    let window = Rc::new(ProbeWindow::default());
    let window_for_app = Rc::clone(&window);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([500.0, 210.0]),
        ..Default::default()
    };
    let app = eframe::create_native(
        TITLE,
        options,
        Box::new(move |creation| {
            creation.egui_ctx.set_fonts(font_definitions);
            creation.egui_ctx.set_theme(egui::Theme::Dark);
            creation.egui_ctx.set_visuals(egui::Visuals {
                panel_fill: egui::Color32::from_rgb(0x14, 0x18, 0x21),
                override_text_color: Some(egui::Color32::from_rgb(0xec, 0xef, 0xf4)),
                ..egui::Visuals::dark()
            });
            window_for_app
                .context
                .get_or_init(|| creation.egui_ctx.clone());
            Ok(Box::new(Probe(window_for_app)))
        }),
        &event_loop,
    );
    let (send, actions) = mpsc::channel();
    let mut probe = TrayProbe {
        app,
        window,
        tray: None,
        send,
        actions,
        proxy: event_loop.create_proxy(),
        quitting: false,
        tray_error: None,
    };
    event_loop
        .run_app(&mut probe)
        .map_err(|error| format!("試作のイベントループでエラーが起きました。{error}"))?;
    if let Some(error) = probe.tray_error {
        return Err(error);
    }
    if !probe.quitting {
        return Err("試作ウィンドウの処理が途中で終了しました。".to_owned());
    }
    Ok(())
}

fn tray_wake_id() -> ViewportId {
    // eframe fixes the event loop's event type. Reserve a non-root ID for tray wakeups.
    ViewportId::from_hash_of("OpenUT ui-probe tray")
}

fn wait_icon_png(scale: Option<f64>) -> &'static [u8] {
    match scale {
        Some(1.0) => include_bytes!("../../docs/design/ui/icons/tray-wait-16.png"),
        Some(1.25) => include_bytes!("../../docs/design/ui/icons/tray-wait-20.png"),
        Some(1.5) => include_bytes!("../../docs/design/ui/icons/tray-wait-24.png"),
        _ => include_bytes!("../../docs/design/ui/icons/tray-wait-32.png"),
    }
}

fn create_tray(
    scale: Option<f64>,
    send: Sender<TrayAction>,
    proxy: EventLoopProxy<UserEvent>,
) -> Result<TrayIcon, Box<dyn std::error::Error + Send + Sync>> {
    let open = MenuItem::new("OpenUTを開く", true, None);
    let quit = MenuItem::new("終了", true, None);
    let menu = Menu::with_items(&[&open, &quit])?;
    let png = eframe::icon_data::from_png_bytes(wait_icon_png(scale))?;
    let icon = Icon::from_rgba(png.rgba, png.width, png.height)?;
    let tray = TrayIconBuilder::new()
        .with_icon(icon)
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_tooltip("OpenUT（待機中）")
        .build()?;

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
            menu_notify(TrayAction::Quit);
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
    Ok(tray)
}

#[cfg(test)]
mod tests {
    use super::wait_icon_png;

    #[test]
    fn notification_icon_uses_the_design_assets_at_supported_scales() {
        for (scale, size) in [
            (Some(1.0), 16),
            (Some(1.25), 20),
            (Some(1.5), 24),
            (Some(2.0), 32),
            (None, 32),
        ] {
            let icon = eframe::icon_data::from_png_bytes(wait_icon_png(scale)).unwrap();
            assert_eq!((icon.width, icon.height), (size, size));
            let (pixels, remainder) = icon.rgba.as_chunks::<4>();
            assert!(remainder.is_empty());
            assert!(pixels.iter().any(|pixel| pixel[3] == 0));
            assert!(pixels.iter().any(|pixel| pixel[3] == 255));
        }
    }
}
