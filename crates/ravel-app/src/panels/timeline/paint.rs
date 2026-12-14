// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Ruler, layer-area, curve-editor, and layer-header painting for
//! [`super::TimelineGpuiPanel`].

use std::collections::HashSet;
use std::ops::Range;
use std::sync::Arc;

use gpui::*;
use gpui_component::menu::{ContextMenuExt as _, PopupMenuItem};
use ravel_core::animation::interpolation::Interpolation;
use ravel_core::composition::Layer;
use ravel_core::id::LayerId;
use ravel_core::runtime::playback::LoopRange;
use ravel_core::types::FrameRate;
use ravel_i18n::t;
use ravel_ui::command::CommandId;
use ravel_ui::keyframes::{self, PropertyRow, PropertyRowId};
use ravel_ui::panels::layer_selection::LayerClickMode;
use ravel_ui::panels::timeline::{
    BpmGrid, PropertyGroup, TimelineChannelRef, TimelinePanel, TimelineViewMode,
};
use ravel_widgets::ActiveTokens as _;
use ravel_widgets::curve_view::{self, format_value_label, value_grid_values};
use ravel_widgets::tokens::Colors;
use ravel_widgets::{
    Button, CurveHit, CurvePoint, CurveSeries, CurveSource, CurveTransform, Escape, Icon,
    ScrubInput, TooltipExt as _, UiIcon, curve_editor_canvas_with_x_scale, hit_test_with_offsets,
};

use super::interaction::{KeyframeRef, PointerHint, TimelineDrag, drag_cursor, graph_pointer_hint};
use super::rows::{
    LAYER_ROW_HEIGHT, LayerBlock, PROPERTY_ROW_HEIGHT, RowHit, iter_layer_rows, layer_blocks,
    visible_blocks,
};
use super::toolbar::{make_toggle, nav_button};
use super::{
    BEAT_LINE_ALPHA, CACHE_BAND_HEIGHT, CURVE_DEGENERATE_MARGIN, CURVE_HIT_RADIUS, DIAMOND_SIZE,
    HEADER_WIDTH, KEY_CONTEXT, LAYER_BAR_CORNER_RADIUS, LAYER_TEXT_PADDING, LOOP_RANGE_ALPHA,
    LOOP_RANGE_EDGE_RATIO, OUT_OF_RANGE_ALPHA, OUT_OF_RANGE_TINT_ALPHA, PLAYHEAD_WIDTH,
    RULER_HEIGHT, TimelineGpuiPanel,
};
use crate::assets::RavelIcon;
use crate::panels::media_bin::DraggedAsset;
use crate::panels::timeline_colors;
use crate::panels::{bpm_grid, cache_band, layer_selection, loop_range};
use crate::workspace::{
    EditDelete, KeyframeInterpolationBezier, KeyframeInterpolationLinear, KeyframeInterpolationStep,
};

#[derive(Clone, Debug)]
pub(super) struct TimelineCurveData {
    pub(super) channel: TimelineChannelRef,
    pub(super) curve: Arc<ravel_core::animation::curve::KeyframeCurve>,
    /// Converts a layer-local key frame to a composition frame.
    pub(super) frame_offset: i64,
    pub(super) color: Hsla,
    /// Whether the row reads its value back rounded to an integer, so the
    /// graph draws the staircase evaluation produces rather than the float
    /// curve underneath it ([`keyframes::RowValueKind::Integer`]).
    pub(super) integral: bool,
}

impl TimelineGpuiPanel {
    pub(super) fn build_ruler(
        &self,
        theme_colors: &Colors,
        bpm: BpmGrid,
        loop_range: Option<LoopRange>,
        cache_band: Vec<Range<u64>>,
    ) -> impl IntoElement + use<> {
        let state = self.state.clone();
        let colors = *theme_colors;
        let ruler_width = self.ruler_width.clone();
        let ruler_origin_x = self.ruler_origin_x.clone();

        canvas(
            move |bounds, _window, _cx| {
                ruler_origin_x.set(bounds.origin.x.into());
                ruler_width.set(bounds.size.width.into());
                state
            },
            move |bounds, state, window, cx| {
                let ppf = state.pixels_per_frame();
                let scroll = state.scroll_offset();
                let fr = state.frame_rate();
                let area_width: f32 = bounds.size.width.into();

                window.paint_quad(fill(bounds, colors.tab_bar()));

                let border_bounds = Bounds::new(
                    point(
                        bounds.origin.x,
                        bounds.origin.y + bounds.size.height - px(1.0),
                    ),
                    size(bounds.size.width, px(1.0)),
                );
                window.paint_quad(fill(border_bounds, colors.border));

                // Beat lines sit under the frame ticks: the two grids are
                // independent and are shown together, so the frame ruler must
                // stay the one that carries the labels.
                paint_beat_lines(&state, bpm, bounds, window);

                let (minor_interval, major_interval) = tick_intervals(ppf, fr);
                if minor_interval == 0 || major_interval == 0 {
                    // The end still has to be visible when the tick maths
                    // degenerates (`LOW-APP-05`).
                    if let Some(range) = loop_range {
                        paint_loop_range(&state, range, bounds, window);
                    }
                    paint_cache_band(&state, &cache_band, bounds, &colors, window);
                    paint_out_of_range(&state, bounds, &colors, window);
                    return;
                }

                let first_frame = scroll.floor().max(0.0) as u64;
                let visible_frames = (area_width as f64 / ppf).ceil() as u64 + 1;
                let last_frame = first_frame + visible_frames;
                let start = (first_frame / minor_interval) * minor_interval;

                for frame in (start..=last_frame).step_by(minor_interval as usize) {
                    let x_px = (frame as f64 - scroll) * ppf;
                    if x_px < 0.0 {
                        continue;
                    }
                    let x = bounds.origin.x + px(x_px as f32);
                    let is_major = frame % major_interval == 0;

                    let tick_h = if is_major {
                        bounds.size.height * 0.6
                    } else {
                        bounds.size.height * 0.3
                    };

                    let tick_bounds = Bounds::new(
                        point(x, bounds.origin.y + bounds.size.height - tick_h),
                        size(px(1.0), tick_h),
                    );
                    let tick_color = if is_major {
                        Hsla {
                            alpha: 0.6,
                            ..colors.foreground
                        }
                    } else {
                        Hsla {
                            alpha: 0.2,
                            ..colors.foreground
                        }
                    };
                    window.paint_quad(fill(tick_bounds, tick_color));

                    if is_major && ppf > 0.5 {
                        let label = format_frame_label(frame, fr);
                        let text: SharedString = label.into();
                        let text_len = text.len();
                        // Monospaced: the ruler labels change every scrub and
                        // proportional digits make the tick column jitter.
                        let font = crate::fonts::mono_font(cx);
                        let shaped = window.text_system().shape_line(
                            text,
                            px(10.0),
                            &[TextRun {
                                len: text_len,
                                font,
                                color: colors.muted_foreground,
                                background_color: None,
                                underline: None,
                                strikethrough: None,
                                letter_spacing: None,
                            }],
                            None,
                        );
                        let text_origin = point(x + px(3.0), bounds.origin.y + px(2.0));
                        shaped
                            .paint(
                                text_origin,
                                bounds.size.height,
                                TextAlign::Left,
                                None,
                                window,
                                cx,
                            )
                            .ok();
                    }
                }

                // Over the ticks and labels: the band says which span plays,
                // and a band the ruler draws through reads as a gradient.
                if let Some(range) = loop_range {
                    paint_loop_range(&state, range, bounds, window);
                }
                // Over both bands: the strip is 3 px of fact and the ticks
                // rise from the same edge, so drawing it earlier would let
                // them cut it into dashes.
                paint_cache_band(&state, &cache_band, bounds, &colors, window);
                // Last, so the ticks and labels past the composition end are
                // knocked back with everything else — the lane paints its
                // band over its content for the same reason.
                paint_out_of_range(&state, bounds, &colors, window);
            },
        )
        .h(px(RULER_HEIGHT))
        .w_full()
        .cursor(CursorStyle::ResizeLeftRight)
    }

    pub(super) fn build_layer_area(
        &self,
        theme_colors: &Colors,
        bpm: BpmGrid,
        area_origin: crate::panels::shared::CapturedCell<(f32, f32)>,
        blocks: Arc<[LayerBlock]>,
        content_height: f32,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let panel = cx.entity().downgrade();
        let colors = *theme_colors;
        // Bars outline every selected layer (REQ-UI-013 multi-selection).
        let selected_layers: Vec<LayerId> = layer_selection(cx).layers().to_vec();
        let preparing_layers: HashSet<LayerId> = self
            .audio
            .as_ref()
            .map(|audio| {
                self.state
                    .layers()
                    .filter(|layer| audio.read(cx).is_layer_preparing(layer.id))
                    .map(|layer| layer.id)
                    .collect()
            })
            .unwrap_or_default();
        let preparing_label = t!("audio.preparing");
        let rubber_band = match &self.drag {
            TimelineDrag::RubberBand {
                start,
                current,
                moved: true,
                ..
            } => Some((*start, *current)),
            _ => None,
        };
        let cursor = self.pointer_hint.cursor();
        let active_drag_cursor = drag_cursor(&self.drag);

        canvas(
            move |bounds, _window, _cx| {
                area_origin.set((bounds.origin.x.into(), bounds.origin.y.into()));
                (
                    selected_layers,
                    rubber_band,
                    preparing_layers,
                    preparing_label,
                )
            },
            move |bounds,
                  (selected_layers, rubber_band, preparing_layers, preparing_label),
                  window,
                  cx| {
                let Some(panel_entity) = panel.upgrade() else {
                    return;
                };
                let area_width: f32 = bounds.size.width.into();
                let mut bar_labels: Vec<(String, Pixels, Pixels, Pixels)> = Vec::new();
                let mut mute_washes: Vec<Bounds<Pixels>> = Vec::new();
                let playhead_x;
                {
                    let panel = panel_entity.read(cx);
                    let state = &panel.state;
                    let selected_keyframes = &panel.selected_keyframes;

                    let ppf = state.pixels_per_frame();
                    let scroll = state.scroll_offset();

                    window.paint_quad(fill(bounds, colors.background));
                    paint_beat_lines(state, bpm, bounds, window);

                    // Vertical culling, the counterpart of the horizontal culling
                    // the bars already do. The canvas is as tall as the whole
                    // stack, so its bounds say nothing about what is on screen; the
                    // content mask is the scroll container's clip rect, which is
                    // exactly the visible window and is re-read on every paint.
                    let clip = window.content_mask().bounds;
                    let visible_top: f32 = (clip.origin.y - bounds.origin.y).into();
                    let visible_bottom: f32 = visible_top + f32::from(clip.size.height);
                    for block in visible_blocks(&blocks, Some((visible_top, visible_bottom))) {
                        let Some(layer) = state.layer(block.id) else {
                            continue;
                        };
                        for (hit, range) in iter_layer_rows(state, layer, block.y) {
                            let y = bounds.origin.y + px(range.start);
                            match hit {
                                RowHit::LayerBar(_) => {
                                    let lane_border = Bounds::new(
                                        point(bounds.origin.x, y + px(LAYER_ROW_HEIGHT) - px(1.0)),
                                        size(bounds.size.width, px(1.0)),
                                    );
                                    window.paint_quad(fill(lane_border, colors.border));

                                    let bar_x = (layer.start_frame as f64 - scroll) * ppf;
                                    let bar_w = layer.duration() as f64 * ppf;

                                    if bar_x + bar_w >= 0.0 && bar_x < area_width as f64 {
                                        let x = bounds.origin.x + px(bar_x.max(0.0) as f32);
                                        let visible_w =
                                            if bar_x < 0.0 { bar_w + bar_x } else { bar_w };
                                        let w =
                                            px(visible_w.min(area_width as f64 - bar_x.max(0.0))
                                                as f32);

                                        let bar_color = layer_color(layer, &colors);
                                        let bar_bounds = Bounds::new(
                                            point(x, y + px(2.0)),
                                            size(w, px(LAYER_ROW_HEIGHT - 4.0)),
                                        );
                                        window.paint_quad(
                                            fill(bar_bounds, bar_color)
                                                .corner_radii(px(LAYER_BAR_CORNER_RADIUS)),
                                        );

                                        if selected_layers.contains(&layer.id) {
                                            window.paint_quad(
                                                outline(
                                                    bar_bounds,
                                                    colors.foreground,
                                                    BorderStyle::default(),
                                                )
                                                .corner_radii(px(LAYER_BAR_CORNER_RADIUS))
                                                .border_widths(px(2.0)),
                                            );
                                        }

                                        if bar_w > 40.0 {
                                            let bar_top = y + px(2.0);
                                            let bar_h = LAYER_ROW_HEIGHT - 4.0;
                                            let label = if preparing_layers.contains(&layer.id) {
                                                format!("{} · {preparing_label}", layer.name)
                                            } else {
                                                layer.name.clone()
                                            };
                                            bar_labels.push((
                                                label,
                                                x + px(LAYER_TEXT_PADDING),
                                                bar_top + px((bar_h - 11.0) / 2.0 - 1.0),
                                                px(bar_h),
                                            ));
                                        }
                                    }

                                    if layer.muted {
                                        mute_washes.push(Bounds::new(
                                            point(bounds.origin.x, y),
                                            size(bounds.size.width, px(LAYER_ROW_HEIGHT)),
                                        ));
                                    }
                                }
                                RowHit::PropertyGroup(..) => {
                                    let prop_border = Bounds::new(
                                        point(
                                            bounds.origin.x,
                                            y + px(PROPERTY_ROW_HEIGHT) - px(1.0),
                                        ),
                                        size(bounds.size.width, px(1.0)),
                                    );
                                    window.paint_quad(fill(
                                        prop_border,
                                        Hsla {
                                            alpha: 0.3,
                                            ..colors.border
                                        },
                                    ));
                                }
                                RowHit::Channel(_, row_id, component) => {
                                    let ch_border = Bounds::new(
                                        point(
                                            bounds.origin.x,
                                            y + px(PROPERTY_ROW_HEIGHT) - px(1.0),
                                        ),
                                        size(bounds.size.width, px(1.0)),
                                    );
                                    window.paint_quad(fill(
                                        ch_border,
                                        Hsla {
                                            alpha: 0.15,
                                            ..colors.border
                                        },
                                    ));

                                    for frame in
                                        keyframes::row_key_frames(layer, &row_id, component)
                                    {
                                        let kf_x = (keyframes::comp_frame_for_key(layer, frame)
                                            as f64
                                            - scroll)
                                            * ppf;
                                        if kf_x >= 0.0 && kf_x < area_width as f64 {
                                            let is_selected =
                                                selected_keyframes.contains(&KeyframeRef {
                                                    layer: layer.id,
                                                    row: row_id.clone(),
                                                    component,
                                                    frame,
                                                });
                                            paint_diamond(
                                                bounds.origin.x + px(kf_x as f32),
                                                y + px(PROPERTY_ROW_HEIGHT / 2.0),
                                                if is_selected {
                                                    colors.foreground
                                                } else {
                                                    colors.primary
                                                },
                                                window,
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }

                    playhead_x = (state.playhead() as f64 - scroll) * ppf;
                }
                for (label, x, y, max_h) in &bar_labels {
                    paint_bar_label(label, *x, *y, *max_h, &colors, window, cx);
                }
                for mute_bounds in mute_washes {
                    window.paint_quad(fill(
                        mute_bounds,
                        Hsla {
                            alpha: 0.5,
                            ..colors.background
                        },
                    ));
                }
                // The end of the composition, over the bars and labels but
                // under the playhead: the bars stay readable, the playhead
                // stays found.
                paint_out_of_range(&panel_entity.read(cx).state, bounds, &colors, window);

                // Playhead
                if playhead_x >= 0.0 && (playhead_x as f32) < area_width {
                    let ph_bounds = Bounds::new(
                        point(
                            bounds.origin.x + px(playhead_x as f32 - PLAYHEAD_WIDTH / 2.0),
                            bounds.origin.y,
                        ),
                        size(px(PLAYHEAD_WIDTH), bounds.size.height),
                    );
                    window.paint_quad(fill(ph_bounds, colors.primary));
                }

                if let Some((start, current)) = rubber_band {
                    let area_height: f32 = bounds.size.height.into();
                    let left = start.0.min(current.0).clamp(0.0, area_width);
                    let right = start.0.max(current.0).clamp(0.0, area_width);
                    let top = start.1.min(current.1).clamp(0.0, area_height);
                    let bottom = start.1.max(current.1).clamp(0.0, area_height);
                    let band_bounds = Bounds::new(
                        point(bounds.origin.x + px(left), bounds.origin.y + px(top)),
                        size(px(right - left), px(bottom - top)),
                    );
                    window.paint_quad(fill(
                        band_bounds,
                        Hsla {
                            alpha: 0.18,
                            ..colors.primary
                        },
                    ));
                    window.paint_quad(
                        outline(band_bounds, colors.primary, BorderStyle::default())
                            .border_widths(px(1.0)),
                    );
                }
                if let Some(cursor) = active_drag_cursor {
                    window.set_window_cursor_style(cursor);
                }
            },
        )
        .flex_grow_1()
        .h(px(content_height))
        .cursor(cursor)
    }

    /// Timeline adapter around the axis-agnostic curve editor widget.
    pub(super) fn build_curve_editor_shell(
        &self,
        theme_colors: &Colors,
        area_origin: crate::panels::shared::CapturedCell<(f32, f32)>,
        content_height: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let colors = *theme_colors;
        let content_height = content_height.max(LAYER_ROW_HEIGHT);
        let playhead_x = self.state.frame_to_x(self.state.playhead() as i64);
        let resolved = selected_timeline_curves(&self.state);
        let has_live_curves = !resolved.is_empty();
        let auto_value_bounds = curve_value_bounds(&resolved)
            .unwrap_or((-CURVE_DEGENERATE_MARGIN, CURVE_DEGENERATE_MARGIN));
        let drag_value_bounds = match &self.drag {
            TimelineDrag::GraphKeyframes { transform, .. }
            | TimelineDrag::GraphTangent { transform, .. }
            | TimelineDrag::GraphRubberBand { transform, .. } => {
                Some((transform.data_min.y, transform.data_max.y))
            }
            _ => None,
        };
        let value_bounds =
            drag_value_bounds.unwrap_or_else(|| self.curve_value_range.resolved(auto_value_bounds));
        let graph_size = self.graph_area_size.clone();
        let grid = curve_grid_canvas(
            self.state.pixels_per_frame(),
            self.state.scroll_offset(),
            self.state.frame_rate(),
            value_bounds,
            colors,
            self.show_curve_grid && has_live_curves,
        );
        let curve_canvas = if has_live_curves {
            let series = resolved
                .iter()
                .map(|item| {
                    let selected_frames = self
                        .selected_keyframes
                        .iter()
                        .filter(|selected| {
                            selected.layer == item.channel.layer
                                && selected.row == item.channel.row
                                && selected.component == item.channel.component
                        })
                        .map(|selected| selected.frame)
                        .collect();
                    CurveSeries {
                        curve: item.curve.clone(),
                        color: item.color,
                        frame_offset: item.frame_offset,
                        selected_frames: Arc::new(selected_frames),
                        integral: item.integral,
                    }
                })
                .collect();
            let transparent = Hsla {
                alpha: 0.0,
                ..colors.background
            };
            curve_editor_canvas_with_x_scale(
                self.state.scroll_offset(),
                self.state.pixels_per_frame(),
                value_bounds.0,
                value_bounds.1,
                series,
                transparent,
                colors.muted_foreground,
            )
            .into_any_element()
        } else {
            div().size_full().into_any_element()
        };

        let hit_curves = resolved.clone();
        let hover_curves = resolved.clone();
        let left_origin = area_origin.clone();
        let left_size = graph_size.clone();
        let hover_origin = area_origin.clone();
        let hover_size = graph_size.clone();
        let right_origin = area_origin.clone();
        let right_size = graph_size.clone();
        let last_right_click = self.last_right_click.clone();
        let graph_rubber_band = match &self.drag {
            TimelineDrag::GraphRubberBand {
                start,
                current,
                moved: true,
                ..
            } => Some((*start, *current)),
            _ => None,
        };
        let cursor = self.pointer_hint.cursor();
        let active_drag_cursor = drag_cursor(&self.drag);

        let host = div()
            .id("timeline-curve-editor-host")
            .relative()
            .flex_grow_1()
            .h(px(content_height))
            .overflow_hidden()
            .bg(colors.background)
            .child(div().absolute().inset_0().child(grid))
            .child(div().absolute().inset_0().child(curve_canvas))
            .child(
                canvas(
                    move |bounds, _window, _cx| {
                        area_origin.set((bounds.origin.x.into(), bounds.origin.y.into()));
                        graph_size.set((bounds.size.width.into(), bounds.size.height.into()));
                    },
                    move |bounds, (), window, _cx| {
                        let area_width: f32 = bounds.size.width.into();
                        if playhead_x >= 0.0 && playhead_x < area_width as f64 {
                            window.paint_quad(fill(
                                Bounds::new(
                                    point(
                                        bounds.origin.x
                                            + px(playhead_x as f32 - PLAYHEAD_WIDTH / 2.0),
                                        bounds.origin.y,
                                    ),
                                    size(px(PLAYHEAD_WIDTH), bounds.size.height),
                                ),
                                colors.primary,
                            ));
                        }
                        if let Some((start, current)) = graph_rubber_band {
                            let area_height: f32 = bounds.size.height.into();
                            let left = start.x.min(current.x).clamp(0.0, area_width as f64) as f32;
                            let right = start.x.max(current.x).clamp(0.0, area_width as f64) as f32;
                            let top = start.y.min(current.y).clamp(0.0, area_height as f64) as f32;
                            let bottom =
                                start.y.max(current.y).clamp(0.0, area_height as f64) as f32;
                            let band_bounds = Bounds::new(
                                point(bounds.origin.x + px(left), bounds.origin.y + px(top)),
                                size(px(right - left), px(bottom - top)),
                            );
                            window.paint_quad(fill(
                                band_bounds,
                                Hsla {
                                    alpha: 0.18,
                                    ..colors.primary
                                },
                            ));
                            window.paint_quad(
                                outline(band_bounds, colors.primary, BorderStyle::default())
                                    .border_widths(px(1.0)),
                            );
                        }
                        if let Some(cursor) = active_drag_cursor {
                            window.set_window_cursor_style(cursor);
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
            .cursor(cursor)
            .on_mouse_move(
                cx.listener(move |this, event: &MouseMoveEvent, _window, cx| {
                    let (origin_x, origin_y) = hover_origin.get();
                    let (width, height) = hover_size.get();
                    let pointer = CurvePoint::new(
                        f64::from(event.position.x) - origin_x as f64,
                        f64::from(event.position.y) - origin_y as f64,
                    );
                    let hint = graph_pointer_hint(graph_hit_at(
                        &hover_curves,
                        this.state.scroll_offset(),
                        this.state.pixels_per_frame(),
                        value_bounds,
                        (width, height),
                        pointer,
                    ));
                    this.update_pointer_hint(hint, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                    let (origin_x, origin_y) = left_origin.get();
                    let (width, height) = left_size.get();
                    let pointer = CurvePoint::new(
                        f64::from(event.position.x) - origin_x as f64,
                        f64::from(event.position.y) - origin_y as f64,
                    );
                    let hit = graph_hit_at(
                        &hit_curves,
                        this.state.scroll_offset(),
                        this.state.pixels_per_frame(),
                        value_bounds,
                        (width, height),
                        pointer,
                    );
                    if let Some(hit) = hit {
                        this.select_graph_hit(&hit_curves, hit, event.modifiers.shift, cx);
                        if let Some(transform) = graph_transform(
                            this.state.scroll_offset(),
                            this.state.pixels_per_frame(),
                            value_bounds,
                            (width, height),
                        ) {
                            this.begin_graph_drag(
                                &hit_curves,
                                hit,
                                pointer,
                                transform,
                                (origin_x, origin_y),
                            );
                        }
                    } else if event.click_count == 2 {
                        if let Some(curve) = hit_curves.first() {
                            let comp_frame = this.state.x_to_frame(pointer.x);
                            this.add_keyframe_at(
                                curve.channel.layer,
                                curve.channel.row.clone(),
                                curve.channel.component,
                                comp_frame,
                                cx,
                            );
                        }
                    } else if let Some(transform) = graph_transform(
                        this.state.scroll_offset(),
                        this.state.pixels_per_frame(),
                        value_bounds,
                        (width, height),
                    ) {
                        let initial_selection = this.selected_keyframes.clone();
                        if !event.modifiers.shift {
                            this.selected_keyframes.clear();
                        }
                        this.drag = TimelineDrag::GraphRubberBand {
                            curves: hit_curves.clone(),
                            transform,
                            graph_origin: (origin_x, origin_y),
                            start: pointer,
                            current: pointer,
                            initial_selection,
                            additive: event.modifiers.shift,
                            moved: false,
                        };
                        cx.notify();
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                    let (origin_x, origin_y) = right_origin.get();
                    let (width, height) = right_size.get();
                    let pointer = CurvePoint::new(
                        f64::from(event.position.x) - origin_x as f64,
                        f64::from(event.position.y) - origin_y as f64,
                    );
                    last_right_click.set((pointer.x as f32, pointer.y as f32));
                    if let Some(hit) = graph_hit_at(
                        &resolved,
                        this.state.scroll_offset(),
                        this.state.pixels_per_frame(),
                        value_bounds,
                        (width, height),
                        pointer,
                    ) {
                        this.select_graph_hit(&resolved, hit, false, cx);
                    }
                }),
            );

        if has_live_curves {
            host
        } else {
            host.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(colors.muted_foreground)
                    .child(SharedString::from(t!("timeline.graph.empty"))),
            )
        }
    }

    pub(super) fn build_layer_headers(
        &mut self,
        blocks: &[LayerBlock],
        total_height: f32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = cx.tokens().clone();
        // Every selected layer is highlighted, not just the primary one
        // (REQ-UI-013 multi-selection).
        let selection = layer_selection(cx);

        let comp_id = self.state.comp_id();

        let mut headers = div()
            .id("layer-headers")
            .w(px(HEADER_WIDTH))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(theme.colors.border)
            .bg(theme.colors.background);

        // Only the rows on screen are built. A composition's header column is a
        // div/button subtree and a `visible_property_rows` walk per layer, and
        // paying that for layers scrolled out of view is what made the panel
        // scale with the layer count rather than with the viewport
        // (`MED-UI-03`). The rows above and below are replaced by two spacers,
        // so the scroll extent and every row's position are unchanged.
        let visible = visible_blocks(blocks, self.visible_content_y());
        let lead = visible.first().map_or(0.0, |block| block.y);
        let trail = visible
            .last()
            .map_or(0.0, |block| total_height - (block.y + block.height));
        if lead > 0.0 {
            headers = headers.child(div().h(px(lead)).flex_shrink_0());
        }

        // Collect layer data to avoid borrow issues
        let layers: Vec<_> = visible
            .iter()
            .filter_map(|block| self.state.layer(block.id))
            .map(|l| (l.id, l.name.clone(), l.solo, l.muted, l.locked))
            .collect();
        let expanded_layers: Vec<_> = layers
            .iter()
            .map(|(id, ..)| self.state.is_layer_expanded(*id))
            .collect();
        // Precomputed like the expansion flags above: the answer comes from
        // the document sync ([`TimelinePanel::sync_offline_layers`]), so the
        // row build is a set lookup.
        let offline_layers: Vec<_> = layers
            .iter()
            .map(|(id, ..)| self.state.is_layer_offline(*id))
            .collect();
        let layer_rows: Vec<Vec<PropertyRow>> = layers
            .iter()
            .map(|(id, ..)| {
                self.state
                    .layer(*id)
                    .map(|layer| self.state.visible_property_rows(layer))
                    .unwrap_or_default()
            })
            .collect();

        for (i, (layer_id, name, solo, muted, locked)) in layers.iter().enumerate() {
            let is_selected = selection.contains(*layer_id);
            let bg = if is_selected {
                theme.colors.selected_surface()
            } else {
                theme.colors.background
            };
            let lid = *layer_id;
            let is_expanded = expanded_layers[i];

            let expand_arrow = if is_expanded {
                UiIcon::ChevronDown
            } else {
                UiIcon::ChevronRight
            };

            headers = headers.child(
                div()
                    .id(SharedString::from(format!("lh-{}", lid)))
                    .h(px(LAYER_ROW_HEIGHT))
                    .flex()
                    .items_center()
                    .px_1()
                    .gap_1()
                    .bg(bg)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _win, cx| {
                            let mode = LayerClickMode::from_modifiers(
                                ev.modifiers.shift,
                                ev.modifiers.platform,
                            );
                            this.select_layer_with_mode(lid, mode, cx);
                            // Header drag reorders the stack; committed on
                            // mouse-up. A modified click is building a
                            // selection, not moving a layer.
                            if !mode.is_additive()
                                && let Some(from_index) =
                                    this.state.layers().position(|l| l.id == lid)
                            {
                                this.drag = TimelineDrag::Reorder {
                                    layer: lid,
                                    from_index,
                                    changed: false,
                                };
                            }
                        }),
                    )
                    // Expand arrow
                    .child(
                        div()
                            .id(SharedString::from(format!("exp-{}", lid)))
                            .cursor_pointer()
                            .child(
                                Icon::new(expand_arrow)
                                    .size_3()
                                    .text_color(theme.colors.muted_foreground),
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _ev, _win, cx| {
                                    // Expanding a row is not selecting it (and
                                    // must not start a reorder drag).
                                    cx.stop_propagation();
                                    this.state.toggle_layer_expanded(lid);
                                    // Expansion decides which channel rows
                                    // exist, and so which inline scrubs do.
                                    this.sync_channel_scrubs(cx);
                                    cx.notify();
                                }),
                            ),
                    )
                    // Layer name. `min_w_0` allows the shrink that `truncate`
                    // needs, so a long name ellipsizes on one line instead of
                    // wrapping past the fixed row height and pushing the
                    // S/M/L toggles out of view.
                    .child(
                        div()
                            .flex_grow_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .text_color(theme.colors.foreground)
                            .child(SharedString::from(name.clone())),
                    )
                    // Offline mark: this layer references media that resolves
                    // to nothing, so it renders transparent. An icon rather
                    // than the MediaBin's word — the header column is a fixed
                    // width shared with the S/M/L toggles — with the same
                    // locale string as its tooltip.
                    .children(offline_layers[i].then(|| {
                        div()
                            .id(SharedString::from(format!("offline-{lid}")))
                            .flex_shrink_0()
                            .child(
                                Icon::new(UiIcon::TriangleAlert)
                                    .size_3()
                                    .text_color(theme.colors.danger),
                            )
                            .ravel_tooltip(t!("media_bin.offline"))
                    }))
                    // S/M/L toggle buttons. The glyphs are untranslated
                    // notation (`docs/specifications/ui/timeline.md`); the
                    // localized word for each one is its tooltip.
                    .child(
                        make_toggle(
                            format!("s-{lid}"),
                            "S",
                            *solo,
                            SharedString::from(t!("timeline.toggle.solo")),
                            &theme.colors,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _ev, _win, cx| {
                                // The flag toggle applies to the whole selection
                                // when this row is part of it, so the row's own
                                // click must not collapse the selection first.
                                cx.stop_propagation();
                                this.toggle_solo(lid, cx);
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        make_toggle(
                            format!("m-{lid}"),
                            "M",
                            *muted,
                            SharedString::from(t!("timeline.toggle.mute")),
                            &theme.colors,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _ev, _win, cx| {
                                // The flag toggle applies to the whole selection
                                // when this row is part of it, so the row's own
                                // click must not collapse the selection first.
                                cx.stop_propagation();
                                this.toggle_mute(lid, cx);
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        make_toggle(
                            format!("l-{lid}"),
                            "L",
                            *locked,
                            SharedString::from(t!("timeline.toggle.lock")),
                            &theme.colors,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _ev, _win, cx| {
                                // The flag toggle applies to the whole selection
                                // when this row is part of it, so the row's own
                                // click must not collapse the selection first.
                                cx.stop_propagation();
                                this.toggle_lock(lid, cx);
                                cx.notify();
                            }),
                        ),
                    ),
            );

            // Property expansion sub-rows
            if is_expanded {
                for (j, row) in layer_rows[i].iter().enumerate() {
                    let is_prop_expanded = self.state.is_property_expanded(lid, &row.id);
                    let arrow = if is_prop_expanded {
                        UiIcon::ChevronDown
                    } else {
                        UiIcon::ChevronRight
                    };
                    // Shell group labels come from the locale; network rows
                    // carry a data-derived label ("node · key", or the bare
                    // key for the In node's custom parameters).
                    let label: SharedString = match &row.id {
                        PropertyRowId::Shell(group) => shell_group_label(*group),
                        PropertyRowId::Network { .. } => {
                            SharedString::from(row.label.clone().unwrap_or_default())
                        }
                    };
                    let row_id = row.id.clone();
                    let keyed = self.row_keyed_at_playhead(lid, &row.id);
                    let (diamond_icon, diamond_color) = if keyed {
                        (RavelIcon::DiamondFilled, theme.colors.primary)
                    } else {
                        (
                            RavelIcon::Diamond,
                            Hsla {
                                alpha: 0.5,
                                ..theme.colors.muted_foreground
                            },
                        )
                    };
                    let prev_row = row.id.clone();
                    let toggle_row = row.id.clone();
                    let next_row = row.id.clone();

                    headers = headers.child(
                        div()
                            .id(SharedString::from(format!("prop-{lid}-{j}")))
                            .h(px(PROPERTY_ROW_HEIGHT))
                            .flex()
                            .items_center()
                            .pl(px(20.0))
                            .bg(theme.colors.background)
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _ev, _win, cx| {
                                    this.state.toggle_property_expanded(lid, row_id.clone());
                                    this.sync_channel_scrubs(cx);
                                    cx.notify();
                                }),
                            )
                            .child(
                                div().mr_1().child(
                                    Icon::new(arrow)
                                        .size_3()
                                        .text_color(theme.colors.muted_foreground),
                                ),
                            )
                            // Keyframe navigator: ◀ jump back, ◆ toggle at
                            // the playhead, ▶ jump forward. The buttons stop
                            // propagation so the row's expand toggle stays
                            // untouched.
                            .child(
                                nav_button(
                                    format!("kf-prev-{lid}-{j}"),
                                    Icon::new(UiIcon::ChevronLeft)
                                        .size_3()
                                        .text_color(theme.colors.muted_foreground),
                                    SharedString::from(t!("timeline.navigator.prev")),
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _ev, _win, cx| {
                                        cx.stop_propagation();
                                        this.jump_to_prev_keyframe(lid, &prev_row, cx);
                                    }),
                                ),
                            )
                            .child(
                                nav_button(
                                    format!("kf-toggle-{lid}-{j}"),
                                    Icon::new(diamond_icon).size_3().text_color(diamond_color),
                                    SharedString::from(t!("timeline.navigator.toggle")),
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _ev, _win, cx| {
                                        cx.stop_propagation();
                                        this.toggle_row_keyframe(lid, &toggle_row, cx);
                                    }),
                                ),
                            )
                            .child(
                                nav_button(
                                    format!("kf-next-{lid}-{j}"),
                                    Icon::new(UiIcon::ChevronRight)
                                        .size_3()
                                        .text_color(theme.colors.muted_foreground),
                                    SharedString::from(t!("timeline.navigator.next")),
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _ev, _win, cx| {
                                        cx.stop_propagation();
                                        this.jump_to_next_keyframe(lid, &next_row, cx);
                                    }),
                                ),
                            )
                            // A network row's label is data-derived
                            // ("node · key") and can outrun the header width;
                            // ellipsize it rather than wrap past the row.
                            .child(
                                div()
                                    .ml_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(theme.colors.muted_foreground)
                                    .child(label),
                            ),
                    );

                    if is_prop_expanded {
                        for (ci, ch_name) in row.channel_names.iter().enumerate() {
                            let channel = TimelineChannelRef {
                                layer: lid,
                                row: row.id.clone(),
                                component: ci,
                            };
                            let is_selected = self.state.is_channel_selected(&channel);
                            // Built by `sync_channel_scrubs` before this pass;
                            // a channel with no editable value has none.
                            let scrub = comp_id
                                .and_then(|comp_id| self.scrubs.get(&(comp_id, channel.clone())))
                                .map(|scrub| scrub.state.clone());
                            let select = channel.clone();
                            headers = headers.child(
                                div()
                                    .id(SharedString::from(format!("ch-{lid}-{j}-{ci}")))
                                    .h(px(PROPERTY_ROW_HEIGHT))
                                    .flex()
                                    .items_center()
                                    .pl(px(36.0))
                                    .pr_1()
                                    .gap_1()
                                    .bg(if is_selected {
                                        theme.colors.selected_surface()
                                    } else {
                                        theme.colors.background
                                    })
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, ev: &MouseDownEvent, _win, cx| {
                                            this.state
                                                .select_channel(select.clone(), ev.modifiers.shift);
                                            cx.notify();
                                        }),
                                    )
                                    .child(
                                        div()
                                            .flex_grow_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_xs()
                                            .text_color(Hsla {
                                                alpha: 0.6,
                                                ..theme.colors.muted_foreground
                                            })
                                            .child(SharedString::from(channel_name_label(ch_name))),
                                    )
                                    .children(scrub.map(|state| {
                                        // Pressing the value starts a scrub, it
                                        // does not pick the row for the graph
                                        // view: the wrapper swallows the press
                                        // on its way up to the row (the scrub's
                                        // own handler already ran).
                                        div()
                                            .id(SharedString::from(format!("chv-{lid}-{j}-{ci}")))
                                            .flex_shrink_0()
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _ev, _win, cx| {
                                                    cx.stop_propagation();
                                                    // A press means nothing is
                                                    // in flight: the frame the
                                                    // last gesture captured is
                                                    // stale even if no sync
                                                    // ran in between.
                                                    this.active_scrub = None;
                                                }),
                                            )
                                            .child(ScrubInput::new(&state))
                                    })),
                            );
                        }
                    }
                }
            }
        }

        if trail > 0.0 {
            headers = headers.child(div().h(px(trail)).flex_shrink_0());
        }
        headers
    }

    pub(super) fn render_timeline(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.tokens().clone();
        // Composition 0 (REQ-UI-013): there is no ruler, no stack and no
        // transport range to draw, so the panel says so instead of showing
        // an empty timeline that looks broken.
        if self.state.comp_id().is_none() {
            return div()
                .id("timeline-root")
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .border_t_1()
                .border_color(theme.colors.border)
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .track_focus(&self.focus_handle)
                .key_context(KEY_CONTEXT)
                .child(SharedString::from(t!("timeline.empty.no_composition")))
                .into_any_element();
        }
        // Compute the vertical layer layout once per render and share it with
        // both the header column and the layer/curve canvas (`MED-UI-09`).
        let blocks: Arc<[LayerBlock]> = layer_blocks(&self.state).into();
        let content_height = blocks.last().map_or(0.0, |block| block.y + block.height);
        let is_playing = cx
            .try_global::<crate::playback::PlaybackControllerHandle>()
            .and_then(|handle| handle.0.upgrade())
            .is_some_and(|controller| controller.read(cx).transport().is_playing());
        let transport_toolbar = self.build_transport_toolbar(is_playing, cx);
        let bpm = bpm_grid(cx);
        let ruler = self.build_ruler(&theme.colors, bpm, loop_range(cx), cache_band(cx));
        let view_mode = self.state.view_mode();
        let right_pane = match view_mode {
            TimelineViewMode::Bars => self
                .build_layer_area(
                    &theme.colors,
                    bpm,
                    self.area_origin.clone(),
                    Arc::clone(&blocks),
                    content_height,
                    cx,
                )
                .into_any_element(),
            TimelineViewMode::Graph => self
                .build_curve_editor_shell(
                    &theme.colors,
                    self.area_origin.clone(),
                    content_height,
                    cx,
                )
                .into_any_element(),
        };
        let layer_headers = self.build_layer_headers(&blocks, content_height, cx);
        let entity = cx.entity().clone();
        let last_right_click = self.last_right_click.clone();
        let menu_area_origin = self.area_origin.clone();
        let drop_highlight = theme.colors.drop_target;

        let root = div()
            .id("timeline-root")
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .border_t_1()
            .border_color(theme.colors.border)
            .track_focus(&self.focus_handle)
            .key_context(KEY_CONTEXT);
        // The reveal chords, from the same table that defines their handlers.
        Self::with_reveal_actions(root, cx)
            .on_action(cx.listener(Self::on_delete))
            .on_action(cx.listener(Self::on_duplicate))
            .on_action(cx.listener(Self::on_split_layer))
            .on_action(cx.listener(Self::on_align_layer_start))
            .on_action(cx.listener(Self::on_align_layer_end))
            .on_action(cx.listener(Self::on_go_to_layer_in))
            .on_action(cx.listener(Self::on_go_to_layer_out))
            .on_action(cx.listener(Self::on_keyframe_bezier))
            .on_action(cx.listener(Self::on_keyframe_linear))
            .on_action(cx.listener(Self::on_keyframe_step))
            .on_action(cx.listener(|this, _: &Escape, _window, cx| {
                if this.timecode_input.is_some() {
                    this.cancel_timecode_edit(cx);
                } else if this.bpm_input.is_some() {
                    this.cancel_bpm_edit(cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _window, cx| {
                if matches!(this.drag, TimelineDrag::None) {
                    if this.state.view_mode() == TimelineViewMode::Bars {
                        let x: f32 = event.position.x.into();
                        let y: f32 = event.position.y.into();
                        let (origin_x, origin_y) = this.area_origin.get();
                        let hint = if x >= origin_x && y >= origin_y {
                            this.pointer_hint_at((x - origin_x) as f64, y - origin_y)
                        } else {
                            PointerHint::Arrow
                        };
                        this.update_pointer_hint(hint, cx);
                    }
                    return;
                }
                if event.pressed_button != Some(MouseButton::Left) {
                    this.cancel_drag(cx);
                    return;
                }
                let x: f32 = event.position.x.into();
                let y: f32 = event.position.y.into();
                this.drag_moved(x, y, event.modifiers.shift, event.modifiers.alt, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _event: &MouseUpEvent, _window, cx| {
                    this.drag_ended(cx);
                }),
            )
            .on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, window, cx| {
                let delta = event.delta.pixel_delta(px(20.0));
                if event.modifiers.platform || event.modifiers.control {
                    let dy: f32 = delta.y.into();
                    let factor = if dy > 0.0 { 1.2 } else { 1.0 / 1.2 };
                    if event.modifiers.shift {
                        // Cmd/Ctrl + Shift + wheel zooms the value axis. It
                        // lives inside the time-zoom branch so the plain wheel
                        // (horizontal scroll) keeps every event it had, and a
                        // graph zoom shrinks the span where a time zoom grows
                        // pixels-per-frame — hence the reciprocal.
                        this.zoom_curve_values(1.0 / factor, event.position.y.into(), cx);
                    } else {
                        this.zoom_time_at(event.position.x.into(), factor);
                        this.sync_zoom_slider(window, cx);
                    }
                } else {
                    let dx: f32 = delta.x.into();
                    let frame_delta = dx as f64 / this.state.pixels_per_frame();
                    let new_offset = this.state.scroll_offset() - frame_delta;
                    this.state.set_scroll_offset(new_offset);
                }
                cx.notify();
            }))
            .child(transport_toolbar)
            .child(
                div()
                    .id("ruler-row")
                    .flex()
                    .flex_row()
                    .h(px(RULER_HEIGHT))
                    .child(
                        div()
                            .w(px(HEADER_WIDTH))
                            .h(px(RULER_HEIGHT))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_end()
                            .px_1()
                            .bg(theme.colors.tab_bar())
                            .border_r_1()
                            .border_color(theme.colors.border)
                            .child(
                                Button::new("timeline-bar-view")
                                    .compact()
                                    .ghost()
                                    .selected(view_mode == TimelineViewMode::Bars)
                                    .icon(Icon::new(RavelIcon::TimelineBars))
                                    .tooltip(t!("timeline.toggle.bar_view"))
                                    .on_click(cx.listener(|this, _event, _window, cx| {
                                        this.state.set_view_mode(TimelineViewMode::Bars);
                                        this.pointer_hint = PointerHint::Lane;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("timeline-graph-view")
                                    .compact()
                                    .ghost()
                                    .selected(view_mode == TimelineViewMode::Graph)
                                    .icon(Icon::new(RavelIcon::CurveEditor))
                                    .tooltip(t!("timeline.toggle.graph_view"))
                                    .on_click(cx.listener(|this, _event, _window, cx| {
                                        this.state.set_view_mode(TimelineViewMode::Graph);
                                        this.pointer_hint = PointerHint::Lane;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                make_toggle(
                                    "follow-playhead".to_string(),
                                    "F",
                                    self.state.follow_playhead(),
                                    SharedString::from(t!("timeline.toggle.follow_playhead")),
                                    &theme.colors,
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _ev, _win, cx| {
                                        this.state.toggle_follow_playhead();
                                        cx.notify();
                                    }),
                                ),
                            ),
                    )
                    .child(
                        // The scrub mousedown lives on the ruler area only;
                        // on the whole row it would also fire for
                        // header-corner clicks (timecode, follow toggle) and
                        // yank the playhead to the first visible frame. The
                        // started drag then tracks on `timeline-root`, so
                        // the pointer may leave the ruler mid-scrub.
                        div()
                            .id("ruler-scrub")
                            .flex_grow_1()
                            .h_full()
                            .child(ruler)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, event: &MouseDownEvent, _window, cx| {
                                    // Shift snaps on the press too, so a
                                    // shift-click lands where a shift-drag
                                    // released at the same pixel would.
                                    let frame = this.scrub_target_frame(
                                        event.position.x.into(),
                                        event.modifiers.shift,
                                    );
                                    // Alt draws the loop range instead of
                                    // moving the playhead: the ruler already
                                    // owns "which frame", and the range is
                                    // the other thing it says.
                                    if event.modifiers.alt {
                                        let before = loop_range(cx);
                                        this.apply_loop_range(
                                            Some(LoopRange::new(frame, frame)),
                                            cx,
                                        );
                                        this.drag = TimelineDrag::LoopRange {
                                            anchor: frame,
                                            before,
                                            moved: false,
                                        };
                                        return;
                                    }
                                    this.scrub_playhead(frame, cx);
                                    this.drag = TimelineDrag::Scrub;
                                }),
                            ),
                    ),
            )
            .child(
                div()
                    .id("layer-scroll-area")
                    .flex_grow_1()
                    .overflow_y_scroll()
                    .track_scroll(&self.layer_scroll)
                    // A MediaBin asset dropped on the stack becomes a layer
                    // starting at the frame under the pointer (unit 10).
                    .drag_over::<DraggedAsset>(move |style, _drag, _window, _cx| {
                        style.bg(drop_highlight)
                    })
                    .on_drop(cx.listener(|this, drag: &DraggedAsset, window, cx| {
                        this.drop_media_assets(drag, window.mouse_position(), cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .h_full()
                            .min_h(px(content_height))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener({
                                    let area_origin = menu_area_origin;
                                    move |this, event: &MouseDownEvent, _window, cx| {
                                        if this.state.view_mode() == TimelineViewMode::Graph {
                                            return;
                                        }
                                        let click_x: f32 = event.position.x.into();
                                        let click_y: f32 = event.position.y.into();
                                        let (origin_x, origin_y) = area_origin.get();
                                        let local = (click_x - origin_x, click_y - origin_y);
                                        this.last_right_click.set(local);
                                        let layer = if local.0 < 0.0 {
                                            this.layer_at_content_y(local.1)
                                        } else {
                                            this.bar_hit(local.0 as f64, local.1)
                                                .map(|(layer, _)| layer)
                                        };
                                        if let Some(layer) = layer {
                                            this.selected_keyframes.clear();
                                            this.select_layer_for_menu(layer, cx);
                                        }
                                    }
                                }),
                            )
                            .context_menu({
                                let entity = entity.clone();
                                move |menu, window, cx| {
                                    let (content_x, content_y) = last_right_click.get();
                                    let (row_hit, layer_hit) = {
                                        let panel = entity.read(cx);
                                        let row_hit = (view_mode == TimelineViewMode::Bars)
                                            .then(|| {
                                                super::rows::row_at_content_y_in(
                                                    &panel.state,
                                                    content_y,
                                                )
                                            })
                                            .flatten();
                                        let layer_hit = if view_mode == TimelineViewMode::Graph {
                                            None
                                        } else if content_x < 0.0 {
                                            match &row_hit {
                                                Some(RowHit::LayerBar(layer)) => Some(*layer),
                                                _ => None,
                                            }
                                        } else {
                                            TimelineGpuiPanel::bar_hit_in(
                                                &panel.state,
                                                content_x as f64,
                                                content_y,
                                            )
                                            .map(|(layer, _)| layer)
                                        };
                                        (row_hit, layer_hit)
                                    };
                                    let mut menu = menu;

                                    if let Some(layer_id) = layer_hit {
                                        let layer_flags = entity
                                            .read(cx)
                                            .state
                                            .layer(layer_id)
                                            .map(|l| (l.solo, l.muted, l.locked));
                                        if let Some((solo, muted, locked)) = layer_flags {
                                            let duplicate_entity = entity.clone();
                                            menu = menu.item(
                                                PopupMenuItem::new(t!(
                                                    "timeline.menu.duplicate_layer"
                                                ))
                                                .on_click(move |_, _window, cx| {
                                                    duplicate_entity.update(cx, |this, cx| {
                                                        this.duplicate_layers_from_row(
                                                            layer_id, cx,
                                                        );
                                                    });
                                                }),
                                            );

                                            let delete_entity = entity.clone();
                                            // Delete takes the whole selection
                                            // when this row is part of it, so it
                                            // is only unavailable when every
                                            // target is locked.
                                            let all_locked = {
                                                let panel = entity.read(cx);
                                                panel.operation_targets(layer_id, cx).iter().all(
                                                    |target| {
                                                        panel
                                                            .state
                                                            .layer(*target)
                                                            .is_none_or(|layer| layer.locked)
                                                    },
                                                )
                                            };
                                            menu = menu.item(
                                                PopupMenuItem::new(t!(
                                                    "timeline.menu.delete_layer"
                                                ))
                                                .disabled(all_locked)
                                                .on_click(move |_, _window, cx| {
                                                    delete_entity.update(cx, |this, cx| {
                                                        this.delete_layer(layer_id, cx);
                                                    });
                                                }),
                                            );

                                            let solo_entity = entity.clone();
                                            let mute_entity = entity.clone();
                                            let lock_entity = entity.clone();
                                            menu = menu
                                                .separator()
                                                .item(
                                                    PopupMenuItem::new(t!("timeline.menu.solo"))
                                                        .checked(solo)
                                                        .on_click(move |_, _window, cx| {
                                                            solo_entity.update(cx, |this, cx| {
                                                                this.toggle_solo(layer_id, cx);
                                                            });
                                                        }),
                                                )
                                                .item(
                                                    PopupMenuItem::new(t!("timeline.menu.mute"))
                                                        .checked(muted)
                                                        .on_click(move |_, _window, cx| {
                                                            mute_entity.update(cx, |this, cx| {
                                                                this.toggle_mute(layer_id, cx);
                                                            });
                                                        }),
                                                )
                                                .item(
                                                    PopupMenuItem::new(t!("timeline.menu.lock"))
                                                        .checked(locked)
                                                        .on_click(move |_, _window, cx| {
                                                            lock_entity.update(cx, |this, cx| {
                                                                this.toggle_lock(layer_id, cx);
                                                            });
                                                        }),
                                                );
                                        }
                                    } else if let Some(RowHit::Channel(layer, row, component)) =
                                        row_hit
                                    {
                                        let (hit_frame, comp_frame) = {
                                            let panel = entity.read(cx);
                                            (
                                                TimelineGpuiPanel::keyframe_at_content_x_in(
                                                    &panel.state,
                                                    layer,
                                                    &row,
                                                    component,
                                                    content_x as f64,
                                                ),
                                                panel.state.x_to_frame(content_x as f64),
                                            )
                                        };
                                        if let Some(frame) = hit_frame {
                                            let clicked = KeyframeRef {
                                                layer,
                                                row,
                                                component,
                                                frame,
                                            };
                                            let delete_entity = entity.clone();
                                            let delete_selection = entity
                                                .read(cx)
                                                .selected_keyframes
                                                .contains(&clicked);
                                            menu = menu.item(
                                                PopupMenuItem::new(t!(
                                                    "timeline.menu.delete_keyframe"
                                                ))
                                                .on_click(move |_, _window, cx| {
                                                    delete_entity.update(cx, |this, cx| {
                                                        if delete_selection {
                                                            this.delete_selected_keyframes(cx);
                                                        } else {
                                                            this.delete_keyframe_from_menu(
                                                                clicked.clone(),
                                                                cx,
                                                            );
                                                        }
                                                    });
                                                }),
                                            );
                                        } else {
                                            let add_entity = entity.clone();
                                            menu = menu.item(
                                                PopupMenuItem::new(t!(
                                                    "timeline.menu.add_keyframe"
                                                ))
                                                .on_click(move |_, _window, cx| {
                                                    add_entity.update(cx, |this, cx| {
                                                        this.add_keyframe_at(
                                                            layer,
                                                            row.clone(),
                                                            component,
                                                            comp_frame,
                                                            cx,
                                                        );
                                                    });
                                                }),
                                            );
                                        }
                                    }

                                    if view_mode == TimelineViewMode::Graph {
                                        let live_selection =
                                            entity.read(cx).selected_keyframes.clone();
                                        let live_interpolation =
                                            entity.read(cx).selected_interpolation();
                                        if !live_selection.is_empty() {
                                            menu = menu.item(
                                                PopupMenuItem::new(t!(
                                                    "timeline.menu.delete_selected_keyframes"
                                                ))
                                                .on_click(|_, window, cx| {
                                                    window
                                                        .dispatch_action(Box::new(EditDelete), cx);
                                                }),
                                            );
                                        }
                                        // A step key has no interpolation to
                                        // choose, so the submenu is absent
                                        // rather than present and inert.
                                        if entity.read(cx).can_edit_selected_interpolation() {
                                            menu = menu.submenu(
                                                t!("timeline.menu.interpolation"),
                                                window,
                                                cx,
                                                move |sub, _window, _cx| {
                                                    sub.item(
                                                        PopupMenuItem::new(t!(
                                                            "timeline.interpolation.bezier"
                                                        ))
                                                        .checked(
                                                            live_interpolation
                                                                == Some(Interpolation::Bezier),
                                                        )
                                                        .on_click(|_, window, cx| {
                                                            window.dispatch_action(
                                                                Box::new(
                                                                    KeyframeInterpolationBezier,
                                                                ),
                                                                cx,
                                                            );
                                                        }),
                                                    )
                                                    .item(
                                                        PopupMenuItem::new(t!(
                                                            "timeline.interpolation.linear"
                                                        ))
                                                        .checked(
                                                            live_interpolation
                                                                == Some(Interpolation::Linear),
                                                        )
                                                        .on_click(|_, window, cx| {
                                                            window.dispatch_action(
                                                                Box::new(
                                                                    KeyframeInterpolationLinear,
                                                                ),
                                                                cx,
                                                            );
                                                        }),
                                                    )
                                                    .item(
                                                        PopupMenuItem::new(t!(
                                                            "timeline.interpolation.step"
                                                        ))
                                                        .checked(
                                                            live_interpolation
                                                                == Some(Interpolation::Step),
                                                        )
                                                        .on_click(|_, window, cx| {
                                                            window.dispatch_action(
                                                                Box::new(KeyframeInterpolationStep),
                                                                cx,
                                                            );
                                                        }),
                                                    )
                                                },
                                            );
                                        }

                                        let (first_channel, comp_frame, no_channels) = {
                                            let panel = entity.read(cx);
                                            let channels = panel.state.selected_channels();
                                            (
                                                channels.first().cloned(),
                                                panel.state.x_to_frame(content_x as f64),
                                                channels.is_empty(),
                                            )
                                        };
                                        if let Some(channel) = first_channel {
                                            let add_entity = entity.clone();
                                            menu = menu.item(
                                                PopupMenuItem::new(t!(
                                                    "timeline.menu.add_keyframe"
                                                ))
                                                .on_click(move |_, _window, cx| {
                                                    add_entity.update(cx, |this, cx| {
                                                        this.add_keyframe_at(
                                                            channel.layer,
                                                            channel.row.clone(),
                                                            channel.component,
                                                            comp_frame,
                                                            cx,
                                                        );
                                                    });
                                                }),
                                            );
                                        }

                                        let select_entity = entity.clone();
                                        let fit_entity = entity.clone();
                                        let grid_entity = entity.clone();
                                        let grid_visible = entity.read(cx).show_curve_grid;
                                        menu = menu
                                            .item(
                                                PopupMenuItem::new(t!(
                                                    "timeline.menu.select_all_keyframes"
                                                ))
                                                .disabled(no_channels)
                                                .on_click(move |_, _window, cx| {
                                                    select_entity.update(cx, |this, cx| {
                                                        this.select_all_displayed_keyframes(cx);
                                                    });
                                                }),
                                            )
                                            .separator()
                                            .item(
                                                PopupMenuItem::new(t!("timeline.graph.fit_values"))
                                                    .on_click(move |_, _window, cx| {
                                                        fit_entity.update(cx, |this, cx| {
                                                            this.fit_curve_values(cx);
                                                        });
                                                    }),
                                            )
                                            .item(
                                                PopupMenuItem::new(t!("timeline.graph.grid"))
                                                    .checked(grid_visible)
                                                    .on_click(move |_, _window, cx| {
                                                        grid_entity.update(cx, |this, cx| {
                                                            this.toggle_curve_grid(cx);
                                                        });
                                                    }),
                                            );
                                    }

                                    let add_layer_entity = entity.clone();
                                    menu.separator().submenu(
                                        t!("timeline.menu.add_layer"),
                                        window,
                                        cx,
                                        move |sub, _window, _cx| {
                                            [
                                                CommandId::LayerAddSolid,
                                                CommandId::LayerAddShape,
                                                CommandId::LayerAddVideo,
                                                CommandId::LayerAddAudio,
                                                CommandId::LayerAddNull,
                                                CommandId::LayerAddAdjustment,
                                            ]
                                            .into_iter()
                                            .filter_map(|command| {
                                                command
                                                    .layer_template_key()
                                                    .map(|template_key| (command, template_key))
                                            })
                                            .fold(
                                                sub,
                                                |sub, (command, template_key)| {
                                                    let entity = add_layer_entity.clone();
                                                    sub.item(
                                                        PopupMenuItem::new(t!(command.label_key()))
                                                            .on_click(move |_, _window, cx| {
                                                                entity.update(cx, |this, cx| {
                                                                    this.add_layer_from_template(
                                                                        template_key,
                                                                        cx,
                                                                    );
                                                                });
                                                            }),
                                                    )
                                                },
                                            )
                                        },
                                    )
                                }
                            })
                            .child(layer_headers.min_h(px(content_height)))
                            .child(
                                div()
                                    .id("layer-area-click")
                                    .flex_grow_1()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener({
                                            let area_origin = self.area_origin.clone();
                                            move |this, event: &MouseDownEvent, _win, cx| {
                                                if this.state.view_mode() == TimelineViewMode::Graph
                                                {
                                                    return;
                                                }
                                                let click_x: f32 = event.position.x.into();
                                                let click_y: f32 = event.position.y.into();
                                                let (origin_x, origin_y) = area_origin.get();
                                                let content_x = (click_x - origin_x) as f64;
                                                let content_y = click_y - origin_y;
                                                match this.row_at_content_y(content_y) {
                                                    Some(RowHit::LayerBar(lid)) => {
                                                        // Bar clicks leave
                                                        // keyframe editing: drop
                                                        // the selection so Delete
                                                        // keeps targeting layers.
                                                        this.selected_keyframes.clear();
                                                        let mode = LayerClickMode::from_modifiers(
                                                            event.modifiers.shift,
                                                            event.modifiers.platform,
                                                        );
                                                        this.press_layer_bar(
                                                            lid, mode, content_x, content_y,
                                                            click_x, cx,
                                                        );
                                                    }
                                                    Some(RowHit::PropertyGroup(lid, row)) => {
                                                        this.state
                                                            .toggle_property_expanded(lid, row);
                                                        this.sync_channel_scrubs(cx);
                                                        cx.notify();
                                                    }
                                                    Some(RowHit::Channel(lid, row, component)) => {
                                                        this.channel_row_mouse_down(
                                                            lid,
                                                            row,
                                                            component,
                                                            content_x,
                                                            event.click_count,
                                                            click_x,
                                                            click_y,
                                                            event.modifiers.shift,
                                                            cx,
                                                        );
                                                    }
                                                    None => this.deselect_layer(cx),
                                                }
                                            }
                                        }),
                                    )
                                    .child(right_pane),
                            ),
                    ),
            )
            .into_any_element()
    }
}

pub(super) fn graph_hit_at(
    curves: &[TimelineCurveData],
    scroll: f64,
    pixels_per_frame: f64,
    value_bounds: (f64, f64),
    size: (f32, f32),
    pointer: CurvePoint,
) -> Option<CurveHit> {
    if curves.is_empty() || size.0 <= 0.0 || size.1 <= 0.0 || pixels_per_frame <= 0.0 {
        return None;
    }
    let transform = graph_transform(scroll, pixels_per_frame, value_bounds, size)?;
    let sources: Vec<_> = curves
        .iter()
        .map(|curve| CurveSource {
            curve: &curve.curve,
            frame_offset: curve.frame_offset,
        })
        .collect();
    hit_test_with_offsets(&sources, transform, pointer, CURVE_HIT_RADIUS)
}

pub(super) fn graph_transform(
    scroll: f64,
    pixels_per_frame: f64,
    value_bounds: (f64, f64),
    size: (f32, f32),
) -> Option<CurveTransform> {
    if size.0 <= 0.0 || size.1 <= 0.0 || pixels_per_frame <= 0.0 {
        return None;
    }
    Some(CurveTransform::new(
        CurvePoint::new(scroll, value_bounds.0),
        CurvePoint::new(scroll + size.0 as f64 / pixels_per_frame, value_bounds.1),
        CurvePoint::new(size.0 as f64, size.1 as f64),
    ))
}

pub(super) fn curve_grid_canvas(
    ppf: f64,
    scroll: f64,
    frame_rate: ravel_core::types::FrameRate,
    value_bounds: (f64, f64),
    colors: Colors,
    visible: bool,
) -> impl IntoElement {
    canvas(
        |_bounds, _window, _cx| (),
        move |bounds, (), window, cx| {
            if !visible {
                return;
            }
            let width: f32 = bounds.size.width.into();
            let height: f32 = bounds.size.height.into();
            if width <= 0.0 || height <= 0.0 {
                return;
            }

            let (minor_frames, major_frames) = tick_intervals(ppf, frame_rate);
            if minor_frames > 0 && major_frames > 0 {
                let first = scroll.floor().max(0.0) as u64;
                let last = first.saturating_add((width as f64 / ppf).ceil() as u64 + 1);
                let start = (first / minor_frames) * minor_frames;
                for frame in (start..=last).step_by(minor_frames as usize) {
                    let x = (frame as f64 - scroll) * ppf;
                    if x < 0.0 || x > width as f64 {
                        continue;
                    }
                    let major = frame % major_frames == 0;
                    window.paint_quad(fill(
                        Bounds::new(
                            point(bounds.origin.x + px(x as f32), bounds.origin.y),
                            size(px(1.0), bounds.size.height),
                        ),
                        Hsla {
                            alpha: if major { 0.18 } else { 0.07 },
                            ..colors.foreground
                        },
                    ));
                }
            }

            for value in value_grid_values(value_bounds.0, value_bounds.1, height as f64) {
                let normalized = (value_bounds.1 - value) / (value_bounds.1 - value_bounds.0);
                let y = bounds.origin.y + px((normalized * height as f64) as f32);
                let is_zero = value.abs() < f64::EPSILON;
                window.paint_quad(fill(
                    Bounds::new(point(bounds.origin.x, y), size(bounds.size.width, px(1.0))),
                    Hsla {
                        alpha: if is_zero { 0.32 } else { 0.12 },
                        ..colors.foreground
                    },
                ));

                let label = SharedString::from(format_value_label(value));
                let label_len = label.len();
                let label_width = px(48.0);
                let label_height = px(14.0);
                let label_y = (y - px(7.0)).max(bounds.origin.y);
                window.paint_quad(fill(
                    Bounds::new(
                        point(bounds.origin.x + px(2.0), label_y),
                        size(label_width, label_height),
                    ),
                    Hsla {
                        alpha: 0.82,
                        ..colors.background
                    },
                ));
                let shaped = window.text_system().shape_line(
                    label,
                    px(10.0),
                    &[TextRun {
                        len: label_len,
                        // Value-grid readout: monospaced for the same reason
                        // as the ruler labels.
                        font: crate::fonts::mono_font(cx),
                        color: colors.muted_foreground,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                        letter_spacing: None,
                    }],
                    Some(label_width),
                );
                let _ = shaped.paint(
                    point(bounds.origin.x + px(5.0), label_y),
                    label_height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }
        },
    )
    .size_full()
}

pub(super) fn selected_timeline_curves(state: &TimelinePanel) -> Vec<TimelineCurveData> {
    let mut series = Vec::new();
    for selected in state.selected_channels() {
        let Some(layer) = state.layer(selected.layer) else {
            continue;
        };
        let Some(curve) = keyframes::row_display_curve(layer, &selected.row, selected.component)
        else {
            continue;
        };
        let color = timeline_colors::ramp(series.len());
        series.push(TimelineCurveData {
            channel: selected.clone(),
            curve: Arc::new(curve),
            frame_offset: layer
                .start_frame
                .saturating_sub(i64::try_from(layer.in_frame).unwrap_or(i64::MAX)),
            color,
            integral: keyframes::row_value_kind(layer, &selected.row).is_integral(),
        });
    }
    series
}

/// Conservative auto-fit bounds for all displayed curves. A Bézier segment
/// lies inside the convex hull of its four control values, so including the
/// active tangent control values guarantees that evaluated curves are not
/// clipped without sampling unbounded frame ranges on the UI thread.
pub(super) fn curve_value_bounds(series: &[TimelineCurveData]) -> Option<(f64, f64)> {
    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    let mut include = |value: f64| {
        if value.is_finite() {
            min = min.min(value);
            max = max.max(value);
        }
    };

    for item in series {
        let keys = item.curve.keyframes();
        for key in keys {
            include(key.value as f64);
        }
        for pair in keys.windows(2) {
            let [left, right] = pair else {
                continue;
            };
            if left.interpolation == ravel_core::animation::Interpolation::Bezier {
                include((left.value + left.tangent_out.1) as f64);
                include((right.value + right.tangent_in.1) as f64);
            }
        }
    }

    if !min.is_finite() || !max.is_finite() {
        return None;
    }
    Some(curve_view::padded_bounds(min, max))
}

pub(super) fn paint_out_of_range(
    state: &TimelinePanel,
    bounds: Bounds<Pixels>,
    colors: &Colors,
    window: &mut Window,
) {
    let Some((x, width)) = state.out_of_range_span(f64::from(f32::from(bounds.size.width))) else {
        return;
    };
    let band = Bounds::new(
        point(bounds.origin.x + px(x as f32), bounds.origin.y),
        size(px(width as f32), bounds.size.height),
    );
    // Two passes: the background wash knocks back whatever content reaches
    // past the end (the same trick the mute overlay uses), and the tint makes
    // the strip read as "outside" even where there is no content to knock
    // back. The tint follows `foreground`, so it darkens a light theme and
    // lightens a dark one.
    window.paint_quad(fill(
        band,
        Hsla {
            alpha: OUT_OF_RANGE_ALPHA,
            ..colors.background
        },
    ));
    window.paint_quad(fill(
        band,
        Hsla {
            alpha: OUT_OF_RANGE_TINT_ALPHA,
            ..colors.foreground
        },
    ));
    // A hairline at the duration itself, so the exact end frame is readable
    // even where the shade sits on a dark background.
    if x > 0.0 {
        window.paint_quad(fill(
            Bounds::new(
                point(bounds.origin.x + px(x as f32), bounds.origin.y),
                size(px(1.0), bounds.size.height),
            ),
            Hsla {
                alpha: 0.5,
                ..colors.foreground
            },
        ));
    }
}

/// Draws the loop range as a band across the ruler, with a solid edge at each
/// end so the exact in and out frames are readable.
///
/// Ruler only, like the composition-end hairline's own reason for being
/// there: the range is a transport setting, and putting it behind the layer
/// bars as well would compete with the content the lanes exist to show.
pub(super) fn paint_loop_range(
    state: &TimelinePanel,
    range: LoopRange,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let Some((x, width)) = state.loop_range_span(range, f64::from(f32::from(bounds.size.width)))
    else {
        return;
    };
    let origin = |offset: f64| point(bounds.origin.x + px(offset as f32), bounds.origin.y);
    let height = bounds.size.height * LOOP_RANGE_EDGE_RATIO;
    window.paint_quad(fill(
        Bounds::new(origin(x), size(px(width as f32), height)),
        Hsla {
            alpha: LOOP_RANGE_ALPHA,
            // A ramp hue for the same reason the beat lines use one: never
            // mistakable for the playhead (`primary`) or a layer bar.
            ..timeline_colors::ramp(0)
        },
    ));
    for edge in [x, x + width - 1.0] {
        window.paint_quad(fill(
            Bounds::new(origin(edge.max(0.0)), size(px(2.0), height)),
            timeline_colors::ramp(0),
        ));
    }
}

/// Draws the frame-cache band along the bottom of the ruler (`CACHE-6`).
///
/// Green is the RAM tier, the only one that exists: the disk tier
/// (`CACHE-11`, blue) has no entries to report yet, and `cached_ranges`
/// carries no tier, so introducing a second colour now would be a promise the
/// data cannot keep.
///
/// Ruler only, for the same reason [`paint_loop_range`] is: a lane-wide band
/// would compete with the content the lanes exist to show.
pub(super) fn paint_cache_band(
    state: &TimelinePanel,
    ranges: &[Range<u64>],
    bounds: Bounds<Pixels>,
    colors: &Colors,
    window: &mut Window,
) {
    if ranges.is_empty() {
        return;
    }
    // One pixel clear of the ruler's bottom border, which separates the ruler
    // from the lanes and must stay a continuous line.
    let top = bounds.origin.y + bounds.size.height - px(CACHE_BAND_HEIGHT) - px(1.0);
    for (x, width) in state.cache_band_spans(ranges, f64::from(f32::from(bounds.size.width))) {
        window.paint_quad(fill(
            Bounds::new(
                point(bounds.origin.x + px(x as f32), top),
                size(px(width as f32), px(CACHE_BAND_HEIGHT)),
            ),
            timeline_colors::cache_band(colors),
        ));
    }
}

/// Draws the musical beat grid across `bounds`, when it is enabled and beats
/// are far enough apart to read as lines.
pub(super) fn paint_beat_lines(
    state: &TimelinePanel,
    bpm: BpmGrid,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let ppf = state.pixels_per_frame();
    if !bpm.enabled || !bpm.is_legible_at(state.frame_rate(), ppf) {
        return;
    }
    let width = f64::from(f32::from(bounds.size.width));
    let scroll = state.scroll_offset();
    for frame in bpm.beat_frames(state.frame_rate(), scroll, scroll + width / ppf) {
        // Fractional beat frames are rounded to a pixel exactly here, at the
        // paint boundary — never back into a whole frame (`BpmGrid`).
        let x = (frame - scroll) * ppf;
        if x < 0.0 || x > width {
            continue;
        }
        window.paint_quad(fill(
            Bounds::new(
                point(bounds.origin.x + px(x as f32), bounds.origin.y),
                size(px(1.0), bounds.size.height),
            ),
            Hsla {
                alpha: BEAT_LINE_ALPHA,
                // A ramp hue, so a beat line never reads as the playhead
                // (`primary`) or as a layer bar (`accent`).
                ..timeline_colors::ramp(1)
            },
        ));
    }
}

pub(super) fn paint_bar_label(
    text: &str,
    x: Pixels,
    y: Pixels,
    max_h: Pixels,
    colors: &Colors,
    window: &mut Window,
    cx: &mut App,
) {
    let text: SharedString = text.into();
    let text_len = text.len();
    let font = crate::fonts::ui_font(cx);
    let shaped = window.text_system().shape_line(
        text,
        px(11.0),
        &[TextRun {
            len: text_len,
            font,
            color: colors.readable_on(colors.accent),
            background_color: None,
            underline: None,
            strikethrough: None,
            letter_spacing: None,
        }],
        None,
    );
    shaped
        .paint(point(x, y), max_h, TextAlign::Left, None, window, cx)
        .ok();
}

/// Paints a keyframe marker as a real diamond (rotated square), matching
/// the `ravel-diamond` icon used by the Properties keyframe toggle.
pub(super) fn paint_diamond(cx_pos: Pixels, cy: Pixels, color: Hsla, window: &mut Window) {
    let half = px(DIAMOND_SIZE / 2.0);
    let mut builder = PathBuilder::fill();
    builder.move_to(point(cx_pos, cy - half));
    builder.line_to(point(cx_pos + half, cy));
    builder.line_to(point(cx_pos, cy + half));
    builder.line_to(point(cx_pos - half, cy));
    builder.close();
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

/// Localized label of a shell property group.
pub(super) fn shell_group_label(group: PropertyGroup) -> SharedString {
    match group {
        PropertyGroup::AnchorPoint => SharedString::from(t!("timeline.property.anchor_point")),
        PropertyGroup::Position => SharedString::from(t!("timeline.property.position")),
        PropertyGroup::Scale => SharedString::from(t!("timeline.property.scale")),
        PropertyGroup::Rotation => SharedString::from(t!("timeline.property.rotation")),
        PropertyGroup::Opacity => SharedString::from(t!("timeline.property.opacity")),
        PropertyGroup::AudioGain => SharedString::from(t!("timeline.property.gain")),
        PropertyGroup::TimeRemap => SharedString::from(t!("timeline.property.time_remap")),
    }
}

/// Display text of one channel row's name
/// ([`ravel_ui::keyframes::PropertyRow::channel_names`]).
///
/// `ravel-ui` has no i18n dependency, so a component named by a word arrives
/// as a locale key and is translated here. The axis letters `X` / `Y` and the
/// colour channels `R` / `G` / `B` / `A` are deliberate language-independent
/// notation (`docs/specifications/ui/timeline.md`): they are not keys, so the
/// lookup returns them unchanged and they pass through.
///
/// `pub` for the `localized_display_text` integration test, which loads the
/// real locale catalogs (the lib unit tests run with an empty i18n store).
pub fn channel_name_label(name: &str) -> String {
    let translated = ravel_i18n::translate(name);
    if translated == name {
        name.to_string()
    } else {
        translated
    }
}

pub(super) fn layer_color(layer: &Layer, colors: &Colors) -> Hsla {
    // Layer "kinds" are creation templates; at runtime a layer is its
    // network. Layers without a frame output (null layers) render muted.
    if layer.has_frame_output() {
        Hsla {
            alpha: 0.8,
            ..colors.accent
        }
    } else {
        Hsla {
            alpha: 0.3,
            ..colors.muted_foreground
        }
    }
}

pub(super) fn tick_intervals(ppf: f64, fr: FrameRate) -> (u64, u64) {
    let fps = fr.as_f64();
    let (minor, raw_major) = if ppf >= 10.0 {
        (1, 5.max(fps.round() as u64))
    } else if ppf >= 4.0 {
        (5.max(fps as u64 / 6), fps.ceil() as u64)
    } else if ppf >= 1.0 {
        (fps.ceil() as u64, (fps * 10.0).ceil() as u64)
    } else {
        ((fps * 10.0).ceil() as u64, (fps * 60.0).ceil() as u64)
    };
    // Round `major` up to a positive multiple of `minor` so the `step_by(minor)`
    // loop visits every major tick even at 24fps / 23.976fps (`LOW-APP-05`).
    let minor = minor.max(1);
    let major = raw_major.max(minor).div_ceil(minor) * minor;
    (minor, major)
}

/// Fixed-layout `HH:MM:SS:FF` timecode for the header readout.
pub(super) fn format_timecode(frame: u64, fr: FrameRate) -> String {
    // Non-drop-frame timecode over the nominal integer rate: every second
    // holds exactly `nominal` frames, so the readout is continuous and
    // monotonic. Mixing wall-clock seconds with a frame modulo would jump
    // backwards around minute boundaries at fractional rates like 23.976
    // (nominal timecode intentionally drifts from wall time there).
    let nominal = fr.as_f64().round().max(1.0) as u64;
    let total_seconds = frame / nominal;
    let frames = frame % nominal;
    let hours = total_seconds / 3600;
    let minutes = (total_seconds / 60) % 60;
    let seconds = total_seconds % 60;
    format!("{hours:02}:{minutes:02}:{seconds:02}:{frames:02}")
}

pub(super) fn format_frame_label(frame: u64, fr: FrameRate) -> String {
    let fps = fr.as_f64();
    let total_seconds = frame as f64 / fps;
    let minutes = (total_seconds / 60.0).floor() as u64;
    let seconds = (total_seconds % 60.0).floor() as u64;
    let remaining_frames = frame % fps.ceil() as u64;
    if minutes > 0 {
        format!("{minutes}:{seconds:02}:{remaining_frames:02}")
    } else {
        format!("{seconds}:{remaining_frames:02}")
    }
}
