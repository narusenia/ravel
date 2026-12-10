// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Unified durable selection state for the application shell (`SelectionState`).
//!
//! Replaces the five previously separate globals (`ActiveComposition`,
//! `LayerSelection`, `CanvasSelection`, `MediaSelection`, and
//! `SelectedPropertiesTarget`) with a single atomic `Global` carrying per-slice
//! revision numbers.
//!
//! Every transition runs through [`update_selection`], which compares each
//! slice before and after the mutation, bumps only the revisions of slices that
//! actually changed, and skips `cx.set_global` entirely on no-op writes. That
//! upholds two properties by construction:
//!
//! 1. Multi-slice transitions (switching compositions, selecting layers and
//!    publishing Properties, pruning deleted layers/assets) emit **at most one**
//!    global notification with no torn intermediate state.
//! 2. Re-publishing an unchanged target (e.g. during a node parameter drag)
//!    emits **zero** selection notifications, eliminating the Properties
//!    double-notification wave.

use std::collections::HashSet;

use gpui::{App, Global};
use ravel_core::composition::{Composition, Document};
use ravel_core::id::{AssetId, CompId, LayerId, NodeId};
use ravel_ui::document::NetworkPath;

use super::viewer;

// ---------------------------------------------------------------------------
// Value types carried inside `SelectionState`
// ---------------------------------------------------------------------------

/// What the Properties panel should currently inspect. The target only
/// IDENTIFIES the subject — the panel resolves live values from the
/// `ProjectState` document on every build/refresh (and observes the
/// document plus the shared `PlaybackPosition`), so edits, undo/redo, and
/// playhead moves never leave stale snapshots behind.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PropertiesTarget {
    #[default]
    Empty,
    Nodes {
        /// Network owning the selected nodes (the node editor's context).
        network: NetworkPath,
        ids: Vec<NodeId>,
    },
    Layer {
        /// Composition owning the layer, for resolving and routing edits
        /// back into the document.
        comp_id: CompId,
        layer_id: LayerId,
    },
    /// Several layers of one composition (REQ-UI-013 multi-selection).
    /// `layer_ids` is in selection order.
    Layers {
        comp_id: CompId,
        layer_ids: Vec<LayerId>,
    },
    /// Composition-level settings (resolution, frame rate, duration,
    /// background colour). Selected from the Outliner or the Composition menu.
    Composition { comp_id: CompId },
    /// A project media asset selected in the MediaBin (REQ-UI-008).
    MediaAsset { id: AssetId },
    /// The project's exposed parameter declarations (REQ-PROJ-006), reached
    /// through `CommandId::ProjectExposedParameters`.
    Project,
}

/// Canvas-level node selection inside a network.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CanvasSelection {
    /// The network owning the selected nodes (`None` when no network is open).
    pub path: Option<NetworkPath>,
    pub nodes: HashSet<NodeId>,
}

/// Selected media assets of the MediaBin, kept in click order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MediaSelection {
    assets: Vec<AssetId>,
}

impl MediaSelection {
    /// The selected asset ids, in click order.
    pub fn assets(&self) -> &[AssetId] {
        &self.assets
    }

    /// The single asset that one-asset views follow (Properties): the first
    /// of the selection.
    pub fn primary(&self) -> Option<AssetId> {
        self.assets.first().copied()
    }

    pub fn contains(&self, asset_id: AssetId) -> bool {
        self.assets.contains(&asset_id)
    }

    pub fn is_empty(&self) -> bool {
        self.assets.is_empty()
    }
}

/// Selected layers of the active composition (REQ-UI-013), in click order.
///
/// **Invariant**: `comp == SelectionState::active_comp()`. Upheld by
/// construction because every writer mutates through [`SelectionState`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LayerSelection {
    comp: Option<CompId>,
    layers: Vec<LayerId>,
}

impl LayerSelection {
    /// Build a selection from ids that are already known, without touching
    /// the global. Application code goes through [`set_layer_selection`].
    #[cfg(test)]
    pub(crate) fn of(comp: CompId, layers: Vec<LayerId>) -> Self {
        Self {
            comp: Some(comp),
            layers,
        }
    }

    /// The composition the selection belongs to (always the active one).
    pub fn comp(&self) -> Option<CompId> {
        self.comp
    }

    /// The selected layers, in click order.
    pub fn layers(&self) -> &[LayerId] {
        &self.layers
    }

    /// The single layer that panels with a one-layer view follow (node
    /// editor network, Properties target): the first of the selection.
    pub fn primary(&self) -> Option<LayerId> {
        self.layers.first().copied()
    }

    pub fn contains(&self, layer: LayerId) -> bool {
        self.layers.contains(&layer)
    }

    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }
}

// ---------------------------------------------------------------------------
// Unified SelectionState Global
// ---------------------------------------------------------------------------

/// Per-slice change revisions carried by [`SelectionState`].
///
/// Observers of `SelectionState` compare the revision(s) of the slice(s) they
/// care about against their last seen values so unrelated selection writes do
/// not trigger redundant rebuilds or repaints.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SelectionRevisions {
    pub comp: u64,
    pub layers: u64,
    pub canvas: u64,
    pub media: u64,
    pub target: u64,
}

/// Single authoritative `Global` for active composition, layer/node/media
/// selections, and the Properties subject.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SelectionState {
    active_comp: Option<CompId>,
    layers: LayerSelection,
    canvas: CanvasSelection,
    media: MediaSelection,
    properties_target: PropertiesTarget,
    revisions: SelectionRevisions,
}

impl Global for SelectionState {}

impl SelectionState {
    pub fn active_comp(&self) -> Option<CompId> {
        self.active_comp
    }

    pub fn layers(&self) -> &LayerSelection {
        &self.layers
    }

    pub fn canvas(&self) -> &CanvasSelection {
        &self.canvas
    }

    pub fn media(&self) -> &MediaSelection {
        &self.media
    }

    pub fn properties_target(&self) -> &PropertiesTarget {
        &self.properties_target
    }

    pub fn revisions(&self) -> SelectionRevisions {
        self.revisions
    }

    fn drop_stale_layer_properties_target(&mut self) {
        let stale = match &self.properties_target {
            PropertiesTarget::Layer { comp_id, layer_id } => {
                self.layers.comp != Some(*comp_id) || !self.layers.contains(*layer_id)
            }
            PropertiesTarget::Layers { comp_id, layer_ids } => {
                self.layers.comp != Some(*comp_id) || self.layers.layers != *layer_ids
            }
            _ => false,
        };
        if stale {
            self.properties_target = PropertiesTarget::Empty;
        }
    }

    fn apply_layer_properties_target(&mut self) {
        let Some(comp_id) = self.layers.comp else {
            return;
        };
        match self.layers.layers.as_slice() {
            [] => {}
            [layer_id] => {
                self.properties_target = PropertiesTarget::Layer {
                    comp_id,
                    layer_id: *layer_id,
                };
            }
            layer_ids => {
                self.properties_target = PropertiesTarget::Layers {
                    comp_id,
                    layer_ids: layer_ids.to_vec(),
                };
            }
        }
    }

    fn apply_node_properties_target(
        &mut self,
        network: Option<&NetworkPath>,
        nodes: &HashSet<NodeId>,
    ) {
        match network {
            Some(network) if !nodes.is_empty() => {
                let mut ids: Vec<_> = nodes.iter().copied().collect();
                ids.sort_by_key(|id| id.raw());
                self.properties_target = PropertiesTarget::Nodes {
                    network: network.clone(),
                    ids,
                };
            }
            _ => {
                if matches!(self.properties_target, PropertiesTarget::Nodes { .. }) {
                    self.properties_target = PropertiesTarget::Empty;
                }
            }
        }
    }

    fn apply_media_properties_target(&mut self) {
        self.properties_target = match self.media.assets() {
            [id] => PropertiesTarget::MediaAsset { id: *id },
            _ => PropertiesTarget::Empty,
        };
    }
}

/// Apply an atomic transition to [`SelectionState`], bumping only the slice
/// revisions that changed and writing the global **at most once** (and never
/// when nothing changed).
fn update_selection(cx: &mut App, mutate: impl FnOnce(&mut SelectionState)) -> bool {
    let prev = cx
        .try_global::<SelectionState>()
        .cloned()
        .unwrap_or_default();
    let mut next = prev.clone();
    mutate(&mut next);

    let comp_changed = next.active_comp != prev.active_comp;
    let layers_changed = next.layers != prev.layers;
    let canvas_changed = next.canvas != prev.canvas;
    let media_changed = next.media != prev.media;
    let target_changed = next.properties_target != prev.properties_target;

    if !(comp_changed || layers_changed || canvas_changed || media_changed || target_changed) {
        return false;
    }
    if comp_changed {
        next.revisions.comp += 1;
    }
    if layers_changed {
        next.revisions.layers += 1;
    }
    if canvas_changed {
        next.revisions.canvas += 1;
    }
    if media_changed {
        next.revisions.media += 1;
    }
    if target_changed {
        next.revisions.target += 1;
    }
    cx.set_global(next);
    true
}

// ---------------------------------------------------------------------------
// Readers
// ---------------------------------------------------------------------------

/// Current [`SelectionState`] snapshot (or default if not yet installed).
pub fn selection_state(cx: &App) -> SelectionState {
    cx.try_global::<SelectionState>()
        .cloned()
        .unwrap_or_default()
}

/// Current per-slice revisions.
pub fn selection_revisions(cx: &App) -> SelectionRevisions {
    cx.try_global::<SelectionState>()
        .map(SelectionState::revisions)
        .unwrap_or_default()
}

/// The active composition id, `None` when the document has no composition
/// (or before any project state published one).
pub fn active_composition(cx: &App) -> Option<CompId> {
    cx.try_global::<SelectionState>()
        .and_then(SelectionState::active_comp)
}

/// The active composition resolved inside `doc`. `None` when nothing is
/// active or the active id no longer exists in this document.
pub fn active_composition_in<'a>(doc: &'a Document, cx: &App) -> Option<&'a Composition> {
    let id = active_composition(cx)?;
    doc.get_composition(id).map(|arc| arc.as_ref())
}

/// The current layer selection.
pub fn layer_selection(cx: &App) -> LayerSelection {
    cx.try_global::<SelectionState>()
        .map(|s| s.layers.clone())
        .unwrap_or_default()
}

/// The layer a single-layer view follows (see [`LayerSelection::primary`]).
pub fn selected_layer(cx: &App) -> Option<LayerId> {
    cx.try_global::<SelectionState>()
        .and_then(|s| s.layers.primary())
}

/// The current canvas node selection.
pub fn canvas_selection(cx: &App) -> CanvasSelection {
    cx.try_global::<SelectionState>()
        .map(|s| s.canvas.clone())
        .unwrap_or_default()
}

/// The current media asset selection.
pub fn media_selection(cx: &App) -> MediaSelection {
    cx.try_global::<SelectionState>()
        .map(|s| s.media.clone())
        .unwrap_or_default()
}

/// The current Properties subject.
pub fn properties_target(cx: &App) -> PropertiesTarget {
    cx.try_global::<SelectionState>()
        .map(|s| s.properties_target.clone())
        .unwrap_or_default()
}

/// The evaluation target the selection itself declares: the geometry output of
/// the first selected node.
pub(crate) fn selected_node_eval_target(
    document: &Document,
    cx: &App,
) -> Option<viewer::overlay::EvalTarget> {
    let (network, node) = selected_node_for_inspection(cx)?;
    Some(viewer::overlay::EvalTarget {
        output: viewer::geometry::geometry_output_port(document, &network, node)?,
        network,
        node,
    })
}

/// The node the selection currently points an inspection panel at: the first
/// node of a node target made in the composition on screen.
pub(crate) fn selected_node_for_inspection(cx: &App) -> Option<(NetworkPath, NodeId)> {
    let state = cx.try_global::<SelectionState>()?;
    let PropertiesTarget::Nodes { network, ids } = &state.properties_target else {
        return None;
    };
    if state.active_comp != Some(network.comp) {
        return None;
    }
    Some((network.clone(), *ids.first()?))
}

// ---------------------------------------------------------------------------
// Atomic writers
// ---------------------------------------------------------------------------

/// Switch the active composition, reset the layer selection, and drop any
/// stale layer Properties target — all in one atomic notification.
///
/// Call [`crate::project_state::ProjectState::set_active_composition`]
/// instead of this from application code; it also drops the compiled root
/// and re-requests the viewer evaluation.
pub(crate) fn set_active_composition(comp: Option<CompId>, cx: &mut App) {
    update_selection(cx, |s| {
        s.active_comp = comp;
        s.layers = LayerSelection {
            comp,
            layers: Vec::new(),
        };
        s.drop_stale_layer_properties_target();
    });
}

/// [`set_active_composition`] reached from an integration test without a
/// `ProjectState` notify behind it.
#[doc(hidden)]
pub fn set_active_composition_for_tests(comp: Option<CompId>, cx: &mut App) {
    set_active_composition(comp, cx);
}

/// Replace the layer selection inside the active composition, dropping any
/// stale layer Properties target in the same atomic write.
pub fn set_layer_selection(layers: Vec<LayerId>, cx: &mut App) {
    update_selection(cx, |s| {
        let comp = s.active_comp;
        s.layers = LayerSelection { comp, layers };
        s.drop_stale_layer_properties_target();
    });
}

/// Replace the layer selection inside the active composition AND publish it as
/// the Properties subject (or clear a layer-owned target when empty) in one
/// atomic notification.
pub fn select_layers_and_publish(layers: Vec<LayerId>, cx: &mut App) {
    update_selection(cx, |s| {
        let comp = s.active_comp;
        s.layers = LayerSelection { comp, layers };
        s.drop_stale_layer_properties_target();
        s.apply_layer_properties_target();
    });
}

/// Publish the current layer selection as the Properties subject: one layer is
/// an editable [`PropertiesTarget::Layer`], several are
/// [`PropertiesTarget::Layers`], and an empty selection leaves the panel alone.
pub(crate) fn publish_layer_properties_target(cx: &mut App) {
    update_selection(cx, |s| {
        s.apply_layer_properties_target();
    });
}

/// Select nothing, keeping the active composition.
pub fn clear_layer_selection(cx: &mut App) {
    set_layer_selection(Vec::new(), cx);
}

/// Replace the canvas node selection without touching the Properties target.
pub fn set_canvas_selection(path: Option<NetworkPath>, nodes: HashSet<NodeId>, cx: &mut App) {
    update_selection(cx, |s| {
        s.canvas = CanvasSelection { path, nodes };
    });
}

/// Replace the canvas node selection AND publish (or withdraw if node-owned)
/// the Properties `Nodes` target in one atomic notification.
pub fn set_canvas_selection_and_publish(
    path: Option<NetworkPath>,
    nodes: HashSet<NodeId>,
    cx: &mut App,
) {
    update_selection(cx, |s| {
        s.apply_node_properties_target(path.as_ref(), &nodes);
        s.canvas = CanvasSelection { path, nodes };
    });
}

/// Publish a node selection as the Properties subject — withdrawing only a
/// target the node selection owns.
pub(crate) fn publish_node_properties_target(
    network: Option<&NetworkPath>,
    nodes: &HashSet<NodeId>,
    cx: &mut App,
) {
    update_selection(cx, |s| {
        s.apply_node_properties_target(network, nodes);
    });
}

/// Replace the media asset selection and publish it as the Properties subject
/// in one atomic notification.
pub fn set_media_selection(assets: Vec<AssetId>, cx: &mut App) {
    update_selection(cx, |s| {
        s.media = MediaSelection { assets };
        s.apply_media_properties_target();
    });
}

/// Replace the Properties subject directly (e.g. selecting a Composition row
/// in the Outliner or opening Exposed Parameters).
pub fn set_properties_target(target: PropertiesTarget, cx: &mut App) {
    update_selection(cx, |s| {
        s.properties_target = target;
    });
}

/// Select a single node inside a layer from the Outliner: updates the layer
/// selection, canvas selection, and Properties `Nodes` target in one atomic
/// notification.
pub(crate) fn select_layer_node_and_publish(network: NetworkPath, node_id: NodeId, cx: &mut App) {
    update_selection(cx, |s| {
        let comp = s.active_comp;
        s.layers = LayerSelection {
            comp,
            layers: vec![network.layer],
        };
        let nodes = HashSet::from([node_id]);
        s.apply_node_properties_target(Some(&network), &nodes);
        s.canvas = CanvasSelection {
            path: Some(network),
            nodes,
        };
    });
}

/// Drop selected layers `document` no longer holds (a delete, an undo, a redo),
/// keeping the rest of the selection, in one atomic notification.
pub(crate) fn prune_layer_selection(document: &Document, cx: &mut App) -> bool {
    let mut changed = false;
    update_selection(cx, |s| {
        let Some(comp_id) = s.layers.comp else {
            return;
        };
        if s.layers.is_empty() {
            return;
        }
        let showing_layers = matches!(
            s.properties_target,
            PropertiesTarget::Layer { .. } | PropertiesTarget::Layers { .. }
        );
        let Some(comp) = document.get_composition(comp_id) else {
            s.layers = LayerSelection {
                comp: s.active_comp,
                layers: Vec::new(),
            };
            if showing_layers {
                s.properties_target = PropertiesTarget::Empty;
            }
            changed = true;
            return;
        };
        let surviving: Vec<LayerId> = s
            .layers
            .layers
            .iter()
            .copied()
            .filter(|layer| comp.get_layer(*layer).is_some())
            .collect();
        if surviving.len() == s.layers.layers.len() {
            return;
        }
        s.layers = LayerSelection {
            comp: s.active_comp,
            layers: surviving,
        };
        s.drop_stale_layer_properties_target();
        if showing_layers {
            s.apply_layer_properties_target();
        }
        changed = true;
    });
    changed
}

/// Drop selected assets `document` no longer holds, and clear any stale
/// `MediaAsset` Properties target, in one atomic notification.
pub(crate) fn prune_media_selection(document: &Document, cx: &mut App) -> bool {
    let mut changed = false;
    update_selection(cx, |s| {
        let surviving: Vec<AssetId> = s
            .media
            .assets
            .iter()
            .filter(|id| document.media_assets.contains_key(*id))
            .copied()
            .collect();
        if surviving.len() != s.media.assets.len() {
            let showing_media = matches!(s.properties_target, PropertiesTarget::MediaAsset { .. });
            s.media = MediaSelection { assets: surviving };
            if showing_media {
                s.apply_media_properties_target();
            }
            changed = true;
        }
        if matches!(
            s.properties_target,
            PropertiesTarget::MediaAsset { id } if !document.media_assets.contains_key(&id)
        ) {
            s.properties_target = PropertiesTarget::Empty;
            changed = true;
        }
    });
    changed
}

/// Drop a Properties target naming a composition that no longer exists.
pub(crate) fn drop_composition_properties_target(comp: CompId, cx: &mut App) {
    update_selection(cx, |s| {
        if matches!(
            s.properties_target,
            PropertiesTarget::Composition { comp_id } if comp_id == comp
        ) {
            s.properties_target = PropertiesTarget::Empty;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext as _, Subscription, TestAppContext};

    struct SelectionObserver {
        notifications: usize,
        saw_torn_layer_comp: bool,
        saw_stale_layer_target: bool,
        _sub: Subscription,
    }

    /// Switching the active composition while layers are selected and
    /// Properties inspects a layer must emit exactly one `SelectionState`
    /// notification, with every slice already consistent (`layers.comp ==
    /// active_comp`, empty layers, cleared target).
    #[gpui::test]
    fn composition_switch_emits_one_atomic_notification_with_no_torn_state(
        cx: &mut TestAppContext,
    ) {
        let comp_a = CompId::next();
        let comp_b = CompId::next();
        let layer_a = LayerId::next();

        cx.update(|cx| {
            cx.set_global(SelectionState::default());
            set_active_composition(Some(comp_a), cx);
            select_layers_and_publish(vec![layer_a], cx);
        });
        cx.run_until_parked();

        let observer = cx.new(|cx| SelectionObserver {
            notifications: 0,
            saw_torn_layer_comp: false,
            saw_stale_layer_target: false,
            _sub: cx.observe_global::<SelectionState>(|this: &mut SelectionObserver, cx| {
                this.notifications += 1;
                let state = selection_state(cx);
                if state.layers().comp() != state.active_comp() {
                    this.saw_torn_layer_comp = true;
                }
                if matches!(
                    state.properties_target(),
                    PropertiesTarget::Layer { comp_id, .. } if Some(*comp_id) != state.active_comp()
                ) {
                    this.saw_stale_layer_target = true;
                }
            }),
        });

        let before_revs = cx.read(selection_revisions);
        cx.update(|cx| set_active_composition(Some(comp_b), cx));
        cx.run_until_parked();

        let after_revs = cx.read(selection_revisions);
        observer.read_with(cx, |obs, _| {
            assert_eq!(
                obs.notifications, 1,
                "switching composition must fire exactly one SelectionState notification"
            );
            assert!(
                !obs.saw_torn_layer_comp,
                "observer must never see LayerSelection.comp != active_comp"
            );
            assert!(
                !obs.saw_stale_layer_target,
                "observer must never see a PropertiesTarget pointing at the old composition"
            );
        });
        assert_eq!(after_revs.comp, before_revs.comp + 1);
        assert_eq!(after_revs.layers, before_revs.layers + 1);
        assert_eq!(after_revs.target, before_revs.target + 1);
        assert_eq!(after_revs.canvas, before_revs.canvas);
        assert_eq!(after_revs.media, before_revs.media);
    }

    /// Re-publishing identical selection slices must be a complete no-op: zero
    /// global notifications and unchanged revision numbers.
    #[gpui::test]
    fn unchanged_selection_republish_emits_zero_notifications(cx: &mut TestAppContext) {
        let comp = CompId::next();
        let layer = LayerId::next();
        let node = NodeId::next();
        let path = NetworkPath::layer(comp, layer);
        let nodes = HashSet::from([node]);

        cx.update(|cx| {
            cx.set_global(SelectionState::default());
            set_active_composition(Some(comp), cx);
            set_canvas_selection_and_publish(Some(path.clone()), nodes.clone(), cx);
        });
        cx.run_until_parked();

        let observer = cx.new(|cx| SelectionObserver {
            notifications: 0,
            saw_torn_layer_comp: false,
            saw_stale_layer_target: false,
            _sub: cx.observe_global::<SelectionState>(|this: &mut SelectionObserver, _cx| {
                this.notifications += 1;
            }),
        });

        let before_revs = cx.read(selection_revisions);
        cx.update(|cx| {
            set_canvas_selection_and_publish(Some(path.clone()), nodes.clone(), cx);
            publish_node_properties_target(Some(&path), &nodes, cx);
            set_properties_target(
                PropertiesTarget::Nodes {
                    network: path.clone(),
                    ids: vec![node],
                },
                cx,
            );
        });
        cx.run_until_parked();

        observer.read_with(cx, |obs, _| {
            assert_eq!(
                obs.notifications, 0,
                "re-publishing unchanged selection must emit zero notifications"
            );
        });
        assert_eq!(cx.read(selection_revisions), before_revs);
    }
}
