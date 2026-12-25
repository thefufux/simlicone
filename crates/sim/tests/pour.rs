//! Petite coulée complète : bilan de matière et disposition des couches.

use simlicone_core::{Container, Method, Silicone, left_above_hole};
use simlicone_geometry::{Cell, voxelize_open_mold};
use simlicone_sim::{Gpu, PER_CELL, pour};

/// Petit gobelet au-dessus d'un petit moule rond.
fn config(method: Method, volume: f64, dx: f64) -> pour::PourConfig {
    pour::PourConfig {
        method,
        hole: 12.0,
        container: Container { top_diameter: 50.0, bottom_diameter: 40.0, height: 60.0 },
        silicone: Silicone { viscosity_cps: 5000.0, density_g_cm3: 1.1 },
        volume,
        pour_time: 4.0,
        drain_time: 3.0,
        final_tilt: 135.0,
        fall_height: 60.0,
        target: [0.0, 0.0],
        settle_time: 2.0,
        dx,
        dt: [0.005, 0.0025, 0.005],
        pressure_iters: 20,
        density_rate: 20.0,
        min_stream_radius: 2.0,
        film_rate: 5.0,
    }
}

#[test]
fn hole_follows_sampson_law() {
    let gpu = Gpu::new().unwrap();
    let mold = voxelize_open_mold([22.0, 22.0], 24.0, 1.5, |p| p[0].hypot(p[1]) < 22.0);
    let cfg = config(Method::Hole, 45_000.0, 1.5);
    let out = pour::simulate(&gpu, &cfg, &mold, |_| true).unwrap();
    let film = out.film.as_ref().unwrap();
    // Tant que la hauteur dépasse nettement le trou : ensuite, une couche mince freine sur le fond.
    for time in [0.5, 1.0, 2.0] {
        let gone = film.cup.leave.iter().filter(|l| l[3] < time).count() as f64 * mold.cell_volume() / PER_CELL as f64;
        let law = cfg.volume - left_above_hole(&cfg.container, &cfg.silicone, cfg.volume, cfg.hole, time as f64);
        println!("{time} s : {:.1} ml sortis, loi {:.1} ml", gone / 1e3, law / 1e3);
        assert!((gone / law - 1.0).abs() < 0.2);
    }
    // Gobelet droit : tout sort par le trou.
    assert!(film.mold.leave.iter().all(|l| l[0].hypot(l[1]) < 0.5 * cfg.hole as f32 + 1.5 && l[2].abs() < 3.0));
    assert_eq!((out.lost, film.tilts.iter().copied().fold(0.0, f32::max)), (0, 0.0));
}

#[test]
fn flipped_cup_empties_into_the_mold() {
    let gpu = Gpu::new().unwrap();
    let mold = voxelize_open_mold([40.0, 40.0], 20.0, 2.0, |p| p[0].hypot(p[1]) < 40.0);
    let cfg = pour::PourConfig { pour_time: 1.0, fall_height: 20.0, ..config(Method::Flip, 60_000.0, 2.0) };
    let out = pour::simulate(&gpu, &cfg, &mold, |_| true).unwrap();
    assert_eq!((out.lost, out.total), (0, out.left_in_container + out.tracers.len()));
    // Rien n'est posé dans une paroi.
    assert!(out.tracers.iter().all(|t| {
        let c = [0, 1, 2].map(|a| ((t.position[a] - mold.origin[a]) / mold.dx) as usize);
        c[2] >= mold.dim[2] || mold.cells[mold.index(c[0], c[1], c[2])] != Cell::Solid
    }));
    // Il reste un film sur la paroi, d'épaisseur racine de (nu z / (g t)) après t secondes.
    let film = |z: f64| (cfg.silicone.kinematic_viscosity() * z * 1e-3 / (9.81 * cfg.drain_time)).sqrt() * 1e3;
    let wall: f64 = (0..60).map(|z| film(z as f64 + 0.5) * 2.0 * std::f64::consts::PI * cfg.container.radius_at(z as f64)).sum();
    let left = out.left_in_container as f64 * mold.cell_volume() / PER_CELL as f64;
    println!("reste {:.1} ml, film de paroi prévu {:.1} ml", left / 1e3, wall / 1e3);
    assert!((0.7..1.6).contains(&(left / wall)));
    assert!((out.film.unwrap().tilts.last().unwrap() - std::f32::consts::PI).abs() < 1e-3);
}

#[test]
fn small_pour_conserves_volume() {
    let gpu = Gpu::new().unwrap();
    let (dx, r, h) = (2.0, 22.0, 24.0);
    let mold = voxelize_open_mold([r, r], h, dx, |p| p[0].hypot(p[1]) < r);
    let cavity = pour::cavity_volume(&mold, h);
    let cfg = config(Method::Tilt, cavity * 1.05, dx);
    let out = pour::simulate(&gpu, &cfg, &mold, |_| true).unwrap();
    assert_eq!(out.total, out.left_in_container + out.lost + out.tracers.len());
    assert_eq!(out.lost, 0, "du silicone a débordé alors que le moule n'est pas plein");
    // Converge vers 26 % quand la maille diminue (2, 1,5 puis 1 mm).
    let left = out.left_in_container as f64 / out.total as f64;
    assert!((0.23..0.30).contains(&left), "reste {left}");

    // Le film suit les mêmes particules, dans le même ordre, jusqu'à la position finale.
    let film = out.film.as_ref().unwrap();
    assert_eq!((film.origins.len(), film.from.len()), (out.total, out.tracers.len()));
    let end = film.mold.packed(film.mold.times.len() - 1);
    let mut far = 0;
    for (j, (p, t)) in end.iter().zip(&out.tracers).enumerate() {
        assert!((film.mold.corner[2] as f64 + p[1] as f64 * film.mold.step as f64 - t.position[2]).abs() < 0.01);
        assert_eq!(film.origins[film.from[j] as usize].map(|v| v as f64), t.origin.map(|v| v as f32 as f64));
        // Le silicone quitte le gobelet près du bec.
        let [x, _, z, time] = film.mold.leave[j];
        assert!((time as f64 - t.exit_time).abs() < 0.006);
        far += (x.hypot(z) > 15.0) as usize;
    }
    println!("sorties à plus de 15 mm du bec : {far} sur {}", end.len());
    assert!(far < end.len() / 20);

    // Volume occupé dans la moitié basse, loin de la surface libre.
    let cells = (0..mold.cells.len()).filter(|&i| mold.cells[i] == Cell::Open && mold.center(i)[2] < 0.5 * h).count();
    let low = out.tracers.iter().filter(|t| t.position[2] < 0.5 * h).count();
    let density = low as f64 / (cells * PER_CELL) as f64;
    println!("densité {density:.3}");
    // Il manque un peu de matière dans le premier quart de voxel, contre le fond.
    assert!((density - 1.0).abs() < 0.04, "densité {density}");

    // Versé au centre, le silicone repousse le précédent vers l'extérieur (anneaux concentriques).
    let mut by_exit = out.tracers.clone();
    by_exit.sort_by(|a, b| a.exit_time.total_cmp(&b.exit_time));
    let radius = |t: &[pour::Tracer]| t.iter().map(|t| t.position[0].hypot(t.position[1])).sum::<f64>() / t.len() as f64;
    let fifth = by_exit.len() / 5;
    let (first, last) = (radius(&by_exit[..fifth]), radius(&by_exit[by_exit.len() - fifth..]));
    println!("rayon moyen : premier versé {first:.1} mm, dernier versé {last:.1} mm");
    assert!(first > last + 2.0);
}
