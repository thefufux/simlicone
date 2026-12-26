//! Du résultat souhaité au contenant : cherche quoi verser dans le gobelet pour approcher les
//! couleurs peintes sur la pièce. La coulée n'est pas refaite : chaque particule connaît déjà
//! son origine, et la couleur n'influence pas l'écoulement.

use crate::surface::SurfaceMap;
use rayon::prelude::*;
use simlicone_core::{Container, Contents, Edit, Layer, PourShape, Wish};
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
/// Volumes essayés, en part du volume total.
const SMALLEST: f64 = 0.015;
const LARGEST: f64 = 0.6;
const VOLUMES: usize = 12;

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
    at: [f64; 2],
    volume: f64,
    shape: PourShape,
    /// Étendue équivalente au volume, pour `reach`.
    limit: f64,
}

/// Même mesure que `Contents::pour`.
fn reach(shape: PourShape, at: [f64; 2], level: f64, p: [f64; 3]) -> f64 {
    let r2 = (p[0] - at[0]).powi(2) + (p[1] - at[1]).powi(2);
    match shape {
        PourShape::Column => r2,
        PourShape::Puddle => r2 + (2.0 * (level - p[2])).powi(2),
    }
}

#[derive(Clone)]
struct Plan {
    /// Couleur (rang) et fin (tranche) de chaque couche.
    layers: Vec<(usize, usize)>,
    pours: Vec<Pour>,
}

struct Search<'a> {
    demand: &'a Demand,
    /// Tranche de volume de chaque particule.
    bins: Vec<u8>,
    /// Points d'égal volume dans le silicone, pour relier volume et étendue.
    filling: Vec<[f64; 3]>,
    container: Container,
    level: f64,
    total: f64,
}

impl<'a> Search<'a> {
    fn new(demand: &'a Demand, container: Container, total: f64) -> Self {
        let level = container.fill_height(total).unwrap_or(container.height);
        let bin = |z: f64| ((container.volume_below(z) / total * BINS as f64) as usize).min(BINS - 1) as u8;
        let r = Contents::radius(&container);
        let step = (total / 8000.0).cbrt();
        let (n, m) = ((2.0 * r / step).ceil() as usize, (level / step).ceil() as usize);
        let axis = |i: usize, n: usize, len: f64| (i as f64 + 0.5) / n as f64 * len;
        let filling = (0..n * n * m)
            .map(|i| [axis(i % n, n, 2.0 * r) - r, axis(i / n % n, n, 2.0 * r) - r, axis(i / n / n, m, level)])
            .filter(|p| p[0].hypot(p[1]) <= container.radius_at(p[2]))
            .collect();
        Self { bins: demand.origins.iter().map(|o| bin(o[2])).collect(), demand, filling, container, level, total }
    }

    /// Couleur reçue par chaque particule.
    fn paint(&self, plan: &Plan) -> Vec<u8> {
        let mut by_bin = [0u8; BINS];
        let mut start = 0;
        for &(color, end) in &plan.layers {
            by_bin[start..end].fill(color as u8);
            start = end;
        }
        (0..self.bins.len())
            .into_par_iter()
            .map(|i| {
                let o = self.demand.origins[i];
                let last = plan.pours.iter().rev().find(|p| reach(p.shape, p.at, self.level, o) <= p.limit);
                last.map_or(by_bin[self.bins[i] as usize], |p| p.color as u8)
            })
            .collect()
    }

    fn value(&self, plan: &Plan) -> f64 {
        let ids = self.paint(plan);
        let met: f64 = ids.iter().enumerate().map(|(i, &c)| self.demand.of(i)[c as usize] as f64).sum();
        met - LAYER_COST * plan.layers.len() as f64 - POUR_COST * plan.pours.len() as f64
    }

    /// Meilleures couches sous des versements donnés : seules comptent les particules restantes.
    fn layers(&self, pours: &[Pour]) -> Vec<(usize, usize)> {
        let n = self.demand.colors.len();
        let mut gain = vec![vec![0.0f64; n]; BINS];
        for (i, o) in self.demand.origins.iter().enumerate() {
            if !pours.iter().any(|p| reach(p.shape, p.at, self.level, *o) <= p.limit) {
                gain[self.bins[i] as usize].iter_mut().zip(self.demand.of(i)).for_each(|(g, v)| *g += *v as f64);
            }
        }
        best_layers(&gain, THINNEST, LAYER_COST)
    }

    /// Versement qui améliore le plus la note, posé après les autres.
    fn best_pour(&self, plan: &Plan) -> Option<(f64, Pour)> {
        let ids = self.paint(plan);
        let have: Vec<f32> = ids.iter().enumerate().map(|(i, &c)| self.demand.of(i)[c as usize]).collect();
        let r = self.container.radius_at(self.level);
        let around = |center: [f64; 2], step: f64, n: i32| {
            (-n..=n).flat_map(move |j| (-n..=n).map(move |i| [center[0] + i as f64 * step, center[1] + j as f64 * step])).filter(|p| p[0].hypot(p[1]) <= 0.97 * r)
        };
        let ratio = (LARGEST / SMALLEST).powf(1.0 / (VOLUMES - 1) as f64);
        let coarse: Vec<f64> = (0..VOLUMES).map(|i| self.total * SMALLEST * ratio.powi(i as i32)).collect();
        let step = r / 6.0;
        let both = [PourShape::Column, PourShape::Puddle];
        let start: Vec<_> = around([0.0; 2], step, 6).flat_map(|at| both.map(|s| (at, s))).collect();
        let mut best = self.try_pours(&have, &start, &coarse)?;
        // Puis de plus en plus fin autour du meilleur.
        for k in 1..=3 {
            let close: Vec<_> = around(best.1.at, step / 2f64.powi(k), 1).map(|at| (at, best.1.shape)).collect();
            let f = ratio.powf(0.5f64.powi(k));
            let volumes: Vec<f64> = [1.0 / f, 1.0, f].iter().map(|x| (best.1.volume * x).clamp(self.total * SMALLEST, self.total * LARGEST)).collect();
            if let Some(b) = self.try_pours(&have, &close, &volumes).filter(|b| b.0 > best.0) {
                best = b;
            }
        }
        Some(best)
    }

    /// `volumes` est croissant.
    fn try_pours(&self, have: &[f32], places: &[([f64; 2], PourShape)], volumes: &[f64]) -> Option<(f64, Pour)> {
        let n = self.demand.colors.len();
        places
            .par_iter()
            .map(|&(at, shape)| {
                let mut far: Vec<f64> = self.filling.iter().map(|&p| reach(shape, at, self.level, p)).collect();
                far.sort_unstable_by(f64::total_cmp);
                let limits: Vec<f64> = volumes.iter().map(|v| far[((v / self.total * far.len() as f64) as usize).min(far.len() - 1)]).collect();
                let mut gain = vec![0.0f64; volumes.len() * n];
                for (i, o) in self.demand.origins.iter().enumerate() {
                    let d = reach(shape, at, self.level, *o);
                    if d <= *limits.last().unwrap() {
                        let v = limits.partition_point(|l| *l < d);
                        self.demand.of(i).iter().enumerate().for_each(|(c, w)| gain[v * n + c] += (w - have[i]) as f64);
                    }
                }
                for i in n..gain.len() {
                    gain[i] += gain[i - n];
                }
                let i = (0..gain.len()).max_by(|&a, &b| gain[a].total_cmp(&gain[b])).unwrap();
                (gain[i], Pour { color: i % n, at, volume: volumes[i / n], shape, limit: limits[i / n] })
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
    }

    fn improve(&self, mut plan: Plan, max_pours: usize) -> (f64, Plan) {
        let mut value = self.value(&plan);
        let mut keep = |plan: &mut Plan, next: Plan| {
            let v = self.value(&next);
            let better = v > value + 1e-4;
            if better {
                (value, *plan) = (v, next);
            }
            better
        };
        loop {
            let mut changed = false;
            if plan.pours.len() < max_pours
                && let Some((_, p)) = self.best_pour(&plan)
            {
                let mut next = plan.clone();
                next.pours.push(p);
                changed |= keep(&mut plan, next);
            }
            // Chaque versement est retiré puis replacé au mieux, compte tenu des autres.
            for i in 0..plan.pours.len() {
                if i >= plan.pours.len() {
                    break;
                }
                let mut next = plan.clone();
                next.pours.remove(i);
                next.layers = self.layers(&next.pours);
                if keep(&mut plan, next.clone()) {
                    changed = true;
                    continue;
                }
                if let Some((_, p)) = self.best_pour(&next) {
                    next.pours.push(p);
                    changed |= keep(&mut plan, next);
                }
            }
            let next = Plan { layers: self.layers(&plan.pours), pours: plan.pours.clone() };
            changed |= keep(&mut plan, next);
            if !changed {
                return (value, plan);
            }
        }
    }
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
    let edits = plan.pours.iter().map(|p| Edit::Pour { color: demand.colors[p.color], at: p.at.map(|v| round(v, 0.5)), volume: round(p.volume, 100.0).max(100.0), shape: p.shape });
    Some(Recipe { layers: layers.collect(), edits: edits.collect() })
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
            edits: vec![Edit::Pour { color: 2, at: [15.0, 0.0], volume: 0.15 * total, shape: PourShape::Column }],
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
