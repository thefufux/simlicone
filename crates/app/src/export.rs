//! Export de la pièce colorée, une couleur par sommet, en PLY ou OBJ.

use crate::project::{Outcome, write_atomic};
use rayon::prelude::*;
use simlicone_core::{Contents, Design};
use simlicone_geometry::Mesh;
use std::io::Write;
use std::path::Path;

/// Au-delà, le fichier devient pénible à ouvrir ailleurs.
const MAX_TRIANGLES: f64 = 1_500_000.0;
/// Teinte des zones non remplies.
const EMPTY: [u8; 3] = [60, 60, 60];

pub struct Painted {
    pub mesh: Mesh,
    pub colors: Vec<[u8; 3]>,
}

fn encode(linear: f32) -> u8 {
    let c = if linear <= 0.003_130_8 { 12.92 * linear } else { 1.055 * linear.powf(1.0 / 2.4) - 0.055 };
    (c.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Affine le maillage à la mesure du motif, puis colore chaque sommet. Le modèle garde
/// les coordonnées du fichier d'origine.
pub fn paint(mesh: &Mesh, outcome: &Outcome, contents: &Contents, design: &Design, smoothing: f64) -> Painted {
    // Triangles équilatéraux d'arête `e` : aire 0,43 e² ; la découpe en donne environ le double.
    let coarsest = (mesh.area() * 2.0 / (0.43 * MAX_TRIANGLES)).sqrt();
    let fine = mesh.subdivided((0.6 * outcome.map.dx).max(coarsest));
    let ids = outcome.map.ids(contents);
    let palette: Vec<[f32; 3]> = design.colors.iter().map(|&c| crate::scene::linear_rgb(c)).collect();
    // La découpe ne change pas l'encombrement : `oriented` replace donc chaque point dans le moule.
    let colors = fine
        .oriented(outcome.settings.up)
        .vertices
        .par_iter()
        .map(|&p| outcome.map.color(p, &ids, &palette, smoothing).map_or(EMPTY, |c| c.map(encode)))
        .collect();
    Painted { mesh: fine, colors }
}

impl Painted {
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let extension = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
        write_atomic(path, |out| {
            match extension.as_str() {
                "ply" => self.ply(out),
                "obj" => self.obj(out),
                _ => return Err("choisis l'extension .ply ou .obj".into()),
            }
            .map_err(|e| e.to_string())
        })
    }

    fn ply(&self, out: &mut impl Write) -> std::io::Result<()> {
        write!(
            out,
            "ply\nformat binary_little_endian 1.0\ncomment Simlicone, unites en mm\nelement vertex {}\n\
             property float x\nproperty float y\nproperty float z\n\
             property uchar red\nproperty uchar green\nproperty uchar blue\n\
             element face {}\nproperty list uchar int vertex_indices\nend_header\n",
            self.mesh.vertices.len(),
            self.mesh.triangles.len()
        )?;
        for (v, c) in self.mesh.vertices.iter().zip(&self.colors) {
            for x in v {
                out.write_all(&(*x as f32).to_le_bytes())?;
            }
            out.write_all(c)?;
        }
        for t in &self.mesh.triangles {
            out.write_all(&[3])?;
            for i in t {
                out.write_all(&(*i as i32).to_le_bytes())?;
            }
        }
        Ok(())
    }

    /// Couleurs à la suite des coordonnées : extension courante, lue par Blender et MeshLab.
    fn obj(&self, out: &mut impl Write) -> std::io::Result<()> {
        writeln!(out, "# Simlicone, unites en mm")?;
        for (v, c) in self.mesh.vertices.iter().zip(&self.colors) {
            let c = c.map(|x| x as f32 / 255.0);
            writeln!(out, "v {:.4} {:.4} {:.4} {:.4} {:.4} {:.4}", v[0], v[1], v[2], c[0], c[1], c[2])?;
        }
        for t in &self.mesh.triangles {
            writeln!(out, "f {} {} {}", t[0] + 1, t[1] + 1, t[2] + 1)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{Balance, Quality, Settings, tests::folder};
    use simlicone_core::{Container, Layer, Silicone};
    use simlicone_geometry::{Cell, Mold, Up};
    use simlicone_sim::{pour::Tracer, surface::SurfaceMap};

    /// Coulée fictive : le côté x < 0 du moule vient du fond du gobelet (couleur 0).
    fn painted(up: Up) -> Painted {
        let mesh = Mesh::example();
        let mold = Mold::from_mesh(&mesh.oriented(up), 3.0).unwrap();
        let tracers: Vec<Tracer> = (0..mold.grid.cells.len())
            .filter(|&i| mold.grid.cells[i] == Cell::Open)
            .map(|i| {
                let position = mold.grid.center(i);
                Tracer { origin: [0.0, 0.0, if position[0] < 0.0 { 5.0 } else { 45.0 }], position, exit_time: 0.0, section: [0.0; 2] }
            })
            .collect();
        let container = Container { top_diameter: 80.0, bottom_diameter: 80.0, height: 100.0 };
        let total = container.volume_below(50.0);
        let design = Design {
            colors: vec![[200, 30, 30], [20, 60, 180]],
            layers: vec![Layer { color: 0, parts: 1.0 }, Layer { color: 1, parts: 1.0 }],
            edits: vec![],
            wish: vec![],
        };
        let outcome = Outcome {
            map: SurfaceMap::new(&mold.grid, &tracers),
            balance: Balance { fill: 1.0, left: 0.0, excess: 0.0, spilled: 0.0, elapsed: 0.0 },
            settings: Settings {
                up, container, silicone: Silicone { viscosity_cps: 5000.0, density_g_cm3: 1.0 }, method: Default::default(), hole: 15.0,
                margin: 0.0, pour_time: 20.0, fall_height: 100.0, target: None, quality: Quality::Draft,
            },
            contents_total: total,
        };
        paint(&mesh, &outcome, &Contents::from_layers(&container, &design.layers, total), &design, 0.7)
    }

    #[test]
    fn colors_land_on_the_right_side() {
        // Moule orienté Z− : la rotation autour de x garde la gauche à gauche.
        for up in [Up::ZPlus, Up::ZMinus] {
            let p = painted(up);
            assert_eq!(p.mesh.vertices.len(), p.colors.len());
            for (v, c) in p.mesh.vertices.iter().zip(&p.colors).filter(|(v, _)| v[0].abs() > 8.0) {
                let expected = if v[0] < 0.0 { [200, 30, 30] } else { [20, 60, 180] };
                assert!((0..3).all(|k| c[k].abs_diff(expected[k]) <= 2), "{up:?} {v:?} {c:?}");
            }
        }
    }

    #[test]
    fn files_can_be_read_back() {
        let dir = folder("export");
        let p = painted(Up::ZPlus);
        let (nv, nt) = (p.mesh.vertices.len(), p.mesh.triangles.len());
        p.save(&dir.join("a.obj")).unwrap();
        let back = Mesh::load(&dir.join("a.obj")).unwrap();
        assert_eq!((back.vertices.len(), back.triangles.len(), back.open_edges()), (nv, nt, 0));
        assert!((back.volume() / p.mesh.volume() - 1.0).abs() < 1e-3);

        p.save(&dir.join("a.ply")).unwrap();
        let raw = std::fs::read(dir.join("a.ply")).unwrap();
        let end = raw.windows(11).position(|w| w == b"end_header\n").unwrap() + 11;
        assert_eq!(raw.len() - end, nv * 15 + nt * 13);
        assert_eq!(raw[end + 12..end + 15], p.colors[0]);
        assert!(p.save(&dir.join("a.stl")).is_err());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
