//! Native egui adapter for the platform-independent window frame.

use eframe::egui::{
    self, Align2, Color32, Context, FontId, Id, Order, Pos2, Rect, Sense, Stroke, StrokeKind, Ui,
    Vec2, pos2, vec2,
};

use eframe::egui::{InnerResponse, UiBuilder};
use openut::language::Language;
use openut::text::{common, main_window};
use openut_core::display::Overall;

use crate::ui::window_frame::{
    self as model, BUTTON_WIDTH, Command, HEIGHT, Input, Resize, WindowFrame,
};

const BG: Color32 = Color32::from_rgb(0x14, 0x18, 0x21);
const PANEL_2: Color32 = Color32::from_rgb(0x26, 0x2c, 0x38);
const LINE: Color32 = Color32::from_rgb(0x2f, 0x36, 0x44);
const INK: Color32 = Color32::from_rgb(0xec, 0xef, 0xf4);
const INK_2: Color32 = Color32::from_rgb(0xa2, 0xab, 0xba);
const CLOSE_HOVER: Color32 = Color32::from_rgb(0xc4, 0x2b, 0x1c);
const CLOSE_PRESS: Color32 = Color32::from_rgb(0xa1, 0x25, 0x1a);

pub(super) fn show_if_open<R>(
    ui: &mut Ui,
    open: bool,
    enabled: bool,
    draw: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    // Even an empty egui scope advances the parent by its item spacing.
    open.then(|| ui.add_enabled_ui(enabled, draw).inner)
}

pub(super) fn viewport(
    mut viewport: egui::ViewportBuilder,
    frame: WindowFrame,
) -> egui::ViewportBuilder {
    if let Some(size) = viewport.inner_size {
        viewport = viewport.with_inner_size(frame.client_size([size.x, size.y]));
    }
    if let Some(size) = viewport.min_inner_size {
        viewport = viewport.with_min_inner_size(frame.client_size([size.x, size.y]));
    }
    viewport.with_decorations(frame == WindowFrame::System)
}

/// Content publishes only presentation state; the frame keeps it outside the drag rectangle.
pub(super) fn release_banner(context: &Context, shown: bool, modal: bool) {
    context.data_mut(|data| data.insert_temp(Id::unique("release-banner"), (shown, modal)));
}

pub(super) fn take_release_open(context: &Context) -> bool {
    context
        .data_mut(|data| data.remove_temp::<bool>(Id::unique("release-open-version")))
        .unwrap_or(false)
}

fn update_banner(ui: &mut Ui, language: Language, strip: Rect, scale: f32) -> Option<Rect> {
    let (shown, modal) = ui
        .ctx()
        .data(|data| data.get_temp::<(bool, bool)>(Id::unique("release-banner")))
        .unwrap_or_default();
    if !shown {
        return None;
    }
    let text = main_window::new_version(language);
    let galley =
        ui.painter()
            .layout_no_wrap(text.to_owned(), FontId::proportional(13.0 * scale), INK_2);
    let size = vec2(
        (8.0 + 14.0 + 6.0 + 10.0) * scale + galley.size().x,
        24.0 * scale,
    );
    let rect = Rect::from_min_size(
        strip.right_top() - vec2((3.0 * BUTTON_WIDTH + 12.0) * scale + size.x, -4.0 * scale),
        size,
    );
    let response = ui
        .interact(rect, Id::unique("release-banner-button"), Sense::CLICK)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, text));
    if response.hovered() {
        ui.painter().rect_filled(rect, 6, PANEL_2);
    }
    ui.painter().rect_stroke(
        rect,
        6,
        Stroke::new(scale, Color32::from_rgb(0x6f, 0x7b, 0x8f)),
        StrokeKind::Inside,
    );
    let origin = rect.left_center() + vec2(8.0, -7.0) * scale;
    let p = |x, y| origin + vec2(x, y) * scale;
    let ink = if response.hovered() { INK } else { INK_2 };
    for segment in [
        [p(7.0, 2.0), p(7.0, 8.5)],
        [p(3.8, 5.6), p(7.0, 8.8)],
        [p(7.0, 8.8), p(10.2, 5.6)],
        [p(2.5, 11.8), p(11.5, 11.8)],
    ] {
        ui.painter()
            .line_segment(segment, Stroke::new(1.4 * scale, ink));
    }
    ui.painter().galley(
        pos2(
            origin.x + 20.0 * scale,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        ink,
    );
    if response.clicked() && !modal {
        ui.ctx()
            .data_mut(|data| data.insert_temp(Id::unique("release-open-version"), true));
        ui.ctx().request_repaint();
    }
    Some(rect)
}

pub(super) struct Frame {
    mode: WindowFrame,
    texture: Option<(u32, egui::TextureHandle)>,
    close_frame: Option<u64>,
}

impl Frame {
    pub(super) fn new(mode: WindowFrame) -> Self {
        Self {
            mode,
            texture: None,
            close_frame: None,
        }
    }

    pub(super) fn reserve(&self, ui: &mut Ui) {
        let height = self.mode.height() / ui.ctx().zoom_factor();
        ui.ctx()
            .data_mut(|data| data.insert_temp(height_id(), height));
        if self.mode == WindowFrame::Custom {
            egui::Panel::top("window-frame-space")
                .exact_size(height)
                .show_separator_line(false)
                .frame(egui::Frame::NONE.fill(BG))
                .show(ui, |_| {});
        }
    }

    /// Draw after the content so the strip remains above any modal dialog.
    pub(super) fn show(&mut self, ui: &mut Ui, language: Language, overall: Overall) -> bool {
        let ctx = ui.ctx();
        let zoom = ctx.zoom_factor();
        let scale = zoom.recip();
        let close_requested = ctx.input(|input| input.viewport().close_requested());
        let mut input = Input {
            close_requested,
            ..Input::default()
        };
        if self.mode == WindowFrame::Custom {
            self.update_texture(ctx, overall);
            let viewport = ctx.content_rect();
            let strip = Rect::from_min_size(viewport.min, vec2(viewport.width(), HEIGHT * scale));
            input.maximized = ctx.input(|input| input.viewport().maximized.unwrap_or(false));
            input.resize = ctx
                .input(|state| state.pointer.hover_pos())
                .and_then(|point| {
                    model::resize_at(
                        [viewport.width() * zoom, viewport.height() * zoom],
                        [
                            (point.x - viewport.min.x) * zoom,
                            (point.y - viewport.min.y) * zoom,
                        ],
                        input.maximized,
                    )
                });
            input.primary_pressed =
                ctx.input(|state| state.pointer.button_pressed(egui::PointerButton::Primary));
            let area = egui::Area::new(Id::unique("window-frame-controls"))
                .order(Order::Foreground)
                .fixed_pos(strip.min)
                .default_size(strip.size())
                .sense(Sense::hover())
                .movable(false)
                .fade_in(false);
            ctx.move_to_top(area.layer());
            area.show(ctx, |ui| {
                ui.set_min_size(strip.size());
                ui.set_clip_rect(strip);
                ui.painter().rect_filled(strip, 0.0, BG);
                if let Some((_, texture)) = &self.texture {
                    let rect = Rect::from_min_size(
                        strip.min + vec2(20.0, 8.0) * scale,
                        Vec2::splat(16.0 * scale),
                    );
                    ui.painter().image(
                        texture.id(),
                        rect,
                        Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                }
                ui.painter().text(
                    strip.min + vec2(44.0, 16.0) * scale,
                    Align2::LEFT_CENTER,
                    "OpenUT",
                    FontId::proportional(12.0 * scale),
                    INK_2,
                );
                let update_rect = update_banner(ui, language, strip, scale);
                let drag_rect = Rect::from_min_max(
                    strip.min,
                    pos2(
                        update_rect.map_or(strip.right() - 3.0 * BUTTON_WIDTH * scale, |rect| {
                            rect.left()
                        }),
                        strip.bottom(),
                    ),
                );
                let response = ui.interact(
                    drag_rect,
                    Id::unique("window-frame-drag"),
                    Sense::CLICK | Sense::DRAG,
                );
                input.double_clicked = response.double_clicked_by(egui::PointerButton::Primary);
                input.drag_started = response.drag_started_by(egui::PointerButton::Primary);
                for (index, (name, glyph)) in [
                    (main_window::minimize(language), Glyph::Minimize),
                    (
                        if input.maximized {
                            main_window::restore(language)
                        } else {
                            main_window::maximize(language)
                        },
                        Glyph::Maximize(input.maximized),
                    ),
                    (common::quit(language), Glyph::Close),
                ]
                .into_iter()
                .enumerate()
                {
                    let rect = Rect::from_min_size(
                        strip.right_top() - vec2((3 - index) as f32 * BUTTON_WIDTH * scale, 0.0),
                        vec2(BUTTON_WIDTH, HEIGHT) * scale,
                    );
                    let clicked = button(ui, rect, name, glyph, input.resize.is_some(), scale);
                    match index {
                        0 => input.minimize_clicked = clicked,
                        1 => input.maximize_clicked = clicked,
                        _ => input.close_clicked = clicked,
                    }
                }
            });
            if let Some(direction) = input.resize {
                ctx.set_cursor_icon(cursor(direction));
            }
        }
        let output = model::commands(input);
        for command in output.commands {
            ctx.send_viewport_cmd(match command {
                Command::CancelClose => egui::ViewportCommand::CancelClose,
                Command::Minimize => egui::ViewportCommand::Minimized(true),
                Command::Maximize(value) => egui::ViewportCommand::Maximized(value),
                Command::StartDrag => egui::ViewportCommand::StartDrag,
                Command::BeginResize(direction) => {
                    egui::ViewportCommand::BeginResize(resize_direction(direction))
                }
            });
        }
        let frame_nr = ctx.cumulative_frame_nr();
        let close = output.close && self.close_frame != Some(frame_nr);
        if close {
            self.close_frame = Some(frame_nr);
        }
        close
    }

    fn update_texture(&mut self, ctx: &Context, overall: Overall) {
        // The strip uses physical 16px at native 100% DPI, independent of
        // egui's content zoom. Only the source resolution changes with DPI.
        let native_scale = f64::from(ctx.pixels_per_point() / ctx.zoom_factor());
        let png = crate::ui::icons::select(overall, Some(native_scale)).frame;
        if self
            .texture
            .as_ref()
            .is_some_and(|(size, _)| *size == png.size)
        {
            return;
        }
        if let Ok(icon) = eframe::icon_data::from_png_bytes(png.bytes) {
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [icon.width as usize, icon.height as usize],
                &icon.rgba,
            );
            self.texture = Some((
                png.size,
                ctx.load_texture("window-frame-mark", image, egui::TextureOptions::LINEAR),
            ));
        }
    }
}

#[derive(Clone, Copy)]
enum Glyph {
    Minimize,
    Maximize(bool),
    Close,
}

fn button(ui: &mut Ui, rect: Rect, name: &str, glyph: Glyph, resizing: bool, scale: f32) -> bool {
    // The native frame controls deliberately do not join keyboard Tab navigation.
    let response = ui.interact(
        rect,
        Id::unique(("window-frame-button", name)),
        Sense::CLICK,
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    let hovered = response.hovered() && !resizing;
    let pressed = response.is_pointer_button_down_on() && !resizing;
    let close = matches!(glyph, Glyph::Close);
    let fill = if pressed {
        if close { CLOSE_PRESS } else { LINE }
    } else if hovered {
        if close { CLOSE_HOVER } else { PANEL_2 }
    } else {
        BG
    };
    let ink = if close && (pressed || hovered) {
        Color32::WHITE
    } else if hovered {
        INK
    } else {
        INK_2
    };
    ui.painter().rect_filled(rect, 0.0, fill);
    let origin = rect.center() - Vec2::splat(8.0 * scale);
    let p = ui.painter();
    let stroke = Stroke::new(1.4 * scale, ink);
    let line = |points: &[[f32; 2]]| {
        p.add(egui::Shape::line(
            points
                .iter()
                .map(|[x, y]| origin + vec2(*x, *y) * scale)
                .collect(),
            stroke,
        ));
    };
    match glyph {
        Glyph::Minimize => line(&[[3.5, 8.0], [12.5, 8.0]]),
        Glyph::Maximize(false) => {
            p.rect_stroke(
                Rect::from_min_max(
                    origin + vec2(3.5, 3.5) * scale,
                    origin + vec2(12.5, 12.5) * scale,
                ),
                scale,
                stroke,
                StrokeKind::Middle,
            );
        }
        Glyph::Maximize(true) => {
            p.rect_stroke(
                Rect::from_min_max(
                    origin + vec2(3.5, 5.5) * scale,
                    origin + vec2(10.5, 12.5) * scale,
                ),
                scale,
                stroke,
                StrokeKind::Middle,
            );
            line(&[
                [5.5, 5.5],
                [5.5, 3.5],
                [12.5, 3.5],
                [12.5, 10.5],
                [10.5, 10.5],
            ]);
        }
        Glyph::Close => {
            line(&[[4.0, 4.0], [12.0, 12.0]]);
            line(&[[12.0, 4.0], [4.0, 12.0]]);
        }
    }
    let clicked = response.clicked_by(egui::PointerButton::Primary) && !resizing;
    if hovered {
        response.on_hover_ui(|ui| {
            ui.label(egui::RichText::new(name).font(FontId::proportional(13.0 * scale)));
        });
    }
    clicked
}

fn cursor(direction: Resize) -> egui::CursorIcon {
    match direction {
        Resize::North => egui::CursorIcon::ResizeNorth,
        Resize::NorthEast => egui::CursorIcon::ResizeNorthEast,
        Resize::East => egui::CursorIcon::ResizeEast,
        Resize::SouthEast => egui::CursorIcon::ResizeSouthEast,
        Resize::South => egui::CursorIcon::ResizeSouth,
        Resize::SouthWest => egui::CursorIcon::ResizeSouthWest,
        Resize::West => egui::CursorIcon::ResizeWest,
        Resize::NorthWest => egui::CursorIcon::ResizeNorthWest,
    }
}

fn resize_direction(direction: Resize) -> egui::viewport::ResizeDirection {
    match direction {
        Resize::North => egui::viewport::ResizeDirection::North,
        Resize::NorthEast => egui::viewport::ResizeDirection::NorthEast,
        Resize::East => egui::viewport::ResizeDirection::East,
        Resize::SouthEast => egui::viewport::ResizeDirection::SouthEast,
        Resize::South => egui::viewport::ResizeDirection::South,
        Resize::SouthWest => egui::viewport::ResizeDirection::SouthWest,
        Resize::West => egui::viewport::ResizeDirection::West,
        Resize::NorthWest => egui::viewport::ResizeDirection::NorthWest,
    }
}

fn height_id() -> Id {
    Id::unique("window-frame-height")
}

pub(in crate::ui) fn content_rect(ctx: &Context) -> Rect {
    let mut rect = ctx.content_rect();
    rect.min.y += ctx.data(|data| data.get_temp::<f32>(height_id()).unwrap_or(0.0));
    rect
}

/// Keep egui's modal focus and Escape handling, with a backdrop confined below
/// the custom frame. The area anchor is relative to the same content rectangle.
pub(super) fn show_modal<T>(
    ui: &Ui,
    modal: egui::Modal,
    content: impl FnOnce(&mut Ui) -> T,
) -> egui::ModalResponse<T> {
    let ctx = ui.ctx();
    let egui::Modal {
        area,
        backdrop_color,
        frame,
    } = modal;
    let area = area.constrain_to(content_rect(ctx));
    let is_top_modal = ctx.memory_mut(|memory| {
        memory.set_modal_layer(area.layer());
        memory.top_modal_layer() == Some(area.layer())
    });
    let any_popup_open = egui::Popup::is_any_open(ctx);
    let InnerResponse {
        inner: (inner, backdrop_response),
        response,
    } = area.show(ctx, |ui| {
        let rect = content_rect(ctx);
        ui.painter().rect_filled(rect, 0.0, backdrop_color);
        let backdrop_response = ui.interact(
            rect,
            ui.scope_id().with("content-backdrop"),
            Sense::CLICK | Sense::DRAG,
        );
        let inner = ui
            .scope_builder(UiBuilder::new().sense(Sense::CLICK | Sense::DRAG), |ui| {
                frame
                    .unwrap_or_else(|| egui::Frame::popup(ui.style()))
                    .show(ui, content)
                    .inner
            })
            .inner;
        (inner, backdrop_response)
    });
    egui::ModalResponse {
        response,
        backdrop_response,
        inner,
        is_top_modal,
        any_popup_open,
    }
}

#[cfg(test)]
mod tests;
