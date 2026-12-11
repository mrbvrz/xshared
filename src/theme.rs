//! Cukup Themes palette, native vibrancy and bundled-font setup.

use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Stroke,
};

pub(crate) const UNCUT_TTF: &[u8] = include_bytes!("../assets/fonts/UncutSans-Variable.ttf");

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ColorMode {
    System,
    Dark,
    Light,
}

impl ColorMode {
    pub(crate) fn label(&self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }

    pub(crate) fn as_code(&self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    pub(crate) fn from_code(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "dark" => Self::Dark,
            "light" => Self::Light,
            _ => Self::System,
        }
    }

    pub(crate) fn icon_name(&self) -> &'static str {
        match self {
            Self::System => "device-desktop",
            Self::Dark => "moon",
            Self::Light => "sun",
        }
    }

    pub(crate) fn resolve_is_dark(&self, ctx: &egui::Context) -> bool {
        match self {
            Self::Dark => true,
            Self::Light => false,
            Self::System => match ctx.system_theme() {
                Some(egui::Theme::Light) => false,
                Some(egui::Theme::Dark) | None => true,
            },
        }
    }
}

pub(crate) struct CukupBoardPalette {
    pub(crate) is_dark: bool,
    pub(crate) ground: Color32,
    pub(crate) tile: Color32,
    pub(crate) tile_alt: Color32,
    pub(crate) tile_active: Color32,
    pub(crate) ink: Color32,
    pub(crate) ink_soft: Color32,
    pub(crate) ink_muted: Color32,
    pub(crate) accent: Color32,
    pub(crate) accent_ink: Color32,
    pub(crate) success: Color32,
    pub(crate) status_ok: Color32,
    pub(crate) status_err: Color32,
}

impl CukupBoardPalette {
    // Dark uses Cukup Kopi tone steps; Light uses Cukup Terang tone steps.
    #[allow(dead_code)]
    pub(crate) fn from_is_dark(is_dark: bool) -> Self {
        Self::from_is_dark_with_vibrancy(is_dark, false)
    }

    pub(crate) fn from_is_dark_with_vibrancy(is_dark: bool, vibrancy: bool) -> Self {
        if is_dark {
            let ground = if vibrancy {
                Color32::from_rgba_unmultiplied(0x16, 0x14, 0x13, 148)
            } else {
                Color32::from_rgb(0x16, 0x14, 0x13)
            };
            let tile = if vibrancy {
                Color32::from_rgba_unmultiplied(0x1F, 0x1C, 0x1A, 199)
            } else {
                Color32::from_rgb(0x1F, 0x1C, 0x1A)
            };
            let tile_alt = if vibrancy {
                Color32::from_rgba_unmultiplied(0x28, 0x24, 0x21, 219)
            } else {
                Color32::from_rgb(0x28, 0x24, 0x21)
            };
            let tile_active = if vibrancy {
                Color32::from_rgba_unmultiplied(0x34, 0x2E, 0x2A, 240)
            } else {
                Color32::from_rgb(0x34, 0x2E, 0x2A)
            };
            Self {
                is_dark: true,
                ground,
                tile,
                tile_alt,
                tile_active,
                ink: Color32::from_rgb(0xEC, 0xE5, 0xDD),
                ink_soft: Color32::from_rgb(0xC9, 0xBF, 0xB5),
                ink_muted: Color32::from_rgb(0x9E, 0x94, 0x89),
                accent: Color32::from_rgb(0xE8, 0x7D, 0x4B),
                accent_ink: Color32::from_rgb(0x16, 0x14, 0x13),
                success: Color32::from_rgb(0x4E, 0x9F, 0x6E),
                status_ok: Color32::from_rgb(0x7D, 0xAE, 0x72),
                status_err: Color32::from_rgb(0xE0, 0x77, 0x70),
            }
        } else {
            let ground = if vibrancy {
                Color32::from_rgba_unmultiplied(0xFA, 0xF8, 0xF5, 163)
            } else {
                Color32::from_rgb(0xFA, 0xF8, 0xF5)
            };
            let tile = if vibrancy {
                Color32::from_rgba_unmultiplied(0xEF, 0xEC, 0xE6, 204)
            } else {
                Color32::from_rgb(0xEF, 0xEC, 0xE6)
            };
            let tile_alt = if vibrancy {
                Color32::from_rgba_unmultiplied(0xE5, 0xE0, 0xD6, 224)
            } else {
                Color32::from_rgb(0xE5, 0xE0, 0xD6)
            };
            let tile_active = if vibrancy {
                Color32::from_rgba_unmultiplied(0xDA, 0xD3, 0xC6, 242)
            } else {
                Color32::from_rgb(0xDA, 0xD3, 0xC6)
            };
            Self {
                is_dark: false,
                ground,
                tile,
                tile_alt,
                tile_active,
                ink: Color32::from_rgb(0x22, 0x1E, 0x1B),
                ink_soft: Color32::from_rgb(0x4F, 0x48, 0x40),
                ink_muted: Color32::from_rgb(0x66, 0x5E, 0x55),
                accent: Color32::from_rgb(0xB0, 0x4F, 0x12),
                accent_ink: Color32::from_rgb(0xFA, 0xF8, 0xF5),
                success: Color32::from_rgb(0x2F, 0x7D, 0x4E),
                status_ok: Color32::from_rgb(0x1F, 0x61, 0x2E),
                status_err: Color32::from_rgb(0x9E, 0x2A, 0x31),
            }
        }
    }
}

pub(crate) fn apply_native_window_vibrancy(cc: &eframe::CreationContext<'_>) -> bool {
    #[cfg(target_os = "macos")]
    {
        if window_vibrancy::apply_vibrancy(
            cc,
            window_vibrancy::NSVisualEffectMaterial::HudWindow,
            Some(window_vibrancy::NSVisualEffectState::Active),
            Some(16.0),
        )
        .is_ok()
        {
            use objc2_app_kit::{NSView, NSWindowOrderingMode};
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(handle) = cc.window_handle() {
                if let RawWindowHandle::AppKit(appkit) = handle.as_raw() {
                    // window-vibrancy adds NSVisualEffectView as a subview of WinitView, which covers
                    // WinitView's OpenGL surface in AppKit. Move it to WinitView's superview below WinitView.
                    unsafe {
                        let view: &NSView = appkit.ns_view.cast().as_ref();
                        if let (Some(blurred_view), Some(superview)) =
                            (view.viewWithTag(91376254), view.superview())
                        {
                            blurred_view.removeFromSuperview();
                            blurred_view.setFrame(view.frame());
                            superview.addSubview_positioned_relativeTo(
                                &blurred_view,
                                NSWindowOrderingMode::Below,
                                Some(view),
                            );
                        }
                    }
                }
            }
            return true;
        }
    }
    #[cfg(target_os = "windows")]
    {
        if window_vibrancy::apply_acrylic(cc, Some((22, 20, 19, 160))).is_ok() {
            return true;
        }
        if window_vibrancy::apply_mica(cc, Some(true)).is_ok() {
            return true;
        }
    }
    let _ = cc;
    false
}

pub(crate) fn apply_native_vibrancy_to_viewport_title(title: &str, is_dark: bool) -> bool {
    #[cfg(target_os = "macos")]
    {
        use objc2_app_kit::{
            NSAppearance, NSAppearanceCustomization, NSApplication, NSAutoresizingMaskOptions,
            NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState,
            NSVisualEffectView, NSWindowOrderingMode,
        };
        use objc2_foundation::{ns_string, MainThreadMarker};
        if let Some(mtm) = MainThreadMarker::new() {
            let app = NSApplication::sharedApplication(mtm);
            let windows = app.windows();
            for window in windows.iter() {
                if window.title().to_string() == title {
                    let name = if is_dark {
                        ns_string!("NSAppearanceNameVibrantDark")
                    } else {
                        ns_string!("NSAppearanceNameAqua")
                    };
                    if let Some(appearance) = NSAppearance::appearanceNamed(name) {
                        window.setAppearance(Some(&appearance));
                    }
                    if let Some(content_view) = window.contentView() {
                        if let Some(superview) = unsafe { content_view.superview() } {
                            let already_has_vibrancy = superview.viewWithTag(91376254).is_some()
                                || content_view.viewWithTag(91376254).is_some()
                                || superview
                                    .subviews()
                                    .iter()
                                    .any(|v| v.downcast_ref::<NSVisualEffectView>().is_some());
                            if already_has_vibrancy {
                                return true;
                            }
                            let effect_view = NSVisualEffectView::initWithFrame(
                                mtm.alloc::<NSVisualEffectView>(),
                                content_view.frame(),
                            );
                            effect_view.setMaterial(NSVisualEffectMaterial::HUDWindow);
                            effect_view.setState(NSVisualEffectState::Active);
                            effect_view
                                .setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
                            effect_view.setAutoresizingMask(
                                NSAutoresizingMaskOptions::ViewWidthSizable
                                    | NSAutoresizingMaskOptions::ViewHeightSizable,
                            );
                            effect_view.setWantsLayer(true);
                            if let Some(layer) = effect_view.layer() {
                                layer.setCornerRadius(16.0);
                                layer.setMasksToBounds(true);
                            }
                            superview.addSubview_positioned_relativeTo(
                                &effect_view,
                                NSWindowOrderingMode::Below,
                                Some(&content_view),
                            );
                            return true;
                        }
                    }
                }
            }
        }
    }
    let _ = title;
    false
}

pub(crate) fn sync_macos_window_appearance(is_dark: bool) {
    #[cfg(target_os = "macos")]
    {
        use std::sync::atomic::{AtomicI8, Ordering};
        static LAST_THEME: AtomicI8 = AtomicI8::new(-1);
        let next = if is_dark { 1 } else { 0 };
        if LAST_THEME.swap(next, Ordering::Relaxed) == next {
            return;
        }
        use objc2_app_kit::{NSAppearance, NSAppearanceCustomization, NSApplication};
        use objc2_foundation::{ns_string, MainThreadMarker};
        if let Some(mtm) = MainThreadMarker::new() {
            let name = if is_dark {
                ns_string!("NSAppearanceNameVibrantDark")
            } else {
                ns_string!("NSAppearanceNameAqua")
            };
            if let Some(appearance) = NSAppearance::appearanceNamed(name) {
                let app = NSApplication::sharedApplication(mtm);
                for window in app.windows().iter() {
                    window.setAppearance(Some(&appearance));
                }
            }
        }
    }
    let _ = is_dark;
}

pub(crate) fn apply_board_visuals(ctx: &egui::Context, p: &CukupBoardPalette) {
    let mut visuals = if p.is_dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };

    visuals.panel_fill = p.ground;
    visuals.window_fill = p.tile;
    visuals.window_corner_radius = CornerRadius::same(18);
    visuals.window_stroke = Stroke::NONE;
    visuals.menu_corner_radius = CornerRadius::same(14);
    visuals.extreme_bg_color = p.tile_alt;
    visuals.faint_bg_color = p.tile;
    visuals.override_text_color = Some(p.ink);

    visuals.widgets.noninteractive.bg_fill = p.tile;
    visuals.widgets.noninteractive.weak_bg_fill = p.tile;
    visuals.widgets.noninteractive.bg_stroke = Stroke::NONE;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.5, p.ink);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(5);

    visuals.widgets.inactive.bg_fill = p.tile_alt;
    visuals.widgets.inactive.weak_bg_fill = p.tile_alt;
    visuals.widgets.inactive.bg_stroke = Stroke::NONE;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.5, p.ink);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(5);

    visuals.widgets.hovered.bg_fill = p.tile_active;
    visuals.widgets.hovered.weak_bg_fill = p.tile_active;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.5, p.accent);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.5, p.ink);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(5);

    visuals.widgets.active.bg_fill = p.accent;
    visuals.widgets.active.weak_bg_fill = p.accent;
    visuals.widgets.active.bg_stroke = Stroke::NONE;
    visuals.widgets.active.fg_stroke = Stroke::new(1.5, p.accent_ink);
    visuals.widgets.active.corner_radius = CornerRadius::same(5);

    visuals.selection.bg_fill = p.accent;
    visuals.selection.stroke = Stroke::new(1.5, p.accent_ink);

    let mut style = (*ctx.style()).clone();
    style.interaction.selectable_labels = false;
    style.animation_time = 0.22;
    style.visuals = visuals;
    ctx.set_style(style);
}

pub(crate) fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    Color32::from_rgba_unmultiplied(
        (a.r() as f32 * inv + b.r() as f32 * t).round() as u8,
        (a.g() as f32 * inv + b.g() as f32 * t).round() as u8,
        (a.b() as f32 * inv + b.b() as f32 * t).round() as u8,
        (a.a() as f32 * inv + b.a() as f32 * t).round() as u8,
    )
}

pub(crate) fn box_blur_rgba(img: &egui::ColorImage, radius: usize, passes: usize) -> egui::ColorImage {
    let [w, h] = img.size;
    if w == 0 || h == 0 || radius == 0 {
        return img.clone();
    }
    // Downscale by 2x before multi-pass box blur for smooth, wide Gaussian-like blur at instant speed
    let dw = (w / 2).max(1);
    let dh = (h / 2).max(1);
    let mut src = vec![[0u32; 4]; dw * dh];
    for y in 0..dh {
        for x in 0..dw {
            let p = img.pixels[(y * 2).min(h - 1) * w + (x * 2).min(w - 1)];
            src[y * dw + x] = [p.r() as u32, p.g() as u32, p.b() as u32, 255];
        }
    }
    let mut dst = vec![[0u32; 4]; dw * dh];
    let r = radius as isize;

    for _ in 0..passes {
        // Horizontal blur pass
        for y in 0..dh {
            for x in 0..dw {
                let mut acc = [0u32; 3];
                let mut count = 0u32;
                for dx in -r..=r {
                    let nx = (x as isize + dx).clamp(0, dw as isize - 1) as usize;
                    let px = src[y * dw + nx];
                    acc[0] += px[0];
                    acc[1] += px[1];
                    acc[2] += px[2];
                    count += 1;
                }
                dst[y * dw + x] = [acc[0] / count, acc[1] / count, acc[2] / count, 255];
            }
        }
        // Vertical blur pass
        for y in 0..dh {
            for x in 0..dw {
                let mut acc = [0u32; 3];
                let mut count = 0u32;
                for dy in -r..=r {
                    let ny = (y as isize + dy).clamp(0, dh as isize - 1) as usize;
                    let px = dst[ny * dw + x];
                    acc[0] += px[0];
                    acc[1] += px[1];
                    acc[2] += px[2];
                    count += 1;
                }
                src[y * dw + x] = [acc[0] / count, acc[1] / count, acc[2] / count, 255];
            }
        }
    }

    let pixels = src
        .into_iter()
        .map(|px| Color32::from_rgb(px[0] as u8, px[1] as u8, px[2] as u8))
        .collect();
    egui::ColorImage {
        size: [dw, dh],
        pixels,
    }
}

pub(crate) fn setup_uncut_sans(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "UncutSans".to_owned(),
        Arc::new(FontData::from_static(UNCUT_TTF)),
    );
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, "UncutSans".to_owned());
    fonts
        .families
        .entry(FontFamily::Monospace)
        .or_default()
        .insert(0, "UncutSans".to_owned());
    ctx.set_fonts(fonts);
}
