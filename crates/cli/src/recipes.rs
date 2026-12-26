//! Mesure du calcul inverse : retrouve-t-on des motifs types, et les recettes tiennent-elles sur
//! une coulée d'une autre finesse ?

use simlicone_core::{Builder, Container, Contents, Design, Edit, Layer, PourShape};
use simlicone_geometry::{Mesh, Mold, Up};
use simlicone_sim::{pour::Tracer, recipe::{self, Links, Samples, Score}, surface::{SMOOTHING, SurfaceMap}};
use std::path::Path;
use std::time::Instant;

/// Gobelet de tous les essais.
pub const CUP: Container = Container { top_diameter: 80.0, bottom_diameter: 60.0, height: 100.0 };

pub struct Cast {
    map: SurfaceMap,
    samples: Samples,
    links: Links,
    total: f64,
}

impl Cast {
    pub fn load(dir: &Path, mesh: &Mesh, dx: f64, margin: f64) -> Result<Self, String> {
        let mesh = mesh.oriented(Up::ZPlus);
        let mold = Mold::from_mesh(&mesh, dx)?;
        let raw = std::fs::read(dir.join("traceurs.bin")).map_err(|e| e.to_string())?;
        let values: Vec<f64> = raw.as_chunks::<8>().0.iter().map(|b| f64::from_le_bytes(*b)).collect();
        let tracers: Vec<Tracer> = values
            .as_chunks::<6>()
            .0
            .iter()
            .map(|v| Tracer { origin: [v[0], v[1], v[2]], position: [v[3], v[4], v[5]], exit_time: 0.0, section: [0.0; 2] })
            .collect();
        let map = SurfaceMap::new(&mold.grid, &tracers);
        let samples = Samples::new(&mesh);
        let links = Links::new(&map, &samples, SMOOTHING);
        Ok(Self { total: mold.cavity * margin, links, samples, map })
    }

    fn contents(&self, layers: &[Layer], edits: &[Edit]) -> Contents {
        let design = Design { colors: vec![[0; 3]; 3], layers: layers.to_vec(), edits: edits.to_vec(), wish: vec![] };
        Builder::default().build(&CUP, self.total, &design).clone()
    }

    fn score(&self, wished: &[Option<u8>], layers: &[Layer], edits: &[Edit]) -> Score {
        self.links.score(wished, &self.map.ids(&self.contents(layers, edits)))
    }
}

pub fn run(cast: &Cast, judge: Option<&Cast>, pours: usize) -> Result<(), String> {
    let points = &cast.samples.points;
    let reach = points.iter().map(|[p, _]| p[0].hypot(p[1])).fold(0.0, f64::max);
    let layer = |color| Layer { color, parts: 1.0 };
    let known = (vec![layer(0), layer(1), layer(0)], vec![Edit::Add { color: 2, at: [12.0, 8.0], volume: 0.12 * cast.total, shape: PourShape::Column }]);
    // Motif vu sur la coulée elle-même, puis motifs dessinés, indépendants de toute coulée.
    let seen = cast.links.seen(&cast.map.ids(&cast.contents(&known.0, &known.1)));
    type Paint = fn([f64; 3], [f64; 3], f64) -> Option<u8>;
    let drawn: [(&str, Paint); 7] = [
        ("moitiés x", |p, _, _| Some((p[0] > 0.0) as u8)),
        ("moitiés y", |p, _, _| Some((p[1] > 0.0) as u8)),
        ("disque dessous", |p, n, r| (n[2] < -0.7).then(|| (p[0].hypot(p[1]) < 0.4 * r) as u8)),
        ("disque dessus", |p, n, r| (n[2] > 0.7).then(|| (p[0].hypot(p[1]) < 0.4 * r) as u8)),
        ("tache décalée", |p, n, r| (n[2] < -0.7).then(|| ((p[0] - 0.4 * r).hypot(p[1]) < 0.25 * r) as u8)),
        ("quartiers", |p, n, _| (n[2] < -0.7).then(|| ((p[0] > 0.0) != (p[1] > 0.0)) as u8)),
        ("flancs / dessous", |_, n, _| if n[2] < -0.7 { Some(0) } else if n[2] < 0.7 { Some(1) } else { None }),
    ];
    let mut goals = vec![("recette connue", seen)];
    goals.extend(drawn.map(|(name, f)| (name, points.iter().map(|&[p, n]| f(p, n, reach)).collect())));
    println!("{:18} {:>12} {:>12} {:>12} {:>7}", "motif (tot./moy.)", "recette", "plafond", "autre maille", "durée");
    let show = |s: &Score| format!("{:.0} / {:.0} %", s.total() * 100.0, s.balanced() * 100.0);
    for (name, wished) in &goals {
        let clock = Instant::now();
        let Some(r) = recipe::find(&cast.map, &cast.links, wished, &CUP, cast.total, pours) else { continue };
        let spent = clock.elapsed().as_secs_f64();
        let best = cast.links.score(wished, &recipe::ideal(&cast.map, &cast.links, wished, 4.0));

        // Les points de surface ne dépendent que de la pièce : le même souhait sert aux deux coulées.
        let other = judge.map_or(String::new(), |j| show(&j.score(wished, &r.layers, &r.edits)));
        println!("{name:18} {:>12} {:>12} {other:>12} {spent:>5.1} s", show(&cast.score(wished, &r.layers, &r.edits)), show(&best));
        let clock = Instant::now();
        if let Some(v) = recipe::exact(&cast.map, &cast.links, wished, &CUP, cast.total) {
            let spent = clock.elapsed().as_secs_f64();
            let edits = [Edit::Exact(std::sync::Arc::new(v))];
            let other = judge.map_or(String::new(), |j| show(&j.score(wished, &r.layers, &edits)));
            println!("{:18} {:>12} {:>12} {other:>12} {spent:>5.1} s", "    au plus précis", show(&cast.score(wished, &r.layers, &edits)), "");
        }
        let layers: Vec<String> = r.layers.iter().map(|l| format!("{}x{:.1}", l.color, l.parts)).collect();
        println!("    couches {}", layers.join(" "));
        for e in &r.edits {
            if let Edit::Add { color, at, volume, shape } = e {
                println!("    {shape:?} {color} en ({:.1}, {:.1}), {:.1} ml", at[0], at[1], volume / 1e3);
            }
        }
    }
    if let Some(j) = judge {
        // Instabilité de la simulation seule, sans rien inverser.
        println!("recette d'origine sur l'autre maille : {}", show(&j.score(&goals[0].1, &known.0, &known.1)));
    }
    Ok(())
}
