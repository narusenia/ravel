// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Single source of truth for timeline row layout, channel counts, and
//! `(RowHit, y_range)` iteration (`MED-APP-13`).

use std::ops::Range;

use ravel_core::composition::Layer;
use ravel_core::id::LayerId;
use ravel_ui::keyframes::{PropertyRow, PropertyRowId};
use ravel_ui::panels::timeline::TimelinePanel;

pub(super) const LAYER_ROW_HEIGHT: f32 = 24.0;
pub(super) const PROPERTY_ROW_HEIGHT: f32 = 20.0;

/// Produced by [`layer_blocks`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct LayerBlock {
    pub(super) id: LayerId,
    /// Distance from the top of the layer area to this block's first row.
    pub(super) y: f32,
    /// Height of every row this layer currently shows.
    pub(super) height: f32,
}

/// The layer-area row under a content-space y position.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum RowHit {
    /// A layer bar row.
    LayerBar(LayerId),
    /// A property group row of the layer's property tree.
    PropertyGroup(LayerId, PropertyRowId),
    /// A channel sub-row (the usize is the row's component index).
    Channel(LayerId, PropertyRowId, usize),
}

/// Single source of truth for how many channel sub-rows a property row spans.
pub(super) fn row_channel_count(row: &PropertyRow) -> usize {
    row.channel_names.len()
}

/// Single `(RowHit, y_range)` iterator over every visible row of one layer
/// starting at `start_y`.
///
/// Driving height calculation, hit testing, rubber-band selection, and painting
/// through this iterator guarantees that row heights and channel counts can
/// never drift apart (`MED-APP-13`). When the layer is collapsed, no property
/// rows are queried at all (`the_row_layout_walk_builds_row_models_only_for_expanded_layers`).
pub(super) struct LayerRowIter<'a> {
    state: &'a TimelinePanel,
    layer: &'a Layer,
    y: f32,
    phase: LayerRowPhase,
}

enum LayerRowPhase {
    Bar,
    Rows {
        rows: Vec<PropertyRow>,
        row_index: usize,
        channel_index: Option<usize>,
    },
    Done,
}

pub(super) fn iter_layer_rows<'a>(
    state: &'a TimelinePanel,
    layer: &'a Layer,
    start_y: f32,
) -> LayerRowIter<'a> {
    LayerRowIter {
        state,
        layer,
        y: start_y,
        phase: LayerRowPhase::Bar,
    }
}

impl Iterator for LayerRowIter<'_> {
    type Item = (RowHit, Range<f32>);

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            match &mut self.phase {
                LayerRowPhase::Bar => {
                    let y0 = self.y;
                    let y1 = y0 + LAYER_ROW_HEIGHT;
                    self.y = y1;
                    self.phase = if self.state.is_layer_expanded(self.layer.id) {
                        LayerRowPhase::Rows {
                            rows: self.state.visible_property_rows(self.layer),
                            row_index: 0,
                            channel_index: None,
                        }
                    } else {
                        LayerRowPhase::Done
                    };
                    return Some((RowHit::LayerBar(self.layer.id), y0..y1));
                }
                LayerRowPhase::Rows {
                    rows,
                    row_index,
                    channel_index,
                } => {
                    let Some(row) = rows.get(*row_index) else {
                        self.phase = LayerRowPhase::Done;
                        return None;
                    };
                    match *channel_index {
                        None => {
                            let y0 = self.y;
                            let y1 = y0 + PROPERTY_ROW_HEIGHT;
                            self.y = y1;
                            let count = if self.state.is_property_expanded(self.layer.id, &row.id) {
                                row_channel_count(row)
                            } else {
                                0
                            };
                            if count > 0 {
                                *channel_index = Some(0);
                            } else {
                                *row_index += 1;
                            }
                            return Some((
                                RowHit::PropertyGroup(self.layer.id, row.id.clone()),
                                y0..y1,
                            ));
                        }
                        Some(component) => {
                            let count = row_channel_count(row);
                            if component >= count {
                                *row_index += 1;
                                *channel_index = None;
                                continue;
                            }
                            let y0 = self.y;
                            let y1 = y0 + PROPERTY_ROW_HEIGHT;
                            self.y = y1;
                            if component + 1 < count {
                                *channel_index = Some(component + 1);
                            } else {
                                *row_index += 1;
                                *channel_index = None;
                            }
                            return Some((
                                RowHit::Channel(self.layer.id, row.id.clone(), component),
                                y0..y1,
                            ));
                        }
                    }
                }
                LayerRowPhase::Done => return None,
            }
        }
    }
}

/// Yields `(RowHit, y_range)` across every visible layer in the stack (top layer first).
pub(super) fn iter_timeline_rows<'a>(
    state: &'a TimelinePanel,
) -> impl Iterator<Item = (RowHit, Range<f32>)> + 'a {
    let mut layers = state.layers().rev();
    let mut y = 0.0f32;
    let mut current: Option<LayerRowIter<'a>> = None;
    std::iter::from_fn(move || {
        loop {
            if let Some(iter) = current.as_mut() {
                if let Some(item) = iter.next() {
                    y = item.1.end;
                    return Some(item);
                }
                current = None;
            }
            let layer = layers.next()?;
            current = Some(iter_layer_rows(state, layer, y));
        }
    })
}

#[cfg(test)]
thread_local! {
    static LAYER_BLOCKS_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(super) fn reset_layer_blocks_calls() {
    LAYER_BLOCKS_CALLS.with(|c| c.set(0));
}

#[cfg(test)]
pub(super) fn layer_blocks_calls() -> usize {
    LAYER_BLOCKS_CALLS.with(|c| c.get())
}

pub(super) fn layer_blocks(state: &TimelinePanel) -> Vec<LayerBlock> {
    #[cfg(test)]
    LAYER_BLOCKS_CALLS.with(|c| c.set(c.get() + 1));

    let mut blocks = Vec::new();
    let mut y = 0.0f32;
    for layer in state.layers().rev() {
        let end_y = iter_layer_rows(state, layer, y)
            .last()
            .map_or(y, |(_, range)| range.end);
        let height = end_y - y;
        blocks.push(LayerBlock {
            id: layer.id,
            y,
            height,
        });
        y = end_y;
    }
    blocks
}

pub(super) fn visible_blocks(blocks: &[LayerBlock], window: Option<(f32, f32)>) -> &[LayerBlock] {
    let Some((top, bottom)) = window else {
        return blocks;
    };
    let first = blocks.partition_point(|block| block.y + block.height <= top);
    let end = blocks.partition_point(|block| block.y < bottom);
    &blocks[first..end.max(first)]
}

#[cfg(test)]
pub(super) fn total_layer_height(state: &TimelinePanel) -> f32 {
    layer_blocks(state)
        .last()
        .map_or(0.0, |block| block.y + block.height)
}

pub(super) fn row_at_content_y_in(state: &TimelinePanel, content_y: f32) -> Option<RowHit> {
    let blocks = layer_blocks(state);
    let block = blocks
        .iter()
        .find(|block| content_y >= block.y && content_y < block.y + block.height)?;
    let layer = state.layer(block.id)?;
    iter_layer_rows(state, layer, block.y)
        .find(|(_, range)| content_y >= range.start && content_y < range.end)
        .map(|(hit, _)| hit)
}
