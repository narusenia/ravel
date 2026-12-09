// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Unified animation channel system (REQ-CORE-007).
//!
//! Every animatable parameter draws its value from an [`AnimationChannel`],
//! whose [`ChannelSource`] may be a constant, a keyframe curve, a scalar
//! expression, another node's output, an audio-reactive analysis, or a blend of
//! two sources. Keyframe curves support Bézier, linear, and step interpolation
//! and full CRUD over their keyframes.
//!
//! ```text
//! AnimationChannel
//! └── ChannelSource
//!     ├── Constant(f32)
//!     ├── Keyframes(KeyframeCurve)
//!     ├── Expression(ParameterExpression)   // this module; the language it
//!     │                                     // compiles to is crate::expression
//!     ├── NodeOutput(NodeId, OutputPortIndex)
//!     ├── AudioReactive(placeholder)
//!     └── Blend(left, right, BlendMode, factor)
//! ```

//! A value that cannot be interpolated draws from a [`StepCurve`] instead:
//! its keys are held rather than blended, which is the only animation an
//! animatable string can have.

pub mod blend;
pub mod channel;
pub mod curve;
pub mod int_channel;
pub mod interpolation;
pub mod step;

pub use blend::BlendMode;
pub use channel::{AnimationChannel, AudioReactivePlaceholder, ChannelSource, ParameterExpression};
pub use curve::{Keyframe, KeyframeCurve};
pub use int_channel::{IntChannel, IntChannelSource, IntKeyframe, IntKeyframeCurve};
pub use interpolation::Interpolation;
pub use step::{StepCurve, StepKey};
