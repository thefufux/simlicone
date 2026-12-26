struct View {
    view_proj: mat4x4<f32>,
    eye: vec4<f32>,
    grid_origin: vec4<f32>,  // mm, w = taille de voxel (0 : pas de résultat)
    grid_dim: vec4<u32>,     // w = 1 si la cible attend du sRGB déjà encodé
    cup: vec4<f32>,          // demi-largeur, hauteur du contenant, nombre de couleurs, lissage
    liquid: vec4<f32>,       // rayon au fond, rayon à la surface, niveau (mm), 1 si une couleur est transparente
    palette: array<vec4<f32>, 64>, // w = 0 : couleur transparente dans l'aperçu du contenant
}
@group(0) @binding(0) var<uniform> V: View;
@group(0) @binding(1) var<storage, read> starts: array<u32>;
@group(0) @binding(2) var<storage, read> positions: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read> ids: array<u32>;
@group(0) @binding(4) var contents: texture_3d<u32>;

struct Vary {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
}

@vertex
fn vertex(@location(0) p: vec3<f32>, @location(1) n: vec3<f32>) -> Vary {
    return Vary(V.view_proj * vec4<f32>(p, 1.0), p, n);
}

fn encode(c: vec3<f32>) -> vec3<f32> {
    if (V.grid_dim.w == 0u) { return c; }
    let x = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    return select(1.055 * pow(x, vec3<f32>(1.0 / 2.4)) - 0.055, 12.92 * x, x <= vec3<f32>(0.0031308));
}

// Silicone : diffusion douce et reflet satiné. Les lumières suivent la caméra.
fn shade(base: vec3<f32>, world: vec3<f32>, n0: vec3<f32>) -> vec4<f32> {
    let to_eye = normalize(V.eye.xyz - world);
    var n = normalize(n0);
    if (dot(n, to_eye) < 0.0) { n = -n; }
    let side = normalize(cross(vec3<f32>(0.0, 0.0, 1.0), to_eye) + vec3<f32>(1e-4, 0.0, 0.0));
    let up = cross(to_eye, side);
    let key = normalize(to_eye + 0.7 * up - 0.6 * side);
    let fill = normalize(to_eye - 0.2 * up + 1.1 * side);
    let light = 0.30 + 0.62 * max(dot(n, key) * 0.8 + 0.2, 0.0) + 0.22 * max(dot(n, fill), 0.0);
    let spec = 0.16 * pow(max(dot(n, normalize(key + to_eye)), 0.0), 38.0);
    let rim = 0.05 * pow(1.0 - max(dot(n, to_eye), 0.0), 3.0);
    return vec4<f32>(encode(base * light + spec + rim), 1.0);
}

// Même calcul que `SurfaceMap::color` : vote des particules voisines, couleur par couleur.
fn pattern(world: vec3<f32>) -> vec4<f32> {
    let dx = V.grid_origin.w;
    let g = (world - V.grid_origin.xyz) / dx;
    let base = vec3<i32>(floor(g));
    let dim = vec3<i32>(V.grid_dim.xyz);
    var votes: array<f32, 64>;
    let sharp = 1.0 / (V.cup.w * V.cup.w);
    var weight = 0.0;
    for (var n = 0; n < 27; n++) {
        let c = base + vec3<i32>(n % 3 - 1, (n / 3) % 3 - 1, n / 9 - 1);
        if (any(c < vec3<i32>(0)) || any(c >= dim)) { continue; }
        let i = c.x + dim.x * (c.y + dim.y * c.z);
        for (var t = starts[i]; t < starts[i + 1]; t++) {
            let d = (positions[t].xyz - world) / dx;
            let w = exp(-dot(d, d) * sharp);
            votes[min(ids[t], 63u)] += w;
            weight += w;
        }
    }
    var sum = vec3<f32>(0.0);
    var total = 0.0;
    for (var i = 0u; i < min(u32(V.cup.z), 64u); i++) {
        let share = votes[i] / max(weight, 1e-20);
        let s = share * share * share;
        sum += s * V.palette[i].rgb;
        total += s;
    }
    return vec4<f32>(sum / max(total, 1e-20), weight);
}

@fragment
fn part(v: Vary) -> @location(0) vec4<f32> {
    if (V.grid_origin.w == 0.0) { return shade(vec3<f32>(0.36, 0.37, 0.39), v.world, v.normal); }
    let c = pattern(v.world);
    if (c.w < 1e-12) {
        // Zone non remplie : hachures.
        let stripe = step(0.5, fract((v.world.x + v.world.y + v.world.z) / 4.0));
        return shade(mix(vec3<f32>(0.05), vec3<f32>(0.16), stripe), v.world, v.normal);
    }
    return shade(c.rgb, v.world, v.normal);
}

fn contents_at(p: vec3<f32>) -> vec4<f32> {
    let dim = vec3<f32>(textureDimensions(contents));
    let t = vec3<f32>((p.xy / V.cup.x + 1.0) * 0.5, p.z / V.cup.y);
    let id = textureLoad(contents, vec3<i32>(clamp(t * dim, vec3<f32>(0.0), dim - 1.0)), 0).r;
    return V.palette[min(id, 63u)];
}

fn in_liquid(p: vec3<f32>) -> bool {
    return p.z >= 0.0 && p.z <= V.liquid.z && length(p.xy) <= mix(V.liquid.x, V.liquid.y, p.z / V.liquid.z);
}

// Normale d'une forme intérieure : du plein vers le vide, sur assez de voxels pour effacer les marches.
fn inner_normal(p: vec3<f32>, to_eye: vec3<f32>) -> vec3<f32> {
    var sum = 1e-3 * to_eye;
    for (var i = 0; i < 125; i++) {
        let o = vec3<f32>(vec3<i32>(i % 5, (i / 5) % 5, i / 25) - 2);
        let q = p + 0.7 * o;
        if (in_liquid(q) && contents_at(q).w > 0.0) { sum -= o * exp(-0.25 * dot(o, o)); }
    }
    return normalize(sum);
}

const MARCH = 0.4;  // pas le long du regard (mm)
const HAZE = 0.003; // teinte d'une couleur transparente, par mm traversé
const SKIN = 0.10;  // et sur sa face avant, pour garder la forme du silicone

@fragment
fn liquid(v: Vary) -> @location(0) vec4<f32> {
    // Légèrement sous la surface, pour rester dans le liquide.
    let front = contents_at(v.world - 0.3 * normalize(v.normal));
    let to_eye = normalize(V.eye.xyz - v.world);
    if (V.liquid.w == 0.0 || front.w > 0.0) { return shade(front.rgb, v.world, v.normal); }
    // Le regard entre par la face avant ; la face arrière est vue au bout du trajet.
    if (dot(v.normal, to_eye) <= 0.0) { discard; }
    // Couleur prémultipliée, de l'avant vers l'arrière.
    var out = SKIN * shade(front.rgb, v.world, v.normal);
    for (var i = 1; i < 1500; i++) {
        let p = v.world - to_eye * MARCH * f32(i);
        if (!in_liquid(p)) {
            if (i == 1) { continue; } // facettes du maillage, un peu en dehors du vrai contour
            break;
        }
        let c = contents_at(p);
        if (c.w > 0.0) {
            // Affine le point d'entrée entre ce pas et le précédent.
            var far = MARCH * f32(i); var near = far - MARCH;
            for (var k = 0; k < 4; k++) {
                let mid = 0.5 * (near + far);
                if (contents_at(v.world - to_eye * mid).w > 0.0) { far = mid; } else { near = mid; }
            }
            let hit = v.world - to_eye * far;
            return out + (1.0 - out.a) * shade(c.rgb, hit, inner_normal(hit, to_eye));
        }
        out += (1.0 - out.a) * HAZE * MARCH * vec4<f32>(encode(c.rgb), 1.0);
    }
    return out;
}

@fragment
fn glass(v: Vary) -> @location(0) vec4<f32> {
    let to_eye = normalize(V.eye.xyz - v.world);
    let f = pow(1.0 - abs(dot(normalize(v.normal), to_eye)), 2.0);
    let a = 0.05 + 0.40 * f;
    return vec4<f32>(encode(vec3<f32>(0.75, 0.80, 0.85)) * a, a);
}

// --- Film de la coulée : une bille par particule, gobelet et moule dessinés séparément ---
struct Film {
    corner: vec4<f32>, // coin du domaine (mm), w = pas de position (mm)
    time: vec4<f32>,   // instant affiché, image précédente, image suivante (s), rayon des billes (mm)
    jet: vec4<f32>,    // axe du filet (mm), vitesse à l'arrivée (mm/s), chute avant d'être rond (mm)
    pivot: vec4<f32>,  // point tenu au-dessus du moule, bec ou centre (mm), w = pesanteur (mm/s²)
    tilt: vec4<f32>,   // cosinus, sinus, ce même point dans le repère du gobelet (x, z) ; nul pour le moule
}
@group(1) @binding(0) var<uniform> F: Film;
@group(1) @binding(1) var<storage, read> frame_a: array<vec2<u32>>;
@group(1) @binding(2) var<storage, read> frame_b: array<vec2<u32>>;
@group(1) @binding(3) var<storage, read> leave: array<vec4<f32>>; // point et instant de sortie du gobelet
@group(1) @binding(4) var<storage, read> film_ids: array<u32>;
@group(1) @binding(5) var<storage, read> slim: array<vec2<f32>>; // finesse du filet (0 : pas de filet), vitesse de sortie (mm/s)

const FLYING = 0xffffu;
const GONE = 0xfffeu;

struct Ball {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) center: vec3<f32>,
    @location(2) @interpolate(flat) color: vec3<f32>,
}

fn unpack(p: vec2<u32>) -> vec3<f32> {
    return F.corner.xyz + F.corner.w * vec3<f32>(f32(p.x & 0xffffu), f32(p.x >> 16u), f32(p.y));
}

// Bille du gobelet : elle disparaît à sa sortie, où celle du moule prend le relais.
fn place_in_cup(i: u32) -> vec4<f32> {
    let a = frame_a[i]; let b = frame_b[i];
    let out = leave[i];
    if (a.y == GONE || F.time.x >= out.w) { return vec4<f32>(0.0); }
    var after = unpack(b);
    var end = F.time.z;
    if (b.y == GONE) { after = out.xyz; end = out.w; }
    let p = mix(unpack(a), after, clamp((F.time.x - F.time.y) / max(end - F.time.y, 1e-3), 0.0, 1.0));
    let x = p.x - F.tilt.z; let z = p.z - F.tilt.w;
    return vec4<f32>(F.pivot.xyz + vec3<f32>(x * F.tilt.x + z * F.tilt.y, p.y, z * F.tilt.x - x * F.tilt.y), 1.0);
}

// Position à l'instant affiché ; w = 0 si la particule n'est pas visible.
fn place(i: u32) -> vec4<f32> {
    let a = frame_a[i]; let b = frame_b[i];
    if (a.y == GONE || b.y == GONE) { return vec4<f32>(0.0); }
    let t = F.time.x;
    var before = unpack(a);
    var start = F.time.y;
    let after = unpack(b);
    if (a.y == FLYING) {
        // Chute libre depuis le bec, jusqu'à la hauteur où l'image suivante retrouve la particule.
        let out = leave[i];
        let s = t - out.w;
        if (s < 0.0) { return vec4<f32>(0.0); }
        let fallen = slim[i].y * s + 0.5 * F.pivot.w * s * s;
        // La nappe qui quitte le bec se resserre en un filet, plus fin que celui du calcul et
        // qui s'amincit en accélérant.
        let thin = slim[i].x * sqrt(F.jet.z / max(F.pivot.w * s, 0.3 * F.jet.z));
        // Le bord des billes, et non leur centre, doit suivre le contour du filet.
        let wide = thin * (before.xy - F.jet.xy);
        let inset = max(1.0 - 0.8 * F.time.w / max(length(wide), 1e-3), 0.0);
        var xy = mix(out.xy, F.jet.xy + inset * wide, smoothstep(0.0, F.jet.w, fallen));
        // Gobelet retourné : chaque bille va droit à son point de chute.
        let drop = max(out.z - after.z, 1.0);
        if (slim[i].x == 0.0) { xy = mix(out.xy, before.xy, clamp(fallen / max(select(drop, out.z, b.y == FLYING), 1.0), 0.0, 1.0)); }
        let z = out.z - fallen;
        if (b.y == FLYING || z > after.z) { return vec4<f32>(xy, max(z, 0.0), 1.0); }
        before = vec3<f32>(xy, after.z);
        let v0 = slim[i].y;
        start = out.w + (sqrt(v0 * v0 + 2.0 * F.pivot.w * max(out.z - after.z, 0.0)) - v0) / F.pivot.w;
    }
    return vec4<f32>(mix(before, after, clamp((t - start) / max(F.time.z - start, 1e-3), 0.0, 1.0)), 1.0);
}

@vertex
fn ball_vertex(@builtin(vertex_index) n: u32, @builtin(instance_index) i: u32) -> Ball {
    let p = place_any(i);
    if (p.w == 0.0) { return hidden(); }
    return facing(n, i, p.xyz, F.time.w);
}

fn place_any(i: u32) -> vec4<f32> {
    if (any(F.tilt.xy != vec2<f32>(0.0))) { return place_in_cup(i); }
    return place(i);
}

fn hidden() -> Ball {
    var out: Ball;
    out.clip = vec4<f32>(2.0, 2.0, 2.0, 1.0);
    return out;
}

// Carré tourné vers l'œil, de demi-côté `size`.
fn facing(n: u32, i: u32, p: vec3<f32>, size: f32) -> Ball {
    var corners = array<vec2<f32>, 6>(vec2(-1.0, -1.0), vec2(1.0, -1.0), vec2(1.0, 1.0), vec2(-1.0, -1.0), vec2(1.0, 1.0), vec2(-1.0, 1.0));
    var out: Ball;
    let to_eye = normalize(V.eye.xyz - p);
    let side = normalize(cross(vec3<f32>(0.0, 0.0, 1.0), to_eye) + vec3<f32>(1e-4, 0.0, 0.0));
    out.uv = corners[n];
    out.center = p;
    out.color = V.palette[min(film_ids[i], 63u)].rgb;
    out.clip = V.view_proj * vec4<f32>(p + size * (out.uv.x * side + out.uv.y * cross(to_eye, side)), 1.0);
    return out;
}

// --- Surface continue, dans l'espace de l'écran (voir `surface.rs`) ---
// Les profondeurs sont mesurées le long de l'axe de vue, en mm ; 0 : rien.
struct Screen {
    eye: vec4<f32>,     // w = taille de voxel (mm)
    right: vec4<f32>,   // rayon vers le bord droit ; w = pixels par mm à 1 mm de l'œil
    up: vec4<f32>,      // w = distance de l'œil au centre de la scène (mm)
    forward: vec4<f32>,
}
@group(2) @binding(0) var<uniform> S: Screen;
@group(2) @binding(1) var depth_map: texture_2d<f32>;
@group(2) @binding(2) var color_map: texture_2d<f32>;

struct BallDepth { @location(0) z: vec4<f32>, @builtin(frag_depth) depth: f32 }

@fragment
fn ball_depth(v: Ball) -> BallDepth {
    let r2 = dot(v.uv, v.uv);
    if (r2 > 1.0) { discard; }
    let z = dot(v.center - S.eye.xyz, S.forward.xyz) - F.time.w * sqrt(1.0 - r2);
    return BallDepth(vec4<f32>(z, 0.0, 0.0, 0.0), clamp(z / 1e4, 0.0, 1.0));
}

struct ScreenVary { @builtin(position) clip: vec4<f32>, @location(0) @interpolate(linear, sample) uv: vec2<f32> }

@vertex
fn screen_vertex(@builtin(vertex_index) n: u32) -> ScreenVary {
    let uv = vec2<f32>(f32((n << 1u) & 2u), f32(n & 2u));
    return ScreenVary(vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0), uv);
}

fn depth_at(p: vec2<i32>) -> f32 {
    let size = vec2<i32>(textureDimensions(depth_map));
    // Au-delà de l'image, la surface se prolonge.
    return textureLoad(depth_map, clamp(p, vec2<i32>(0), size - 1), 0).r;
}

// Contours : chaque pixel prend la couche (devant, derrière ou vide) que ses voisins désignent.
// Les bosses des billes et les gouttes isolées s'effacent, les petits trous se comblent.
const CONTOUR = 0.9;  // écart-type du vote (voxels)
const NEAR = 0.45;    // part des voix nécessaire à la couche de devant
const STEP = 0.6;     // entre deux lectures (écarts-types)
const JUMP = 3.5;     // saut de profondeur entre deux couches (voxels) ; plus petit, une surface vue de biais se découpe

// Loin de tout bord : que du vide, ou une surface sans saut entre points opposés. Évite presque
// partout le vote, bien plus long.
fn uniform_around(p: vec2<i32>, stride: i32) -> bool {
    let z = depth_at(p);
    var axes = array<vec2<i32>, 4>(vec2(3, 0), vec2(0, 3), vec2(3, 3), vec2(3, -3));
    for (var i = 0; i < 4; i++) {
        let a = depth_at(p + stride * axes[i]); let b = depth_at(p - stride * axes[i]);
        if (z == 0.0) {
            if (a + b > 0.0) { return false; }
        } else if (a == 0.0 || b == 0.0 || abs(a + b - 2.0 * z) > JUMP * S.eye.w) { return false; }
    }
    return true;
}

fn vote(p: vec2<i32>, sigma: f32, stride: i32) -> vec4<f32> {
    if (uniform_around(p, stride)) { return vec4<f32>(depth_at(p), 0.0, 0.0, 0.0); }
    let reach = JUMP * S.eye.w;
    var z: array<f32, 49>;
    var w: array<f32, 49>;
    var left = 0.0; // voix restantes
    var empty = 0.0; var closest = 0.0; var closest_w = 0.0;
    var low = 1e9;
    var total = 0.0;
    for (var i = 0; i < 49; i++) {
        let o = stride * (vec2<i32>(i % 7, i / 7) - 3);
        let d = vec2<f32>(o) / sigma;
        z[i] = depth_at(p + o);
        w[i] = exp(-0.5 * dot(d, d));
        left += w[i]; total += w[i];
        if (z[i] == 0.0) { empty += w[i]; continue; }
        low = min(low, z[i]);
        if (w[i] > closest_w) { closest_w = w[i]; closest = z[i]; }
    }
    // Couche par couche depuis l'œil : une couche écartée ne vote plus pour les suivantes.
    for (var layer = 0; layer < 4 && low < 1e9; layer++) {
        // Une couche s'étend tant que les profondeurs se suivent, même en pente.
        var high = low;
        for (var k = 0; k < 16; k++) {
            var next = high;
            for (var i = 0; i < 49; i++) { if (z[i] <= high + reach) { next = max(next, z[i]); } }
            if (next == high) { break; }
            high = next;
        }
        var votes = 0.0; var best = 0.0; var chosen = 0.0; var after = 1e9;
        for (var i = 0; i < 49; i++) {
            if (z[i] >= low && z[i] <= high) {
                votes += w[i];
                if (w[i] > best) { best = w[i]; chosen = z[i]; }
            } else if (z[i] > high) { after = min(after, z[i]); }
        }
        // Le voisin le plus proche de cette couche ; le pixel lui-même s'il en fait partie.
        if (votes >= NEAR * left) { return vec4<f32>(chosen, 0.0, 0.0, 0.0); }
        left -= votes;
        low = after;
    }
    // Aucune couche ne l'emporte : pas de trou si le vide est minoritaire.
    return vec4<f32>(select(0.0, closest, empty < 0.5 * total), 0.0, 0.0, 0.0);
}
// Même pas pour toute l'image, mesuré au centre de la scène : la profondeur d'un pixel saute au bord.
fn contour_step() -> i32 { return max(1, i32(round(STEP * CONTOUR * S.eye.w * S.right.w / S.up.w))); }
@fragment
fn contour_wide(v: ScreenVary) -> @location(0) vec4<f32> {
    let p = vec2<i32>(v.clip.xy); let s = contour_step();
    return vote(p, f32(s) / STEP, s);
}
// Second vote, plus serré : efface les marches laissées par l'espacement du premier.
@fragment
fn contour_fine(v: ScreenVary) -> @location(0) vec4<f32> {
    let p = vec2<i32>(v.clip.xy); let s = f32(contour_step());
    return vote(p, s, max(1, i32(round(STEP * s))));
}

// Lissage gaussien limité au même morceau de surface : l'écart de profondeur toléré suit la
// pente en s'éloignant du centre, pour lisser aussi les surfaces vues de biais.
fn blur(p: vec2<i32>, axis: vec2<i32>, sigma: f32, stride: i32) -> vec4<f32> {
    let z0 = depth_at(p);
    if (z0 == 0.0) { return vec4<f32>(0.0); }
    let reach = 1.2 * S.eye.w;
    var low = vec2<f32>(z0 - reach); var high = vec2<f32>(z0 + reach);
    var pairs: array<f32, 17>;
    var n = 0;
    // Par paires symétriques : une pente ne décale pas la moyenne.
    for (var k = 1; k <= 16 && f32(k * stride) <= 2.0 * sigma; k++) {
        let v = vec2<f32>(depth_at(p + k * stride * axis), depth_at(p - k * stride * axis));
        if (any(v == vec2<f32>(0.0)) || any(v < low) || any(v > high)) { break; }
        low = min(low, v - reach); high = max(high, v + reach);
        pairs[k] = v.x + v.y;
        n = k;
    }
    // Près d'un bord, la gaussienne se resserre au lieu d'être coupée net : pas de stries.
    let width = min(sigma, 0.5 * f32((n + 1) * stride));
    var sum = z0; var weight = 1.0;
    for (var k = 1; k <= n; k++) {
        let d = f32(k * stride) / width;
        let w = exp(-0.5 * d * d);
        sum += w * pairs[k]; weight += 2.0 * w;
    }
    return vec4<f32>(sum / weight, 0.0, 0.0, 0.0);
}
fn sigma_at(p: vec2<i32>) -> f32 { return 1.1 * S.eye.w * S.right.w / max(depth_at(p), 1.0); }
fn stride_for(sigma: f32) -> i32 { return max(1, i32(ceil(sigma / 8.0))); }

fn wide(at: vec2<f32>, axis: vec2<i32>) -> vec4<f32> {
    let sigma = sigma_at(vec2<i32>(at));
    return blur(vec2<i32>(at), axis, sigma, stride_for(sigma));
}
// Dernière passe, pixel par pixel : efface la trame laissée par l'espacement des lectures.
fn polish(at: vec2<f32>, axis: vec2<i32>) -> vec4<f32> {
    return blur(vec2<i32>(at), axis, 1.5 * f32(stride_for(sigma_at(vec2<i32>(at)))), 1);
}
@fragment
fn wide_x(v: ScreenVary) -> @location(0) vec4<f32> { return wide(v.clip.xy, vec2<i32>(1, 0)); }
@fragment
fn wide_y(v: ScreenVary) -> @location(0) vec4<f32> { return wide(v.clip.xy, vec2<i32>(0, 1)); }
@fragment
fn polish_x(v: ScreenVary) -> @location(0) vec4<f32> { return polish(v.clip.xy, vec2<i32>(1, 0)); }
@fragment
fn polish_y(v: ScreenVary) -> @location(0) vec4<f32> { return polish(v.clip.xy, vec2<i32>(0, 1)); }

fn on_ray(p: vec2<f32>, z: f32) -> vec3<f32> {
    let s = p / vec2<f32>(textureDimensions(depth_map)) * 2.0 - 1.0;
    return S.eye.xyz + z * (S.forward.xyz + s.x * S.right.xyz - s.y * S.up.xyz);
}

const TINT_SIZE = 1.8; // voxels

@vertex
fn tint_vertex(@builtin(vertex_index) n: u32, @builtin(instance_index) i: u32) -> Ball {
    let p = place_any(i);
    if (p.w == 0.0) { return hidden(); }
    // Loin derrière la surface visible : sans effet sur sa couleur.
    let clip = V.view_proj * vec4<f32>(p.xyz, 1.0);
    let at = vec2<f32>(0.5 + 0.5 * clip.x / clip.w, 0.5 - 0.5 * clip.y / clip.w) * vec2<f32>(textureDimensions(depth_map));
    let z = depth_at(vec2<i32>(floor(at)));
    if (z > 0.0 && dot(p.xyz - S.eye.xyz, S.forward.xyz) > z + 6.0 * S.eye.w) { return hidden(); }
    return facing(n, i, p.xyz, TINT_SIZE * S.eye.w);
}

// Moyenne des couleurs des particules proches de la surface, jamais de leurs origines.
@fragment
fn tint(v: Ball) -> @location(0) vec4<f32> {
    let z = depth_at(vec2<i32>(v.clip.xy));
    if (z == 0.0) { discard; }
    let d = (on_ray(v.clip.xy, z) - v.center) / S.eye.w;
    let w = exp(-dot(d, d) / 0.36);
    if (w < 1e-4) { discard; }
    return vec4<f32>(v.color * w, w);
}

struct SurfacePixel { @location(0) color: vec4<f32>, @builtin(frag_depth) depth: f32 }

// Pente de la surface le long d'un axe : le côté où la profondeur varie le moins.
fn slope(p: vec2<i32>, z: f32, axis: vec2<i32>) -> vec3<f32> {
    let here = vec2<f32>(p) + 0.5;
    let a = depth_at(p + axis); let b = depth_at(p - axis);
    let step = vec2<f32>(axis);
    if (a != 0.0 && (b == 0.0 || abs(a - z) < abs(b - z))) { return on_ray(here + step, a) - on_ray(here, z); }
    if (b != 0.0) { return on_ray(here, z) - on_ray(here - step, b); }
    return on_ray(here + step, z) - on_ray(here, z);
}

@fragment
fn surface(v: ScreenVary) -> SurfacePixel {
    let at = v.uv * vec2<f32>(textureDimensions(depth_map));
    let p = vec2<i32>(at);
    let z = depth_at(p);
    if (z == 0.0) { discard; }
    var c = textureLoad(color_map, p, 0);
    // Aucune particule assez proche (repli, bord comblé) : couleur des pixels voisins.
    if (c.a < 1e-4) {
        for (var i = 0; i < 49; i++) { c += textureLoad(color_map, p + contour_step() * (vec2<i32>(i % 7, i / 7) - 3), 0); }
        if (c.a < 1e-4) { discard; }
    }
    let n = normalize(cross(slope(p, z, vec2<i32>(1, 0)), slope(p, z, vec2<i32>(0, 1))));
    // Les billes dépassent de la vraie surface : on la recule d'autant, derrière le verre.
    let world = on_ray(at, z + 0.45 * S.eye.w);
    let clip = V.view_proj * vec4<f32>(world, 1.0);
    return SurfacePixel(shade(c.rgb / c.a, world, n), clip.z / clip.w);
}
