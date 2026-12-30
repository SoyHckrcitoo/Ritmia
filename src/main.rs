//! Ritmia: aprende Keys (piano) y Pads (finger drumming) tocando de verdad.
//! App nativa Rust + egui (glow/OpenGL), sin Electron ni navegador oculto.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod audio;
mod device;
mod latency;
mod lessons;
mod logic;
mod midi;
mod profile;
mod scoring;
mod songs;
mod update;

use eframe::egui;

/// Icono de ventana generado proceduralmente en memoria (RGBA):
/// teclas de piano + pads + onda, sobrio sobre fondo oscuro.
/// (El repo solo lleva texto: assets/icon.svg es la versión vectorial.)
fn procedural_icon() -> egui::IconData {
    let size = 128usize;
    let mut rgba = vec![0u8; size * size * 4];
    let mut set = |x: usize, y: usize, c: (u8, u8, u8)| {
        if x < size && y < size {
            let i = (y * size + x) * 4;
            rgba[i] = c.0;
            rgba[i + 1] = c.1;
            rgba[i + 2] = c.2;
            rgba[i + 3] = 255;
        }
    };
    let bg = (20, 23, 28);
    let white = (232, 230, 223);
    let dark = (35, 39, 47);
    let teal = (45, 212, 191);
    let orange = (245, 158, 11);
    for y in 0..size {
        for x in 0..size {
            set(x, y, bg);
        }
    }
    // Teclas blancas (izquierda).
    for k in 0..3 {
        let x0 = 14 + k * 16;
        for y in 26..98 {
            for x in x0..x0 + 13 {
                set(x, y, white);
            }
        }
    }
    // Teclas negras.
    for k in 0..2 {
        let x0 = 24 + k * 16;
        for y in 26..72 {
            for x in x0..x0 + 9 {
                set(x, y, dark);
            }
        }
    }
    // Pads 2×2 (derecha).
    let pads = [(70, 26, teal), (94, 26, (23, 94, 86)), (70, 52, (23, 94, 86)), (94, 52, orange)];
    for (x0, y0, c) in pads {
        for y in y0..y0 + 20 {
            for x in x0..x0 + 20 {
                set(x, y, c);
            }
        }
    }
    // Onda inferior.
    for x in 14..114 {
        let phase = (x as f32 - 14.0) / 100.0 * std::f32::consts::TAU * 2.0;
        let y = 110.0 + phase.sin() * 6.0;
        for dy in -2..=2i32 {
            set(x, (y as i32 + dy).clamp(0, 127) as usize, teal);
        }
    }
    egui::IconData { rgba, width: size as u32, height: size as u32 }
}

fn main() {
    profile::log_line(&format!("inicio Ritmia {}", update::CURRENT_VERSION));
    std::panic::set_hook(Box::new(|info| {
        // Registrar y también enseñar: sustituir el hook por defecto sin
        // imprimir dejaba los cierres sin ninguna pista en consola.
        profile::log_line(&format!("PANIC: {info}"));
        eprintln!("Ritmia se ha cerrado por un error interno: {info}");
    }));
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Ritmia")
            .with_inner_size([1240.0, 820.0])
            .with_min_inner_size([860.0, 600.0])
            .with_icon(procedural_icon()),
        ..Default::default()
    };
    let result = eframe::run_native(
        "Ritmia",
        options,
        Box::new(|cc| {
            let mut visuals = egui::Visuals::dark();
            visuals.panel_fill = app::BG;
            visuals.window_fill = app::BG;
            visuals.override_text_color = Some(app::TEXT);
            visuals.widgets.inactive.bg_fill = egui::Color32::from_rgb(52, 62, 76);
            visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(64, 76, 92);
            visuals.widgets.active.bg_fill = egui::Color32::from_rgb(74, 88, 106);
            visuals.widgets.inactive.fg_stroke = egui::Stroke::new(1.0_f32, app::TEXT);
            visuals.extreme_bg_color = egui::Color32::from_rgb(16, 20, 26);
            visuals.selection.bg_fill = app::TEAL;
            cc.egui_ctx.set_visuals(visuals);
            let mut style = (*cc.egui_ctx.style()).clone();
            style.text_styles.insert(egui::TextStyle::Body, egui::FontId::proportional(15.0));
            style.text_styles.insert(egui::TextStyle::Button, egui::FontId::proportional(15.0));
            cc.egui_ctx.set_style(style);
            Ok(Box::new(app::RitmiaApp::new()))
        }),
    );
    if let Err(e) = result {
        profile::log_line(&format!("error fatal al abrir la ventana: {e}"));
        eprintln!("Ritmia no pudo abrir la ventana: {e}");
        std::process::exit(1);
    }
}
