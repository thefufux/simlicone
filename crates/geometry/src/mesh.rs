//! Pièce importée : maillage triangulaire en mm.

use std::collections::HashMap;
use std::path::Path;

type V3 = [f64; 3];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mesh {
    pub vertices: Vec<V3>,
    pub triangles: Vec<[u32; 3]>,
}

/// Direction du modèle qui se retrouve en haut, côté ouverture du moule.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Up {
    XPlus,
    XMinus,
    YPlus,
    YMinus,
    ZPlus,
    ZMinus,
}

impl Up {
    pub const ALL: [Up; 6] = [Up::ZPlus, Up::ZMinus, Up::YPlus, Up::YMinus, Up::XPlus, Up::XMinus];

    /// Rotation (sans symétrie) amenant cette direction sur +z.
    fn apply(self, [x, y, z]: V3) -> V3 {
        match self {
            Up::ZPlus => [x, y, z],
            Up::ZMinus => [x, -y, -z],
            Up::YPlus => [x, -z, y],
            Up::YMinus => [x, z, -y],
            Up::XPlus => [-z, y, x],
            Up::XMinus => [z, y, -x],
        }
    }
}

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

impl Mesh {
    /// Charge un fichier STL ou OBJ ; les sommets confondus sont soudés.
    pub fn load(path: &Path) -> Result<Self, String> {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
        let raw = match ext.as_str() {
            "stl" => {
                let file = std::fs::File::open(path).map_err(|e| format!("lecture impossible : {e}"))?;
                let stl = stl_io::read_stl(&mut std::io::BufReader::new(file)).map_err(|e| format!("STL invalide : {e}"))?;
                Mesh {
                    vertices: stl.vertices.iter().map(|v| [v[0] as f64, v[1] as f64, v[2] as f64]).collect(),
                    triangles: stl.faces.iter().map(|f| f.vertices.map(|i| i as u32)).collect(),
                }
            }
            "obj" => {
                let options = tobj::LoadOptions { triangulate: true, ..Default::default() };
                let (models, _) = tobj::load_obj(path, &options).map_err(|e| format!("OBJ invalide : {e}"))?;
                let mut mesh = Mesh::default();
                for m in models {
                    let base = mesh.vertices.len() as u32;
                    mesh.vertices.extend(m.mesh.positions.chunks(3).map(|p| [p[0] as f64, p[1] as f64, p[2] as f64]));
                    mesh.triangles.extend(m.mesh.indices.chunks(3).map(|t| [base + t[0], base + t[1], base + t[2]]));
                }
                mesh
            }
            _ => return Err("format non pris en charge : choisis un fichier STL ou OBJ".into()),
        };
        raw.welded()
    }

    fn welded(self) -> Result<Self, String> {
        if self.vertices.iter().flatten().any(|v| !v.is_finite()) {
            return Err("le modèle contient des coordonnées invalides".into());
        }
        let (lo, hi) = self.bounds();
        let size = (0..3).map(|a| hi[a] - lo[a]).fold(0.0, f64::max);
        if self.triangles.is_empty() || size <= 0.0 {
            return Err("le modèle ne contient aucune surface".into());
        }
        let step = size * 1e-6;
        let mut ids: HashMap<[i64; 3], u32> = HashMap::new();
        let mut vertices = Vec::new();
        let map: Vec<u32> = self
            .vertices
            .iter()
            .map(|v| {
                *ids.entry(v.map(|x| (x / step).round() as i64)).or_insert_with(|| {
                    vertices.push(*v);
                    vertices.len() as u32 - 1
                })
            })
            .collect();
        let triangles = self
            .triangles
            .iter()
            .map(|t| t.map(|i| map[i as usize]))
            .filter(|t| t[0] != t[1] && t[1] != t[2] && t[0] != t[2])
            .collect();
        Ok(Mesh { vertices, triangles })
    }

    pub fn bounds(&self) -> (V3, V3) {
        let mut lo = [f64::MAX; 3];
        let mut hi = [f64::MIN; 3];
        for v in &self.vertices {
            for a in 0..3 {
                lo[a] = lo[a].min(v[a]);
                hi[a] = hi[a].max(v[a]);
            }
        }
        (lo, hi)
    }

    fn corners(&self, t: &[u32; 3]) -> [V3; 3] {
        t.map(|i| self.vertices[i as usize])
    }

    /// Volume (mm³), exact si la surface est fermée.
    pub fn volume(&self) -> f64 {
        let signed: f64 = self
            .triangles
            .iter()
            .map(|t| {
                let [a, b, c] = self.corners(t);
                dot(a, cross(b, c)) / 6.0
            })
            .sum();
        signed.abs()
    }

    /// Nombre d'arêtes qui ne joignent pas exactement deux faces de même orientation.
    pub fn open_edges(&self) -> usize {
        let mut edges: HashMap<(u32, u32), i32> = HashMap::new();
        for t in &self.triangles {
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                *edges.entry((a.min(b), a.max(b))).or_default() += if a < b { 1 } else { -1 };
            }
        }
        edges.values().filter(|&&n| n != 0).count()
    }

    /// Place la pièce dans le moule : `up` vers +z, base à z = 0, centrée en x et y.
    pub fn oriented(&self, up: Up) -> Mesh {
        let vertices: Vec<V3> = self.vertices.iter().map(|&v| up.apply(v)).collect();
        let mut out = Mesh { vertices, triangles: self.triangles.clone() };
        let (lo, hi) = out.bounds();
        let shift = [0.5 * (lo[0] + hi[0]), 0.5 * (lo[1] + hi[1]), lo[2]];
        out.vertices.iter_mut().for_each(|v| *v = sub(*v, shift));
        out
    }

    /// Normale à chaque coin de triangle, lissée sauf aux arêtes vives (plus de 40°).
    pub fn corner_normals(&self) -> Vec<[V3; 3]> {
        let unit = |v: V3| {
            let l = dot(v, v).sqrt().max(1e-30);
            v.map(|x| x / l)
        };
        // Produit vectoriel non normalisé : pondère chaque face par son aire.
        let faces: Vec<V3> = self
            .triangles
            .iter()
            .map(|t| {
                let [a, b, c] = self.corners(t);
                cross(sub(b, a), sub(c, a))
            })
            .collect();
        let mut around: Vec<Vec<u32>> = vec![Vec::new(); self.vertices.len()];
        for (i, t) in self.triangles.iter().enumerate() {
            t.iter().for_each(|&v| around[v as usize].push(i as u32));
        }
        let limit = 40f64.to_radians().cos();
        self.triangles
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let own = unit(faces[i]);
                t.map(|v| {
                    let mut sum = [0.0; 3];
                    for &f in &around[v as usize] {
                        let n = faces[f as usize];
                        if dot(unit(n), own) >= limit {
                            (0..3).for_each(|a| sum[a] += n[a]);
                        }
                    }
                    unit(sum)
                })
            })
            .collect()
    }

    /// Découpe les triangles jusqu'à ce qu'aucune arête ne dépasse `max_edge` (mm).
    /// Une arête est coupée de la même façon des deux côtés : la surface reste fermée.
    pub fn subdivided(&self, max_edge: f64) -> Mesh {
        let mut m = self.clone();
        loop {
            let mut middle: HashMap<(u32, u32), u32> = HashMap::new();
            let mut next = Vec::with_capacity(m.triangles.len() * 2);
            for t in &m.triangles {
                let mids = [0, 1, 2].map(|k| {
                    let (a, b) = (t[k], t[(k + 1) % 3]);
                    let (p, q) = (m.vertices[a as usize], m.vertices[b as usize]);
                    let d = sub(p, q);
                    (dot(d, d) > max_edge * max_edge).then(|| {
                        *middle.entry((a.min(b), a.max(b))).or_insert_with(|| {
                            m.vertices.push([0, 1, 2].map(|i| 0.5 * (p[i] + q[i])));
                            m.vertices.len() as u32 - 1
                        })
                    })
                });
                match mids {
                    [None, None, None] => next.push(*t),
                    [Some(x), Some(y), Some(z)] => next.extend([[t[0], x, z], [x, t[1], y], [z, y, t[2]], [x, y, z]]),
                    _ => {
                        // On tourne le triangle pour que la première arête soit coupée et la dernière non.
                        let k = (0..3).find(|&k| mids[k].is_some() && mids[(k + 2) % 3].is_none()).unwrap();
                        let [a, b, c] = [t[k], t[(k + 1) % 3], t[(k + 2) % 3]];
                        let x = mids[k].unwrap();
                        match mids[(k + 1) % 3] {
                            None => next.extend([[a, x, c], [x, b, c]]),
                            Some(y) => next.extend([[x, b, y], [a, x, y], [a, y, c]]),
                        }
                    }
                }
            }
            m.triangles = next;
            if middle.is_empty() {
                return m;
            }
        }
    }

    pub fn area(&self) -> f64 {
        self.triangles
            .iter()
            .map(|t| {
                let [a, b, c] = self.corners(t);
                let n = cross(sub(b, a), sub(c, a));
                0.5 * dot(n, n).sqrt()
            })
            .sum()
    }

    /// Pièce d'exemple : galet à cinq lobes, face plate en haut (environ 110 ml).
    pub fn example() -> Mesh {
        const TURNS: usize = 120;
        const RINGS: usize = 24;
        let mut m = Mesh::default();
        for k in 0..=RINGS {
            let t = k as f64 / RINGS as f64;
            let z = 32.0 * t;
            let r0 = 20.0 + 18.0 * (1.0 - (1.0 - t).powi(3));
            for i in 0..TURNS {
                let a = i as f64 / TURNS as f64 * std::f64::consts::TAU;
                let r = r0 * (1.0 + 0.12 * (5.0 * a).cos());
                m.vertices.push([r * a.cos(), r * a.sin(), z]);
            }
        }
        let (n, id) = (TURNS as u32, |k: usize, i: usize| (k * TURNS + i % TURNS) as u32);
        for k in 0..RINGS {
            for i in 0..TURNS {
                m.triangles.push([id(k, i), id(k, i + 1), id(k + 1, i + 1)]);
                m.triangles.push([id(k, i), id(k + 1, i + 1), id(k + 1, i)]);
            }
        }
        let base = m.vertices.len() as u32;
        debug_assert_eq!(base, n * (RINGS as u32 + 1));
        m.vertices.extend([[0.0, 0.0, 0.0], [0.0, 0.0, 32.0]]);
        for i in 0..TURNS {
            m.triangles.push([base, id(0, i + 1), id(0, i)]);
            m.triangles.push([base + 1, id(RINGS, i), id(RINGS, i + 1)]);
        }
        m
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn cube(s: f64) -> Mesh {
        let vertices = (0..8).map(|n| [n & 1, n >> 1 & 1, n >> 2].map(|v| v as f64 * s)).collect();
        let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
        let triangles = quads.iter().flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]).collect();
        Mesh { vertices, triangles }
    }

    #[test]
    fn cube_volume_and_closure() {
        let mut c = cube(20.0);
        assert!((c.volume() - 8000.0).abs() < 1e-9);
        assert_eq!(c.open_edges(), 0);
        c.triangles.pop();
        assert_eq!(c.open_edges(), 3);
    }

    #[test]
    fn subdivision_keeps_the_surface() {
        for (m, edge) in [(cube(20.0), 3.0), (Mesh::example(), 2.0)] {
            let s = m.subdivided(edge);
            assert_eq!(s.open_edges(), 0);
            assert!((s.volume() / m.volume() - 1.0).abs() < 1e-9 && (s.area() / m.area() - 1.0).abs() < 1e-9);
            let longest = s.triangles.iter().flat_map(|t| { let c = s.corners(t); [0, 1, 2].map(|k| { let d = sub(c[k], c[(k + 1) % 3]); dot(d, d).sqrt() }) }).fold(0.0, f64::max);
            assert!(longest <= edge && s.triangles.len() > m.triangles.len());
        }
    }

    #[test]
    fn example_is_closed() {
        let m = Mesh::example();
        assert_eq!(m.open_edges(), 0);
        assert!((90_000.0..140_000.0).contains(&m.volume()), "{}", m.volume());
    }

    #[test]
    fn orientation_keeps_volume_and_sits_on_ground() {
        let m = Mesh::example();
        for up in Up::ALL {
            let o = m.oriented(up);
            let (lo, hi) = o.bounds();
            assert!(lo[2].abs() < 1e-9 && (lo[0] + hi[0]).abs() < 1e-9);
            assert!((o.volume() / m.volume() - 1.0).abs() < 1e-9);
            // Rotation propre : les faces restent orientées vers l'extérieur.
            let signed: f64 = o.triangles.iter().map(|t| { let [a, b, c] = o.corners(t); dot(a, cross(b, c)) }).sum();
            assert!(signed > 0.0, "{up:?} inverse les faces");
        }
        // La direction choisie monte bien.
        let tip = Mesh { vertices: vec![[0.0; 3], [0.0, 9.0, 0.0], [1.0, 0.0, 1.0]], triangles: vec![[0, 1, 2]] };
        assert!((tip.oriented(Up::YPlus).vertices[1][2] - 9.0).abs() < 1e-9);
        assert!(tip.oriented(Up::YMinus).vertices[1][2].abs() < 1e-9);
    }

    #[test]
    fn loads_stl_and_obj() {
        let dir = std::env::temp_dir().join(format!("simlicone-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let c = cube(10.0);
        let mut stl = String::from("solid c\n");
        let mut obj = String::new();
        for v in &c.vertices {
            obj += &format!("v {} {} {}\n", v[0], v[1], v[2]);
        }
        for t in &c.triangles {
            stl += "facet normal 0 0 0\nouter loop\n";
            for v in c.corners(t) {
                stl += &format!("vertex {} {} {}\n", v[0], v[1], v[2]);
            }
            stl += "endloop\nendfacet\n";
            obj += &format!("f {} {} {}\n", t[0] + 1, t[1] + 1, t[2] + 1);
        }
        stl += "endsolid c\n";
        for (name, text) in [("c.stl", stl), ("c.OBJ", obj)] {
            let path = dir.join(name);
            std::fs::write(&path, text).unwrap();
            let m = Mesh::load(&path).unwrap();
            assert_eq!((m.vertices.len(), m.triangles.len(), m.open_edges()), (8, 12, 0), "{name}");
            assert!((m.volume() - 1000.0).abs() < 1e-3);
        }
        assert!(Mesh::load(&dir.join("c.step")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
