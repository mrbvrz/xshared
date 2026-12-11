//! Spring physics and the throughput sparkline painter.

use std::collections::VecDeque;

use eframe::egui::{self, Color32, Stroke};


#[derive(Clone, Copy, Debug)]
pub(crate) struct SecondOrderSpringState {
    pos: f32,
    vel: f32,
    last_time: f64,
}

/// Evaluates a second-order spring-damper differential equation (`x'' + 2 * zeta * omega * x' + omega^2 * (x - target) = 0`)
/// and requests continuous `egui` repaints until both position and velocity settle to equilibrium.
pub(crate) fn animate_spring_f32(
    ctx: &egui::Context,
    id: egui::Id,
    target: f32,
    omega: f32,
    zeta: f32,
    initial_pos: Option<f32>,
) -> f32 {
    let now = ctx.input(|i| i.time);
    let state_id = id.with("spring_2nd_order");
    let prev = ctx.data(|d| d.get_temp::<SecondOrderSpringState>(state_id));

    let mut state = match prev {
        Some(s) => s,
        None => {
            let start = initial_pos.unwrap_or(target);
            let s = SecondOrderSpringState {
                pos: start,
                vel: 0.0,
                last_time: now,
            };
            ctx.data_mut(|d| d.insert_temp(state_id, s));
            if (start - target).abs() > 0.0005 {
                ctx.request_repaint();
            }
            return start;
        }
    };

    let raw_dt = (now - state.last_time) as f32;
    state.last_time = now;

    if raw_dt > 0.0 {
        // Clamp delta time to avoid jump spikes after window suspension, and substep for numerical stability.
        let dt = raw_dt.min(0.05);
        let steps = 4;
        let sub_dt = dt / (steps as f32);
        for _ in 0..steps {
            let disp = state.pos - target;
            let accel = -omega * omega * disp - 2.0 * zeta * omega * state.vel;
            state.vel += accel * sub_dt;
            state.pos += state.vel * sub_dt;
        }
    }

    if (state.pos - target).abs() < 0.0008 && state.vel.abs() < 0.005 {
        state.pos = target;
        state.vel = 0.0;
    } else {
        ctx.request_repaint();
    }

    ctx.data_mut(|d| d.insert_temp(state_id, state));
    state.pos
}

pub(crate) fn reset_spring_f32(ctx: &egui::Context, id: egui::Id, pos: f32) {
    let now = ctx.input(|i| i.time);
    let state_id = id.with("spring_2nd_order");
    ctx.data_mut(|d| {
        d.insert_temp(
            state_id,
            SecondOrderSpringState {
                pos,
                vel: 0.0,
                last_time: now,
            },
        );
    });
}

pub(crate) fn throughput_peak_kbps(history: &VecDeque<(f64, f64)>) -> f64 {
    let mut peak = 0.0_f64;
    for &(up, down) in history.iter() {
        if up.is_finite() && up > peak {
            peak = up;
        }
        if down.is_finite() && down > peak {
            peak = down;
        }
    }
    peak
}

pub(crate) fn paint_dual_throughput_chart(
    painter: &egui::Painter,
    rect: egui::Rect,
    history: &VecDeque<(f64, f64)>,
    up_color: Color32,
    down_color: Color32,
    stroke_width: f32,
    fill_alpha: u8,
) {
    if rect.width() <= 2.0 || rect.height() <= 2.0 || history.is_empty() {
        return;
    }

    let scale_max = throughput_peak_kbps(history).max(1.0);
    let count = history.len();
    let denom = (count.saturating_sub(1)).max(1) as f32;
    let left = rect.left();
    let right = rect.right();
    let top = rect.top() + 1.5;
    let bottom = rect.bottom() - 1.5;
    let usable_w = (right - left).max(1.0);
    let usable_h = (bottom - top).max(1.0);

    let mut up_points = Vec::with_capacity(count);
    let mut down_points = Vec::with_capacity(count);

    for (idx, &(up, down)) in history.iter().enumerate() {
        let x = if count <= 1 {
            right
        } else {
            left + (idx as f32 / denom) * usable_w
        };
        let up_norm = (up.max(0.0) / scale_max).clamp(0.0, 1.0) as f32;
        let down_norm = (down.max(0.0) / scale_max).clamp(0.0, 1.0) as f32;
        up_points.push(egui::pos2(x, bottom - up_norm * usable_h));
        down_points.push(egui::pos2(x, bottom - down_norm * usable_h));
    }

    let draw_area_fill = |points: &[egui::Pos2], color: Color32| {
        if points.len() < 2 || fill_alpha == 0 {
            return;
        }
        let fill_c =
            Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), fill_alpha);
        for pair in points.windows(2) {
            let p0 = pair[0];
            let p1 = pair[1];
            let b0 = egui::pos2(p0.x, bottom);
            let b1 = egui::pos2(p1.x, bottom);
            painter.add(egui::Shape::convex_polygon(
                vec![b0, p0, p1, b1],
                fill_c,
                Stroke::NONE,
            ));
        }
    };

    draw_area_fill(&down_points, down_color);
    draw_area_fill(&up_points, up_color);

    if down_points.len() >= 2 {
        painter.add(egui::epaint::PathShape::line(
            down_points,
            Stroke::new(stroke_width, down_color),
        ));
    }
    if up_points.len() >= 2 {
        painter.add(egui::epaint::PathShape::line(
            up_points,
            Stroke::new(stroke_width, up_color),
        ));
    }
}
