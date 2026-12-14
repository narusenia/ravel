// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Unified per-node display/layout cache (`GraphRenderCache`) and measurement
//! pass for [`super::NodeEditorPanel`].

use std::collections::HashMap;
use std::sync::Arc;

use gpui::*;
use ravel_core::graph::Graph;
use ravel_core::id::NodeId;
use ravel_core::registry::NodeCategory;
use ravel_ui::node_editor::FlowDirection;

use super::NodeEditorPanel;
use crate::node_editor::painting::{self, CachedParamText, EvalReadout};

/// Consolidated render/layout cache for the currently displayed graph,
/// wrapped in `Arc` so `render()` shares every map with `O(1)` refcount bumps
/// instead of cloning five maps on every repaint (`MED-UI-08`, `LOW-UI-01`).
#[derive(Default)]
pub(super) struct GraphRenderCache {
    /// Load readouts of the displayed nodes, already reduced to what the
    /// canvas draws.
    pub(super) displayed_timings: Arc<HashMap<NodeId, EvalReadout>>,
    /// Measured node box sizes at zoom 1.0.
    pub(super) node_sizes: Arc<HashMap<NodeId, (f32, f32)>>,
    /// Header tint category per node.
    pub(super) node_categories: Arc<HashMap<NodeId, NodeCategory>>,
    /// Localized display label per node.
    pub(super) node_labels: Arc<HashMap<NodeId, String>>,
    /// Pre-formatted parameter strings per node (`LOW-UI-01`).
    pub(super) param_texts: Arc<HashMap<NodeId, CachedParamText>>,
    /// Visible node IDs in ascending `z` order (`MED-UI-08`).
    pub(super) z_order: Arc<Vec<NodeId>>,
    /// Measured width of each node's top-down label column (zoom 1.0).
    pub(super) label_widths: HashMap<NodeId, painting::LabelWidths>,
    /// Text -> width at zoom 1.0, keyed by `(monospace, text)`.
    pub(super) text_widths: HashMap<(bool, String), f32>,
}

impl GraphRenderCache {
    pub(super) fn clear(&mut self) {
        self.node_sizes = Arc::default();
        self.node_categories = Arc::default();
        self.node_labels = Arc::default();
        self.param_texts = Arc::default();
        self.z_order = Arc::default();
        self.label_widths.clear();
        self.displayed_timings = Arc::default();
    }
}

impl NodeEditorPanel {
    pub(super) fn refresh_node_sizes(&mut self) {
        self.render_cache.node_sizes = Arc::new(Self::compute_all_sizes(
            &self.graph,
            self.viewport.zoom,
            self.show_param_values,
            self.flow_direction,
            &self.render_cache.label_widths,
        ));
    }

    pub(super) fn refresh_z_order(&mut self) {
        self.render_cache.z_order = Arc::new(painting::z_ordered_ids(&self.graph));
    }

    /// Measure every node's label column at zoom 1.0 — the name and the widest
    /// value line — through the text system, caching per text. Runs wherever
    /// the text can change (a graph change: rename, parameter edit, undo); zoom
    /// and the values flag reuse the result. Value text is the frame-0 sample,
    /// so playback never changes it and nothing here runs per frame.
    pub(super) fn measure_label_columns(&mut self, cx: &App) {
        const MAX_CACHED_TEXTS: usize = 8192;
        // Only the top-down body has a label column; switching to it
        // measures (see the settings observer).
        if self.flow_direction != FlowDirection::Vertical {
            self.render_cache.label_widths.clear();
            return;
        }
        if self.render_cache.text_widths.len() > MAX_CACHED_TEXTS {
            self.render_cache.text_widths.clear();
        }
        // A private line layout cache: the window's is only reachable while painting.
        let system = WindowTextSystem::new(cx.text_system().clone());
        let (ui, mono) = (crate::fonts::ui_font(cx), crate::fonts::mono_font(cx));
        let cache = &mut self.render_cache.text_widths;
        let mut measure = |text: &str, is_mono: bool| -> f32 {
            *cache.entry((is_mono, text.to_string())).or_insert_with(|| {
                let (font, size) = if is_mono {
                    (mono.clone(), painting::VERTICAL_VALUE_FONT)
                } else {
                    (ui.clone(), painting::VERTICAL_NAME_FONT)
                };
                let run = TextRun {
                    len: text.len(),
                    font,
                    color: Hsla::default(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                    letter_spacing: None,
                };
                system
                    .layout_line(text, px(size), &[run], None)
                    .width
                    .into()
            })
        };
        self.render_cache.label_widths = self
            .graph
            .nodes()
            .filter(|n| !n.metadata.synthetic)
            .map(|n| {
                let label = self
                    .render_cache
                    .node_labels
                    .get(&n.id)
                    .map_or(&*n.type_key, |l| l);
                (n.id, painting::measure_label_widths(n, label, &mut measure))
            })
            .collect();
    }

    /// Rebuild only the localized node display labels from the current
    /// `ravel-i18n` snapshot (`MED-APP-51`). Callers that also need vertical
    /// label-column widths and node box sizes updated follow this with
    /// [`Self::measure_label_columns`] and [`Self::refresh_node_sizes`].
    pub(super) fn refresh_node_labels_only(&mut self) {
        // A user rename wins over the locale entry; the paint path only
        // looks the map up.
        self.render_cache.node_labels = Arc::new(
            self.graph
                .nodes()
                .map(|n| (n.id, crate::node_locale::display_label(n, &self.registry)))
                .collect(),
        );
    }

    /// Rebuild everything derived from the displayed graph. Called from the
    /// two places `self.graph` is replaced with a non-empty graph
    /// ([`Self::refresh_from_document`] and [`Self::commit_to_document`]);
    /// [`Self::close_network`] clears the same four maps. `render()` never
    /// rebuilds them — it clones what is already there — so the per-node
    /// registry and locale lookups cost one pass per graph change instead of
    /// one per frame.
    ///
    /// [`Self::displayed_timings`] is rebuilt here too, which is what makes
    /// it a function of (graph, timings global) at all times: leaving the
    /// previous graph's readouts in place would show nothing for a node that
    /// just appeared and — since node ids are reused across networks and
    /// documents — another node's measurement for one that did not.
    ///
    /// Only [`Self::node_sizes`] also depends on the zoom, which is why
    /// [`Self::refresh_node_sizes`] stays separate for viewport changes.
    ///
    /// Runtime language switches rebuild `node_labels` (and re-measure
    /// top-down label columns / node sizes) through `settings_sub` whenever
    /// `ravel_i18n::generation()` advances (`MED-APP-51`).
    pub(super) fn refresh_graph_caches(&mut self, cx: &App) {
        // Nodes without a registered template (and synthetic ones) get no
        // header tint, so they are simply absent from the map.
        self.render_cache.node_categories = Arc::new(
            self.graph
                .nodes()
                .filter_map(|n| {
                    self.registry
                        .get(&n.type_key)
                        .map(|template| (n.id, template.category))
                })
                .collect(),
        );
        self.refresh_node_labels_only();
        self.render_cache.param_texts = Arc::new(painting::build_param_text_cache(&self.graph));
        self.refresh_z_order();
        // Labels first: the top-down label column is measured from them, and
        // the sizes read the measurement.
        self.measure_label_columns(cx);
        self.refresh_node_sizes();
        self.render_cache.displayed_timings = Arc::new(Self::collect_readouts(&self.graph, cx));
    }

    /// Load readouts for the nodes of `graph`, from the published timings
    /// global. Reducing to [`EvalReadout`] here is what lets the observer
    /// compare at the grain the canvas actually draws.
    ///
    /// Only the nodes that are actually drawn with a readout are collected:
    /// [`painting::paint_nodes`] skips synthetic nodes and hides the readout
    /// of a bypassed one (the pass-through records no timing), so including
    /// them would repaint for a change nobody can see.
    ///
    /// This runs on every published evaluation result — once a frame during
    /// playback — so the readout texts are written into one reused buffer
    /// instead of a `String` per node.
    pub(super) fn collect_readouts(graph: &Graph, cx: &App) -> HashMap<NodeId, EvalReadout> {
        let Some(all) = cx.try_global::<crate::project_state::NodeEvalTimings>() else {
            return HashMap::new();
        };
        let mut scratch = String::new();
        graph
            .nodes()
            .filter(|node| !node.metadata.synthetic && !node.metadata.bypassed)
            .filter_map(|node| {
                let value = all.0.get(&node.id)?;
                Some((node.id, EvalReadout::written(*value, &mut scratch)))
            })
            .collect()
    }

    /// Measure every node. `show_param_values` is the same flag the paint
    /// pass gets ([`Self::show_param_values`]), because the parameter rows are
    /// part of the height: measuring rows that are not drawn would leave the
    /// node box — and with it every body hit test and the popover anchor —
    /// taller than the picture.
    pub(super) fn compute_all_sizes(
        graph: &Graph,
        zoom: f32,
        show_param_values: bool,
        flow: FlowDirection,
        label_widths: &HashMap<NodeId, painting::LabelWidths>,
    ) -> HashMap<NodeId, (f32, f32)> {
        graph
            .nodes()
            .map(|n| {
                let label_w = label_widths.get(&n.id).map_or(
                    // Unmeasured: the widest column.
                    f32::MAX,
                    |widths| widths.column(show_param_values),
                );
                (
                    n.id,
                    painting::compute_node_size_labeled(n, zoom, show_param_values, flow, label_w),
                )
            })
            .collect()
    }
}
