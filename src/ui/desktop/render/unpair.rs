//! Direct row action and the shared broken-link icon for unpairing.

use super::*;

#[cfg(test)]
mod tests;

pub(super) const LABEL: &str = "ペアリングを解除";

pub(super) fn row_bounds(row: Rect) -> Rect {
    Rect::from_min_size(row.right_center() - vec2(52.0, 16.0), vec2(32.0, 32.0))
}

pub(super) fn row(ui: &mut egui::Ui, row: Rect, identity: (usize, usize, u64)) -> bool {
    let bounds = row_bounds(row);
    let response = ui
        .interact(
            bounds,
            ui.scope_id().with(("unpair", identity)),
            Sense::click(),
        )
        .on_hover_text(
            RichText::new(LABEL)
                .font(font(13.0, false))
                .line_height(Some(18.0))
                .color(INK),
        );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, LABEL));
    let highlighted = response.hovered() || response.has_focus();
    if highlighted {
        ui.painter().rect_filled(bounds, 6, PANEL_2);
    }
    icon(
        ui.painter(),
        bounds.center(),
        20.0,
        if highlighted { INK } else { INK_2 },
    );
    focus_ring(ui.painter(), bounds, response.has_focus());
    response.clicked()
}

pub(super) fn busy(ui: &mut egui::Ui, bounds: Rect, size: f32, id: impl egui::AsIdSalt) {
    let id = ui.scope_id().with("unpair-busy").with(id);
    ui.interact(bounds, id, Sense::hover())
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, false, LABEL));
    let mut spinner = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_center_size(bounds.center(), vec2(size, size)))
            .id_salt(id.with("spinner")),
    );
    spinner.add(egui::Spinner::new().size(size).color(INK_2));
}

pub(super) fn icon(painter: &Painter, center: Pos2, size: f32, ink: Color32) {
    let scale = size / 20.0;
    let stroke = Stroke::new(1.7 * scale, ink);
    let point = |x: f32, y: f32| {
        let (x, y) = (x - 10.0, y - 10.0);
        center
            + vec2(
                (x + y) * std::f32::consts::FRAC_1_SQRT_2,
                (y - x) * std::f32::consts::FRAC_1_SQRT_2,
            ) * scale
    };
    for mirror in [false, true] {
        let transform = |x: f32, y: f32| point(if mirror { 20.0 - x } else { x }, y);
        let mut points = vec![transform(8.1, 6.7), transform(5.3, 6.7)];
        for step in 1..=16 {
            let angle = (-90.0 - 180.0 * step as f32 / 16.0).to_radians();
            points.push(transform(5.3 + 3.3 * angle.cos(), 10.0 + 3.3 * angle.sin()));
        }
        points.push(transform(8.1, 13.3));
        painter.add(Shape::line(points, stroke));
    }
    for (from, to) in [((10.0, 2.8), (10.0, 4.8)), ((10.0, 15.2), (10.0, 17.2))] {
        painter.line_segment([point(from.0, from.1), point(to.0, to.1)], stroke);
    }
}
