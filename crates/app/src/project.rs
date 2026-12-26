//! Fichier de projet `.simlicone` : une archive zip contenant les réglages en JSON, la
//! pièce et, s'il existe, le résultat du calcul. Le projet se rouvre donc sans la pièce
//! d'origine et sans refaire la simulation.

use serde::{Deserialize, Serialize};
use simlicone_core::{Container, Design, Edit, Method, Silicone};
use simlicone_geometry::{Mesh, Up};
use simlicone_sim::surface::SurfaceMap;
use std::fs::File;
use std::io::{BufWriter, Read, Seek, Write};
use std::path::Path;
use zip::write::SimpleFileOptions;

pub const EXTENSION: &str = "simlicone";
/// 2 : versements qui s'ajoutent (`Edit::Add`). 3 : contenu calculé (`Edit::Exact`). Un projet est
/// écrit dans la plus ancienne version qui suffit, pour rester lisible partout.
const VERSION: u32 = 3;

fn version_for(design: &Design) -> u32 {
    let needed = design.edits.iter().map(|e| match e {
        Edit::Exact(_) => 3,
        Edit::Add { .. } => 2,
        _ => 1,
    });
    needed.max().unwrap_or(1)
}
/// Garde-fou contre un fichier abîmé qui annoncerait une taille absurde.
const MAX_ENTRY: u64 = 1 << 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Quality {
    Draft,
    Normal,
    Fine,
}

/// Tout ce qui change l'écoulement. Les couleurs n'en font pas partie.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub up: Up,
    pub container: Container,
    pub silicone: Silicone,
    #[serde(default)]
    pub method: Method,
    /// Diamètre du trou au fond (mm), pour ce seul mode.
    #[serde(default = "default_hole")]
    pub hole: f64,
    /// Silicone préparé en plus du volume de la pièce (%).
    pub margin: f64,
    pub pour_time: f64,
    pub fall_height: f64,
    /// `None` : au plus large de l'ouverture.
    pub target: Option<[f64; 2]>,
    pub quality: Quality,
}

fn within(ranges: &[(f64, f64, f64)]) -> bool {
    ranges.iter().all(|(v, lo, hi)| (lo..=hi).contains(&v))
}

pub fn container_ok(c: &Container) -> bool {
    within(&[(c.top_diameter, 10.0, 600.0), (c.bottom_diameter, 10.0, 600.0), (c.height, 10.0, 600.0)])
}

pub fn silicone_ok(s: &Silicone) -> bool {
    within(&[(s.viscosity_cps, 500.0, 200_000.0), (s.density_g_cm3, 0.8, 2.0)])
}

/// Diamètres de trou permis (mm).
pub const HOLE: (f64, f64) = (4.0, 60.0);

fn default_hole() -> f64 {
    15.0
}

/// Durées permises (s) : geste de versement, demi-tour ou écoulement.
pub fn pour_times(method: Method) -> std::ops::RangeInclusive<f64> {
    if method == Method::Flip { 0.3..=5.0 } else { 2.0..=90.0 }
}

impl Settings {
    /// Change de mode avec les réglages habituels du nouveau : ceux de l'ancien n'y ont pas de sens.
    pub fn set_method(&mut self, method: Method) {
        self.method = method;
        (self.pour_time, self.fall_height, self.margin) = match method {
            Method::Tilt => (20.0, 100.0, 15.0),
            // Le film resté sur toute la paroi retient bien plus de silicone.
            Method::Flip => (1.0, 30.0, 45.0),
            Method::Hole => (20.0, 100.0, 15.0),
        };
    }

    fn validate(&self) -> Result<(), String> {
        let ok = container_ok(&self.container)
            && silicone_ok(&self.silicone)
            && within(&[(self.margin, 0.0, 100.0), (self.fall_height, 5.0, 600.0), (self.hole, HOLE.0, HOLE.1)])
            && pour_times(self.method).contains(&self.pour_time)
            && self.target.is_none_or(|t| t.iter().all(|v| v.is_finite()));
        if ok { Ok(()) } else { Err("réglages hors limites".into()) }
    }
}

/// Bilan d'une coulée, volumes en mm³.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Balance {
    /// Part de la cavité remplie.
    pub fill: f64,
    /// Resté dans le contenant, au-dessus du bord du moule, tombé à côté.
    pub left: f64,
    pub excess: f64,
    pub spilled: f64,
    /// Durée du calcul (s).
    pub elapsed: f64,
}

#[derive(Clone, Debug)]
pub struct Outcome {
    pub map: SurfaceMap,
    pub balance: Balance,
    pub settings: Settings,
    /// Volume versé dans le contenant pour ce calcul (mm³).
    pub contents_total: f64,
}

/// Contenu d'un projet, emprunté à l'application pour l'enregistrement.
pub struct Project<'a> {
    pub name: &'a str,
    pub mesh: &'a Mesh,
    pub settings: &'a Settings,
    pub design: &'a Design,
    pub smoothing: f64,
    pub outcome: Option<&'a Outcome>,
}

pub struct Loaded {
    pub name: String,
    pub mesh: Mesh,
    pub settings: Settings,
    pub design: Design,
    pub smoothing: f64,
    pub outcome: Option<Outcome>,
}

#[derive(Serialize, Deserialize)]
struct Head {
    version: u32,
    piece: String,
    settings: Settings,
    design: Design,
    smoothing: f64,
    outcome: Option<OutcomeHead>,
}

#[derive(Serialize, Deserialize)]
struct OutcomeHead {
    settings: Settings,
    balance: Balance,
    contents_total: f64,
    dim: [usize; 3],
    origin: [f64; 3],
    dx: f64,
}

/// Écrit `path` par l'intermédiaire d'un fichier voisin : en cas d'échec, l'ancien reste intact.
pub fn write_atomic(path: &Path, write: impl FnOnce(&mut BufWriter<File>) -> Result<(), String>) -> Result<(), String> {
    let mut name = path.file_name().ok_or("nom de fichier manquant")?.to_os_string();
    name.push(".tmp");
    let temporary = path.with_file_name(name);
    let result = File::create(&temporary).map_err(|e| e.to_string()).and_then(|f| {
        let mut out = BufWriter::new(f);
        write(&mut out)?;
        out.flush().map_err(|e| e.to_string())?;
        out.get_ref().sync_all().map_err(|e| e.to_string())
    });
    let result = result.and_then(|()| std::fs::rename(&temporary, path).map_err(|e| e.to_string()));
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result.map_err(|e| format!("écriture impossible : {e}"))
}

impl Project<'_> {
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let head = Head {
            version: version_for(self.design),
            piece: self.name.into(),
            settings: self.settings.clone(),
            design: self.design.clone(),
            smoothing: self.smoothing,
            outcome: self.outcome.map(|o| OutcomeHead {
                settings: o.settings.clone(),
                balance: o.balance,
                contents_total: o.contents_total,
                dim: o.map.dim,
                origin: o.map.origin,
                dx: o.map.dx,
            }),
        };
        // Un contenu calculé compte des milliers de nombres : pas une ligne pour chacun.
        let json = if head.version < 3 { serde_json::to_vec_pretty(&head) } else { serde_json::to_vec(&head) };
        let json = json.map_err(|e| e.to_string())?;
        write_atomic(path, |file| {
            let mut zip = zip::ZipWriter::new(file);
            let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
            let mut entry = |name: &str, bytes: &[u8]| {
                zip.start_file(name, options).map_err(|e| e.to_string())?;
                zip.write_all(bytes).map_err(|e| e.to_string())
            };
            entry("projet.json", &json)?;
            entry("piece/sommets.f64", bytemuck::cast_slice(&self.mesh.vertices))?;
            entry("piece/triangles.u32", bytemuck::cast_slice(&self.mesh.triangles))?;
            if let Some(o) = self.outcome {
                entry("coulee/voxels.u32", bytemuck::cast_slice(&o.map.starts))?;
                entry("coulee/positions.f32", bytemuck::cast_slice(&o.map.positions))?;
                entry("coulee/origines.f32", bytemuck::cast_slice(&o.map.origins))?;
            }
            zip.finish().map(drop).map_err(|e| e.to_string())
        })
    }
}

fn entry<R: Read + Seek>(zip: &mut zip::ZipArchive<R>, name: &str) -> Result<Vec<u8>, String> {
    let file = zip.by_name(name).map_err(|_| format!("{name} manquant"))?;
    let mut bytes = Vec::new();
    file.take(MAX_ENTRY).read_to_end(&mut bytes).map_err(|e| format!("{name} illisible : {e}"))?;
    Ok(bytes)
}

fn values<T: bytemuck::Pod, R: Read + Seek>(zip: &mut zip::ZipArchive<R>, name: &str) -> Result<Vec<T>, String> {
    let bytes = entry(zip, name)?;
    if bytes.len() % size_of::<T>() != 0 {
        return Err(format!("{name} est tronqué"));
    }
    Ok(bytemuck::pod_collect_to_vec(&bytes))
}

pub fn load(path: &Path) -> Result<Loaded, String> {
    let file = File::open(path).map_err(|e| format!("lecture impossible : {e}"))?;
    let mut zip = zip::ZipArchive::new(std::io::BufReader::new(file)).map_err(|_| "ce n'est pas un projet Simlicone")?;
    let json = entry(&mut zip, "projet.json")?;
    // La version se lit à part : un format futur peut avoir d'autres champs.
    #[derive(Deserialize)]
    struct Version {
        version: u32,
    }
    let invalid = |e: serde_json::Error| format!("projet invalide : {e}");
    if serde_json::from_slice::<Version>(&json).map_err(invalid)?.version > VERSION {
        return Err("projet créé par une version plus récente de Simlicone".into());
    }
    let head: Head = serde_json::from_slice(&json).map_err(invalid)?;
    head.settings.validate()?;
    head.design.validate()?;

    let mesh = Mesh { vertices: values(&mut zip, "piece/sommets.f64")?, triangles: values(&mut zip, "piece/triangles.u32")? };
    let count = mesh.vertices.len() as u32;
    let sound = mesh.vertices.iter().flatten().all(|v| v.is_finite()) && mesh.triangles.iter().flatten().all(|&i| i < count);
    if mesh.triangles.is_empty() || !sound {
        return Err("la pièce du projet est abîmée".into());
    }

    let outcome = match head.outcome {
        None => None,
        Some(o) => {
            o.settings.validate()?;
            let map = SurfaceMap {
                dim: o.dim,
                origin: o.origin,
                dx: o.dx,
                starts: values(&mut zip, "coulee/voxels.u32")?,
                positions: values(&mut zip, "coulee/positions.f32")?,
                origins: values(&mut zip, "coulee/origines.f32")?,
            };
            let cells = o.dim.iter().try_fold(1usize, |n, &d| n.checked_mul(d));
            let sound = cells.is_some_and(|n| n > 0 && map.starts.len() == n + 1)
                && map.starts.is_sorted()
                && *map.starts.last().unwrap() as usize == map.positions.len()
                && map.positions.len() == map.origins.len()
                && !map.positions.is_empty()
                && o.dx > 0.0;
            if !sound {
                return Err("le résultat enregistré est abîmé".into());
            }
            Some(Outcome { map, balance: o.balance, settings: o.settings, contents_total: o.contents_total })
        }
    };
    Ok(Loaded {
        name: head.piece,
        mesh,
        settings: head.settings,
        design: head.design,
        smoothing: head.smoothing.clamp(0.3, 1.5),
        outcome,
    })
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use simlicone_core::{Layer, PourShape, Volume, Wish};
    use std::path::PathBuf;

    pub fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("simlicone-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn settings() -> Settings {
        Settings {
            up: Up::YMinus,
            container: Container { top_diameter: 80.1, bottom_diameter: 60.0, height: 100.0 / 3.0 },
            silicone: Silicone { viscosity_cps: 5000.0, density_g_cm3: 1.1 },
            method: Method::Hole,
            hole: 12.5,
            margin: 15.0,
            pour_time: 20.0,
            fall_height: 100.0,
            target: Some([1.0 / 3.0, -2.5]),
            quality: Quality::Fine,
        }
    }

    fn design() -> Design {
        Design {
            colors: vec![[1, 2, 3], [250, 0, 7]],
            layers: vec![Layer { color: 1, parts: 0.7 }],
            edits: vec![
                Edit::Pour { color: 0, at: [0.1, 0.2], volume: 1234.5, shape: PourShape::Puddle },
                Edit::Add { color: 1, at: [-0.1, 1.0 / 7.0], volume: 5000.5, shape: PourShape::Column },
                Edit::Stir { radius: 3.0, depth: 0.9, points: vec![[0.0, 0.1], [2.0 / 3.0, 5.0]] },
                Edit::Exact(std::sync::Arc::new(Volume::new([2, 1, 3], &[0, 1, 1, 0, 0, 0]))),
            ],
            wish: vec![
                Wish::Fill { color: 0 },
                Wish::Stroke { color: Some(1), radius: 4.5, points: vec![[[1.0 / 3.0, 2.0, 3.0], [0.0, 0.6, 0.8]]] },
                Wish::Stroke { color: None, radius: 1.5, points: vec![] },
            ],
        }
    }

    #[test]
    fn round_trip_is_exact() {
        let dir = folder("projet");
        let path = dir.join("essai.simlicone");
        let (mesh, settings, design) = (Mesh::example(), settings(), design());
        let map = SurfaceMap {
            dim: [1, 1, 2],
            origin: [0.1, 0.2, 0.3],
            dx: 1.7,
            starts: vec![0, 1, 2],
            positions: vec![[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]],
            origins: vec![[0.1, 0.2, 0.3], [0.4, 0.5, 0.6]],
        };
        let balance = Balance { fill: 0.99, left: 1.0, excess: 2.0, spilled: 3.0, elapsed: 40.0 };
        let outcome = Outcome { map, balance, settings: settings.clone(), contents_total: 1e5 / 3.0 };
        let project = Project { name: "Pièce d'été", mesh: &mesh, settings: &settings, design: &design, smoothing: 0.8, outcome: Some(&outcome) };
        project.save(&path).unwrap();
        // Réenregistrer par-dessus doit fonctionner aussi.
        project.save(&path).unwrap();
        let l = load(&path).unwrap();
        assert_eq!((l.name.as_str(), &l.mesh, &l.settings, &l.design, l.smoothing), ("Pièce d'été", &mesh, &settings, &design, 0.8));
        let o = l.outcome.unwrap();
        assert_eq!((o.balance, o.contents_total, &o.settings), (balance, outcome.contents_total, &settings));
        assert_eq!((&o.map.starts, &o.map.positions, &o.map.origins), (&outcome.map.starts, &outcome.map.positions, &outcome.map.origins));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "aucun fichier temporaire oublié");

        // Sans résultat.
        Project { outcome: None, ..project }.save(&path).unwrap();
        assert!(load(&path).unwrap().outcome.is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn settings_from_before_the_methods_still_load() {
        let old = r#"{"up":"ZPlus","container":{"top_diameter":80.0,"bottom_diameter":60.0,"height":100.0},
            "silicone":{"viscosity_cps":5000.0,"density_g_cm3":1.1},"margin":15.0,"pour_time":20.0,"fall_height":100.0,"target":null,"quality":"Normal"}"#;
        let mut s: Settings = serde_json::from_str(old).unwrap();
        assert_eq!((s.method, s.hole, s.validate()), (Method::Tilt, 15.0, Ok(())));
        for method in [Method::Flip, Method::Hole, Method::Tilt] {
            s.set_method(method);
            assert_eq!(s.validate(), Ok(()));
        }
    }

    #[test]
    fn projects_use_the_oldest_version_that_fits() {
        let mut d = design();
        assert_eq!(version_for(&d), 3);
        d.edits.pop();
        assert_eq!(version_for(&d), 2);
        d.edits.remove(1);
        assert_eq!(version_for(&d), 1);
    }

    #[test]
    fn designs_from_before_the_wish_still_load() {
        let d: Design = serde_json::from_str(r#"{"colors":[[1,2,3]],"layers":[{"color":0,"parts":1.0}],"edits":[]}"#).unwrap();
        assert_eq!((d.wish.len(), d.validate()), (0, Ok(())));
    }

    #[test]
    fn damaged_files_are_refused() {
        let dir = folder("abime");
        let path = dir.join("essai.simlicone");
        let (mesh, settings, mut design) = (Mesh::example(), settings(), design());
        let save = |design: &Design, mesh: &Mesh| Project { name: "", mesh, settings: &settings, design, smoothing: 0.7, outcome: None }.save(&path).unwrap();
        save(&design, &mesh);
        let good = std::fs::read(&path).unwrap();
        std::fs::write(&path, &good[..good.len() / 2]).unwrap();
        assert!(load(&path).is_err());
        std::fs::write(&path, b"bonjour").unwrap();
        assert!(load(&path).is_err());
        design.layers[0].color = 9;
        save(&design, &mesh);
        assert!(load(&path).unwrap_err_text().contains("couches"));
        design.layers[0].color = 0;
        let mut broken = mesh.clone();
        broken.triangles[0][0] = 1_000_000;
        save(&design, &broken);
        assert!(load(&path).unwrap_err_text().contains("abîmée"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    trait ErrText {
        fn unwrap_err_text(self) -> String;
    }
    impl ErrText for Result<Loaded, String> {
        fn unwrap_err_text(self) -> String {
            self.err().expect("le fichier aurait dû être refusé")
        }
    }
}
