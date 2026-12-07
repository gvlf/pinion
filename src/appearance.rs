use eframe::egui::{
    self, Align2, Button, Color32, CornerRadius, FontId, Frame, Margin, Painter, Pos2, Rect,
    Response, RichText, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, WidgetInfo, WidgetType, pos2,
    vec2,
};

use crate::model::Status;

pub const BG: Color32 = Color32::from_rgb(15, 18, 27);
pub const SIDEBAR: Color32 = Color32::from_rgb(20, 24, 36);
pub const PANEL: Color32 = Color32::from_rgb(23, 28, 42);
pub const FIELD: Color32 = Color32::from_rgb(17, 21, 33);
pub const BORDER: Color32 = Color32::from_rgb(44, 52, 73);
pub const TEXT: Color32 = Color32::from_rgb(239, 242, 255);
pub const MUTED: Color32 = Color32::from_rgb(160, 173, 202);
pub const ACCENT: Color32 = Color32::from_rgb(140, 164, 255);
pub const ACCENT_BG: Color32 = Color32::from_rgb(39, 51, 91);
pub const GREEN: Color32 = Color32::from_rgb(111, 223, 180);
pub const AMBER: Color32 = Color32::from_rgb(244, 191, 122);
pub const RED: Color32 = Color32::from_rgb(255, 145, 161);

pub fn apply(context: &egui::Context) {
    let mut style = egui::Style::default();
    let mut visuals = egui::Visuals::dark();
    visuals.override_text_color = Some(TEXT);
    visuals.weak_text_color = Some(MUTED);
    visuals.panel_fill = BG;
    visuals.window_fill = PANEL;
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.window_corner_radius = CornerRadius::same(12);
    visuals.extreme_bg_color = FIELD;
    visuals.text_edit_bg_color = Some(FIELD);
    visuals.selection.bg_fill = ACCENT_BG;
    visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.inactive.bg_fill = PANEL;
    visuals.widgets.inactive.weak_bg_fill = PANEL;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.widgets.hovered.bg_fill = ACCENT_BG;
    visuals.widgets.hovered.weak_bg_fill = ACCENT_BG;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.active.bg_fill = ACCENT_BG;
    visuals.widgets.active.weak_bg_fill = ACCENT_BG;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    style.visuals = visuals;
    style.spacing.item_spacing = vec2(8.0, 8.0);
    style.spacing.button_padding = vec2(12.0, 7.0);
    style.spacing.interact_size.y = 31.0;
    context.set_theme(egui::Theme::Dark);
    context.set_style_of(egui::Theme::Dark, style);
}

pub fn card() -> Frame {
    Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(10)
}

pub fn panel(fill: Color32, margin: i8) -> Frame {
    Frame::new().fill(fill).inner_margin(Margin::same(margin))
}

pub fn primary(label: &str) -> Button<'_> {
    Button::new(RichText::new(label).size(14.0).strong().color(BG))
        .fill(ACCENT)
        .stroke(Stroke::NONE)
        .corner_radius(7)
        .min_size(vec2(0.0, 35.0))
}

pub fn status_color(status: Status) -> Color32 {
    match status {
        Status::Active => ACCENT,
        Status::Complete => GREEN,
        Status::Paused => AMBER,
        Status::Error => RED,
        Status::Waiting | Status::Removed => MUTED,
    }
}

pub fn progress(painter: &Painter, rect: Rect, fraction: f32, color: Color32) {
    painter.rect_filled(rect, 3, BORDER);
    if fraction > 0.0 {
        let filled = Rect::from_min_size(
            rect.min,
            vec2((fraction * rect.width()).max(4.0), rect.height()),
        );
        painter.rect_filled(filled, 3, color);
    }
}

#[derive(Clone, Copy)]
pub enum Icon {
    Download,
    Layers,
    Check,
    Alert,
    Settings,
    File,
    Close,
}

impl Icon {
    pub fn draw(self, painter: &Painter, center: Pos2, size: f32, color: Color32) {
        let at = |x, y| center + vec2(x, y) * (size / 24.0);
        let stroke = Stroke::new(if size < 20.0 { 1.5_f32 } else { 1.8_f32 }, color);
        let line = |points: &[(f32, f32)]| {
            painter.add(Shape::line(
                points.iter().map(|&(x, y)| at(x, y)).collect(),
                stroke,
            ));
        };
        match self {
            Self::Download => {
                line(&[(0., -9.), (0., 4.)]);
                line(&[(-5., -1.), (0., 4.), (5., -1.)]);
                line(&[(-8., 4.), (-8., 8.), (8., 8.), (8., 4.)]);
            }
            Self::Layers => {
                for y in [-7., 0., 7.] {
                    painter.circle_filled(at(-7., y), 1.1, color);
                    line(&[(-2., y), (8., y)]);
                }
            }
            Self::Check => line(&[(-8., 0.), (-2., 6.), (8., -6.)]),
            Self::Alert => {
                painter.circle_stroke(center, size * 0.36, stroke);
                line(&[(0., -4.), (0., 1.)]);
                painter.circle_filled(at(0., 5.), 0.8, color);
            }
            Self::Settings => {
                for (y, x) in [(-6., -3.), (0., 4.), (6., 0.)] {
                    line(&[(-8., y), (8., y)]);
                    painter.circle_filled(at(x, y), 2.0, color);
                }
            }
            Self::File => {
                line(&[
                    (-6., 8.),
                    (-6., -8.),
                    (2., -8.),
                    (6., -4.),
                    (6., 8.),
                    (-6., 8.),
                ]);
                line(&[(2., -8.), (2., -4.), (6., -4.)]);
            }
            Self::Close => {
                line(&[(-5., -5.), (5., 5.)]);
                line(&[(5., -5.), (-5., 5.)]);
            }
        }
    }
}

pub fn icon_button(ui: &mut Ui, icon: Icon, label: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), label));
    if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, 6, ACCENT_BG);
    }
    icon.draw(ui.painter(), rect.center(), 18.0, MUTED);
    response
        .on_hover_text(label)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn nav_item(ui: &mut Ui, icon: Icon, label: &str, selected: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 37.0), Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::SelectableLabel,
            ui.is_enabled(),
            selected,
            label,
        )
    });
    let color = if selected { ACCENT } else { MUTED };
    if selected || response.hovered() || response.has_focus() {
        ui.painter()
            .rect_filled(rect, 7, if selected { ACCENT_BG } else { BORDER });
    }
    icon.draw(
        ui.painter(),
        pos2(rect.left() + 17.0, rect.center().y),
        18.0,
        color,
    );
    ui.painter().text(
        pos2(rect.left() + 34.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(14.0),
        if selected { TEXT } else { MUTED },
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn row_focus(ui: &Ui, rect: Rect, response: &Response) {
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect.shrink(1.0),
            5,
            Stroke::new(1.0_f32, ACCENT),
            StrokeKind::Inside,
        );
    }
}
