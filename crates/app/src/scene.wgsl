struct View {
    view_proj: mat4x4<f32>,
    eye: vec4<f32>,
    grid_origin: vec4<f32>,  // mm, w = taille de voxel (0 : pas de résultat)
    grid_dim: vec4<u32>,     // w = 1 si la cible attend du sRGB déjà encodé
    cup: vec4<f32>,          // demi-largeur, hauteur du contenant, nombre de couleurs, lissage
    palette: array<vec4<f32>, 64>,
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

@fragment
fn liquid(v: Vary) -> @location(0) vec4<f32> {
    let dim = vec3<f32>(textureDimensions(contents));
    // Légèrement sous la surface, pour rester dans le liquide.
    let p = v.world - 0.3 * normalize(v.normal);
    let t = vec3<f32>((p.xy / V.cup.x + 1.0) * 0.5, p.z / V.cup.y);
    let id = textureLoad(contents, vec3<i32>(clamp(t * dim, vec3<f32>(0.0), dim - 1.0)), 0).r;
    return shade(V.palette[min(id, 63u)].rgb, v.world, v.normal);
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
    pivot: vec4<f32>,  // bec dans le repère de la pièce (mm), w = pesanteur (mm/s²)
    tilt: vec4<f32>,   // cosinus, sinus, bec dans le repère du gobelet (x, z) ; nul pour le moule
}
@group(1) @binding(0) var<uniform> F: Film;
@group(1) @binding(1) var<storage, read> frame_a: array<vec2<u32>>;
@group(1) @binding(2) var<storage, read> frame_b: array<vec2<u32>>;
@group(1) @binding(3) var<storage, read> leave: array<vec4<f32>>; // point et instant de sortie du gobelet
@group(1) @binding(4) var<storage, read> film_ids: array<u32>;
@group(1) @binding(5) var<storage, read> slim: array<f32>;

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
        let fallen = 0.5 * F.pivot.w * s * s;
        // La nappe qui quitte le bec se resserre en un filet, plus fin que celui du calcul et
        // qui s'amincit en accélérant.
        let thin = slim[i] * sqrt(F.jet.z / max(F.pivot.w * s, 0.3 * F.jet.z));
        let xy = mix(out.xy, mix(F.jet.xy, before.xy, thin), smoothstep(0.0, F.jet.w, fallen));
        let z = out.z - fallen;
        if (b.y == FLYING || z > after.z) { return vec4<f32>(xy, max(z, 0.0), 1.0); }
        before = vec3<f32>(xy, after.z);
        start = out.w + sqrt(2.0 * max(out.z - after.z, 0.0) / F.pivot.w);
    }
    return vec4<f32>(mix(before, after, clamp((t - start) / max(F.time.z - start, 1e-3), 0.0, 1.0)), 1.0);
}

@vertex
fn ball_vertex(@builtin(vertex_index) n: u32, @builtin(instance_index) i: u32) -> Ball {
    var corners = array<vec2<f32>, 6>(vec2(-1.0, -1.0), vec2(1.0, -1.0), vec2(1.0, 1.0), vec2(-1.0, -1.0), vec2(1.0, 1.0), vec2(-1.0, 1.0));
    var out: Ball;
    var p: vec4<f32>;
    if (F.tilt.w > 0.0) { p = place_in_cup(i); } else { p = place(i); }
    if (p.w == 0.0) { out.clip = vec4<f32>(2.0, 2.0, 2.0, 1.0); return out; }
    let to_eye = normalize(V.eye.xyz - p.xyz);
    let side = normalize(cross(vec3<f32>(0.0, 0.0, 1.0), to_eye) + vec3<f32>(1e-4, 0.0, 0.0));
    out.uv = corners[n];
    out.center = p.xyz;
    out.color = V.palette[min(film_ids[i], 63u)].rgb;
    out.clip = V.view_proj * vec4<f32>(p.xyz + F.time.w * (out.uv.x * side + out.uv.y * cross(to_eye, side)), 1.0);
    return out;
}

struct BallPixel { @location(0) color: vec4<f32>, @builtin(frag_depth) depth: f32 }

@fragment
fn ball(v: Ball) -> BallPixel {
    let r2 = dot(v.uv, v.uv);
    if (r2 > 1.0) { discard; }
    let to_eye = normalize(V.eye.xyz - v.center);
    let side = normalize(cross(vec3<f32>(0.0, 0.0, 1.0), to_eye) + vec3<f32>(1e-4, 0.0, 0.0));
    let n = v.uv.x * side + v.uv.y * cross(to_eye, side) + sqrt(1.0 - r2) * to_eye;
    let world = v.center + F.time.w * n;
    let clip = V.view_proj * vec4<f32>(world, 1.0);
    return BallPixel(shade(v.color, world, n), clip.z / clip.w);
}
