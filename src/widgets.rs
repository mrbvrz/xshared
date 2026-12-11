//! Reusable Cukup-styled egui widgets.

use eframe::egui::{
    self, Color32, CornerRadius, Frame, Margin, RichText, Stroke, Vec2,
};
use crate::motion::*;
use crate::tabler;
use crate::tabler::tabler_icon;
use crate::theme::*;

pub(crate) fn tile_frame(fill: Color32, padding_x: i8, padding_y: i8) -> Frame {
    Frame::NONE
        .fill(fill)
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(padding_x, padding_y))
}

pub(crate) fn dialog_frame(fill: Color32, padding_x: i8, padding_y: i8) -> Frame {
    Frame::NONE
        .fill(fill)
        .corner_radius(CornerRadius::same(18))
        .inner_margin(Margin::symmetric(padding_x, padding_y))
}

pub(crate) fn paint_capsule_button_chrome(
    ui: &egui::Ui,
    rect: egui::Rect,
    fill: Color32,
    hover_t: f32,
    hover_rgb: (u8, u8, u8),
) {
    let is_light_fill = (fill.r() as u16 + fill.g() as u16 + fill.b() as u16) > 540;
    let base_rim = if is_light_fill {
        Color32::from_rgba_unmultiplied(34, 30, 27, 16)
    } else {
        Color32::from_rgba_unmultiplied(255, 255, 255, 14)
    };
    let hover_rim = Color32::from_rgba_unmultiplied(hover_rgb.0, hover_rgb.1, hover_rgb.2, 68);
    let rim_color = lerp_color(base_rim, hover_rim, hover_t);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(255),
        Stroke::new(0.65, rim_color),
        egui::StrokeKind::Inside,
    );
}

pub(crate) fn tile_button(
    ui: &mut egui::Ui,
    fill: Color32,
    padding_x: i8,
    padding_y: i8,
    add_contents: impl FnOnce(&mut egui::Ui),
) -> egui::Response {
    let hover_mem_id = ui.next_auto_id().with("btn_micro_hover");
    let prev_hovered = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(hover_mem_id))
        .unwrap_or(false);
    let hover_t = animate_spring_f32(
        ui.ctx(),
        hover_mem_id,
        if prev_hovered { 1.0 } else { 0.0 },
        32.0,
        0.82,
        Some(if prev_hovered { 1.0 } else { 0.0 }),
    )
    .clamp(0.0, 1.0);

    let bright_target = Color32::from_rgb(
        fill.r().saturating_add(20),
        fill.g().saturating_add(18),
        fill.b().saturating_add(16),
    );
    let animated_fill = lerp_color(fill, bright_target, hover_t);

    let inner = Frame::NONE
        .fill(animated_fill)
        .corner_radius(CornerRadius::same(255))
        .shadow(egui::Shadow {
            offset: [0, 3],
            blur: 10,
            spread: 0,
            color: Color32::from_rgba_unmultiplied(0, 0, 0, 56),
        })
        .inner_margin(Margin::symmetric(padding_x.max(12), padding_y))
        .show(ui, |ui| {
            ui.style_mut().interaction.selectable_labels = false;
            ui.horizontal(|ui| {
                add_contents(ui);
            });
        });
    let resp = ui.interact(inner.response.rect, inner.response.id, egui::Sense::click());
    ui.ctx()
        .data_mut(|d| d.insert_temp(hover_mem_id, resp.hovered()));

    paint_capsule_button_chrome(ui, inner.response.rect, fill, hover_t, (232, 125, 75));

    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

pub(crate) fn tile_button_with_shadow(
    ui: &mut egui::Ui,
    fill: Color32,
    padding_x: i8,
    padding_y: i8,
    shadow: egui::Shadow,
    add_contents: impl FnOnce(&mut egui::Ui),
) -> egui::Response {
    let hover_mem_id = ui.next_auto_id().with("btn_micro_hover");
    let prev_hovered = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(hover_mem_id))
        .unwrap_or(false);
    let hover_t = animate_spring_f32(
        ui.ctx(),
        hover_mem_id,
        if prev_hovered { 1.0 } else { 0.0 },
        32.0,
        0.82,
        Some(if prev_hovered { 1.0 } else { 0.0 }),
    )
    .clamp(0.0, 1.0);

    let bright_target = Color32::from_rgb(
        fill.r().saturating_add(20),
        fill.g().saturating_add(18),
        fill.b().saturating_add(16),
    );
    let animated_fill = lerp_color(fill, bright_target, hover_t);

    let inner = Frame::NONE
        .fill(animated_fill)
        .corner_radius(CornerRadius::same(255))
        .inner_margin(Margin::symmetric(padding_x.max(12), padding_y))
        .shadow(shadow)
        .show(ui, |ui| {
            ui.style_mut().interaction.selectable_labels = false;
            ui.horizontal(|ui| {
                add_contents(ui);
            });
        });
    let resp = ui.interact(inner.response.rect, inner.response.id, egui::Sense::click());
    ui.ctx()
        .data_mut(|d| d.insert_temp(hover_mem_id, resp.hovered()));

    paint_capsule_button_chrome(ui, inner.response.rect, fill, hover_t, (255, 255, 255));

    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

pub(crate) fn board_text_input(
    ui: &mut egui::Ui,
    p: &CukupBoardPalette,
    text: &mut String,
    width: f32,
    password: bool,
    hint: &str,
) -> egui::Response {
    board_text_input_sized(ui, p, text, width, 5, 14.0, 12.5, password, hint)
}

pub(crate) fn board_text_input_sized(
    ui: &mut egui::Ui,
    p: &CukupBoardPalette,
    text: &mut String,
    width: f32,
    padding_y: i8,
    min_h: f32,
    font_size: f32,
    password: bool,
    hint: &str,
) -> egui::Response {
    let mut edit_resp: Option<egui::Response> = None;
    let inner = Frame::NONE
        .fill(p.tile_alt)
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(9, padding_y))
        .show(ui, |ui| {
            ui.set_min_height(min_h);
            ui.horizontal(|ui| {
                let mut te = egui::TextEdit::singleline(text)
                    .frame(false)
                    .font(egui::FontId::proportional(font_size))
                    .text_color(p.ink)
                    .password(password)
                    .margin(Margin::ZERO)
                    .desired_width((width - 18.0).max(24.0));
                if !hint.is_empty() {
                    te = te.hint_text(RichText::new(hint).size(font_size - 0.5).color(p.ink_muted));
                }
                edit_resp = Some(ui.add(te));
            });
        });

    let frame_rect = inner.response.rect;
    let resp = edit_resp.unwrap_or(inner.response);
    let focused = resp.has_focus();
    let border_color = if focused {
        p.accent
    } else if resp.hovered() {
        p.ink_muted
    } else {
        p.tile_active
    };
    let border_width = if focused { 1.4 } else { 1.0 };
    ui.painter().rect_stroke(
        frame_rect,
        CornerRadius::same(8),
        Stroke::new(border_width, border_color),
        egui::StrokeKind::Inside,
    );
    resp
}

pub(crate) fn board_password_input(
    ui: &mut egui::Ui,
    p: &CukupBoardPalette,
    text: &mut String,
    show_password: &mut bool,
    width: f32,
    hint: &str,
) -> egui::Response {
    let mut edit_resp: Option<egui::Response> = None;
    let inner = Frame::NONE
        .fill(p.tile_alt)
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(9, 5))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let mut te = egui::TextEdit::singleline(text)
                    .frame(false)
                    .font(egui::FontId::proportional(12.5))
                    .text_color(p.ink)
                    .password(!*show_password)
                    .margin(Margin::ZERO)
                    .desired_width((width - 42.0).max(40.0));
                if !hint.is_empty() {
                    te = te.hint_text(RichText::new(hint).size(12.0).color(p.ink_muted));
                }
                edit_resp = Some(ui.add(te));

                let eye_icon = if *show_password { "eye-off" } else { "eye" };
                let eye_color = if *show_password { p.accent } else { p.ink_soft };
                let eye_resp = ui
                    .scope_builder(egui::UiBuilder::new().sense(egui::Sense::click()), |ui| {
                        tabler_icon(ui, eye_icon, 15.0, eye_color);
                    })
                    .response;
                if eye_resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if eye_resp.clicked() {
                    *show_password = !*show_password;
                }
            });
        });

    let frame_rect = inner.response.rect;
    let resp = edit_resp.unwrap_or(inner.response);
    let focused = resp.has_focus();
    let border_color = if focused {
        p.accent
    } else if resp.hovered() {
        p.ink_muted
    } else {
        p.tile_active
    };
    let border_width = if focused { 1.4 } else { 1.0 };
    ui.painter().rect_stroke(
        frame_rect,
        CornerRadius::same(8),
        Stroke::new(border_width, border_color),
        egui::StrokeKind::Inside,
    );
    resp
}

pub(crate) fn board_checkbox(
    ui: &mut egui::Ui,
    p: &CukupBoardPalette,
    checked: &mut bool,
    label: &str,
) -> bool {
    let id = ui.make_persistent_id(label);
    let mut changed = false;

    let resp = ui
        .scope_builder(egui::UiBuilder::new().sense(egui::Sense::click()), |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (box_rect, _) = ui.allocate_exact_size(Vec2::splat(16.0), egui::Sense::hover());
                let anim_t = ui.ctx().animate_bool_responsive(id, *checked);
                let fill = lerp_color(p.tile_alt, p.accent, anim_t);
                let border_c = lerp_color(p.ink_muted, p.accent, anim_t);

                ui.painter()
                    .rect_filled(box_rect, CornerRadius::same(4), fill);
                ui.painter().rect_stroke(
                    box_rect,
                    CornerRadius::same(4),
                    Stroke::new(1.25, border_c),
                    egui::StrokeKind::Inside,
                );

                if *checked {
                    let hex = tabler::color_to_hex(p.accent_ink);
                    let uri = format!("bytes://tabler/check-{}.svg", hex);
                    let bytes = tabler::tabler_svg_bytes("check", p.accent_ink);
                    ui.put(
                        box_rect.shrink(2.0),
                        egui::Image::from_bytes(uri, bytes).fit_to_exact_size(Vec2::splat(12.0)),
                    );
                }

                ui.label(RichText::new(label).size(12.5).color(p.ink));
            });
        })
        .response;

    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if resp.clicked() {
        *checked = !*checked;
        changed = true;
    }
    changed
}
