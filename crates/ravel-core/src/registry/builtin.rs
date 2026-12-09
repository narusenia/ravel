// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Minimal built-in node contract referenced by `ravel-core` editing and
//! legacy format migration.
//!
//! Full built-in node templates and processor registrations live side-by-side
//! in `ravel-nodes` (`ravel_nodes::builtin` / `ravel_nodes::registry`), so
//! adding or modifying node parameters does not rebuild `ravel-core` or its
//! downstream crates (`HIGH-37`, `OVERHAUL-1-01`).

use crate::animation::channel::AnimationChannel;
use crate::composition::Composition;
use crate::graph::{Node, Parameter, ParameterValue, PortRetype};

pub const VECTOR_CONSTRUCT_VEC2: &str = "vector.construct.vec2";
pub const VECTOR_CONSTRUCT_VEC3: &str = "vector.construct.vec3";
pub const VECTOR_CONSTRUCT_VEC4: &str = "vector.construct.vec4";
pub const VECTOR_COMPONENT_KEYS: [&str; 4] = ["x", "y", "z", "w"];

/// Attribute types `attribute.set` can write.
pub const ATTRIBUTE_SET_TYPES: [&str; 8] = [
    "f32", "vec2", "vec3", "vec4", "color", "i32", "bool", "string",
];

/// The `attribute.set` `type` that `value` is shaped for when the node is
/// created (and the fallback the processor uses for an unknown `type`).
pub const ATTRIBUTE_SET_DEFAULT_TYPE: &str = "f32";

/// Per-component defaults of `attribute.set`'s `value` for one `type`, which
/// also fix its arity. An empty slice means the type reads a different
/// parameter (`int_value` / `bool_value` / `string_value`) and `value` is
/// carried along as a 1-component channel.
///
/// Colour alpha defaults to 1, matching every other colour in the registry.
/// The `.ravprj` v4 templates wrote all four `value_*` components, so a real
/// v4 file always supplies its own alpha and this default only fills a gap no
/// Ravel-written file has.
pub fn attribute_set_value_defaults(type_name: &str) -> &'static [f32] {
    match type_name {
        "vec2" => &[0.0, 0.0],
        "vec3" => &[0.0, 0.0, 0.0],
        "vec4" => &[0.0, 0.0, 0.0, 0.0],
        "color" => &[0.0, 0.0, 0.0, 1.0],
        _ => &[0.0],
    }
}

/// Component count of `attribute.set`'s `value` for one `type`.
pub fn attribute_set_value_arity(type_name: &str) -> usize {
    attribute_set_value_defaults(type_name).len()
}

/// Reshape `existing` into the `value` an `attribute.set` of `type_name`
/// reads: components both shapes have are kept (channels and their keyframes
/// included), components the new shape adds take
/// [`attribute_set_value_defaults`], and components it drops are discarded.
/// `None` when `existing` carries no float components at all.
pub fn attribute_set_value_for_type(
    type_name: &str,
    existing: &ParameterValue,
) -> Option<ParameterValue> {
    let defaults = attribute_set_value_defaults(type_name);
    let kept = existing.channels()?;
    let channels: Vec<AnimationChannel> = defaults
        .iter()
        .enumerate()
        .map(|(index, default)| {
            kept.get(index)
                .cloned()
                .unwrap_or_else(|| AnimationChannel::constant(*default))
        })
        .collect();
    ParameterValue::from_channels(Some(existing), channels)
}

/// Parameter updates that must accompany `changed` for `node` to stay
/// self-consistent, so one command writes both (the Document snapshot is the
/// undo unit — a half-applied change must never be committable).
///
/// The only such dependency today is `attribute.set`'s `value`, whose arity
/// follows its `type`. `Graph::set_params` applies the result and re-types the
/// affected parameter port.
pub fn dependent_param_updates(node: &Node, changed: &Parameter) -> Vec<Parameter> {
    if node.type_key != "attribute.set" || changed.key != "type" {
        return Vec::new();
    }
    let Some(type_name) = changed.value.as_str() else {
        return Vec::new();
    };
    let Some(value) = node.parameters.iter().find(|p| p.key == "value") else {
        return Vec::new();
    };
    match attribute_set_value_for_type(type_name, &value.value) {
        Some(reshaped) if reshaped != value.value => vec![Parameter {
            key: "value".into(),
            value: reshaped,
        }],
        _ => Vec::new(),
    }
}

/// Output port types that must follow `changed` for `node` to stop lying
/// about what it produces, so one command writes the value and the type
/// together (the Document snapshot is the undo unit).
///
/// The only such dependency today is `layer.ref`, whose output carries
/// whatever the referenced port carries: `port` names it and `layer` says
/// which layer's `net.out` it belongs to, so **either** parameter decides the
/// type. The parameter not being edited is read off `node`.
///
/// **An unresolvable reference changes nothing.** No layer picked yet, a
/// target this composition does not hold, a network with no `net.out`, a port
/// the target does not have, a `comp` the caller could not supply: each
/// answers with no retype, so the declared type stays as it is. Falling back
/// to the default instead would drop every edge the output feeds the moment a
/// reference broke — and a broken reference is usually a step in the middle
/// of an edit, not an end state.
///
/// [`Graph::set_params_and_output_types`] applies the result.
///
/// [`Graph::set_params_and_output_types`]: crate::graph::Graph::set_params_and_output_types
pub fn dependent_port_updates(
    node: &Node,
    changed: &Parameter,
    comp: Option<&Composition>,
) -> Vec<PortRetype> {
    if node.type_key != "layer.ref" || !matches!(changed.key.as_str(), "layer" | "port") {
        return Vec::new();
    }
    let effective = |key: &str| {
        if changed.key == key {
            Some(changed.value.clone())
        } else {
            node.parameters
                .iter()
                .find(|p| p.key == key)
                .map(|p| p.value.clone())
        }
    };
    let (Some(comp), Some(layer), Some(port)) = (comp, effective("layer"), effective("port"))
    else {
        return Vec::new();
    };
    let Some(port) = port.as_str() else {
        return Vec::new();
    };
    // The target layer's output ports are its `net.out` node's *inputs*
    // (REQ-LAYER-002/003) — the same ports the candidate list offers and the
    // evaluator reads (`LayerRefProcessor::process`). Its declared type is
    // read back the one way the rest of the code reads a port's type.
    let Some(data_type) = super::layer_ref_out_node(comp, &layer)
        .and_then(|out| crate::network::custom_port_type(out, crate::graph::PortSide::Input, port))
        .map(|port_type| port_type.data_type())
    else {
        return Vec::new();
    };
    // One output, whose name the template owns.
    node.outputs
        .first()
        .map(|out| {
            vec![PortRetype {
                port: out.name.clone(),
                data_type,
            }]
        })
        .unwrap_or_default()
}
