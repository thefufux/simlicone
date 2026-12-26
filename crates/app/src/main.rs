//! Simlicone : aperçu d'une coulée de silicone multicolore.
//! Usage : simlicone [modèle.stl|obj|projet.simlicone] [--capture image.png [--normale] [--angle radians]
//!                  [--mode incline|retourne|trou]
//!                  [--outil couches|verser|pinceau|batonnet]
//!                  [--animation secondes [--sans-gobelet]]   montre la coulée à cet instant
//!                  [--souhait voulu|obtenu]   peint un exemple, cherche la recette et montre l'un ou l'autre
//!                  [--export base]]   écrit base.png, base.ply, base.obj et base.simlicone

mod app;
mod editor;
mod export;
mod job;
mod presets;
mod project;
mod scene;
mod surface;
mod wish;

use eframe::{egui, egui_wgpu};
use simlicone_core::Method;

fn main() -> eframe::Result {
    let mut model = None;
    let mut capture = None;
    let (mut pitch, mut normal) = (None, false);
    let mut demo = None;
    let mut export = None;
    let mut film_at = None;
    let mut film_cup = true;
    let mut method = None;
    let mut wish = None;
    let mut exact = false;
    let mut clear = Vec::new();
    let mut args = std::env::args_os().skip(1);
    while let Some(a) = args.next() {
        match a.to_str() {
            Some("--capture") => capture = args.next().map(Into::into),
            Some("--export") => export = args.next().map(Into::into),
            Some("--angle") => pitch = args.next().and_then(|v| v.to_str()?.parse().ok()),
            Some("--animation") => film_at = args.next().and_then(|v| v.to_str()?.parse().ok()),
            Some("--sans-gobelet") => film_cup = false,
            Some("--mode") => {
                method = args.next().and_then(|v| match v.to_str()? {
                    "incline" => Some(Method::Tilt),
                    "retourne" => Some(Method::Flip),
                    "trou" => Some(Method::Hole),
                    _ => None,
                })
            }
            Some("--normale") => normal = true,
            Some("--precis") => exact = true,
            // Rangs des couleurs, à partir de 1 : « 1,3 ».
            Some("--transparent") => {
                let list = args.next().and_then(|v| v.into_string().ok()).unwrap_or_default();
                clear = list.split(',').filter_map(|n| n.trim().parse::<usize>().ok()?.checked_sub(1)).collect();
            }
            Some("--souhait") => wish = args.next().map(|v| if v == "voulu" { app::View::Wish } else { app::View::Part }),
            Some("--outil") => {
                demo = args.next().and_then(|v| match v.to_str()? {
                    "couches" => Some(editor::Tool::Layers),
                    "verser" => Some(editor::Tool::Pour),
                    "pinceau" => Some(editor::Tool::Brush),
                    "batonnet" => Some(editor::Tool::Stir),
                    _ => None,
                })
            }
            _ => model = Some(a.into()),
        }
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title("Simlicone").with_inner_size([1420.0, 920.0]).with_min_inner_size([980.0, 620.0]),
        renderer: eframe::Renderer::Wgpu,
        depth_buffer: scene::DEPTH_BITS,
        multisampling: scene::SAMPLES,
        wgpu_options: egui_wgpu::WgpuConfiguration::default(),
        ..Default::default()
    };
    eframe::run_native("Simlicone", options, Box::new(|cc| Ok(Box::new(app::App::new(cc, app::Start { model, capture, export, pitch, normal, demo, clear, film_at, film_cup, method, wish, exact })?))))
}
