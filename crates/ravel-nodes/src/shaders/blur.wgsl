// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT
//
// Separable Gaussian blur — one dispatch per axis.
// The same shader handles both horizontal and vertical passes via `params.horizontal`.
//
// The convolution runs in premultiplied alpha (issue MED-GPU-02): weighting
// straight-alpha texels lets a transparent texel's RGB darken its opaque
// neighbours, leaving a halo along alpha boundaries. The two-pass structure is
// kept by carrying the intermediate premultiplied — the horizontal pass
// premultiplies on load, the vertical pass converts back on store — so no
// extra dispatch is needed.
//
// Prepend `premultiplied.wgsl` (see `gpu_util::with_premultiplied_helpers`).

struct Params {
    radius:     i32,
    horizontal: u32,   // 1 = horizontal, 0 = vertical
    sigma:      f32,
    edge_mode:  u32,   // 0 = clamp, 1 = transparent, 2 = repeat
}

@group(0) @binding(0) var input_tex:  texture_2d<f32>;
@group(0) @binding(1) var output_tex: texture_storage_2d<rgba32float, write>;
@group(0) @binding(2) var<uniform> params: Params;

fn gaussian_weight(x: i32, sigma: f32) -> f32 {
    let xf = f32(x);
    return exp(-(xf * xf) / (2.0 * sigma * sigma));
}

fn load_edge(x: i32, y: i32, dims: vec2<i32>, horizontal: bool) -> vec4<f32> {
    var sx = x;
    var sy = y;
    if (params.edge_mode == 1u) {
        if (sx < 0 || sx >= dims.x || sy < 0 || sy >= dims.y) {
            return vec4<f32>(0.0);
        }
    } else if (params.edge_mode == 2u) {
        sx = ((sx % dims.x) + dims.x) % dims.x;
        sy = ((sy % dims.y) + dims.y) % dims.y;
    } else {
        sx = clamp(sx, 0, dims.x - 1);
        sy = clamp(sy, 0, dims.y - 1);
    }
    var texel = textureLoad(input_tex, vec2<i32>(sx, sy), 0);
    if (horizontal) {
        texel = premultiply(texel);
    }
    return texel;
}

@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let dims = textureDimensions(input_tex);
    if (gid.x >= dims.x || gid.y >= dims.y) {
        return;
    }

    let coord = vec2<i32>(i32(gid.x), i32(gid.y));
    let idims = vec2<i32>(dims);
    let r = params.radius;
    let sigma = params.sigma;
    let horizontal = params.horizontal == 1u;

    var total = vec4<f32>(0.0);
    var weight_sum: f32 = 0.0;

    for (var i: i32 = -r; i <= r; i = i + 1) {
        let sx = select(coord.x, coord.x + i, horizontal);
        let sy = select(coord.y + i, coord.y, horizontal);
        let w = gaussian_weight(i, sigma);
        let texel = load_edge(sx, sy, idims, horizontal);
        total = total + texel * w;
        weight_sum = weight_sum + w;
    }

    var result = total / weight_sum;
    if (!horizontal) {
        result = un_premultiply(result);
    }
    textureStore(output_tex, coord, result);
}
