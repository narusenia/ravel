// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Keyframe interpolation algorithms: Bézier, linear, and step (hold).
//!
//! The interpolation between two adjacent keyframes is driven by the **left**
//! keyframe's [`Interpolation`] mode:
//!
//! * [`Interpolation::Step`] holds the left value until the next keyframe.
//! * [`Interpolation::Linear`] linearly interpolates between the two values.
//! * [`Interpolation::Bezier`] follows a cubic Bézier defined by the left
//!   keyframe's out tangent and the right keyframe's in tangent — reproducing
//!   After-Effects-style easing curves.

use crate::types::Vec2;

/// Interpolation mode used between a keyframe and its successor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum Interpolation {
    /// Cubic Bézier easing (uses the keyframes' tangent handles).
    #[default]
    Bezier,
    /// Straight linear ramp between the two values.
    Linear,
    /// Hold the left value until the next keyframe (a.k.a. "hold"/"constant").
    Step,
}

/// Linearly interpolate `value` for `frame` between `(f0, v0)` and `(f1, v1)`.
///
/// Keyframe anchors sit on integer frames; the sampled position is continuous
/// so sub-frame contexts (motion blur, time remapping) interpolate rather than
/// repeating the value of the enclosing integer frame.
///
/// `frame` is expected to lie within `[f0, f1]`; callers guarantee this.
///
/// The ratio is formed in `f64` and rounded once to `f32`. For any segment
/// shorter than 2^24 frames that is bit-identical to the integer-only `f32`
/// division it replaced; beyond that the `f32` denominator itself was
/// inexact, and the `f64` form is the more accurate of the two.
pub fn linear(f0: u64, v0: f32, f1: u64, v1: f32, frame: f64) -> f32 {
    debug_assert!(f1 >= f0, "keyframes must be ordered by frame");
    if f1 == f0 {
        return v1;
    }
    let t = ((frame - f0 as f64) / (f1 - f0) as f64) as f32;
    v0 + (v1 - v0) * t
}

/// Linearly interpolate between `(x0, v0)` and `(x1, v1)` on a continuous
/// axis.
///
/// The keyframe form above anchors its ends to integer frames; parameter
/// curves ([`crate::param_curve::CurveParam`]) place their control points at
/// arbitrary scalar inputs, so the axis is `f32` throughout. A degenerate
/// segment returns the right-hand value, matching [`linear`].
///
/// `x` is expected to lie within `[x0, x1]`; callers guarantee this.
pub fn linear_at(x0: f32, v0: f32, x1: f32, v1: f32, x: f32) -> f32 {
    debug_assert!(x1 >= x0, "control points must be ordered by input value");
    let width = x1 - x0;
    if width <= 0.0 {
        return v1;
    }
    v0 + (v1 - v0) * ((x - x0) / width)
}

/// Evaluate a cubic Bézier on a single axis at parameter `t ∈ [0, 1]`.
fn cubic(p0: f32, p1: f32, p2: f32, p3: f32, t: f32) -> f32 {
    let u = 1.0 - t;
    u * u * u * p0 + 3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t * p3
}

/// Solve for the Bézier parameter `t` whose x-coordinate equals `target_x`.
///
/// The control x-coordinates are clamped into `[x0, x3]` by the caller so the
/// x(t) curve is monotonically non-decreasing; bisection therefore converges to
/// a unique solution. Early exit stops as soon as `x(mid)` is within tolerance
/// or the bracket collapses, keeping 60 iterations as a hard upper bound.
fn solve_t_for_x(x0: f32, x1: f32, x2: f32, x3: f32, target_x: f32) -> f32 {
    solve_t_for_x_counted(x0, x1, x2, x3, target_x).0
}

fn solve_t_for_x_counted(x0: f32, x1: f32, x2: f32, x3: f32, target_x: f32) -> (f32, u32) {
    if target_x <= x0 {
        return (0.0, 0);
    }
    if target_x >= x3 {
        return (1.0, 0);
    }
    let span = (x3 - x0).abs();
    let x_tol = (span * 1e-6).max(1e-6);
    const T_TOL: f32 = 1e-6;
    let mut lo = 0.0f32;
    let mut hi = 1.0f32;
    let mut mid = 0.5f32;
    let mut iterations = 0u32;
    for _ in 0..60 {
        iterations += 1;
        mid = 0.5 * (lo + hi);
        let x = cubic(x0, x1, x2, x3, mid);
        let diff = x - target_x;
        if diff.abs() <= x_tol || (hi - lo) <= T_TOL {
            break;
        }
        if diff < 0.0 {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    (mid, iterations)
}

/// Cubic Bézier interpolation between two keyframes.
///
/// Control points are formed in (frame, value) space from the left keyframe's
/// out tangent and the right keyframe's in tangent, both expressed as offsets:
///
/// ```text
/// c0 = (f0, v0)
/// c1 = (f0, v0) + tangent_out      (left out handle)
/// c2 = (f1, v1) + tangent_in       (right in handle)
/// c3 = (f1, v1)
/// ```
///
/// The control x-coordinates are clamped to `[f0, f1]` so the curve remains a
/// proper function of the frame axis (one value per frame).
#[allow(clippy::too_many_arguments)]
pub fn bezier(
    f0: u64,
    v0: f32,
    tangent_out: Vec2,
    f1: u64,
    v1: f32,
    tangent_in: Vec2,
    frame: f64,
) -> f32 {
    debug_assert!(f1 >= f0, "keyframes must be ordered by frame");
    if f1 == f0 {
        return v1;
    }
    bezier_at(
        f0 as f32,
        v0,
        tangent_out,
        f1 as f32,
        v1,
        tangent_in,
        frame as f32,
    )
}

/// Cubic Bézier interpolation between two control points on a continuous
/// axis, with the same handle convention as [`bezier`].
///
/// The keyframe form anchors its ends to integer frames; parameter curves
/// ([`crate::param_curve::CurveParam`]) place their control points at
/// arbitrary scalar inputs. Both go through this function, so a curve shaped
/// in the Timeline and the same shape used as a parameter evaluate
/// identically.
///
/// The control x-coordinates are clamped to `[x0, x3]` so the curve remains a
/// proper function of the input axis (one output per input).
#[allow(clippy::too_many_arguments)]
pub fn bezier_at(
    x0: f32,
    v0: f32,
    tangent_out: Vec2,
    x3: f32,
    v1: f32,
    tangent_in: Vec2,
    x: f32,
) -> f32 {
    debug_assert!(x3 >= x0, "control points must be ordered by input value");
    if x3 <= x0 {
        return v1;
    }
    let x1 = (x0 + tangent_out.0).clamp(x0, x3);
    let x2 = (x3 + tangent_in.0).clamp(x0, x3);
    let y0 = v0;
    let y1 = v0 + tangent_out.1;
    let y2 = v1 + tangent_in.1;
    let y3 = v1;

    let t = solve_t_for_x(x0, x1, x2, x3, x);
    cubic(y0, y1, y2, y3, t)
}

/// Linearly interpolate `f64` values for `frame` between `(f0, v0)` and
/// `(f1, v1)` without rounding through `f32` (preserves full `i32` precision).
pub fn linear_f64(f0: u64, v0: f64, f1: u64, v1: f64, frame: f64) -> f64 {
    debug_assert!(f1 >= f0, "keyframes must be ordered by frame");
    if f1 == f0 {
        return v1;
    }
    let t = (frame - f0 as f64) / (f1 - f0) as f64;
    v0 + (v1 - v0) * t
}

fn cubic_f64(p0: f64, p1: f64, p2: f64, p3: f64, t: f64) -> f64 {
    let u = 1.0 - t;
    u * u * u * p0 + 3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t * p3
}

fn solve_t_for_x_f64(x0: f64, x1: f64, x2: f64, x3: f64, target_x: f64) -> f64 {
    solve_t_for_x_f64_counted(x0, x1, x2, x3, target_x).0
}

fn solve_t_for_x_f64_counted(x0: f64, x1: f64, x2: f64, x3: f64, target_x: f64) -> (f64, u32) {
    if target_x <= x0 {
        return (0.0, 0);
    }
    if target_x >= x3 {
        return (1.0, 0);
    }
    let span = (x3 - x0).abs();
    let x_tol = (span * 1e-12).max(1e-12);
    const T_TOL: f64 = 1e-12;
    let mut lo = 0.0_f64;
    let mut hi = 1.0_f64;
    let mut mid = 0.5_f64;
    let mut iterations = 0u32;
    for _ in 0..60 {
        iterations += 1;
        mid = 0.5 * (lo + hi);
        let x = cubic_f64(x0, x1, x2, x3, mid);
        let diff = x - target_x;
        if diff.abs() <= x_tol || (hi - lo) <= T_TOL {
            break;
        }
        if diff < 0.0 {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    (mid, iterations)
}

/// Cubic Bézier interpolation in `f64` precision between two keyframes.
///
/// Mirrors [`bezier`] while keeping every `i32` endpoint exact.
#[allow(clippy::too_many_arguments)]
pub fn bezier_f64(
    f0: u64,
    v0: f64,
    tangent_out: Vec2,
    f1: u64,
    v1: f64,
    tangent_in: Vec2,
    frame: f64,
) -> f64 {
    debug_assert!(f1 >= f0, "keyframes must be ordered by frame");
    if f1 == f0 {
        return v1;
    }
    let x0 = f0 as f64;
    let x3 = f1 as f64;
    let x1 = (x0 + f64::from(tangent_out.0)).clamp(x0, x3);
    let x2 = (x3 + f64::from(tangent_in.0)).clamp(x0, x3);
    let y0 = v0;
    let y1 = v0 + f64::from(tangent_out.1);
    let y2 = v1 + f64::from(tangent_in.1);
    let y3 = v1;

    let t = solve_t_for_x_f64(x0, x1, x2, x3, frame);
    cubic_f64(y0, y1, y2, y3, t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_midpoint() {
        assert!((linear(0, 0.0, 10, 1.0, 5.0) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn linear_endpoints() {
        assert!((linear(0, 0.0, 10, 1.0, 0.0) - 0.0).abs() < 1e-6);
        assert!((linear(0, 0.0, 10, 1.0, 10.0) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn linear_zero_width_segment() {
        // Degenerate segment returns the right value.
        assert!((linear(5, 0.0, 5, 2.0, 5.0) - 2.0).abs() < 1e-6);
    }

    #[test]
    fn linear_sub_frame_positions() {
        // A quarter of the way into a 0→1 ramp over ten frames.
        assert!((linear(0, 0.0, 10, 1.0, 2.5) - 0.25).abs() < 1e-6);
        assert!((linear(0, 0.0, 10, 1.0, 7.5) - 0.75).abs() < 1e-6);
        // Fractions inside a single frame resolve too.
        assert!((linear(0, 0.0, 1, 1.0, 0.125) - 0.125).abs() < 1e-6);
    }

    #[test]
    fn bezier_with_linear_tangents_matches_linear() {
        // Tangents placed at 1/3 along the connecting line reduce the cubic
        // Bézier to a straight line.
        let tan_out = Vec2(10.0 / 3.0, 1.0 / 3.0);
        let tan_in = Vec2(-10.0 / 3.0, -1.0 / 3.0);
        for step in 0..=20u32 {
            let frame = f64::from(step) * 0.5;
            let b = bezier(0, 0.0, tan_out, 10, 1.0, tan_in, frame);
            let l = linear(0, 0.0, 10, 1.0, frame);
            assert!(
                (b - l).abs() < 1e-4,
                "frame {frame}: bezier {b} vs linear {l}"
            );
        }
    }

    #[test]
    fn bezier_symmetric_ease_midpoint_is_half() {
        // A symmetric ease-in/ease-out curve passes through 0.5 at the temporal
        // midpoint by symmetry.
        let tan_out = Vec2(3.0, 0.0);
        let tan_in = Vec2(-3.0, 0.0);
        let mid = bezier(0, 0.0, tan_out, 10, 1.0, tan_in, 5.0);
        assert!((mid - 0.5).abs() < 1e-4, "midpoint was {mid}");
    }

    #[test]
    fn bezier_hits_endpoints_exactly() {
        let tan_out = Vec2(3.0, 0.0);
        let tan_in = Vec2(-3.0, 0.0);
        let start = bezier(0, 0.0, tan_out, 10, 1.0, tan_in, 0.0);
        let end = bezier(0, 0.0, tan_out, 10, 1.0, tan_in, 10.0);
        assert!((start - 0.0).abs() < 1e-4);
        assert!((end - 1.0).abs() < 1e-4);
    }

    #[test]
    fn bezier_is_monotonic_across_sub_frame_positions() {
        // An ease curve must still rise between integer frames; a quantising
        // implementation would return the same value across each frame.
        let tan_out = Vec2(3.0, 0.0);
        let tan_in = Vec2(-3.0, 0.0);
        let mut previous = f32::NEG_INFINITY;
        for step in 0..=40u32 {
            let frame = f64::from(step) * 0.25;
            let value = bezier(0, 0.0, tan_out, 10, 1.0, tan_in, frame);
            assert!(value >= previous, "frame {frame}: {value} < {previous}");
            previous = value;
        }
        // Strictly inside a frame the value differs from the frame's own value.
        let at_two = bezier(0, 0.0, tan_out, 10, 1.0, tan_in, 2.0);
        let at_two_half = bezier(0, 0.0, tan_out, 10, 1.0, tan_in, 2.5);
        assert!(at_two_half > at_two);
    }

    #[test]
    fn bezier_bisection_exits_early_while_meeting_precision() {
        let curves = [
            (0.0f32, 3.333f32, 6.667f32, 10.0f32),
            (0.0, 4.0, 6.0, 10.0),
            (0.0, 0.0, 10.0, 10.0),
            (0.0, 9.5, 9.8, 10.0),
        ];
        let mut total_iters = 0u64;
        let mut samples = 0u64;
        for (x0, x1, x2, x3) in curves {
            for step in 0..=100u32 {
                let target = x0 + (x3 - x0) * (step as f32 / 100.0);
                let (t, iters) = solve_t_for_x_counted(x0, x1, x2, x3, target);
                let solved_x = cubic(x0, x1, x2, x3, t);
                assert!(
                    (solved_x - target).abs() < 1e-4,
                    "curve ({x0},{x1},{x2},{x3}) target {target}: solved {solved_x}"
                );
                assert!(iters <= 60);
                total_iters += u64::from(iters);
                samples += 1;
            }
        }
        let avg = total_iters as f64 / samples as f64;
        assert!(
            avg < 25.0,
            "expected early exit to keep average iterations well below 60, got {avg:.2}"
        );

        let (t64, iters64) = solve_t_for_x_f64_counted(0.0, 4.0, 6.0, 10.0, 5.0);
        assert!((t64 - 0.5).abs() < 1e-12);
        assert!(iters64 <= 2, "symmetric midpoint should exit immediately");
    }
}
