use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use eframe::egui::{self, Context, FontFamily, RichText, ViewportCommand};
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use super::probe_state::ProbeState;

mod fonts;

const TITLE: &str = "OpenUT ウィンドウの試作";
const SAMPLE: &str = "待機中：トラッカーの接続を確認しています";

#[derive(Clone, Copy)]
enum TrayAction {
    Open,
    Quit,
}

struct Probe {
    _tray: TrayIcon,
    actions: Receiver<TrayAction>,
    state: ProbeState,
}

impl eframe::App for Probe {
    fn logic(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        if ctx.input(|input| input.viewport().close_requested()) && self.state.hide_on_close() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        }
        for action in self.actions.try_iter() {
            match action {
                TrayAction::Open if self.state.show() => {
                    ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(ViewportCommand::Focus);
                }
                TrayAction::Open => {}
                TrayAction::Quit => {
                    self.state.quit();
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                    break;
                }
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        ui.heading(TITLE);
        ui.label(format!("ウィンドウを表示した回数：{}", self.state.openings));
        ui.separator();
        ui.label("通常");
        ui.label(RichText::new(SAMPLE).family(FontFamily::Proportional));
        ui.label("太字");
        ui.label(RichText::new(SAMPLE).family(fonts::bold_family()));
    }
}

pub(super) fn run() -> Result<(), String> {
    let font_definitions = fonts::load()?;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_visible(false)
            .with_inner_size([500.0, 210.0]),
        ..Default::default()
    };
    eframe::run_native(
        TITLE,
        options,
        Box::new(move |creation| {
            creation.egui_ctx.set_fonts(font_definitions);
            let (send, actions) = mpsc::channel();
            let tray = create_tray(&creation.egui_ctx, send)?;
            Ok(Box::new(Probe {
                _tray: tray,
                actions,
                state: ProbeState::default(),
            }))
        }),
    )
    .map_err(|error| format!("ウィンドウとトレイの試作を実行できませんでした。{error}"))
}

fn create_tray(
    ctx: &Context,
    send: Sender<TrayAction>,
) -> Result<TrayIcon, Box<dyn std::error::Error + Send + Sync>> {
    let open = MenuItem::new("開く", true, None);
    let quit = MenuItem::new("終了", true, None);
    let menu = Menu::with_items(&[&open, &quit])?;
    let icon = Icon::from_rgba([71, 126, 221, 255].repeat(16 * 16), 16, 16)?;
    let tray = TrayIconBuilder::new()
        .with_icon(icon)
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_tooltip(TITLE)
        .build()?;

    let open_id = open.id().clone();
    let quit_id = quit.id().clone();
    let menu_ctx = ctx.clone();
    let menu_send = send.clone();
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        let action = if event.id == open_id {
            TrayAction::Open
        } else if event.id == quit_id {
            TrayAction::Quit
        } else {
            return;
        };
        if menu_send.send(action).is_ok() {
            menu_ctx.request_repaint();
        }
    })));

    let tray_ctx = ctx.clone();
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
        ) && send.send(TrayAction::Open).is_ok()
        {
            tray_ctx.request_repaint();
        }
    }));
    Ok(tray)
}
