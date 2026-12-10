// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Transport toolbar, timecode/BPM inline editors, and zoom slider controls for
//! [`super::TimelineGpuiPanel`].

use gpui::*;
use gpui_component::slider::Slider;
use ravel_core::animation::interpolation::Interpolation;
use ravel_core::types::FrameRate;
use ravel_i18n::t;
use ravel_ui::panels::timeline::{MAX_PPF, MIN_PPF, TimelineViewMode};
use ravel_widgets::ActiveTokens as _;
use ravel_widgets::tokens::Colors;
use ravel_widgets::{Button, Icon, Input, InputEvent, InputState, TooltipExt as _};

use super::paint::format_timecode;
use super::rows::PROPERTY_ROW_HEIGHT;
use super::{
    BPM_FIELD_WIDTH, BPM_TOGGLE_WIDTH, TOGGLE_BUTTON_SIZE, TRANSPORT_HEIGHT, TimelineGpuiPanel,
};
use crate::assets::RavelIcon;
use crate::panels::{bpm_grid, set_bpm_grid};
use crate::workspace::{
    FrameStepBackward, FrameStepForward, KeyframeInterpolationBezier, KeyframeInterpolationLinear,
    KeyframeInterpolationStep, PlaybackStop, PlaybackToggle,
};

/// Which number of the beat grid a transport-toolbar readout edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BpmField {
    /// Tempo in beats per minute.
    Bpm,
    /// Composition frame carrying beat 1.
    Offset,
}

impl BpmField {
    pub(super) fn element_id(self) -> &'static str {
        match self {
            Self::Bpm => "timeline-bpm-value",
            Self::Offset => "timeline-bpm-offset",
        }
    }
}

impl TimelineGpuiPanel {
    // ----- playback glue -------------------------------------------------------

    pub(super) fn begin_timecode_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.timecode_input.is_some() {
            return;
        }
        let frame = self.state.playhead().to_string();
        let input = cx.new(|cx| InputState::new(window, cx).default_value(frame));
        let input_sub =
            cx.subscribe(
                &input,
                |this: &mut Self, _input, event: &InputEvent, cx| match event {
                    InputEvent::PressEnter { .. } => this.commit_timecode_edit(cx),
                    InputEvent::Blur => this.cancel_timecode_edit(cx),
                    InputEvent::Change | InputEvent::Focus => {}
                },
            );
        input.update(cx, |input, cx| input.focus(window, cx));
        self.timecode_input = Some(input);
        self.timecode_input_sub = Some(input_sub);
        cx.notify();
    }

    pub(super) fn commit_timecode_edit(&mut self, cx: &mut Context<Self>) {
        let Some(input) = self.timecode_input.take() else {
            return;
        };
        self.timecode_input_sub = None;
        let value = input.read(cx).value().to_string();
        if let Some(frame) = parse_frame_entry(
            &value,
            self.state.frame_rate(),
            self.state.duration_frames(),
        ) {
            self.scrub_playhead(frame, cx);
        }
        cx.notify();
    }

    pub(super) fn cancel_timecode_edit(&mut self, cx: &mut Context<Self>) {
        self.timecode_input = None;
        self.timecode_input_sub = None;
        cx.notify();
    }

    // ----- BPM grid ------------------------------------------------------------
    //
    // The toggle and the two readouts are panel-local view state, not
    // commands: nothing outside the Timeline invokes them, they have no
    // keybinding and no menu entry, so they stay button handlers like the
    // graph-grid toggle rather than adding a `CommandId`.

    pub(super) fn toggle_bpm_grid(&mut self, cx: &mut Context<Self>) {
        let mut grid = bpm_grid(cx);
        grid.enabled = !grid.enabled;
        set_bpm_grid(grid, cx);
        self.cancel_bpm_edit(cx);
    }

    pub(super) fn begin_bpm_edit(
        &mut self,
        field: BpmField,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.bpm_input.is_some() {
            return;
        }
        let grid = bpm_grid(cx);
        // Seeded unit-free so the text the user edits is the text that parses.
        let value = format_bpm_number(match field {
            BpmField::Bpm => grid.bpm,
            BpmField::Offset => grid.offset_frames,
        });
        let input = cx.new(|cx| InputState::new(window, cx).default_value(value));
        let input_sub =
            cx.subscribe(
                &input,
                |this: &mut Self, _input, event: &InputEvent, cx| match event {
                    InputEvent::PressEnter { .. } => this.commit_bpm_edit(cx),
                    InputEvent::Blur => this.cancel_bpm_edit(cx),
                    InputEvent::Change | InputEvent::Focus => {}
                },
            );
        input.update(cx, |input, cx| input.focus(window, cx));
        self.bpm_input = Some((field, input));
        self.bpm_input_sub = Some(input_sub);
        cx.notify();
    }

    pub(super) fn commit_bpm_edit(&mut self, cx: &mut Context<Self>) {
        let Some((field, input)) = self.bpm_input.take() else {
            return;
        };
        self.bpm_input_sub = None;
        // Unparseable text leaves the grid alone: the readout snaps back to
        // the value that is still in force rather than inventing one.
        let text = input.read(cx).value();
        // Tolerate the `f` the offset readout shows, in case it was pasted.
        let text = text.trim().trim_end_matches(['f', 'F']).trim();
        if let Ok(value) = text.parse::<f64>() {
            let mut grid = bpm_grid(cx);
            match field {
                BpmField::Bpm => grid.bpm = value,
                BpmField::Offset => grid.offset_frames = value,
            }
            // `set_bpm_grid` sanitizes, so a typed 0 or 10000 lands inside
            // the accepted tempo range instead of breaking the paint.
            set_bpm_grid(grid, cx);
        }
        cx.notify();
    }

    pub(super) fn cancel_bpm_edit(&mut self, cx: &mut Context<Self>) {
        self.bpm_input = None;
        self.bpm_input_sub = None;
        cx.notify();
    }

    /// The BPM toggle plus, while the grid is on, the tempo and beat-1
    /// readouts. Each readout turns into an input when clicked.
    pub(super) fn build_bpm_controls(&self, colors: &Colors, cx: &mut Context<Self>) -> Div {
        let grid = bpm_grid(cx);
        let mut row = div().flex().items_center().gap_1().child(
            make_toggle(
                "bpm-grid".to_string(),
                "BPM",
                grid.enabled,
                SharedString::from(t!("timeline.bpm.toggle")),
                colors,
            )
            .w(px(BPM_TOGGLE_WIDTH))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev, _win, cx| this.toggle_bpm_grid(cx)),
            ),
        );
        if !grid.enabled {
            return row;
        }
        for (field, text, tooltip) in [
            (
                BpmField::Bpm,
                format_bpm_number(grid.bpm),
                t!("timeline.bpm.tempo"),
            ),
            (
                BpmField::Offset,
                format_beat_offset(grid.offset_frames),
                t!("timeline.bpm.offset"),
            ),
        ] {
            let editing = self.bpm_input.as_ref().filter(|(open, _)| *open == field);
            row = row.child(match editing {
                Some((_, input)) => div()
                    .w(px(BPM_FIELD_WIDTH))
                    .h(px(22.0))
                    .child(Input::new(input))
                    .into_any_element(),
                None => {
                    let tooltip = SharedString::from(tooltip);
                    div()
                        .id(SharedString::from(field.element_id()))
                        .w(px(BPM_FIELD_WIDTH))
                        .h(px(22.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(2.0))
                        .cursor_pointer()
                        .text_xs()
                        .text_color(colors.foreground)
                        .hover(|this| this.bg(colors.hover_surface()))
                        .child(SharedString::from(text))
                        .ravel_tooltip(tooltip)
                        .on_click(cx.listener(move |this, _event, window, cx| {
                            this.begin_bpm_edit(field, window, cx);
                        }))
                        .into_any_element()
                }
            });
        }
        row
    }

    pub(super) fn sync_zoom_slider(&self, window: &mut Window, cx: &mut Context<Self>) {
        let value = ppf_to_slider(self.state.pixels_per_frame());
        self.zoom_slider
            .update(cx, |slider, cx| slider.set_value(value, window, cx));
    }

    pub(super) fn fit_timeline(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ppf = fit_pixels_per_frame(self.ruler_width.get() as f64, self.state.duration_frames());
        self.state.set_pixels_per_frame(ppf);
        self.state.set_scroll_offset(0.0);
        self.sync_zoom_slider(window, cx);
        cx.notify();
    }

    pub(super) fn build_transport_toolbar(
        &self,
        is_playing: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let colors = cx.tokens().colors;
        let playhead = self.state.playhead();
        let fps_value = self.state.frame_rate();
        let fps = format_fps(fps_value);
        let duration_frames = self.state.duration_frames();
        let graph_mode = self.state.view_mode() == TimelineViewMode::Graph;
        let interpolation = self.selected_interpolation();
        let can_edit_interpolation = self.can_edit_selected_interpolation();

        let graph_controls = if graph_mode {
            div()
                .flex()
                .items_center()
                .gap_1()
                .ml_2()
                .pl_2()
                .border_l_1()
                .border_color(colors.border)
                .child(
                    Button::new("curve-grid")
                        .compact()
                        .ghost()
                        .selected(self.show_curve_grid)
                        .icon(Icon::new(RavelIcon::GridOverlay))
                        .tooltip(t!("timeline.graph.grid"))
                        .on_click(cx.listener(|this, _event, _window, cx| {
                            this.toggle_curve_grid(cx);
                        })),
                )
                .child(
                    Button::new("curve-fit-values")
                        .compact()
                        .ghost()
                        // Rule 6: with the axis already following the data
                        // there is nothing to fit, and a button that looks
                        // live but changes nothing costs the user a guess
                        // every time.
                        .disabled(self.curve_value_range.is_auto())
                        .icon(Icon::new(RavelIcon::TimelineFit))
                        .tooltip(t!("timeline.graph.fit_values"))
                        .on_click(cx.listener(|this, _event, _window, cx| {
                            this.fit_curve_values(cx);
                        })),
                )
                .child(
                    Button::new("curve-bezier")
                        .compact()
                        .ghost()
                        .selected(interpolation == Some(Interpolation::Bezier))
                        .disabled(!can_edit_interpolation)
                        .icon(Icon::new(RavelIcon::InterpolationBezier))
                        .tooltip(t!("timeline.interpolation.bezier"))
                        .on_click(|_event, window, cx| {
                            window.dispatch_action(Box::new(KeyframeInterpolationBezier), cx);
                        }),
                )
                .child(
                    Button::new("curve-linear")
                        .compact()
                        .ghost()
                        .selected(interpolation == Some(Interpolation::Linear))
                        .disabled(!can_edit_interpolation)
                        .icon(Icon::new(RavelIcon::InterpolationLinear))
                        .tooltip(t!("timeline.interpolation.linear"))
                        .on_click(|_event, window, cx| {
                            window.dispatch_action(Box::new(KeyframeInterpolationLinear), cx);
                        }),
                )
                .child(
                    Button::new("curve-step")
                        .compact()
                        .ghost()
                        .selected(interpolation == Some(Interpolation::Step))
                        .disabled(!can_edit_interpolation)
                        .icon(Icon::new(RavelIcon::InterpolationStep))
                        .tooltip(t!("timeline.interpolation.step"))
                        .on_click(|_event, window, cx| {
                            window.dispatch_action(Box::new(KeyframeInterpolationStep), cx);
                        }),
                )
                .into_any_element()
        } else {
            div().into_any_element()
        };

        let bpm_controls = self.build_bpm_controls(&colors, cx);

        let timecode = if let Some(input) = &self.timecode_input {
            div()
                .w(px(92.0))
                .h(px(22.0))
                .debug_selector(|| "timeline/toolbar/timecode".to_owned())
                .child(
                    // `Input` takes no selector; this wrapper is exactly as
                    // tall as the field, so its bounds are the field's.
                    div()
                        .debug_selector(|| "timeline/toolbar/timecode/input".to_owned())
                        .child(Input::new(input)),
                )
                .into_any_element()
        } else {
            div()
                .id("timeline-timecode")
                .w(px(92.0))
                .h(px(22.0))
                .debug_selector(|| "timeline/toolbar/timecode".to_owned())
                .flex()
                .items_center()
                .px_1()
                .rounded(px(2.0))
                .cursor_pointer()
                .text_xs()
                .text_color(colors.foreground)
                .hover(|this| this.bg(colors.hover_surface()))
                .child(SharedString::from(format_timecode(playhead, fps_value)))
                .on_click(cx.listener(|this, _event, window, cx| {
                    this.begin_timecode_edit(window, cx);
                }))
                .into_any_element()
        };

        div()
            .id("timeline-transport-toolbar")
            .debug_selector(|| "timeline/toolbar".to_owned())
            .h(px(TRANSPORT_HEIGHT))
            .w_full()
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .px_1()
            .bg(colors.tab_bar())
            .border_b_1()
            .border_color(colors.border)
            .child(timecode)
            // `f` and `fps` are unit notation, not prose: they stay
            // untranslated in every locale by design, and the words for them
            // live on the localized rows that carry the same numbers (the
            // Properties Duration row, the composition frame rate field).
            // `docs/specifications/ui/timeline.md` is the authority.
            .child(
                div()
                    .text_xs()
                    .text_color(colors.muted_foreground)
                    .child(SharedString::from(format!("{playhead}f"))),
            )
            .child(
                div()
                    .ml_2()
                    .text_xs()
                    .text_color(colors.muted_foreground)
                    .child(SharedString::from(format!(
                        "{fps} fps · {duration_frames}f"
                    ))),
            )
            .child(bpm_controls)
            .child(graph_controls)
            .child(div().flex_1())
            .child(
                Button::new("timeline-to-start")
                    .compact()
                    .ghost()
                    .icon(Icon::new(RavelIcon::SkipBack))
                    .tooltip(t!("timeline.transport.to_start"))
                    .on_click(cx.listener(|this, _event, _window, cx| {
                        this.scrub_playhead(0, cx);
                    })),
            )
            .child(
                Button::new("timeline-step-back")
                    .compact()
                    .ghost()
                    .icon(Icon::new(RavelIcon::StepBack))
                    .tooltip(t!("timeline.transport.step_back"))
                    .on_click(|_event, window, cx| {
                        window.dispatch_action(Box::new(FrameStepBackward), cx);
                    }),
            )
            .child(
                Button::new("timeline-play-pause")
                    .compact()
                    .ghost()
                    .icon(Icon::new(if is_playing {
                        RavelIcon::Pause
                    } else {
                        RavelIcon::Play
                    }))
                    .tooltip(if is_playing {
                        t!("timeline.transport.pause")
                    } else {
                        t!("timeline.transport.play")
                    })
                    .on_click(|_event, window, cx| {
                        window.dispatch_action(Box::new(PlaybackToggle), cx);
                    }),
            )
            .child(
                Button::new("timeline-stop")
                    .compact()
                    .ghost()
                    .icon(Icon::new(RavelIcon::Stop))
                    .tooltip(t!("timeline.transport.stop"))
                    .on_click(|_event, window, cx| {
                        window.dispatch_action(Box::new(PlaybackStop), cx);
                    }),
            )
            .child(
                Button::new("timeline-step-forward")
                    .compact()
                    .ghost()
                    .icon(Icon::new(RavelIcon::StepForward))
                    .tooltip(t!("timeline.transport.step_forward"))
                    .on_click(|_event, window, cx| {
                        window.dispatch_action(Box::new(FrameStepForward), cx);
                    }),
            )
            .child(
                Button::new("timeline-to-end")
                    .compact()
                    .ghost()
                    .icon(Icon::new(RavelIcon::SkipForward))
                    .tooltip(t!("timeline.transport.to_end"))
                    .on_click(cx.listener(|this, _event, _window, cx| {
                        let end = this.state.duration_frames().saturating_sub(1);
                        this.scrub_playhead(end, cx);
                    })),
            )
            .child(div().flex_1())
            .child(
                div()
                    .w(px(104.0))
                    .px_1()
                    .child(Slider::new(&self.zoom_slider)),
            )
            .child(
                Button::new("timeline-fit")
                    .compact()
                    .ghost()
                    .icon(Icon::new(RavelIcon::TimelineFit))
                    .tooltip(t!("timeline.transport.fit"))
                    .on_click(cx.listener(|this, _event, window, cx| {
                        this.fit_timeline(window, cx);
                    })),
            )
    }
}

/// A 14px icon button for the per-row keyframe navigator.
pub(super) fn nav_button(id: String, icon: Icon, tooltip: SharedString) -> Stateful<Div> {
    div()
        .id(SharedString::from(id))
        .w(px(14.0))
        .h(px(PROPERTY_ROW_HEIGHT))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .child(icon)
        .ravel_tooltip(tooltip)
}

pub(super) fn ppf_to_slider(ppf: f64) -> f32 {
    ((ppf.clamp(MIN_PPF, MAX_PPF) / MIN_PPF).ln() / (MAX_PPF / MIN_PPF).ln()) as f32
}

pub(super) fn slider_to_ppf(value: f32) -> f64 {
    MIN_PPF * (MAX_PPF / MIN_PPF).powf(value.clamp(0.0, 1.0) as f64)
}

pub(super) fn fit_pixels_per_frame(ruler_width: f64, duration_frames: u64) -> f64 {
    (ruler_width.max(0.0) / duration_frames.max(1) as f64).clamp(MIN_PPF, MAX_PPF)
}

/// A beat-grid number: whole values plain, fractional ones to one decimal.
/// Unit-free, so the same text seeds the editor and parses back.
pub(super) fn format_bpm_number(value: f64) -> String {
    if (value - value.round()).abs() < 0.05 {
        format!("{value:.0}")
    } else {
        format!("{value:.1}")
    }
}

/// Beat-1 readout. `f` is the same unit notation the transport already uses
/// for the playhead and the duration (`docs/specifications/ui/timeline.md`).
pub(super) fn format_beat_offset(offset_frames: f64) -> String {
    format!("{}f", format_bpm_number(offset_frames))
}

pub(super) fn format_fps(frame_rate: FrameRate) -> String {
    let fps = frame_rate.as_f64();
    if (fps - fps.round()).abs() < 0.000_5 {
        format!("{fps:.0}")
    } else {
        format!("{fps:.3}")
    }
}

pub(super) fn parse_frame_entry(
    input: &str,
    frame_rate: FrameRate,
    duration_frames: u64,
) -> Option<u64> {
    let input = input.trim();
    let max_frame = duration_frames.saturating_sub(1);
    if !input.contains(':') {
        let frame = input.parse::<i128>().ok()?;
        return Some(frame.clamp(0, max_frame as i128) as u64);
    }

    let parts: Vec<_> = input.split(':').collect();
    let nominal = frame_rate.as_f64().round().max(1.0) as u64;
    let (hours, minutes, seconds, frames) = match parts.as_slice() {
        [minutes, seconds, frames] => (
            0,
            minutes.parse::<u64>().ok()?,
            seconds.parse::<u64>().ok()?,
            frames.parse::<u64>().ok()?,
        ),
        [hours, minutes, seconds, frames] => (
            hours.parse::<u64>().ok()?,
            minutes.parse::<u64>().ok()?,
            seconds.parse::<u64>().ok()?,
            frames.parse::<u64>().ok()?,
        ),
        _ => return None,
    };
    if seconds >= 60 || frames >= nominal || (parts.len() == 4 && minutes >= 60) {
        return None;
    }
    let total_seconds = hours
        .checked_mul(60)?
        .checked_add(minutes)?
        .checked_mul(60)?
        .checked_add(seconds)?;
    let frame = total_seconds.checked_mul(nominal)?.checked_add(frames)?;
    Some(frame.min(max_frame))
}

/// A single-glyph toggle (`S` / `M` / `L` / `F`).
///
/// `label` is untranslated notation by design — the glyph is the same in
/// every locale and the tooltip carries the localized word
/// (`docs/specifications/ui/timeline.md`). Pass a locale key's *resolved*
/// text as `tooltip`, never a key.
pub(super) fn make_toggle(
    id: String,
    label: &str,
    active: bool,
    tooltip: SharedString,
    colors: &Colors,
) -> Stateful<Div> {
    let text_color = if active {
        colors.primary
    } else {
        Hsla {
            alpha: 0.4,
            ..colors.muted_foreground
        }
    };
    div()
        .id(SharedString::from(id))
        .w(px(TOGGLE_BUTTON_SIZE))
        .h(px(TOGGLE_BUTTON_SIZE))
        .flex()
        .items_center()
        .justify_center()
        .text_xs()
        .text_color(text_color)
        .cursor_pointer()
        .child(SharedString::from(label))
        .ravel_tooltip(tooltip)
}
