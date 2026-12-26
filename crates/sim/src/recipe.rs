//! Du résultat souhaité au contenant : cherche quoi verser dans le gobelet pour approcher les
//! couleurs peintes sur la pièce. La coulée n'est pas refaite : chaque particule connaît déjà
//! son origine, et la couleur n'influence pas l'écoulement.

use crate::surface::SurfaceMap;
use rayon::prelude::*;
use simlicone_core::{Container, Deposit, Edit, Layer, PourShape, Reduced, Volume, Wish, reduced_cell as cell};
use simlicone_geometry::{Mesh, Placement};

/// Points répartis sur la surface de la pièce, dans le repère du moule. Tous ont la même aire.
#[derive(Clone, Debug)]
pub struct Samples {
    pub points: Vec<[[f64; 3]; 2]>,
    /// Les mêmes points rangés par case, dans le même ordre, pour les afficher comme un résultat.
    pub map: SurfaceMap,
}

impl Samples {
    pub const COUNT: usize = 40_000;

    /// `mesh` est déjà placé dans le moule.
    pub fn new(mesh: &Mesh) -> Self {
        let mut points = mesh.scatter(Self::COUNT);
        let (lo, hi) = mesh.bounds();
        // Assez large pour que chaque case voisine d'un point de la surface en contienne.
        let dx = (1.5 * (mesh.area() / Self::COUNT as f64).sqrt()).max((0..3).map(|a| hi[a] - lo[a]).fold(0.0, f64::max) / 200.0);
        let origin = lo.map(|v| v - dx);
        let dim = [0, 1, 2].map(|a| ((hi[a] - lo[a]) / dx) as usize + 3);
        let cell = |p: &[[f64; 3]; 2]| {
            let c = [0, 1, 2].map(|a| ((p[0][a] - origin[a]) / dx) as usize);
            c[0] + dim[0] * (c[1] + dim[1] * c[2])
        };
        points.sort_by_cached_key(cell);
        let mut starts = vec![0u32; dim.iter().product::<usize>() + 1];
        points.iter().for_each(|p| starts[cell(p) + 1] += 1);
        for i in 1..starts.len() {
            starts[i] += starts[i - 1];
        }
        let positions = points.iter().map(|p| p[0].map(|v| v as f32)).collect();
        Self { points, map: SurfaceMap { dim, origin, dx, starts, positions, origins: vec![] } }
    }

    /// Couleur voulue à chaque point ; `None` : libre.
    pub fn wished(&self, wish: &[Wish], place: &Placement) -> Vec<Option<u8>> {
        let mut out = vec![None; self.points.len()];
        wish.iter().for_each(|w| self.apply(&mut out, w, place));
        out
    }

    /// Ajoute un geste. Le pinceau ignore les faces qui tournent le dos à celle qu'il touche :
    /// il ne traverse pas une paroi mince.
    pub fn apply(&self, out: &mut [Option<u8>], wish: &Wish, place: &Placement) {
        let (color, radius, points) = match wish {
            Wish::Fill { color } => return out.fill(Some(*color)),
            Wish::Stroke { color, radius, points } => (*color, *radius, points),
        };
        let path: Vec<[[f64; 3]; 2]> = points.iter().map(|&[p, n]| [place.to_mold(p), place.turn_to_mold(n)]).collect();
        let Some(&first) = path.first() else { return };
        let segments: Vec<[[[f64; 3]; 2]; 2]> = if path.len() == 1 { vec![[first; 2]] } else { path.windows(2).map(|w| [w[0], w[1]]).collect() };
        out.par_iter_mut().zip(&self.points).for_each(|(slot, [p, n])| {
            let touched = segments.iter().any(|[a, b]| {
                let ab = [0, 1, 2].map(|i| b[0][i] - a[0][i]);
                let ap = [0, 1, 2].map(|i| p[i] - a[0][i]);
                let len2 = dot(ab, ab);
                let t = if len2 > 0.0 { (dot(ab, ap) / len2).clamp(0.0, 1.0) } else { 0.0 };
                let gap = [0, 1, 2].map(|i| ap[i] - t * ab[i]);
                dot(gap, gap) <= radius * radius && dot(*n, if t < 0.5 { a[1] } else { b[1] }) > 0.1
            });
            if touched {
                *slot = color;
            }
        });
    }
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Particules qui colorent chaque point de la surface, et leur part (somme 1).
pub struct Links {
    starts: Vec<u32>,
    voters: Vec<(u32, f32)>,
}

impl Links {
    pub fn new(map: &SurfaceMap, samples: &Samples, smoothing: f64) -> Self {
        let lists: Vec<Vec<(u32, f32)>> = samples
            .points
            .par_iter()
            .map(|[p, _]| {
                let (mut list, mut sum) = (Vec::new(), 0.0);
                map.voters(*p, smoothing, |t, w| {
                    list.push((t as u32, w as f32));
                    sum += w;
                });
                if sum < 1e-12 {
                    return Vec::new();
                }
                // Les voix négligeables ne changent pas la couleur, mais prendraient l'essentiel de la mémoire.
                let max = list.iter().map(|v| v.1).fold(0.0, f32::max);
                list.retain(|v| v.1 > 0.003 * max);
                let sum: f32 = list.iter().map(|v| v.1).sum();
                list.iter_mut().for_each(|v| v.1 /= sum);
                list
            })
            .collect();
        let mut starts = vec![0];
        for l in &lists {
            starts.push(starts.last().unwrap() + l.len() as u32);
        }
        Self { starts, voters: lists.concat() }
    }

    fn of(&self, sample: usize) -> &[(u32, f32)] {
        &self.voters[self.starts[sample] as usize..self.starts[sample + 1] as usize]
    }

    /// Couleur dominante à chaque point ; `None` là où le moule est resté vide.
    pub fn seen(&self, ids: &[u32]) -> Vec<Option<u8>> {
        (0..self.starts.len() - 1)
            .into_par_iter()
            .map(|s| {
                let mut votes = [0.0f32; 256];
                self.of(s).iter().for_each(|&(t, w)| votes[ids[t as usize] as usize] += w);
                (0..=255u8).max_by(|&a, &b| votes[a as usize].total_cmp(&votes[b as usize])).filter(|&c| votes[c as usize] > 0.0)
            })
            .collect()
    }

    /// Compare la pièce obtenue avec `ids` (couleur de chaque particule) au résultat souhaité.
    pub fn score(&self, wished: &[Option<u8>], ids: &[u32]) -> Score {
        let mut colors = vec![[0u32; 2]; 256];
        for (w, s) in wished.iter().zip(self.seen(ids)) {
            if let Some(w) = w {
                colors[*w as usize][0] += (s == Some(*w)) as u32;
                colors[*w as usize][1] += 1;
            }
        }
        Score { colors: (0..=255u8).zip(colors).filter(|(_, n)| n[1] > 0).map(|(c, n)| (c, n[0], n[1])).collect() }
    }
}

/// Pour chaque couleur voulue : points de la bonne couleur, points peints.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Score {
    pub colors: Vec<(u8, u32, u32)>,
}

impl Score {
    /// Part de la surface peinte qui a la bonne couleur.
    pub fn total(&self) -> f64 {
        let (right, all) = self.colors.iter().fold((0, 0), |(r, a), c| (r + c.1, a + c.2));
        right as f64 / all.max(1) as f64
    }

    /// Moyenne des couleurs, chacune comptant autant quelle que soit son aire.
    pub fn balanced(&self) -> f64 {
        self.colors.iter().map(|c| c.1 as f64 / c.2 as f64).sum::<f64>() / self.colors.len().max(1) as f64
    }
}

/// Ce qu'il faut verser : couches, puis colonnes et taches dans l'ordre.
#[derive(Clone, Debug, PartialEq)]
pub struct Recipe {
    pub layers: Vec<Layer>,
    pub edits: Vec<Edit>,
}

/// Tranches de volume égal pour le découpage en couches : une tranche vaut 0,1 part.
const BINS: usize = 100;
/// Couche la plus mince (tranches) : en dessous, elle est difficile à verser.
const THINNEST: usize = 5;
/// Gain exigé pour chaque couche et chaque versement, en part de la demande totale.
const LAYER_COST: f64 = 0.004;
const POUR_COST: f64 = 0.008;
/// Part du volume total laissée au moins aux couches.
const LEAST_LAYERS: f64 = 0.1;
/// Volumes essayés, en part du silicone présent une fois versé.
const SMALLEST: f64 = 0.015;
const LARGEST: f64 = 0.6;
const VOLUMES: usize = 10;

/// Demande de chaque couleur, rapportée à l'origine des particules. Elle s'additionne : la note
/// d'un contenant est la somme, sur les particules, de la demande de la couleur reçue.
struct Demand {
    colors: Vec<u8>,
    origins: Vec<[f64; 3]>,
    /// `colors.len()` valeurs par particule ; total de 1.
    need: Vec<f32>,
}

impl Demand {
    fn new(map: &SurfaceMap, links: &Links, wished: &[Option<u8>]) -> Self {
        let mut count = [0usize; 256];
        wished.iter().flatten().for_each(|&c| count[c as usize] += 1);
        let colors: Vec<u8> = (0..=255).filter(|&c| count[c as usize] > 0).collect();
        // Un détail sur un grand fond compte plus que sa seule surface. À 0,5, une petite tache est
        // ignorée ; à 1, le fond se dégrade.
        let weight = |c: u8| (count[c as usize] as f64).powf(-0.75);
        let total: f64 = colors.iter().map(|&c| weight(c) * count[c as usize] as f64).sum();
        let mut slot = vec![u32::MAX; map.origins.len()];
        let (mut origins, mut need) = (Vec::new(), Vec::new());
        for (s, c) in wished.iter().enumerate().filter_map(|(s, c)| Some((s, (*c)?))) {
            let k = colors.binary_search(&c).unwrap();
            let w = (weight(c) / total) as f32;
            for &(t, share) in links.of(s) {
                let n = &mut slot[t as usize];
                if *n == u32::MAX {
                    *n = origins.len() as u32;
                    origins.push(map.origins[t as usize].map(|v| v as f64));
                    need.resize(need.len() + colors.len(), 0.0);
                }
                need[*n as usize * colors.len() + k] += w * share;
            }
        }
        Self { colors, origins, need }
    }

    fn of(&self, i: usize) -> &[f32] {
        &self.need[i * self.colors.len()..(i + 1) * self.colors.len()]
    }
}

#[derive(Clone, Copy, Debug)]
struct Pour {
    /// Rang de la couleur dans `Demand::colors`.
    color: usize,
    /// Point de versement réduit (disque unité).
    at: [f64; 2],
    /// Part du silicone présent une fois ce versement fait. Verser ensuite autre chose réduit donc
    /// son volume, sans déformer ce qui a déjà été trouvé.
    share: f64,
    shape: PourShape,
}

#[derive(Clone)]
struct Plan {
    /// Couleur (rang) et fin (tranche) de chaque couche.
    layers: Vec<(usize, usize)>,
    pours: Vec<Pour>,
}

/// Grille du contenu réduit, pour lire vite un contenu déjà décrit.
const GRID: [usize; 3] = [64, 64, BINS];

/// Grille plus large, pour comparer vite des milliers de versements.
const COARSE: [usize; 3] = [20, 20, 40];


/// Origines regroupées par case, et leur demande par couleur.
#[derive(Default)]
struct Spots {
    points: Vec<Reduced>,
    need: Vec<f32>,
    colors: usize,
}

impl Spots {
    fn new<'a>(colors: usize, grid: [usize; 3], items: impl Iterator<Item = (Reduced, &'a [f32])>) -> Self {
        let mut slot = vec![u32::MAX; grid.iter().product()];
        let mut counts: Vec<f64> = Vec::new();
        let mut out = Self { colors, ..Default::default() };
        for (p, need) in items {
            let n = &mut slot[cell(p, grid)];
            if *n == u32::MAX {
                *n = counts.len() as u32;
                counts.push(0.0);
                out.points.push(([0.0; 2], 0.0));
                out.need.resize(out.need.len() + colors, 0.0);
            }
            let n = *n as usize;
            // Moyenne des positions d'une même case : elle y reste.
            counts[n] += 1.0;
            let (u, w) = &mut out.points[n];
            (0..2).for_each(|a| u[a] += (p.0[a] - u[a]) / counts[n]);
            *w += (p.1 - *w) / counts[n];
            out.need[n * colors..][..colors].iter_mut().zip(need).for_each(|(a, b)| *a += b);
        }
        out
    }

    fn of(&self, i: usize) -> &[f32] {
        &self.need[i * self.colors..][..self.colors]
    }
}

struct Search {
    fine: Spots,
    coarse: Spots,
    colors: usize,
    container: Container,
    total: f64,
}

impl Search {
    fn new(demand: &Demand, container: Container, total: f64) -> Self {
        let colors = demand.colors.len();
        let fine = Spots::new(colors, GRID, demand.origins.iter().enumerate().map(|(i, o)| (reduce(&container, total, *o), demand.of(i))));
        let coarse = Spots::new(colors, COARSE, fine.points.iter().enumerate().map(|(i, p)| (*p, fine.of(i))));
        Self { fine, coarse, colors, container, total }
    }

    /// Volume présent après chaque versement (mm³).
    fn volumes(&self, pours: &[Pour]) -> Vec<f64> {
        let mut after = self.total;
        let mut out = vec![0.0; pours.len()];
        for (slot, p) in out.iter_mut().zip(pours).rev() {
            *slot = after;
            after *= 1.0 - p.share;
        }
        out
    }

    fn deposits(&self, pours: &[Pour]) -> Vec<Deposit> {
        pours.iter().zip(self.volumes(pours)).map(|(p, after)| Deposit::new(&self.container, p.at, p.share, after, p.shape)).collect()
    }

    /// Remonte les versements, du dernier au premier : rang de celui qui a apporté ce point, ou
    /// tranche d'où il vient dans les couches.
    fn trace(deposits: &[Deposit], mut p: Reduced) -> Source {
        for (i, d) in deposits.iter().enumerate().rev() {
            match d.undo(p) {
                Some(q) => p = q,
                None => return Source::Pour(i),
            }
        }
        Source::Layer(((p.1 * BINS as f64) as usize).min(BINS - 1))
    }

    fn value(&self, plan: &Plan) -> f64 {
        let deposits = self.deposits(&plan.pours);
        let by_bin = bins(&plan.layers);
        let met: f64 = (0..self.fine.points.len())
            .into_par_iter()
            .map(|i| {
                let c = match Self::trace(&deposits, self.fine.points[i]) {
                    Source::Pour(n) => plan.pours[n].color,
                    Source::Layer(b) => by_bin[b],
                };
                self.fine.of(i)[c] as f64
            })
            // Somme par paquets fixes : même résultat à chaque exécution.
            .collect::<Vec<f64>>()
            .iter()
            .sum();
        met - LAYER_COST * plan.layers.len() as f64 - POUR_COST * plan.pours.len() as f64
    }

    /// Meilleures couches sous des versements donnés : seules comptent les particules restantes.
    fn layers(&self, pours: &[Pour]) -> Vec<(usize, usize)> {
        let deposits = self.deposits(pours);
        let mut gain = vec![vec![0.0f64; self.colors]; BINS];
        for (i, p) in self.fine.points.iter().enumerate() {
            if let Source::Layer(b) = Self::trace(&deposits, *p) {
                gain[b].iter_mut().zip(self.fine.of(i)).for_each(|(g, v)| *g += *v as f64);
            }
        }
        best_layers(&gain, THINNEST, LAYER_COST)
    }

    /// Part du total qui reste aux couches.
    fn rest(pours: &[Pour]) -> f64 {
        pours.iter().map(|p| 1.0 - p.share).product()
    }

    /// Versement à ajouter après les autres pour approcher le mieux le souhait.
    fn best_pour(&self, plan: &Plan) -> Option<Pour> {
        // Le contenu actuel, lu dans une grille : il garde ses proportions quand on verse dessus.
        let deposits = self.deposits(&plan.pours);
        let by_bin = bins(&plan.layers);
        let grid: Vec<u8> = (0..GRID.iter().product::<usize>())
            .into_par_iter()
            .map(|i| {
                let c = [i % GRID[0], i / GRID[0] % GRID[1], i / GRID[0] / GRID[1]];
                let c = [0, 1, 2].map(|a| (c[a] as f64 + 0.5) / GRID[a] as f64);
                let u = [2.0 * c[0] - 1.0, 2.0 * c[1] - 1.0];
                let r = u[0].hypot(u[1]).max(1.0);
                match Self::trace(&deposits, (u.map(|v| v / r), c[2])) {
                    Source::Pour(n) => plan.pours[n].color as u8,
                    Source::Layer(b) => by_bin[b] as u8,
                }
            })
            .collect();
        let largest = LARGEST.min(1.0 - LEAST_LAYERS / Self::rest(&plan.pours));
        if largest <= SMALLEST {
            return None;
        }
        let around = |center: [f64; 2], step: f64, n: i32| {
            (-n..=n).flat_map(move |j| (-n..=n).map(move |i| [center[0] + i as f64 * step, center[1] + j as f64 * step])).filter(|p| p[0].hypot(p[1]) <= 0.97)
        };
        const STEP: f64 = 1.0 / 6.0;
        let ratio = (largest / SMALLEST).powf(1.0 / (VOLUMES - 1) as f64);
        let shares: Vec<f64> = (0..VOLUMES).map(|i| SMALLEST * ratio.powi(i as i32)).collect();
        let places: Vec<_> = around([0.0; 2], STEP, 6).collect();
        let mut best = self.try_pours(&grid, &places, &shares, &[PourShape::Column, PourShape::Puddle])?;
        // Puis de plus en plus fin autour du meilleur.
        for k in 1..=3 {
            let places: Vec<_> = around(best.1.at, STEP / 2f64.powi(k), 1).collect();
            let f = ratio.powf(0.5f64.powi(k));
            let shares = [1.0 / f, 1.0, f].map(|x| (best.1.share * x).clamp(SMALLEST, largest));
            if let Some(b) = self.try_pours(&grid, &places, &shares, &[best.1.shape]).filter(|b| b.0 > best.0) {
                best = b;
            }
        }
        Some(best.1)
    }

    fn try_pours(&self, grid: &[u8], places: &[[f64; 2]], shares: &[f64], shapes: &[PourShape]) -> Option<(f64, Pour)> {
        let kinds: Vec<(PourShape, f64, Deposit)> =
            shapes.iter().flat_map(|&s| shares.iter().map(move |&q| (s, q))).map(|(s, q)| (s, q, Deposit::new(&self.container, [0.0; 2], q, self.total, s))).collect();
        (0..kinds.len() * places.len())
            .into_par_iter()
            .map(|n| {
                let ((shape, share, deposit), at) = (&kinds[n / places.len()], places[n % places.len()]);
                let deposit = deposit.moved(at);
                let (mut kept, mut inside) = (0.0f64, vec![0.0f64; self.colors]);
                for (i, p) in self.coarse.points.iter().enumerate() {
                    let need = self.coarse.of(i);
                    match deposit.undo(*p) {
                        Some(q) => kept += need[grid[cell(q, GRID)] as usize] as f64,
                        None => inside.iter_mut().zip(need).for_each(|(a, b)| *a += *b as f64),
                    }
                }
                let color = (0..self.colors).max_by(|&a, &b| inside[a].total_cmp(&inside[b])).unwrap();
                (kept + inside[color], Pour { color, at, share: *share, shape: *shape })
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
    }

    fn improve(&self, mut plan: Plan, max_pours: usize) -> (f64, Plan) {
        let mut value = self.value(&plan);
        let mut keep = |plan: &mut Plan, next: Plan| {
            if Self::rest(&next.pours) < 0.999 * LEAST_LAYERS {
                return false;
            }
            let v = self.value(&next);
            let better = v > value + 1e-4;
            if better {
                (value, *plan) = (v, next);
            }
            better
        };
        // Chaque tour doit améliorer la note ; la borne évite de courir après des miettes.
        for _ in 0..8 {
            let mut changed = false;
            if plan.pours.len() < max_pours
                && let Some(p) = self.best_pour(&plan)
            {
                let mut next = plan.clone();
                next.pours.push(p);
                next.layers = self.layers(&next.pours);
                changed |= keep(&mut plan, next);
            }
            // Chaque versement est retiré puis replacé au mieux, compte tenu des autres.
            let mut i = 0;
            while i < plan.pours.len() {
                let mut next = plan.clone();
                next.pours.remove(i);
                next.layers = self.layers(&next.pours);
                if keep(&mut plan, next.clone()) {
                    changed = true;
                    continue;
                }
                if let Some(p) = self.best_pour(&next) {
                    next.pours.push(p);
                    next.layers = self.layers(&next.pours);
                    changed |= keep(&mut plan, next);
                }
                i += 1;
            }
            // Puis ajusté sur place : déplacer un versement déplace tout ce qui a été versé avant.
            for i in 0..plan.pours.len() {
                for (dx, dy, f) in [(0.08, 0.0, 1.0), (-0.08, 0.0, 1.0), (0.0, 0.08, 1.0), (0.0, -0.08, 1.0), (0.0, 0.0, 1.2), (0.0, 0.0, 1.0 / 1.2)] {
                    let mut next = plan.clone();
                    let p = &mut next.pours[i];
                    p.at = [p.at[0] + dx, p.at[1] + dy];
                    p.share = (p.share * f).clamp(SMALLEST, LARGEST);
                    if p.at[0].hypot(p.at[1]) <= 0.97 {
                        changed |= keep(&mut plan, next);
                    }
                }
            }
            let next = Plan { layers: self.layers(&plan.pours), pours: plan.pours.clone() };
            changed |= keep(&mut plan, next);
            if !changed {
                break;
            }
        }
        (value, plan)
    }
}

enum Source {
    Pour(usize),
    Layer(usize),
}

/// Couleur de chaque tranche.
fn bins(layers: &[(usize, usize)]) -> [usize; BINS] {
    let (mut out, mut start) = ([0; BINS], 0);
    for &(color, end) in layers {
        out[start..end].fill(color);
        start = end;
    }
    out
}

/// Découpage optimal de tranches en couches d'au moins `thinnest` tranches. `gain[b][c]` : note de
/// la tranche `b` en couleur `c`. Renvoie la couleur et la fin de chaque couche.
fn best_layers(gain: &[Vec<f64>], thinnest: usize, cost: f64) -> Vec<(usize, usize)> {
    let (bins, colors) = (gain.len(), gain[0].len());
    let mut sums = vec![vec![0.0; colors]];
    for g in gain {
        let last = sums.last().unwrap();
        sums.push(last.iter().zip(g).map(|(a, b)| a + b).collect());
    }
    // `best[b]` : note des `b` premières tranches, début et couleur de la dernière couche.
    let mut best = vec![(f64::NEG_INFINITY, 0, 0); bins + 1];
    best[0].0 = 0.0;
    for end in thinnest..=bins {
        for start in 0..=end - thinnest {
            for c in 0..colors {
                let v = best[start].0 + sums[end][c] - sums[start][c] - cost;
                if v > best[end].0 {
                    best[end] = (v, start, c);
                }
            }
        }
    }
    let (mut out, mut end) = (Vec::new(), bins);
    while end > 0 {
        let (_, start, c) = best[end];
        out.push((c, end));
        end = start;
    }
    out.reverse();
    // Sans coût, deux couches voisines peuvent avoir la même couleur.
    out.dedup_by(|next, kept| next.0 == kept.0 && { kept.1 = next.1; true });
    out
}

/// Cherche la recette la plus proche du résultat souhaité, avec `max_pours` versements au plus
/// après les couches. `None` si rien n'est peint, ou seulement là où le moule est vide.
pub fn find(map: &SurfaceMap, links: &Links, wished: &[Option<u8>], container: &Container, total: f64, max_pours: usize) -> Option<Recipe> {
    let demand = Demand::new(map, links, wished);
    if demand.origins.is_empty() {
        return None;
    }
    let search = Search::new(&demand, *container, total);

    // Partir des seules couches mène parfois à une impasse : on part aussi de chaque couleur unie.
    let mut starts = vec![Plan { layers: search.layers(&[]), pours: vec![] }];
    starts.extend((0..demand.colors.len().min(4)).map(|c| Plan { layers: vec![(c, BINS)], pours: vec![] }));
    let (_, plan) = starts.into_par_iter().map(|p| search.improve(p, max_pours)).max_by(|a, b| a.0.total_cmp(&b.0))?;
    let mut start = 0;
    let layers = plan.layers.iter().map(|&(c, end)| {
        let parts = (end - start) as f64 / 10.0;
        start = end;
        Layer { color: demand.colors[c], parts }
    });
    let round = |v: f64, unit: f64| (v / unit).round() * unit;
    let edits = plan.pours.iter().zip(search.volumes(&plan.pours)).map(|(p, after)| {
        let surface = container.radius_at(container.fill_height(after).unwrap_or(container.height));
        Edit::Add { color: demand.colors[p.color], at: p.at.map(|v| round(v * surface, 0.5)), volume: round(p.share * after, 100.0).max(100.0), shape: p.shape }
    });
    Some(Recipe { layers: layers.collect(), edits: edits.collect() })
}

fn reduce(container: &Container, total: f64, o: [f64; 3]) -> Reduced {
    let r = container.radius_at(o[2]).max(o[0].hypot(o[1]));
    ([o[0] / r, o[1] / r], (container.volume_below(o[2]) / total).min(1.0))
}

/// Grille du contenu précis, et lissage de la demande (mm). De 0,4 à 4 mm, le résultat jugé sur une
/// autre maille ne change presque pas (85 à 87 % en moyenne) : on garde le plus fidèle.
const EXACT: [usize; 3] = [96, 96, 72];
const SPREAD: f64 = 0.4;

/// Contenu le plus fidèle au résultat souhaité, sans se soucier de pouvoir le verser : chaque
/// endroit prend la couleur la plus demandée autour de lui. Les endroits que
/// personne ne demande suivent leurs voisins. `None` dans les mêmes cas que `find`.
pub fn exact(map: &SurfaceMap, links: &Links, wished: &[Option<u8>], container: &Container, total: f64) -> Option<Volume> {
    let demand = Demand::new(map, links, wished);
    if demand.origins.is_empty() {
        return None;
    }
    let level = container.fill_height(total.min(container.volume()))?;
    let across = 2.0 * container.radius_at(0.5 * level);
    let size = [across / EXACT[0] as f64, across / EXACT[1] as f64, level / EXACT[2] as f64];
    let cells: Vec<usize> = demand.origins.iter().map(|o| cell(reduce(container, total, *o), EXACT)).collect();
    let fields: Vec<Vec<f32>> = (0..demand.colors.len())
        .into_par_iter()
        .map(|c| {
            let mut field = vec![0.0f32; EXACT.iter().product()];
            cells.iter().enumerate().for_each(|(i, &n)| field[n] += demand.of(i)[c]);
            let mut sum = vec![0.0f32; field.len()];
            // De plus en plus large et de moins en moins fort : le voisinage proche décide, le
            // lointain ne sert que là où il n'y a rien.
            let mut weight = 1.0;
            let mut s = SPREAD;
            loop {
                let mut wide = field.clone();
                (0..3).for_each(|a| blur(&mut wide, EXACT, a, s / size[a]));
                sum.iter_mut().zip(&wide).for_each(|(a, b)| *a += weight * b);
                if s > 0.5 * across.max(level) {
                    break sum;
                }
                (s, weight) = (2.0 * s, 1e-3 * weight);
            }
        })
        .collect();
    let ids: Vec<u8> = (0..EXACT.iter().product())
        .map(|i| demand.colors[(0..fields.len()).max_by(|&a, &b| fields[a][i].total_cmp(&fields[b][i])).unwrap()])
        .collect();
    Some(Volume::new(EXACT, &ids))
}

/// Lissage gaussien le long d'un axe ; `sigma` en cases.
fn blur(field: &mut [f32], dim: [usize; 3], axis: usize, sigma: f64) {
    let n = dim[axis];
    let reach = ((3.0 * sigma).ceil() as usize).min(n - 1);
    let kernel: Vec<f32> = (0..=reach).map(|i| (-0.5 * (i as f64 / sigma).powi(2)).exp() as f32).collect();
    let step = dim[..axis].iter().product::<usize>();
    let mut line = vec![0.0f32; n];
    for start in (0..field.len()).filter(|i| i / step % n == 0) {
        (0..n).for_each(|i| line[i] = field[start + i * step]);
        for i in 0..n {
            field[start + i * step] = (i.saturating_sub(reach)..(i + reach + 1).min(n)).map(|j| line[j] * kernel[i.abs_diff(j)]).sum();
        }
    }
}

/// Couleurs des particules si chaque cube de côté `cell` (mm) du contenant pouvait avoir la sienne :
/// limite de ce que cette coulée peut donner, pour juger une recette.
pub fn ideal(map: &SurfaceMap, links: &Links, wished: &[Option<u8>], cell: f64) -> Vec<u32> {
    use std::collections::HashMap;
    let demand = Demand::new(map, links, wished);
    let key = |o: [f64; 3]| o.map(|v| (v / cell).floor() as i32);
    let mut cells: HashMap<[i32; 3], Vec<f32>> = HashMap::new();
    for (i, o) in demand.origins.iter().enumerate() {
        let sum = cells.entry(key(*o)).or_insert_with(|| vec![0.0; demand.colors.len()]);
        sum.iter_mut().zip(demand.of(i)).for_each(|(a, b)| *a += b);
    }
    let best = |v: &Vec<f32>| demand.colors[(0..v.len()).max_by(|&a, &b| v[a].total_cmp(&v[b])).unwrap()] as u32;
    map.origins.iter().map(|o| cells.get(&key(o.map(|v| v as f64))).map_or(0, best)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pour::Tracer;
    use simlicone_core::{Builder, Design};
    use simlicone_geometry::{Cell, Mold, Up};

    #[test]
    fn layers_match_an_exhaustive_search() {
        // Tranches et gains pseudo-aléatoires, comparés à tous les coloriages possibles.
        let mut seed = 7u32;
        let mut random = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 16) as f64 / 65536.0
        };
        for _ in 0..20 {
            let gain: Vec<Vec<f64>> = (0..8).map(|_| (0..3).map(|_| random()).collect()).collect();
            let (thin, cost) = (2, 0.3);
            let mut best = f64::MIN;
            for code in 0..3usize.pow(8) {
                let c: Vec<usize> = (0..8).map(|i| code / 3usize.pow(i) % 3).collect();
                let runs: Vec<&[usize]> = c.chunk_by(|a, b| a == b).collect();
                if runs.iter().all(|r| r.len() >= thin) {
                    best = best.max(c.iter().zip(&gain).map(|(c, g)| g[*c]).sum::<f64>() - cost * runs.len() as f64);
                }
            }
            let found = best_layers(&gain, thin, cost);
            let (mut start, mut value) = (0, -cost * found.len() as f64);
            for &(c, end) in &found {
                assert!(end - start >= thin);
                value += gain[start..end].iter().map(|g| g[c]).sum::<f64>();
                start = end;
            }
            assert!(start == 8 && (value - best).abs() < 1e-9, "{value} au lieu de {best}");
        }
    }

    /// Coulée fictive : le moule est un gobelet couché, le bas de la pièce venant du côté +x.
    fn fake() -> (Mesh, SurfaceMap, Container, f64) {
        let mesh = Mesh::example().oriented(Up::ZPlus);
        let mold = Mold::from_mesh(&mesh, 2.0).unwrap();
        let cup = Container { top_diameter: 80.0, bottom_diameter: 80.0, height: 100.0 };
        let tracers: Vec<Tracer> = (0..mold.grid.cells.len())
            .filter(|&i| mold.grid.cells[i] == Cell::Open && mold.grid.center(i)[2] < mold.height)
            .map(|i| {
                let p = mold.grid.center(i);
                Tracer { origin: [30.0 - 2.0 * p[2].min(30.0), 0.7 * p[1], 30.0 + 0.6 * p[0]], position: p, exit_time: 0.0, section: [0.0; 2] }
            })
            .collect();
        (mesh, SurfaceMap::new(&mold.grid, &tracers), cup, cup.volume_below(60.0))
    }

    #[test]
    fn a_known_recipe_is_found_again() {
        let (mesh, map, cup, total) = fake();
        let samples = Samples::new(&mesh);
        let links = Links::new(&map, &samples, 0.7);
        let mut design = Design {
            colors: vec![[0; 3]; 3],
            layers: vec![Layer { color: 0, parts: 1.0 }, Layer { color: 1, parts: 1.0 }],
            edits: vec![Edit::Add { color: 2, at: [15.0, 0.0], volume: 0.15 * total, shape: PourShape::Column }],
            wish: vec![],
        };
        let wished = links.seen(&map.ids(Builder::default().build(&cup, total, &design)));
        let clock = std::time::Instant::now();
        let recipe = find(&map, &links, &wished, &cup, total, 4).unwrap();
        println!("{recipe:?} en {:.2} s", clock.elapsed().as_secs_f64());
        (design.layers, design.edits) = (recipe.layers, recipe.edits);
        let score = links.score(&wished, &map.ids(Builder::default().build(&cup, total, &design)));
        assert!(score.total() > 0.95 && score.balanced() > 0.92, "{score:?}");
        assert!(find(&map, &links, &vec![None; wished.len()], &cup, total, 4).is_none());
        assert!(exact(&map, &links, &vec![None; wished.len()], &cup, total).is_none());
    }

    #[test]
    fn exact_contents_draw_what_no_recipe_can() {
        let (mesh, map, cup, total) = fake();
        let samples = Samples::new(&mesh);
        let links = Links::new(&map, &samples, 0.7);
        // Damier de 12 mm.
        let wished: Vec<Option<u8>> = samples.points.iter().map(|[p, _]| Some(((p[0] / 12.0).floor() + (p[1] / 12.0).floor()).rem_euclid(2.0) as u8)).collect();
        let score = |layers, edits| {
            let design = Design { colors: vec![[0; 3]; 2], layers, edits, wish: vec![] };
            links.score(&wished, &map.ids(Builder::default().build(&cup, total, &design))).total()
        };
        let volume = exact(&map, &links, &wished, &cup, total).unwrap();
        let precise = score(vec![Layer { color: 0, parts: 1.0 }], vec![Edit::Exact(std::sync::Arc::new(volume))]);
        let recipe = find(&map, &links, &wished, &cup, total, 4).unwrap();
        let recipe = score(recipe.layers, recipe.edits);
        assert!(precise > 0.93 && precise > recipe + 0.1, "{precise} contre {recipe}");
    }

    #[test]
    fn brush_does_not_cross_a_thin_wall() {
        let mesh = Mesh::example();
        let place = mesh.placement(Up::ZMinus);
        let samples = Samples::new(&mesh.oriented(Up::ZMinus));
        // Pinceau plus large que la pièce n'est épaisse, posé sur la face plate du fichier.
        let wish = [Wish::Stroke { color: Some(1), radius: 40.0, points: vec![[[0.0, 0.0, 32.0], [0.0, 0.0, 1.0]]] }];
        let wished = samples.wished(&wish, &place);
        let (mut near, mut far) = (0, 0);
        for ([p, n], w) in samples.points.iter().zip(&wished) {
            let z = place.to_file(*p)[2];
            if w.is_some() {
                assert!(place.turn_to_file(*n)[2] > 0.0);
                near += (z > 31.9) as usize;
                far += (z < 0.1) as usize;
            }
        }
        assert!(near > 1000 && far == 0);
        let erased = samples.wished(&[Wish::Fill { color: 0 }, Wish::Stroke { color: None, radius: 5.0, points: vec![[[0.0, 0.0, 32.0], [0.0, 0.0, 1.0]]] }], &place);
        let free = erased.iter().filter(|w| w.is_none()).count();
        assert!(free > 50 && free < wished.len() / 10);
    }
}
