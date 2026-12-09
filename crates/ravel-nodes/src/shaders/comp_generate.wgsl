// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT
//
// The generator image nodes of `comp/generate.rs`: no input, one colour per
// pixel from the pixel's position alone. `params.mode.x` selects:
//   0 gradient     a = (start px, end px); mode.w = 1 radial; table = ramp
//   1 noise        a.x = feature size px, a.y = roughness, a.zw = offset px;
//                  b = (evolution phase rad, lacunarity, contrast, brightness);
//                  mode.y = octaves, mode.z = seed,
//                  mode.w = noise_type (low 8 bits) | (invert << 8);
//                  c = colour A, d = colour B
//   2 fractal      a = (centre re, im, view height in units); b.xy = Julia c;
//                  mode.y = iterations, mode.w = 1 Julia; table = ramp;
//                  c = colour of points that never escape
//   3 checkerboard a.xy = cell size px, b.xy = offset px; c / d = the colours
// Everything position-like arrives already in device pixels (composition value
// x scale) or as a frame fraction, so the picture does not depend on the
// resolution. The colours are written as given (straight alpha).
//
// Noise uses the exact same hash, phase-rotated gradients, 5 noise modes, and
// fractal accumulation as `ravel-core`'s `geometry/field.rs` and
// `field_prelude.wgsl` (`OVERHAUL-2-02`).

struct Params {
    mode:  vec4<u32>,
    a:     vec4<f32>,
    b:     vec4<f32>,
    c:     vec4<f32>,
    d:     vec4<f32>,
    table: array<vec4<f32>, 256>,
}

@group(0) @binding(0) var output_tex: texture_storage_2d<rgba32float, write>;
@group(0) @binding(1) var<uniform> params: Params;

const TAU: f32 = 6.283185307179586;
const SQRT2: f32 = 1.4142135623730951;

/// The ramp baked on the CPU (`RampParam::evaluate` at i / 255), interpolated.
fn ramp_at(t: f32) -> vec4<f32> {
    let x = clamp(t, 0.0, 1.0) * 255.0;
    let i = u32(floor(x));
    let j = min(i + 1u, 255u);
    return mix(params.table[i], params.table[j], x - f32(i));
}

fn hash_lattice(ix: i32, iy: i32, seed: u32) -> u32 {
    var h = seed ^ (bitcast<u32>(ix) * 0x9e3779b9u);
    h = h ^ (bitcast<u32>(iy) * 0x85ebca6bu);
    h = h ^ (h >> 16u);
    h = h * 0x7feb352du;
    h = h ^ (h >> 15u);
    h = h * 0x846ca68bu;
    return h ^ (h >> 16u);
}

/// Phase-rotated unit gradient of the lattice point (period-1 in `evolution`).
fn lattice_gradient(ix: i32, iy: i32, seed: u32, phase: f32) -> vec2<f32> {
    let angle = f32(hash_lattice(ix, iy, seed) >> 8u) * (TAU / 16777216.0) + phase;
    return vec2<f32>(cos(angle), sin(angle));
}

/// Classic 2D Perlin gradient noise in about [-1, 1].
fn perlin_2d(p: vec2<f32>, seed: u32, phase: f32) -> f32 {
    let i = floor(p);
    let f = p - i;
    let ix = i32(i.x);
    let iy = i32(i.y);
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let n00 = dot(lattice_gradient(ix, iy, seed, phase), f);
    let n10 = dot(lattice_gradient(ix + 1, iy, seed, phase), f - vec2<f32>(1.0, 0.0));
    let n01 = dot(lattice_gradient(ix, iy + 1, seed, phase), f - vec2<f32>(0.0, 1.0));
    let n11 = dot(lattice_gradient(ix + 1, iy + 1, seed, phase), f - vec2<f32>(1.0, 1.0));
    return mix(mix(n00, n10, u.x), mix(n01, n11, u.x), u.y) * SQRT2;
}

fn simplex_corner(dx: f32, dy: f32, lattice_x: i32, lattice_y: i32, seed: u32, phase: f32) -> f32 {
    let attenuation = 0.5 - dx * dx - dy * dy;
    var result = 0.0;
    if (attenuation > 0.0) {
        let gradient = lattice_gradient(lattice_x, lattice_y, seed, phase);
        let attenuation2 = attenuation * attenuation;
        result = attenuation2 * attenuation2 * (gradient.x * dx + gradient.y * dy);
    }
    return result;
}

/// 2D Simplex gradient noise with phase-rotated unit gradients in about [-1, 1].
fn simplex_2d(p: vec2<f32>, seed: u32, phase: f32) -> f32 {
    let f2 = 0.36602542;
    let g2 = 0.21132487;
    let skew = (p.x + p.y) * f2;
    let i = i32(floor(p.x + skew));
    let j = i32(floor(p.y + skew));
    let unskew = f32(i + j) * g2;
    let x0 = p.x - (f32(i) - unskew);
    let y0 = p.y - (f32(j) - unskew);
    var i1 = 0;
    var j1 = 1;
    if (x0 > y0) {
        i1 = 1;
        j1 = 0;
    }
    let x1 = x0 - f32(i1) + g2;
    let y1 = y0 - f32(j1) + g2;
    let x2 = x0 - 1.0 + 2.0 * g2;
    let y2 = y0 - 1.0 + 2.0 * g2;
    return 99.0 * (simplex_corner(x0, y0, i, j, seed, phase)
        + simplex_corner(x1, y1, i + i1, j + j1, seed, phase)
        + simplex_corner(x2, y2, i + 1, j + 1, seed, phase));
}

/// 2D Worley / cellular noise with orbiting cell feature points (period-1).
fn cellular_2d(p: vec2<f32>, seed: u32, phase: f32) -> f32 {
    let i = floor(p);
    let f = p - i;
    let ix = i32(i.x);
    let iy = i32(i.y);
    var min_dist_sq = 10.0;
    for (var dy = -1; dy <= 1; dy = dy + 1) {
        for (var dx = -1; dx <= 1; dx = dx + 1) {
            let cx = ix + dx;
            let cy = iy + dy;
            let h1 = hash_lattice(cx, cy, seed);
            let h2 = hash_lattice(cx, cy, seed + 0x517cc1b7u);
            let base_angle = f32(h1 >> 8u) * (TAU / 16777216.0);
            let orbit = 0.15 + 0.28 * (f32(h2 >> 8u) / 16777216.0);
            let angle = base_angle + phase;
            let px = f32(dx) + 0.5 + orbit * cos(angle) - f.x;
            let py = f32(dy) + 0.5 + orbit * sin(angle) - f.y;
            let d2 = px * px + py * py;
            if (d2 < min_dist_sq) {
                min_dist_sq = d2;
            }
        }
    }
    return 2.0 * clamp(sqrt(min_dist_sq), 0.0, 1.0) - 1.0;
}

// Use a single-exit if/else chain rather than `switch` with early `return`:
// Windows DX12's FXC compiler rejects inlined `switch` statements with early
// returns inside a loop nested under another `switch` ("no storage type for
// block output").
fn noise_octave(noise_type: u32, p: vec2<f32>, seed: u32, phase: f32) -> f32 {
    var result = 0.0;
    if (noise_type == 1u) {
        result = simplex_2d(p, seed, phase);
    } else if (noise_type == 2u) {
        result = 2.0 * abs(perlin_2d(p, seed, phase)) - 1.0;
    } else if (noise_type == 3u) {
        result = 1.0 - 2.0 * abs(perlin_2d(p, seed, phase));
    } else if (noise_type == 4u) {
        result = cellular_2d(p, seed, phase);
    } else {
        result = perlin_2d(p, seed, phase);
    }
    return result;
}

fn fractal_noise(p: vec2<f32>, noise_type: u32) -> f32 {
    let phase = params.b.x;
    let lacunarity = params.b.y;
    var sum = 0.0;
    var norm = 0.0;
    var amp = 1.0;
    var freq = 1.0;
    for (var o = 0u; o < params.mode.y; o = o + 1u) {
        sum = sum + amp * noise_octave(noise_type, p * freq, params.mode.z + o * 101u, phase);
        norm = norm + amp;
        amp = amp * params.a.y;
        freq = freq * lacunarity;
    }
    return sum / max(norm, 1e-6);
}

@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let dims = textureDimensions(output_tex);
    if (gid.x >= dims.x || gid.y >= dims.y) {
        return;
    }
    let size = vec2<f32>(f32(dims.x), f32(dims.y));
    let p = vec2<f32>(f32(gid.x) + 0.5, f32(gid.y) + 0.5);
    var out = vec4<f32>(0.0);

    if (params.mode.x == 0u) {
        let s = params.a.xy;
        let e = params.a.zw;
        let v = e - s;
        let len2 = dot(v, v);
        var t = 0.0;
        if (len2 > 0.0) {
            if (params.mode.w == 1u) {
                t = length(p - s) / sqrt(len2);
            } else {
                t = dot(p - s, v) / len2;
            }
        }
        out = ramp_at(t);
    } else if (params.mode.x == 1u) {
        let noise_type = params.mode.w & 0xffu;
        let invert = (params.mode.w >> 8u) != 0u;
        let q = (p - params.a.zw) / max(params.a.x, 1e-3);
        let raw = 0.5 + 0.5 * fractal_noise(q, noise_type);
        var v = clamp((raw - 0.5) * params.b.z + 0.5 + params.b.w, 0.0, 1.0);
        if (invert) {
            v = 1.0 - v;
        }
        out = mix(params.c, params.d, v);
    } else if (params.mode.x == 2u) {
        let q = (p - 0.5 * size) / size.y * params.a.z;
        var z = vec2<f32>(0.0);
        var k = vec2<f32>(0.0);
        if (params.mode.w == 1u) {
            z = params.a.xy + q;
            k = params.b.xy;
        } else {
            k = params.a.xy + q;
        }
        var n = 0u;
        var escaped = false;
        for (; n < params.mode.y; n = n + 1u) {
            z = vec2<f32>(z.x * z.x - z.y * z.y, 2.0 * z.x * z.y) + k;
            if (dot(z, z) > 256.0) {
                escaped = true;
                break;
            }
        }
        if (escaped) {
            // Smooth escape time (no banding), as a fraction of the iteration cap;
            // the square root spreads the cheap outer escapes over the ramp.
            let mu = f32(n) + 1.0 - log2(max(log2(dot(z, z)) * 0.5, 1e-6));
            out = ramp_at(sqrt(clamp(mu / f32(params.mode.y), 0.0, 1.0)));
        } else {
            out = params.c;
        }
    } else {
        let cell = floor((p - params.b.xy) / max(params.a.xy, vec2<f32>(1e-3)));
        let odd = (i32(cell.x) + i32(cell.y)) & 1;
        out = select(params.c, params.d, odd != 0);
    }
    textureStore(output_tex, vec2<i32>(i32(gid.x), i32(gid.y)), out);
}
