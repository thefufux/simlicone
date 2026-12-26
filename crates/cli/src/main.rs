//! Coulée d'essai sans interface : mesure le temps, le volume et dessine des coupes.
//! Usage : simlicone-cli [--dx 2] [--dt 2.5] [--dt-gobelet 5] [--iters 20] [--pour 20] [--drain 8]
//!         [--visc 5000] [--fall 100] [--radius 2] [--images 0] [--model exemple|fichier] [--out dossier]
//!         [--mode incline|retourne|trou] [--trou 15]
//!         [--faces dossier] compare les faces des essais A et B à une autre finesse (dossier de --out)
//!         simlicone-cli --disque 90x15 fichier.stl   (pièce des coulées tests, en mm)
//!         simlicone-cli --model m --dx 2 --recette dossier [--note dossier --dx-note 1.4] [--versements 4]
//!            inverse des motifs types sur une coulée enregistrée par --out, sans la refaire ; --note juge
//!            les mêmes recettes sur une coulée d'une autre finesse. Mêmes --model, --margin et maille qu'à --out.

mod recipes;

use simlicone_core::{Container, Method, Silicone, left_above_hole};
use simlicone_geometry::{Cell, Mesh, Mold, Up, VoxelGrid, voxelize_open_mold};
use simlicone_sim::{Gpu, PER_CELL, pour, surface::SurfaceMap};
use std::path::PathBuf;

const COLORS: [[u8; 3]; 6] =
    [[230, 57, 70], [241, 196, 15], [42, 157, 143], [38, 70, 160], [245, 245, 240], [150, 60, 170]];

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let text = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1));
    let num = |name: &str, default: f64| -> Result<f64, String> {
        text(name).map_or(Ok(default), |v| v.parse().map_err(|_| format!("valeur invalide pour {name} : {v}")))
    };
    if let Some(size) = text("--disque") {
        let path = args.iter().position(|a| a == "--disque").and_then(|i| args.get(i + 2)).ok_or("indique le fichier STL à écrire")?;
        let (d, h) = size.split_once('x').ok_or("taille attendue : diamètre x hauteur, par exemple 90x15")?;
        let read = |v: &str| v.parse::<f64>().ok().filter(|v| (1.0..=600.0).contains(v)).ok_or(format!("dimension invalide : {v}"));
        return write_disc(path.as_ref(), read(d)?, read(h)?);
    }
    let dx = num("--dx", 2.0)?;
    if let Some(dir) = text("--recette") {
        let name = text("--model").ok_or("--recette demande --model")?;
        let mesh = if name == "exemple" { Mesh::example() } else { Mesh::load(name.as_ref())? };
        let margin = num("--margin", 1.15)?;
        let cast = recipes::Cast::load(dir.as_ref(), &mesh, dx, margin)?;
        let judge = text("--note").map(|d| recipes::Cast::load(d.as_ref(), &mesh, num("--dx-note", dx)?, margin)).transpose()?;
        return recipes::run(&cast, judge.as_ref(), num("--versements", 4.0)? as usize);
    }
    // `--model` : fichier STL/OBJ (axe Z vers le haut) ou « exemple » ; sinon cylindre de 200 ml.
    let (radius, mut height) = (40.0, 40.0);
    let mut target = [0.0; 2];
    let mold = match text("--model") {
        Some(name) => {
            let mesh = if name == "exemple" { Mesh::example() } else { Mesh::load(name.as_ref())? };
            let m = Mold::from_mesh(&mesh.oriented(Up::ZPlus), dx)?;
            (height, target) = (m.height, m.target);
            m.grid
        }
        None => voxelize_open_mold([radius, radius], height, dx, |p| p[0].hypot(p[1]) < radius),
    };
    let dx = mold.dx; // ajustée à la hauteur de la pièce
    let cavity = pour::cavity_volume(&mold, height);
    let container = Container { top_diameter: 80.0, bottom_diameter: 60.0, height: 100.0 };
    let method = match text("--mode").map(String::as_str) {
        None | Some("incline") => Method::Tilt,
        Some("retourne") => Method::Flip,
        Some("trou") => Method::Hole,
        Some(other) => return Err(format!("mode inconnu : {other} (incline, retourne ou trou)")),
    };
        let cfg = pour::PourConfig {
        method,
        hole: num("--trou", 15.0)?,
        container,
        silicone: Silicone { viscosity_cps: num("--visc", 5000.0)?, density_g_cm3: 1.1 },
        volume: cavity * num("--margin", 1.15)?,
        pour_time: num("--pour", if method == Method::Flip { 1.0 } else { 20.0 })?,
        drain_time: num("--drain", 8.0)?,
        final_tilt: 135.0,
        fall_height: num("--fall", 100.0)?,
        target,
        settle_time: num("--settle", 10.0)?,
        dx,
        dt: [num("--dt-gobelet", 5.0)? * 1e-3, num("--dt", 2.5)? * 1e-3, num("--dt-repos", 5.0)? * 1e-3],
        pressure_iters: num("--iters", 20.0)? as usize,
        density_rate: num("--gain", 20.0)?,
        min_stream_radius: num("--radius", 2.0)?,
        film_rate: num("--images", 0.0)?,
    };
    let gpu = Gpu::new()?;
    println!("GPU : {}", gpu.name);
    let r = pour::simulate(&gpu, &cfg, &mold, |_| true)?;
    let ml = |n: usize| n as f64 * dx.powi(3) / PER_CELL as f64 / 1000.0;
    println!("maille {dx} mm, pas {:?} ms, {} particules, {} itérations de viscosité", cfg.dt.map(|t| (t * 1e4).round() / 10.0), r.total, r.viscosity_iters);
    for (name, steps, time, res) in [
        ("gobelet", r.cup_steps, r.cup_time, r.residuals[0]),
        ("moule", r.mold_steps, r.mold_time, r.residuals[1]),
    ] {
        let s = time.as_secs_f64();
        println!("{name:8}: {steps} pas en {s:.1} s ({:.2} ms/pas), résidu pression {res:.1e}", s * 1e3 / steps as f64);
    }
    if let Some(film) = &r.film {
        println!("film     : {} + {} images, {:.0} Mo", film.cup.times.len(), film.mold.times.len(), film.bytes() as f64 / 1e6);
    }
    println!("TOTAL    : {:.1} s", (r.cup_time + r.mold_time).as_secs_f64());
    println!("volume (ml) : versé {:.1}, resté {:.1}, débordé {:.1}, dans le moule {:.1}, cavité {:.1}",
        ml(r.total), ml(r.left_in_container), ml(r.lost), ml(r.tracers.len()), cavity / 1000.0);

    if method == Method::Hole {
        println!("loi de Sampson : resterait {:.1} ml", left_above_hole(&container, &cfg.silicone, cfg.volume, cfg.hole, cfg.pour_time) / 1e3);
    }
    let peak = r.tracers.iter().map(|t| t.position[2]).fold(f64::MIN, f64::max);
    println!("point le plus haut : {:.1} mm au-dessus du bord", peak - height);
    let mut count = vec![0usize; mold.cells.len()];
    for t in &r.tracers {
        let c = [0, 1, 2].map(|a| ((t.position[a] - mold.origin[a]) / dx) as usize);
        count[mold.index(c[0], c[1], c[2])] += 1;
    }
    let inside: Vec<usize> = (0..count.len()).filter(|&i| mold.cells[i] == Cell::Open && mold.center(i)[2] < height).collect();
    let empty = inside.iter().filter(|&&i| count[i] == 0).count();
    let held: usize = inside.iter().map(|&i| count[i]).sum();
    // Densité loin de la surface : 1 si le volume est conservé.
    let deep: Vec<usize> = inside.iter().copied().filter(|&i| mold.center(i)[2] < 0.5 * height).collect();
    let density = deep.iter().map(|&i| count[i]).sum::<usize>() as f64 / (deep.len() * PER_CELL) as f64;
    println!("cavité : {:.1} % de voxels vides, {:.1} ml sous le bord, densité au fond {density:.3}",
        100.0 * empty as f64 / inside.len() as f64, ml(held));

    let (origin, exit, section) = incoherence(&r.tracers, dx);
    println!("voisins : origines distantes de {origin:.1} mm, sorties séparées de {exit:.3} s, sections distantes de {section:.2} rayon (médianes)");

    let level = container.fill_height(cfg.volume).unwrap();
    let middle = container.fill_height(0.5 * cfg.volume).unwrap();
    let faces = test_faces(&SurfaceMap::new(&mold, &r.tracers), radius_of(&mold, height), height, middle);
    let blue = faces[0].iter().flatten().sum::<f32>() as f64;
    println!("essai A : disque bleu du dessous {:.1} mm (diamètre équivalent)", 2.0 * (blue / std::f64::consts::PI).sqrt());
    if let Some(reference) = text("--faces") {
        let raw = std::fs::read(PathBuf::from(reference).join("faces.bin")).map_err(|e| e.to_string())?;
        let other: Vec<f32> = raw.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
        let n = faces[0].len();
        if other.len() != n * faces.len() {
            return Err("faces de tailles différentes : pièces différentes".into());
        }
        for (name, (mine, theirs)) in ["A dessous", "A dessus", "B dessous", "B dessus"].iter().zip(faces.iter().zip(other.chunks(n))) {
            let both: Vec<_> = mine.iter().zip(theirs).filter_map(|(a, b)| a.filter(|_| b.is_finite()).map(|a| (a - b).abs())).collect();
            println!("{name:9} : {:.0} % de la face change de couleur", 100.0 * both.iter().sum::<f32>() / both.len().max(1) as f32);
        }
    }
    if let Some(reference) = text("--against") {
        compare(&r.tracers, reference)?;
    }
    if let Some(dir) = text("--out") {
        let dir = PathBuf::from(dir);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let raw: Vec<u8> = r.tracers.iter().flat_map(|t| t.origin.into_iter().chain(t.position)).flat_map(f64::to_le_bytes).collect();
        std::fs::write(dir.join("traceurs.bin"), raw).map_err(|e| e.to_string())?;
        let raw: Vec<u8> = faces.iter().flatten().flat_map(|v| v.unwrap_or(f32::NAN).to_le_bytes()).collect();
        std::fs::write(dir.join("faces.bin"), raw).map_err(|e| e.to_string())?;
        draw_faces(&dir.join("faces.png"), &faces)?;
        let band = |o: [f64; 3]| COLORS[((o[2] / level * 6.0) as usize).min(5)];
        let side: Vec<_> = r.tracers.iter().filter(|t| t.position[1].abs() < dx).map(|t| ([t.position[0], t.position[2]], band(t.origin))).collect();
        let below: Vec<_> = r.tracers.iter().filter(|t| t.position[2] < dx).map(|t| ([t.position[0], t.position[1]], band(t.origin))).collect();
        draw(&dir.join("coupe.png"), &mold, 2, &side)?;
        let end = cfg.pour_time + 1.0;
        let when: Vec<_> = r.tracers.iter().filter(|t| t.position[1].abs() < dx)
            .map(|t| ([t.position[0], t.position[2]], COLORS[((t.exit_time / end * 6.0) as usize).min(5)])).collect();
        // Structure interne du filet au fil du temps : largeur (x) et instant de sortie (z).
        let half = mold.dim[0] as f64 * dx * 0.4;
        let sheet: Vec<_> = r.tracers.iter().filter(|t| t.section[0].abs() < 0.15)
            .map(|t| ([t.section[1] * half, t.exit_time / end * height], band(t.origin))).collect();
        draw(&dir.join("filet.png"), &mold, 2, &sheet)?;
        draw(&dir.join("ordre.png"), &mold, 2, &when)?;
        draw(&dir.join("dessous.png"), &mold, 1, &below)?;
    }
    Ok(())
}

/// Demi-largeur de la cavité (mm).
fn radius_of(mold: &VoxelGrid, height: f64) -> f64 {
    let open = (0..mold.cells.len()).filter(|&i| mold.cells[i] == Cell::Open && mold.center(i)[2] < height);
    open.map(|i| mold.center(i)).map(|c| c[0].abs().max(c[1].abs())).fold(0.0, f64::max) + 0.5 * mold.dx
}

/// Part de bleu, par mm², sur les faces des coulées tests : A dessous, A dessus, B dessous,
/// B dessus. A : moitié basse du gobelet bleue. B : moitié bleue côté bec. La grille ne dépend
/// pas de la maille, ce qui permet de comparer deux finesses.
fn test_faces(map: &SurfaceMap, radius: f64, height: f64, middle: f64) -> [Vec<Option<f32>>; 4] {
    let n = radius.round() as i64;
    let a: Vec<u32> = map.origins.iter().map(|o| ((o[2] as f64) < middle) as u32).collect();
    let b: Vec<u32> = map.origins.iter().map(|o| (o[0] > 0.0) as u32).collect();
    let palette = [[0.0; 3], [1.0; 3]];
    let face = |ids: &[u32], z: f64| {
        (-n..n)
            .flat_map(|y| (-n..n).map(move |x| [x as f64 + 0.5, y as f64 + 0.5, z]))
            .map(|p| if p[0].hypot(p[1]) > radius { None } else { map.color(p, ids, &palette, simlicone_sim::surface::SMOOTHING).map(|c| c[0]) })
            .collect()
    };
    [face(&a, 0.0), face(&a, height), face(&b, 0.0), face(&b, height)]
}

/// Les quatre faces côte à côte, 4 pixels par mm.
fn draw_faces(path: &std::path::Path, faces: &[Vec<Option<f32>>; 4]) -> Result<(), String> {
    let n = faces[0].len().isqrt();
    let img = image::RgbImage::from_fn((n * 16) as u32, (n * 4) as u32, |x, y| {
        let (x, y) = (x as usize / 4, n - 1 - y as usize / 4);
        let mix = |v: f32| [[250.0, 25.0], [250.0, 60.0], [250.0, 150.0]].map(|c| (c[0] + (c[1] - c[0]) * v) as u8);
        image::Rgb(faces[x / n][y * n + x % n].map_or([30, 30, 34], mix))
    });
    img.save(path).map_err(|e| e.to_string())
}

/// Disque plat centré, posé sur z = 0, en STL texte.
fn write_disc(path: &std::path::Path, diameter: f64, height: f64) -> Result<(), String> {
    const N: usize = 128;
    let rim = |i: usize, z: f64| {
        let (s, c) = ((i % N) as f64 / N as f64 * std::f64::consts::TAU).sin_cos();
        [0.5 * diameter * c, 0.5 * diameter * s, z]
    };
    let mut out = String::from("solid disque\n");
    for i in 0..N {
        let (a, b, c, d) = (rim(i, 0.0), rim(i + 1, 0.0), rim(i, height), rim(i + 1, height));
        for t in [[[0.0; 3], b, a], [[0.0, 0.0, height], c, d], [a, b, d], [a, d, c]] {
            out += "facet normal 0 0 0\nouter loop\n";
            for v in t {
                out += &format!("vertex {:.6} {:.6} {:.6}\n", v[0], v[1], v[2]);
            }
            out += "endloop\nendfacet\n";
        }
    }
    std::fs::write(path, out + "endsolid disque\n").map_err(|e| e.to_string())
}

/// Dessine des particules projetées sur le plan (x, axe), 6 pixels par voxel.
fn draw(path: &std::path::Path, grid: &VoxelGrid, axis: usize, points: &[([f64; 2], [u8; 3])]) -> Result<(), String> {
    const S: f64 = 6.0;
    let (w, h) = ((grid.dim[0] as f64 * S) as i64, (grid.dim[axis] as f64 * S) as i64);
    let mut img = image::RgbImage::from_pixel(w as u32, h as u32, image::Rgb([30, 30, 34]));
    for (p, color) in points {
        let x = ((p[0] - grid.origin[0]) / grid.dx * S) as i64;
        let y = h - 1 - ((p[1] - grid.origin[axis]) / grid.dx * S) as i64;
        for j in -2..=2 {
            for i in -2..=2 {
                if (0..w).contains(&(x + i)) && (0..h).contains(&(y + j)) {
                    img.put_pixel((x + i) as u32, (y + j) as u32, image::Rgb(*color));
                }
            }
        }
    }
    img.save(path).map_err(|e| e.to_string())
}

/// Netteté du motif : pour chaque particule, distance d'origine (mm) et écart de sortie (s)
/// avec sa plus proche voisine. Médianes sur un échantillon ; plus c'est petit, plus c'est net.
fn incoherence(tracers: &[pour::Tracer], dx: f64) -> (f64, f64, f64) {
    use std::collections::HashMap;
    let key = |p: [f64; 3]| p.map(|v| (v / dx).floor() as i32);
    let mut cells: HashMap<[i32; 3], Vec<usize>> = HashMap::new();
    for (i, t) in tracers.iter().enumerate() {
        cells.entry(key(t.position)).or_default().push(i);
    }
    let dist = |a: [f64; 3], b: [f64; 3]| (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt();
    let (mut origin, mut exit, mut section) = (Vec::new(), Vec::new(), Vec::new());
    for (i, t) in tracers.iter().enumerate().step_by(7) {
        let k = key(t.position);
        let mut best = (f64::MAX, i);
        for n in 0..27 {
            let c = [k[0] + n % 3 - 1, k[1] + n / 3 % 3 - 1, k[2] + n / 9 - 1];
            for &j in cells.get(&c).into_iter().flatten().filter(|&&j| j != i) {
                let d = dist(t.position, tracers[j].position);
                if d < best.0 {
                    best = (d, j);
                }
            }
        }
        let other = &tracers[best.1];
        origin.push(dist(t.origin, other.origin));
        exit.push((t.exit_time - other.exit_time).abs());
        section.push((t.section[0] - other.section[0]).hypot(t.section[1] - other.section[1]));
    }
    let median = |v: &mut Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    (median(&mut origin), median(&mut exit), median(&mut section))
}

/// Écart de position finale, particule par particule, avec une coulée de même maille
/// enregistrée par `--out` (les origines sont alors identiques).
fn compare(tracers: &[pour::Tracer], dir: &str) -> Result<(), String> {
    use std::collections::HashMap;
    let raw = std::fs::read(PathBuf::from(dir).join("traceurs.bin")).map_err(|e| e.to_string())?;
    let values: Vec<f64> = raw.as_chunks::<8>().0.iter().map(|b| f64::from_le_bytes(*b)).collect();
    let reference: HashMap<[u64; 3], &[f64]> =
        values.as_chunks::<6>().0.iter().map(|v| ([v[0].to_bits(), v[1].to_bits(), v[2].to_bits()], &v[3..])).collect();
    let mut gaps: Vec<f64> = tracers
        .iter()
        .filter_map(|t| reference.get(&t.origin.map(f64::to_bits)).map(|p| (0..3).map(|a| (p[a] - t.position[a]).powi(2)).sum::<f64>().sqrt()))
        .collect();
    if gaps.is_empty() {
        return Err("aucune particule commune : mailles ou volumes différents".into());
    }
    gaps.sort_by(f64::total_cmp);
    println!("écart à la référence : médiane {:.1} mm, 90e centile {:.1} mm", gaps[gaps.len() / 2], gaps[gaps.len() * 9 / 10]);
    Ok(())
}
