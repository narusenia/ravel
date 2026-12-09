// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT
//
// `comp.matte.{alpha,alpha_inverted,luma,luma_inverted}` — the shell's
// track-matte stage (REQ-LAYER-001).
//
// Multiplies the source layer's alpha by the matte value `m` while preserving
// straight RGB:
//   mode 0 (Alpha): m = clamp(matte.a, 0, 1)
//   mode 1 (Luma):  m = clamp(dot(matte.rgb, Rec.709) * matte.a, 0, 1)
//   inverted != 0:  m = 1 - m
//
// Either input may differ from the composition canvas size; reads outside an
// input's own dimensions evaluate as transparent (matching `comp_merge.wgsl`
// and the CPU reference in `comp/matte.rs`).

struct Params {
    src_width:    u32,
    src_height:   u32,
    matte_width:  u32,
    matte_height: u32,
    out_width:    u32,
    out_height:   u32,
    // 0 = Alpha, 1 = Luma
    mode:         u32,
    // 0 = normal, 1 = inverted
    inverted:     u32,
}

@group(0) @binding(0) var src_tex:    texture_2d<f32>;
@group(0) @binding(1) var matte_tex:  texture_2d<f32>;
@group(0) @binding(2) var output_tex: texture_storage_2d<rgba32float, write>;
@group(0) @binding(3) var<uniform> params: Params;

fn pixel_at(tex: texture_2d<f32>, x: u32, y: u32, width: u32, height: u32) -> vec4<f32> {
    if (x >= width || y >= height) {
        return vec4<f32>(0.0);
    }
    return textureLoad(tex, vec2<i32>(i32(x), i32(y)), 0);
}

@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= params.out_width || gid.y >= params.out_height) {
        return;
    }

    let src = pixel_at(src_tex, gid.x, gid.y, params.src_width, params.src_height);
    let matte = pixel_at(matte_tex, gid.x, gid.y, params.matte_width, params.matte_height);

    var m: f32;
    if (params.mode == 0u) {
        m = matte.a;
    } else {
        m = (0.2126 * matte.r + 0.7152 * matte.g + 0.0722 * matte.b) * matte.a;
    }
    m = clamp(m, 0.0, 1.0);
    if (params.inverted != 0u) {
        m = 1.0 - m;
    }

    let out_px = vec4<f32>(src.rgb, src.a * m);
    textureStore(output_tex, vec2<i32>(i32(gid.x), i32(gid.y)), out_px);
}
