// Écoulement visqueux incompressible à surface libre, APIC sur grille décalée (MAC).
// Unités : longueur = 1 voxel, temps = 1 s. La face `a` du voxel c est à c - a/2.

struct Params {
    dim: vec4<u32>,      // nx, ny, nz, x périodique
    gravity: vec4<f32>,  // voxels/s², w = temps en fin de pas
    num: vec4<f32>,      // dt, beta = nu.dt/dx², gain densité, particules par voxel
    count: vec4<u32>,    // particules, voxels
}
struct Coef { c: vec4<f32> }

// pos.w : 0 active ; > 0 en vol, lâchée à cet instant ; < 0 sortie à l'instant -w.
// cN = (ligne N de la matrice affine, composante N de la vitesse)
struct Particle { pos: vec4<f32>, cx: vec4<f32>, cy: vec4<f32>, cz: vec4<f32> }

@group(0) @binding(0) var<uniform> P: Params;
@group(0) @binding(1) var<storage, read_write> parts: array<Particle>;
@group(0) @binding(2) var<storage, read_write> acc: array<atomic<i32>>;
@group(0) @binding(3) var<storage, read_write> ctype: array<u32>;
@group(0) @binding(4) var<storage, read_write> flags: array<u32>;
@group(0) @binding(5) var<storage, read_write> vel: array<vec4<f32>>;
@group(0) @binding(6) var<storage, read_write> rhs: array<vec4<f32>>;
@group(0) @binding(7) var<storage, read_write> dir: array<vec4<f32>>;
@group(0) @binding(8) var<storage, read_write> idiag: array<vec4<f32>>;
@group(0) @binding(9) var<storage, read_write> q: array<f32>;
@group(0) @binding(10) var<storage, read_write> cg: array<vec4<f32>>; // phi, r, p, Ap
@group(0) @binding(11) var<storage, read_write> red: array<f32>;
@group(0) @binding(12) var<storage, read> stat: array<vec4<f32>>; // poids au repos, type de voxel
@group(1) @binding(0) var<uniform> K: Coef;

const AIR = 0u; const SOLID = 1u; const FLUID = 2u;
const SCALE = 1048576.0;
const RED_HEAD = 8u; // red[0]=rz, red[1]=alpha, red[2]=beta, red[3]=rz initial

fn idx(c: vec3<i32>) -> u32 {
    let d = vec3<i32>(P.dim.xyz);
    var x = c.x;
    if (P.dim.w == 1u) { x = (x + d.x) % d.x; }
    let e = clamp(vec3<i32>(x, c.y, c.z), vec3<i32>(0), d - 1);
    return u32(e.x + d.x * (e.y + d.y * e.z));
}
fn cell(i: u32) -> vec3<i32> {
    let nx = P.dim.x; let ny = P.dim.y;
    return vec3<i32>(i32(i % nx), i32((i / nx) % ny), i32(i / (nx * ny)));
}
fn unit(a: u32) -> vec3<i32> {
    return vec3<i32>(i32(a == 0u), i32(a == 1u), i32(a == 2u));
}
fn static_type(c: vec3<i32>) -> u32 { return u32(stat[idx(c)].w); }

@compute @workgroup_size(256)
fn clear(@builtin(global_invocation_id) g: vec3<u32>) {
    if (g.x >= P.count.y) { return; }
    for (var a = 0u; a < 8u; a++) { atomicStore(&acc[g.x * 8u + a], 0); }
}

@compute @workgroup_size(256)
fn p2g(@builtin(global_invocation_id) g: vec3<u32>) {
    if (g.x >= P.count.x) { return; }
    let p = parts[g.x];
    if (p.pos.w != 0.0) { return; }
    let x = p.pos.xyz;
    let here = vec3<i32>(floor(x));
    atomicAdd(&acc[idx(here) * 8u + 6u], 1);
    for (var a = 0u; a < 3u; a++) {
        var row = p.cx;
        if (a == 1u) { row = p.cy; } else if (a == 2u) { row = p.cz; }
        let off = vec3<f32>(0.5) - 0.5 * vec3<f32>(unit(a));
        let s = x - off;
        let base = floor(s);
        let f = s - base;
        for (var n = 0u; n < 8u; n++) {
            let o = vec3<f32>(f32(n & 1u), f32((n >> 1u) & 1u), f32(n >> 2u));
            let w3 = mix(1.0 - f, f, o);
            let w = w3.x * w3.y * w3.z;
            let v = clamp((row.w + dot(row.xyz, o - f)) * P.num.x, -8.0, 8.0);
            let i = idx(vec3<i32>(base + o)) * 8u;
            atomicAdd(&acc[i + a], i32(round(w * v * SCALE)));
            atomicAdd(&acc[i + 3u + a], i32(round(w * SCALE)));
        }
    }
}

// Type des voxels ; un trou d'un voxel entouré de fluide reste fluide.
@compute @workgroup_size(256)
fn classify_cells(@builtin(global_invocation_id) g: vec3<u32>) {
    if (g.x >= P.count.y) { return; }
    let c = cell(g.x);
    var t = AIR;
    if (static_type(c) == SOLID) { t = SOLID; }
    else if (atomicLoad(&acc[g.x * 8u + 6u]) > 0) { t = FLUID; }
    else {
        var wet = 0u; var full = 0u;
        for (var a = 0u; a < 3u; a++) {
            for (var s = -1; s <= 1; s += 2) {
                let n = c + s * unit(a);
                if (atomicLoad(&acc[idx(n) * 8u + 6u]) > 0) { wet++; full++; }
                else if (static_type(n) == SOLID) { full++; }
            }
        }
        if (full == 6u && wet > 0u) { t = FLUID; }
    }
    ctype[g.x] = t;
    if (t != FLUID) { q[g.x] = 0.0; }
}

// Bits 0-1 type, 2-4 face inconnue, 5-7 face solide, 8-10 face noyée dans le solide.
@compute @workgroup_size(256)
fn classify_faces(@builtin(global_invocation_id) g: vec3<u32>) {
    if (g.x >= P.count.y) { return; }
    let c = cell(g.x);
    let t = ctype[g.x];
    var f = t;
    for (var a = 0u; a < 3u; a++) {
        let n = ctype[idx(c - unit(a))];
        if (t == SOLID || n == SOLID) {
            f |= 1u << (5u + a);
            if (t == n) { f |= 1u << (8u + a); }
        } else if (t == FLUID || n == FLUID) {
            f |= 1u << (2u + a);
        }
    }
    flags[g.x] = f;
}

fn valid(f: u32, a: u32) -> bool { return (f & (0x24u << a)) != 0u; }
fn buried(f: u32, a: u32) -> u32 { return (f >> (8u + a)) & 1u; }

// Arêtes xy, xz, yz : bit 11+5e active, puis 4 bits de faces fantômes.
// Une arête touchant l'air n'exerce aucune contrainte (surface libre).
@compute @workgroup_size(256)
fn classify_edges(@builtin(global_invocation_id) g: vec3<u32>) {
    if (g.x >= P.count.y) { return; }
    let c = cell(g.x);
    let m = 0x7ffu;
    let f = flags[g.x] & m;
    var fn3 = array<u32, 3>(flags[idx(c - unit(0u))] & m, flags[idx(c - unit(1u))] & m, flags[idx(c - unit(2u))] & m);
    var out = f;
    for (var e = 0u; e < 3u; e++) {
        let a = select(0u, 1u, e == 2u);
        let b = select(2u, 1u, e == 0u);
        let fa = fn3[a]; let fb = fn3[b];
        if (valid(f, a) && valid(fb, a) && valid(f, b) && valid(fa, b)) {
            let bits = 1u | (buried(f, a) << 1u) | (buried(fb, a) << 2u) | (buried(f, b) << 3u) | (buried(fa, b) << 4u);
            out |= bits << (11u + 5u * e);
        }
    }
    atomicStore(&acc[g.x * 8u + 7u], i32(out));
}

@compute @workgroup_size(256)
fn store_flags(@builtin(global_invocation_id) g: vec3<u32>) {
    if (g.x >= P.count.y) { return; }
    flags[g.x] = u32(atomicLoad(&acc[g.x * 8u + 7u]));
}

fn ebits(f: u32, e: u32) -> u32 { return (f >> (11u + 5u * e)) & 31u; }
// Contrainte d'arête : (p - m) + (r - s) ; face noyée = opposée de sa voisine (adhérence).
fn stress(bits: u32, p: f32, m: f32, r: f32, s: f32) -> f32 {
    if ((bits & 1u) == 0u) { return 0.0; }
    var d1 = p - m; var d2 = r - s;
    if ((bits & 2u) != 0u) { d1 = -2.0 * m; }
    if ((bits & 4u) != 0u) { d1 = select(2.0 * p, 0.0, (bits & 2u) != 0u); }
    if ((bits & 8u) != 0u) { d2 = -2.0 * s; }
    if ((bits & 16u) != 0u) { d2 = select(2.0 * r, 0.0, (bits & 8u) != 0u); }
    return d1 + d2;
}
fn fluidf(f: u32) -> f32 { return select(0.0, 2.0, (f & 3u) == FLUID); }

fn viscous_force(c: vec3<i32>, f: u32) -> vec3<f32> {
    let X = unit(0u); let Y = unit(1u); let Z = unit(2u);
    let ixm = idx(c - X); let iym = idx(c - Y); let izm = idx(c - Z);
    let ixp = idx(c + X); let iyp = idx(c + Y); let izp = idx(c + Z);
    let v = vel[idx(c)].xyz;
    let xm = vel[ixm].xyz; let ym = vel[iym].xyz; let zm = vel[izm].xyz;
    let xp = vel[ixp].xyz; let yp = vel[iyp].xyz; let zp = vel[izp].xyz;
    let fx = flags[ixp]; let fy = flags[iyp]; let fz = flags[izp];
    let n0 = fluidf(f);
    let nx = n0 * (xp.x - v.x) - fluidf(flags[ixm]) * (v.x - xm.x);
    let ny = n0 * (yp.y - v.y) - fluidf(flags[iym]) * (v.y - ym.y);
    let nz = n0 * (zp.z - v.z) - fluidf(flags[izm]) * (v.z - zm.z);
    let xy = stress(ebits(f, 0u), v.x, ym.x, v.y, xm.y);
    let xz = stress(ebits(f, 1u), v.x, zm.x, v.z, xm.z);
    let yz = stress(ebits(f, 2u), v.y, zm.y, v.z, ym.z);
    let xy_x = stress(ebits(fx, 0u), xp.x, vel[idx(c + X - Y)].x, xp.y, v.y);
    let xz_x = stress(ebits(fx, 1u), xp.x, vel[idx(c + X - Z)].x, xp.z, v.z);
    let xy_y = stress(ebits(fy, 0u), yp.x, v.x, yp.y, vel[idx(c + Y - X)].y);
    let yz_y = stress(ebits(fy, 2u), yp.y, vel[idx(c + Y - Z)].y, yp.z, v.z);
    let xz_z = stress(ebits(fz, 1u), zp.x, v.x, zp.z, vel[idx(c + Z - X)].z);
    let yz_z = stress(ebits(fz, 2u), zp.y, v.y, zp.z, vel[idx(c + Z - Y)].z);
    return vec3<f32>(nx + xy_y - xy + xz_z - xz, ny + xy_x - xy + yz_z - yz, nz + xz_x - xz + yz_y - yz);
}

fn dofs(f: u32) -> vec3<f32> {
    return vec3<f32>(f32((f >> 2u) & 1u), f32((f >> 3u) & 1u), f32((f >> 4u) & 1u));
}
fn edge_weight(bits: u32, pair: u32) -> f32 {
    if ((bits & 1u) == 0u) { return 0.0; }
    return select(1.0, 2.0, (bits & (6u << (2u * pair))) != 0u);
}

@compute @workgroup_size(256)
fn setup(@builtin(global_invocation_id) g: vec3<u32>) {
    if (g.x >= P.count.y) { return; }
    let c = cell(g.x);
    let f = flags[g.x];
    let d = dofs(f);
    let dt = P.num.x;
    var u = vec3<f32>(0.0);
    var gq = vec3<f32>(0.0);
    var diag = vec3<f32>(0.0);
    let fp = array<u32, 3>(flags[idx(c + unit(0u))], flags[idx(c + unit(1u))], flags[idx(c + unit(2u))]);
    let e0 = vec3<u32>(ebits(f, 0u), ebits(f, 1u), ebits(f, 2u));
    for (var a = 0u; a < 3u; a++) {
        if (d[a] == 0.0) { continue; }
        let w = atomicLoad(&acc[g.x * 8u + 3u + a]);
        if (w > 64) { u[a] = f32(atomicLoad(&acc[g.x * 8u + a])) / f32(w) / dt; }
        let im = idx(c - unit(a));
        gq[a] = q[g.x] - q[im];
        diag[a] = fluidf(f) + fluidf(flags[im]);
    }
    diag.x += edge_weight(e0.x, 0u) + edge_weight(e0.y, 0u) + edge_weight(ebits(fp[1], 0u), 0u) + edge_weight(ebits(fp[2], 1u), 0u);
    diag.y += edge_weight(e0.x, 1u) + edge_weight(e0.z, 0u) + edge_weight(ebits(fp[0], 0u), 1u) + edge_weight(ebits(fp[2], 2u), 0u);
    diag.z += edge_weight(e0.y, 1u) + edge_weight(e0.z, 1u) + edge_weight(ebits(fp[0], 1u), 1u) + edge_weight(ebits(fp[1], 2u), 1u);
    vel[g.x] = vec4<f32>(u, 0.0);
    rhs[g.x] = vec4<f32>((u + dt * (P.gravity.xyz - gq)) * d, 0.0);
    idiag[g.x] = vec4<f32>(d / (1.0 + P.num.y * diag), 0.0);
    dir[g.x] = vec4<f32>(0.0);
}

// Itération de Chebyshev pour (I - beta L) u = rhs.
@compute @workgroup_size(256)
fn cheb_dir(@builtin(global_invocation_id) g: vec3<u32>) {
    if (g.x >= P.count.y) { return; }
    let f = flags[g.x];
    if ((f & 0x1cu) == 0u) { return; }
    let r = rhs[g.x].xyz - vel[g.x].xyz + P.num.y * viscous_force(cell(g.x), f);
    dir[g.x] = vec4<f32>(K.c.x * dir[g.x].xyz + K.c.y * idiag[g.x].xyz * r, 0.0);
}
@compute @workgroup_size(256)
fn cheb_add(@builtin(global_invocation_id) g: vec3<u32>) {
    if (g.x >= P.count.y || (flags[g.x] & 0x1cu) == 0u) { return; }
    vel[g.x] += dir[g.x];
}

// --- Pression : gradient conjugué préconditionné par la diagonale ---
var<workgroup> part: array<f32, 256>;

fn partial(local: u32) {
    // Somme en deux temps : 16 paquets de 16, puis le total.
    if (local < 16u) {
        var s = 0.0;
        for (var i = 0u; i < 16u; i++) { s += part[local * 16u + i]; }
        part[local * 16u] = s;
    }
}
fn total() -> f32 {
    var s = 0.0;
    for (var i = 0u; i < 16u; i++) { s += part[i * 16u]; }
    return s;
}
fn pdiag(c: vec3<i32>) -> f32 {
    var n = 0.0;
    for (var a = 0u; a < 3u; a++) {
        if ((flags[idx(c - unit(a))] & 3u) != SOLID) { n += 1.0; }
        if ((flags[idx(c + unit(a))] & 3u) != SOLID) { n += 1.0; }
    }
    return max(n, 1.0);
}

@compute @workgroup_size(256)
fn cg_init(@builtin(global_invocation_id) g: vec3<u32>, @builtin(local_invocation_index) l: u32, @builtin(workgroup_id) wg: vec3<u32>) {
    var s = 0.0;
    for (var n = 0u; n < 8u; n++) {
        let i = g.x * 8u + n;
        if (i >= P.count.y) { break; }
        if ((flags[i] & 3u) != FLUID) { cg[i] = vec4<f32>(0.0); continue; }
        let c = cell(i);
        var div = 0.0; var dens = 0.0; var nf = 0.0; var inner = true;
        for (var a = 0u; a < 3u; a++) {
            let ip = idx(c + unit(a));
            let im = idx(c - unit(a));
            div += vel[ip][a] - vel[i][a];
            if ((flags[i] & (32u << a)) == 0u) { dens += f32(atomicLoad(&acc[i * 8u + 3u + a])) / stat[i][a]; nf += 1.0; }
            if ((flags[ip] & (32u << a)) == 0u) { dens += f32(atomicLoad(&acc[ip * 8u + 3u + a])) / stat[ip][a]; nf += 1.0; }
            inner = inner && (flags[ip] & 3u) != AIR && (flags[im] & 3u) != AIR;
        }
        // Dérive de densité : on écarte les zones tassées, on resserre les vides internes.
        var e = dens / max(nf, 1.0) / (SCALE * P.num.w) - 1.0;
        if (!inner) { e = max(e, 0.0); }
        let src = clamp(P.num.z * e, -0.05, 0.05) / P.num.x;
        let r = src - div;
        let z = r / pdiag(c);
        cg[i] = vec4<f32>(0.0, r, z, 0.0);
        s += r * z;
    }
    part[l] = s;
    workgroupBarrier(); partial(l); workgroupBarrier();
    if (l == 0u) { red[RED_HEAD + wg.x] = total(); }
}
fn sum_groups() -> f32 {
    var s = 0.0;
    let n = (P.count.y + 2047u) / 2048u;
    for (var i = 0u; i < n; i++) { s += red[RED_HEAD + i]; }
    return s;
}
@compute @workgroup_size(1)
fn cg_start() { let s = sum_groups(); red[0] = s; red[3] = s; }

@compute @workgroup_size(256)
fn cg_apply(@builtin(global_invocation_id) g: vec3<u32>, @builtin(local_invocation_index) l: u32, @builtin(workgroup_id) wg: vec3<u32>) {
    var s = 0.0;
    for (var n = 0u; n < 8u; n++) {
        let i = g.x * 8u + n;
        if (i >= P.count.y) { break; }
        if ((flags[i] & 3u) != FLUID) { continue; }
        let c = cell(i);
        let p = cg[i].z;
        var ap = 0.0;
        for (var a = 0u; a < 3u; a++) {
            let ip = idx(c + unit(a)); let im = idx(c - unit(a));
            if ((flags[ip] & 3u) != SOLID) { ap += p - cg[ip].z; }
            if ((flags[im] & 3u) != SOLID) { ap += p - cg[im].z; }
        }
        cg[i].w = ap;
        s += p * ap;
    }
    part[l] = s;
    workgroupBarrier(); partial(l); workgroupBarrier();
    if (l == 0u) { red[RED_HEAD + wg.x] = total(); }
}
@compute @workgroup_size(1)
fn cg_alpha() {
    let pap = sum_groups();
    red[1] = select(0.0, red[0] / pap, pap > 1e-30 && red[0] > 1e-12 * red[3]);
}
@compute @workgroup_size(256)
fn cg_update(@builtin(global_invocation_id) g: vec3<u32>, @builtin(local_invocation_index) l: u32, @builtin(workgroup_id) wg: vec3<u32>) {
    var s = 0.0;
    let alpha = red[1];
    for (var n = 0u; n < 8u; n++) {
        let i = g.x * 8u + n;
        if (i >= P.count.y) { break; }
        if ((flags[i] & 3u) != FLUID) { continue; }
        var v = cg[i];
        v.x += alpha * v.z;
        v.y -= alpha * v.w;
        cg[i] = v;
        s += v.y * v.y / pdiag(cell(i));
    }
    part[l] = s;
    workgroupBarrier(); partial(l); workgroupBarrier();
    if (l == 0u) { red[RED_HEAD + wg.x] = total(); }
}
@compute @workgroup_size(1)
fn cg_beta() {
    let s = sum_groups();
    red[2] = select(0.0, s / red[0], red[0] > 1e-30);
    red[0] = s;
}
@compute @workgroup_size(256)
fn cg_dir(@builtin(global_invocation_id) g: vec3<u32>) {
    if (g.x >= P.count.y || (flags[g.x] & 3u) != FLUID) { return; }
    cg[g.x].z = cg[g.x].y / pdiag(cell(g.x)) + red[2] * cg[g.x].z;
}

@compute @workgroup_size(256)
fn project(@builtin(global_invocation_id) g: vec3<u32>) {
    if (g.x >= P.count.y) { return; }
    let c = cell(g.x);
    let phi = cg[g.x].x;
    let gr = vec3<f32>(phi - cg[idx(c - unit(0u))].x, phi - cg[idx(c - unit(1u))].x, phi - cg[idx(c - unit(2u))].x);
    vel[g.x] = vec4<f32>((vel[g.x].xyz - gr) * dofs(flags[g.x]), 0.0);
    q[g.x] += phi / P.num.x;
}

// Vitesse (w) et gradient (xyz) d'une composante, sur les seules faces définies.
fn sample(x: vec3<f32>, a: u32, fallback: f32) -> vec4<f32> {
    let s = x - (vec3<f32>(0.5) - 0.5 * vec3<f32>(unit(a)));
    let base = floor(s);
    let f = s - base;
    var v: array<f32, 8>;
    var ok: array<bool, 8>;
    var sw = 0.0; var sv = 0.0;
    for (var n = 0u; n < 8u; n++) {
        let o = vec3<f32>(f32(n & 1u), f32((n >> 1u) & 1u), f32(n >> 2u));
        let i = idx(vec3<i32>(base + o));
        ok[n] = valid(flags[i], a);
        v[n] = vel[i][a];
        if (ok[n]) {
            let w = mix(1.0 - f, f, o);
            let ww = w.x * w.y * w.z;
            sw += ww; sv += ww * v[n];
        }
    }
    if (sw < 1e-4) { return vec4<f32>(0.0, 0.0, 0.0, fallback); }
    let mean = sv / sw;
    var gr = vec3<f32>(0.0);
    for (var n = 0u; n < 8u; n++) {
        if (!ok[n]) { continue; }
        let o = vec3<f32>(f32(n & 1u), f32((n >> 1u) & 1u), f32(n >> 2u));
        let w = mix(1.0 - f, f, o);
        let sg = 2.0 * o - 1.0;
        gr += (v[n] - mean) * vec3<f32>(sg.x * w.y * w.z, sg.y * w.x * w.z, sg.z * w.x * w.y);
    }
    return vec4<f32>(gr, mean);
}

// Vitesse de déplacement : comme `sample`, mais nulle au contact des parois. La grille ne connaît
// la vitesse le long d'une paroi qu'à un demi-voxel d'elle ; en deçà, elle décroît linéairement,
// et la vitesse vers la paroi comme le carré de la distance (écoulement sans perte de volume).
// Sauf au front : le silicone y roule et se dépose contre la paroi ; freiné, il laisserait un vide.
fn glide(x: vec3<f32>, fallback: vec3<f32>) -> vec3<f32> {
    var v = vec3<f32>(sample(x, 0u, fallback.x).w, sample(x, 1u, fallback.y).w, sample(x, 2u, fallback.z).w);
    let c = vec3<i32>(floor(x));
    let f = x - floor(x);
    var front = false;
    for (var a = 0u; a < 3u; a++) {
        front = front || (flags[idx(c - unit(a))] & 3u) == AIR || (flags[idx(c + unit(a))] & 3u) == AIR;
    }
    for (var b = 0u; b < 3u; b++) {
        let lo = static_type(c - unit(b)) == SOLID;
        let hi = static_type(c + unit(b)) == SOLID;
        if (lo == hi) { continue; }
        let s = select(1.0 - f[b], f[b], lo);
        // `sample` donne la moitié de la vitesse à la paroi, sa valeur pleine à un demi-voxel.
        let along = select(1.0, 2.0 * s / (0.5 + s), s < 0.5);
        for (var a = 0u; a < 3u; a++) { v[a] *= select(along, select(s, 1.0, front), a == b); }
    }
    return v;
}

@compute @workgroup_size(256)
fn g2p(@builtin(global_invocation_id) g: vec3<u32>) {
    if (g.x >= P.count.x) { return; }
    var p = parts[g.x];
    let dt = P.num.x;
    let now = P.gravity.w;
    if (p.pos.w < 0.0 || p.pos.w > now) { return; }
    if (p.pos.w > 0.0) {
        // Chute libre dans le filet jusqu'au premier voxel occupé.
        p.cz.w += P.gravity.z * dt;
        var left = p.cz.w * dt;
        for (var n = 0u; n < 64u && left < 0.0; n++) {
            let s = max(left, -0.5);
            let next = p.pos.xyz + vec3<f32>(0.0, 0.0, s);
            if ((flags[idx(vec3<i32>(floor(next)))] & 3u) != AIR) {
                p.pos.w = 0.0;
                // La vitesse de chute est gardée : c'est l'élan du filet qui écrase le tas.
                p.cz.w = max(p.cz.w, -7.5 / dt);
                break;
            }
            p.pos.z = next.z;
            left -= s;
        }
        parts[g.x] = p;
        return;
    }
    let x = p.pos.xyz;
    p.cx = sample(x, 0u, p.cx.w);
    p.cy = sample(x, 1u, p.cy.w);
    p.cz = sample(x, 2u, p.cz.w);
    let v1 = vec3<f32>(p.cx.w, p.cy.w, p.cz.w);
    let m = x + 0.5 * dt * clamp(glide(x, v1), vec3<f32>(-2.0 / dt), vec3<f32>(2.0 / dt));
    let v2 = glide(m, v1);
    let d = clamp(v2 * dt, vec3<f32>(-1.5), vec3<f32>(1.5));
    var y = x;
    for (var a = 0u; a < 3u; a++) {
        let old = y[a];
        y[a] = old + d[a];
        if (static_type(vec3<i32>(floor(y))) == SOLID) { y[a] = old; }
    }
    if (P.dim.w == 1u) { let nx = f32(P.dim.x); y.x = y.x - nx * floor(y.x / nx); }
    p.pos = vec4<f32>(y, 0.0);
    if (static_type(vec3<i32>(floor(y))) == 2u) { p.pos.w = -now; }
    parts[g.x] = p;
}
