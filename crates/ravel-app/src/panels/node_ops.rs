// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Direct `ProjectState` + `NetworkPath` node editing operations shared by
//! `PropertiesGpuiPanel` and `NodeEditorPanel`.
//!
//! Routing parameter values, keyframes, expressions, parameter ports, and
//! custom interface ports directly through `ProjectState` removes any need for
//! `Properties` to look up a singleton `NodeEditorHandle`: edits work even in
//! workspaces with zero open node editors, and every open `NodeEditorPanel`
//! refreshes through its `ProjectState` observer.

use std::sync::Arc;

use gpui::{App, Entity};
use ravel_core::animation::channel::{AnimationChannel, ChannelSource};
use ravel_core::animation::curve::KeyframeCurve;
use ravel_core::animation::interpolation::Interpolation;
use ravel_core::animation::step::StepCurve;
use ravel_core::edit::{EditOp, NodeRef};
use ravel_core::eval::EvalContext;
use ravel_core::exposed::KeyRename;
use ravel_core::graph::{Graph, ParameterValue};
use ravel_core::id::NodeId;
use ravel_core::network::{CustomPortType, NetworkContext, NetworkError, PinRename, PortEdit};
use ravel_core::runtime::InvalidationHint;
use ravel_core::types::FrameRate;
use ravel_ui::document::{NetworkPath, replace_network_renaming_pin, resolve_network};
use ravel_ui::properties::{PropertyValue, expression};

use crate::project_state::ProjectState;

/// Layer-local frame for `path` at an explicit playback `frame` (`None` =
/// current playhead from [`super::PlaybackPosition`]).
pub(crate) fn local_frame_at(
    project: &Entity<ProjectState>,
    path: &NetworkPath,
    frame: Option<u64>,
    cx: &App,
) -> Option<u64> {
    let document = project.read(cx).document(cx);
    let layer = document.get_composition(path.comp)?.get_layer(path.layer)?;
    let frame = frame.unwrap_or_else(|| super::playback_frame(cx));
    Some(ravel_ui::keyframes::layer_local_frame(layer, frame))
}

/// Evaluation context used to sample expression-driven channels for display
/// or detach-freeze at the current playhead.
pub(crate) fn display_eval_context(
    project: &Entity<ProjectState>,
    path: &NetworkPath,
    cx: &App,
) -> EvalContext {
    let resolved = (|| {
        let document = project.read(cx).document(cx);
        let comp = document.get_composition(path.comp)?;
        let frame = local_frame_at(project, path, None, cx).unwrap_or(0);
        Some(EvalContext::new(frame, comp.frame_rate, comp.resolution))
    })();
    resolved.unwrap_or_else(|| EvalContext::new(0, FrameRate::new(30, 1), (1, 1)))
}

/// Commit a replacement `graph` at `path` into `project`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn commit_network_graph(
    project: &Entity<ProjectState>,
    path: &NetworkPath,
    graph: Graph,
    key_rename: Option<KeyRename>,
    pin_rename: Option<PinRename>,
    hint: InvalidationHint,
    commit: bool,
    cx: &mut App,
) {
    project.update(cx, |project, cx| {
        let Some(doc) =
            replace_network_renaming_pin(project.document(cx), path, graph, pin_rename.as_ref())
        else {
            return;
        };
        let doc = match &key_rename {
            Some(rename) => ravel_core::exposed::apply::follow_key_rename(doc, rename),
            None => doc,
        };
        if commit {
            project.commit_document(doc, hint, cx);
        } else {
            project.apply_document(doc, hint, cx);
        }
    });
}

/// Apply a property edit across `node_ids` in `path` through the edit layer.
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_property_change_at(
    project: &Entity<ProjectState>,
    path: &NetworkPath,
    node_ids: &[NodeId],
    key: &str,
    value: &PropertyValue,
    commit: bool,
    frame: Option<u64>,
    cx: &mut App,
) {
    if node_ids.is_empty() {
        return;
    }
    let ops: Vec<_> = node_ids
        .iter()
        .map(|node| EditOp::SetParameter {
            path: path.clone().into(),
            node: NodeRef::Id(*node),
            key: key.to_string(),
            value: value.clone(),
        })
        .collect();
    let local_frame = local_frame_at(project, path, frame, cx);
    let refused = project.update(cx, |project, cx| {
        project.edit_ops_skipping_refused(
            &ops,
            local_frame,
            InvalidationHint::Params(node_ids.to_vec()),
            commit,
            cx,
        )
    });
    for refusal in &refused {
        tracing::warn!(
            node = ?node_ids[refusal.index],
            %key,
            err = %refusal.error,
            "parameter edit not applied"
        );
    }
}

/// Toggle one parameter input port as a single structural Document undo step.
pub(crate) fn toggle_param_port(
    project: &Entity<ProjectState>,
    path: &NetworkPath,
    node_id: NodeId,
    key: &str,
    cx: &mut App,
) -> Option<Graph> {
    let graph = resolve_network(project.read(cx).document(cx), path)?.clone();
    let node = graph.node(node_id)?;
    let exposed = node.param_port_index(key).is_some();
    if !exposed && ravel_core::composition::validate::is_identifier_parameter(&node.type_key, key) {
        return None;
    }
    let next = if exposed {
        graph.remove_param_port(node_id, key).ok()?
    } else {
        graph.expose_param_port(node_id, key).ok()?
    };
    commit_network_graph(
        project,
        path,
        next.clone(),
        None,
        None,
        InvalidationHint::Structural,
        true,
        cx,
    );
    Some(next)
}

/// Run a custom-port mutation against `path` and commit it atomically.
pub(crate) fn edit_custom_ports(
    project: &Entity<ProjectState>,
    path: &NetworkPath,
    cx: &mut App,
    edit: impl FnOnce(Graph, NetworkContext) -> Result<PortEdit, NetworkError>,
) -> Result<Option<Graph>, NetworkError> {
    let Some(current) = resolve_network(project.read(cx).document(cx), path).cloned() else {
        return Ok(None);
    };
    let (graph, key_rename, pin_rename) = edit(current.clone(), path.context())?.into_parts();
    if graph.ptr_eq(&current) && key_rename.is_none() && pin_rename.is_none() {
        return Ok(None);
    }
    commit_network_graph(
        project,
        path,
        graph.clone(),
        key_rename,
        pin_rename,
        InvalidationHint::Structural,
        true,
        cx,
    );
    Ok(Some(graph))
}

pub(crate) fn add_custom_port(
    project: &Entity<ProjectState>,
    path: &NetworkPath,
    node_id: NodeId,
    name: &str,
    port_type: CustomPortType,
    cx: &mut App,
) -> Result<Option<Graph>, NetworkError> {
    edit_custom_ports(project, path, cx, |graph, context| {
        ravel_core::network::add_custom_port(graph, node_id, name, port_type, context)
            .map(PortEdit::from)
    })
}

pub(crate) fn remove_custom_port(
    project: &Entity<ProjectState>,
    path: &NetworkPath,
    node_id: NodeId,
    name: &str,
    cx: &mut App,
) -> Result<Option<Graph>, NetworkError> {
    edit_custom_ports(project, path, cx, |graph, context| {
        ravel_core::network::remove_custom_port(graph, node_id, name, context).map(PortEdit::from)
    })
}

pub(crate) fn rename_custom_port(
    project: &Entity<ProjectState>,
    path: &NetworkPath,
    node_id: NodeId,
    old_name: &str,
    new_name: &str,
    cx: &mut App,
) -> Result<Option<Graph>, NetworkError> {
    edit_custom_ports(project, path, cx, |graph, context| {
        ravel_core::network::rename_custom_port(graph, node_id, old_name, new_name, context)
    })
}

pub(crate) fn set_custom_port_type(
    project: &Entity<ProjectState>,
    path: &NetworkPath,
    node_id: NodeId,
    name: &str,
    port_type: CustomPortType,
    cx: &mut App,
) -> Result<Option<Graph>, NetworkError> {
    edit_custom_ports(project, path, cx, |graph, context| {
        ravel_core::network::set_custom_port_type(graph, node_id, name, port_type, context)
            .map(PortEdit::from)
    })
}

pub(crate) fn set_custom_port_group(
    project: &Entity<ProjectState>,
    path: &NetworkPath,
    node_id: NodeId,
    name: &str,
    group: &str,
    cx: &mut App,
) -> Result<Option<Graph>, NetworkError> {
    edit_custom_ports(project, path, cx, |graph, _context| {
        ravel_core::network::set_custom_port_group(graph, node_id, name, group).map(PortEdit::from)
    })
}

pub(crate) fn set_output_option(
    project: &Entity<ProjectState>,
    path: &NetworkPath,
    node_id: NodeId,
    name: &str,
    present: bool,
    cx: &mut App,
) -> Result<Option<Graph>, NetworkError> {
    let options = {
        let proj = project.read(cx);
        let registry = proj.registry(cx);
        resolve_network(proj.document(cx), path)
            .and_then(|g| g.node(node_id))
            .map(|node| registry.output_options(&node.type_key).to_vec())
            .unwrap_or_default()
    };
    edit_custom_ports(project, path, cx, |graph, _context| {
        ravel_core::network::set_output_option(graph, node_id, name, present, &options)
            .map(PortEdit::from)
    })
}

pub(crate) fn move_custom_port(
    project: &Entity<ProjectState>,
    path: &NetworkPath,
    node_id: NodeId,
    name: &str,
    offset: i32,
    cx: &mut App,
) -> Result<Option<Graph>, NetworkError> {
    edit_custom_ports(project, path, cx, |graph, _context| {
        ravel_core::network::move_custom_port(graph, node_id, name, offset).map(PortEdit::from)
    })
}

/// Toggle a keyframe at the current layer-local frame on `param_key` of
/// `node_id` in `path`.
pub(crate) fn toggle_param_keyframe(
    project: &Entity<ProjectState>,
    path: &NetworkPath,
    node_id: NodeId,
    param_key: &str,
    cx: &mut App,
) -> Option<Graph> {
    let local_frame = local_frame_at(project, path, None, cx)?;
    let graph = resolve_network(project.read(cx).document(cx), path)?.clone();
    let node = graph.node(node_id)?;
    let param = node.parameters.iter().find(|p| p.key == param_key)?;
    if ravel_core::composition::validate::is_identifier_parameter(&node.type_key, param_key) {
        return None;
    }
    let value = match &param.value {
        ParameterValue::Float(v) => {
            let mut channel = AnimationChannel::constant(*v);
            insert_channel_key(&mut channel, local_frame);
            ParameterValue::Channel(channel)
        }
        ParameterValue::Channel(channel) => {
            let mut channel = channel.clone();
            let toggled = if channel_has_key(&channel, local_frame) {
                remove_channel_key(&mut channel, local_frame)
            } else {
                insert_channel_key(&mut channel, local_frame)
            };
            if !toggled {
                return None;
            }
            ParameterValue::Channel(channel)
        }
        ParameterValue::Channel2(channels) => {
            let mut channels = channels.clone();
            if !toggle_components_key(&mut channels, local_frame) {
                return None;
            }
            ParameterValue::Channel2(channels)
        }
        ParameterValue::Channel3(channels) => {
            let mut channels = channels.clone();
            if !toggle_components_key(&mut channels, local_frame) {
                return None;
            }
            ParameterValue::Channel3(channels)
        }
        ParameterValue::Channel4(channels) => {
            let mut channels = channels.clone();
            if !toggle_components_key(&mut channels, local_frame) {
                return None;
            }
            ParameterValue::Channel4(channels)
        }
        ParameterValue::Int(v) => {
            use ravel_core::animation::int_channel::{IntChannel, IntKeyframeCurve};
            let mut curve = IntKeyframeCurve::with_default(*v);
            curve.insert(local_frame, *v, Interpolation::Linear);
            ParameterValue::IntChannel(IntChannel::keyframes(curve))
        }
        ParameterValue::IntChannel(channel) => {
            use ravel_core::animation::int_channel::{
                IntChannelSource, IntKeyframeCurve, set_int_curve_value,
            };
            let mut channel = channel.clone();
            let toggled = match &mut channel.source {
                IntChannelSource::Constant(v) => {
                    let value = *v;
                    let mut curve = IntKeyframeCurve::with_default(value);
                    curve.insert(local_frame, value, Interpolation::Linear);
                    channel.source = IntChannelSource::Keyframes(curve);
                    true
                }
                IntChannelSource::Keyframes(curve) => {
                    if curve.keyframes().iter().any(|k| k.frame == local_frame) {
                        if let Some(removed) = curve.remove(local_frame) {
                            if curve.is_empty() {
                                channel.source = IntChannelSource::Constant(removed.value);
                            }
                            true
                        } else {
                            false
                        }
                    } else {
                        let sample = curve.sample(local_frame as f64);
                        set_int_curve_value(curve, local_frame, sample);
                        true
                    }
                }
                _ => false,
            };
            if !toggled {
                return None;
            }
            ParameterValue::IntChannel(channel)
        }
        ParameterValue::String(v) => {
            ParameterValue::StringSteps(StepCurve::keyed(local_frame, v.clone()))
        }
        ParameterValue::StringSteps(steps) => {
            let mut steps = steps.clone();
            if steps.contains_key(local_frame) {
                steps.remove(local_frame).expect("key checked above");
                if steps.is_empty() {
                    ParameterValue::String(steps.default_value().clone())
                } else {
                    ParameterValue::StringSteps(steps)
                }
            } else {
                let held = steps.sample(local_frame as f64).clone();
                steps.insert(local_frame, held);
                ParameterValue::StringSteps(steps)
            }
        }
        _ => return None,
    };
    replace_param_value(project, path, &graph, node_id, param_key, value, cx)
}

/// Attach or detach an expression on every channel of `param_key` in `path`.
pub(crate) fn toggle_param_expression(
    project: &Entity<ProjectState>,
    path: &NetworkPath,
    node_id: NodeId,
    param_key: &str,
    cx: &mut App,
) -> Option<Graph> {
    let frame = local_frame_at(project, path, None, cx).unwrap_or(0) as f64;
    let eval = display_eval_context(project, path, cx);
    let graph = resolve_network(project.read(cx).document(cx), path)?.clone();
    let edited = {
        let node = graph.node(node_id)?;
        let param = node.parameters.iter().find(|p| p.key == param_key)?;
        if expression::has_expression(&param.value) {
            expression::detach(&param.value, frame, &eval)
        } else {
            expression::attach(&param.value)
        }
    }?;
    replace_param_value(project, path, &graph, node_id, param_key, edited, cx)
}

/// Store expression `source` on one component of `param_key` in `path`.
pub(crate) fn set_param_expression(
    project: &Entity<ProjectState>,
    path: &NetworkPath,
    node_id: NodeId,
    param_key: &str,
    component: usize,
    source: &str,
    cx: &mut App,
) -> Option<Graph> {
    let graph = resolve_network(project.read(cx).document(cx), path)?.clone();
    let edited = {
        let node = graph.node(node_id)?;
        let param = node.parameters.iter().find(|p| p.key == param_key)?;
        if expression::component_expression(&param.value, component)
            .is_some_and(|existing| existing.source() == source)
        {
            return None;
        }
        expression::set_source(&param.value, component, source)
    }?;
    replace_param_value(project, path, &graph, node_id, param_key, edited, cx)
}

fn replace_param_value(
    project: &Entity<ProjectState>,
    path: &NetworkPath,
    graph: &Graph,
    node_id: NodeId,
    param_key: &str,
    value: ParameterValue,
    cx: &mut App,
) -> Option<Graph> {
    let node = graph.node(node_id)?;
    let mut updated = (**node).clone();
    let parameter = updated.parameters.iter_mut().find(|p| p.key == param_key)?;
    parameter.value = value;
    let next = graph.clone().replace_node(Arc::new(updated));
    commit_network_graph(
        project,
        path,
        next.clone(),
        None,
        None,
        InvalidationHint::Params(vec![node_id]),
        true,
        cx,
    );
    Some(next)
}

fn channel_has_key(channel: &AnimationChannel, frame: u64) -> bool {
    matches!(
        &channel.source,
        ChannelSource::Keyframes(curve) if curve.keyframes().iter().any(|k| k.frame == frame)
    )
}

fn insert_channel_key(channel: &mut AnimationChannel, frame: u64) -> bool {
    match &mut channel.source {
        ChannelSource::Constant(v) => {
            let mut curve = KeyframeCurve::new();
            curve.insert(frame, *v, Interpolation::Linear);
            channel.source = ChannelSource::Keyframes(curve);
            true
        }
        ChannelSource::Keyframes(curve) => {
            let value = curve.sample(frame as f64);
            curve.insert(frame, value, Interpolation::Linear);
            true
        }
        _ => false,
    }
}

fn remove_channel_key(channel: &mut AnimationChannel, frame: u64) -> bool {
    let ChannelSource::Keyframes(curve) = &mut channel.source else {
        return false;
    };
    let Some(removed) = curve.remove(frame) else {
        return false;
    };
    if curve.is_empty() {
        channel.source = ChannelSource::Constant(removed.value);
    }
    true
}

fn toggle_components_key(channels: &mut [AnimationChannel], frame: u64) -> bool {
    let any_keyed = channels.iter().any(|c| channel_has_key(c, frame));
    let mut changed = false;
    for ch in channels {
        changed |= if any_keyed {
            remove_channel_key(ch, frame)
        } else {
            insert_channel_key(ch, frame)
        };
    }
    changed
}
