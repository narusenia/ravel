// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Transient gesture state, pointer hints, and background/content types for [`super::ViewerPanel`].

use gpui::*;
use ravel_core::composition::{Document, GuideAxis};
use ravel_core::graph::{Parameter, PathPoint};
use ravel_core::id::{CompId, LayerId, NodeId};
use ravel_core::runtime::InvalidationHint;
use ravel_core::types::FrameBuffer;
use ravel_gpu::GpuFrameBuffer;
use ravel_i18n::t;
use ravel_ui::document::NetworkPath;
use ravel_ui::panels::viewer::ViewerResolution;
use std::collections::HashSet;
use std::sync::Arc;

use super::interaction::box_rect;
use super::overlay::{BoxSelect, BoxSelectScope, OverlayContext, OverlayEdit, OverlayHandle};
use super::snap::SnapLines;
use super::viewport;
use super::{ToolState, ViewerFrame};
use crate::panels::CanvasSelection;
use crate::project_state::AutoSaveSuspensionGuard;

#[derive(Clone, Copy)]
pub(super) struct PanDrag {
    pub(super) pointer_start: (f32, f32),
    pub(super) offset_start: (f32, f32),
}

/// Zoom is exponential in pointer travel: `current * exp(-dy * RATE)` for a
/// scroll of `dy` panel pixels. The Zoom tool's click names its own travel
/// ([`ZOOM_CLICK_TRAVEL`]) and multiplies through this same function, so the
/// tool lands on the wheel's ladder instead of introducing a second zoom scale.
pub(super) const ZOOM_RATE_PER_PIXEL: f32 = 0.002;

/// The scroll travel one Zoom-tool click stands for: ten wheel notches of the
/// `px(20.0)` line height, i.e. `exp(0.4)` ≈ 1.49x in, 0.67x out.
pub(super) const ZOOM_CLICK_TRAVEL: f32 = 200.0;

/// A press that travels less than this on *either* axis is a click, not a
/// rectangle. Without the floor a hand tremor becomes a two-pixel rectangle
/// blown up to fill the panel — a jump to `MAX_ZOOM` nobody asked for.
pub(super) const ZOOM_RECT_MIN_PIXELS: f32 = 8.0;

pub(super) fn zoom_factor(dy: f32) -> f32 {
    (-dy * ZOOM_RATE_PER_PIXEL).exp()
}

/// A Zoom-tool press. Which of the two gestures it is — a click zoom or a
/// rectangle zoom — is only known when the button comes back up, so the press
/// records and the release decides.
#[derive(Clone, Copy)]
pub(super) struct ZoomDrag {
    /// Panel-local pixels, where the press landed. Also the click's anchor:
    /// the user aimed there, not wherever the pointer drifted to.
    pub(super) start: (f32, f32),
    pub(super) current: (f32, f32),
    /// `Alt` was held on the press, so a click zooms out.
    pub(super) zoom_out: bool,
}

impl ZoomDrag {
    /// The dragged rectangle in panel-local pixels, or `None` while the
    /// gesture is still a click (see [`ZOOM_RECT_MIN_PIXELS`]).
    pub(super) fn rect(self) -> Option<viewport::Rect> {
        let width = (self.current.0 - self.start.0).abs();
        let height = (self.current.1 - self.start.1).abs();
        (width >= ZOOM_RECT_MIN_PIXELS && height >= ZOOM_RECT_MIN_PIXELS).then_some(
            viewport::Rect {
                x: self.start.0.min(self.current.0),
                y: self.start.1.min(self.current.1),
                width,
                height,
            },
        )
    }
}

/// What a box-selection drag picks from, and what was already selected when it
/// started.
///
/// The two halves travel together because they have to match: a Shift drag
/// publishes the union of the sweep and the selection as it stood at the press,
/// and a union across selection models is not a thing. Capturing the start is
/// the whole point — `LOW-APP-03` is the Node Editor publishing the box's
/// contents alone and dropping what Shift promised to keep.
#[derive(Clone)]
pub(super) enum BoxSelectTarget {
    Nodes {
        network: NetworkPath,
        initial: HashSet<NodeId>,
    },
    Layers {
        comp: CompId,
        initial: Vec<LayerId>,
    },
}

impl BoxSelectTarget {
    pub(super) fn scope(&self) -> BoxSelectScope {
        match self {
            Self::Nodes { network, .. } => BoxSelectScope::Nodes(network.clone()),
            Self::Layers { comp, .. } => BoxSelectScope::Layers(*comp),
        }
    }

    /// The composition the candidates live in. A drag cannot outlive it being
    /// the one on screen.
    pub(super) fn comp(&self) -> CompId {
        match self {
            Self::Nodes { network, .. } => network.comp,
            Self::Layers { comp, .. } => *comp,
        }
    }
}

/// A Select-tool press on empty space, sweeping a rectangle.
///
/// Nothing is decided until the release: the contents are recomputed there,
/// from the evaluation results as they stand at that moment, because the
/// candidate bboxes the drag asked for arrive asynchronously and the first
/// frames of the gesture can legitimately see none of them.
#[derive(Clone)]
pub(super) struct BoxSelectGesture {
    /// Composition-space press point.
    pub(super) start: (f32, f32),
    pub(super) current: (f32, f32),
    /// Shift was held on the press, so the sweep adds to `target`'s capture.
    pub(super) shift: bool,
    pub(super) target: BoxSelectTarget,
}

impl BoxSelectGesture {
    /// The gesture as the overlays see it.
    pub(super) fn live(&self) -> BoxSelect {
        BoxSelect {
            scope: self.target.scope(),
            rect: Some(box_rect(self.start, self.current)),
        }
    }
}

/// The active canvas tool. One reader for the Global, so every gesture asks
/// the same question the same way.
pub(super) fn active_tool(cx: &App) -> ravel_ui::ToolKind {
    cx.try_global::<ToolState>()
        .map(|state| state.active)
        .unwrap_or_default()
}

/// The cursor a tool promises where nothing under the pointer claims its own —
/// the single place a tool becomes a hint, so the toolbar switch and the
/// pointer hit test can never disagree.
pub(super) fn tool_pointer_hint(tool: ravel_ui::ToolKind) -> ViewerPointerHint {
    match tool {
        ravel_ui::ToolKind::Select => ViewerPointerHint::Empty,
        ravel_ui::ToolKind::Pen
        | ravel_ui::ToolKind::Rect
        | ravel_ui::ToolKind::Ellipse
        | ravel_ui::ToolKind::Polygon
        | ravel_ui::ToolKind::Star => ViewerPointerHint::Drawing,
        ravel_ui::ToolKind::Hand => ViewerPointerHint::Hand,
        ravel_ui::ToolKind::Zoom => ViewerPointerHint::Zoom,
    }
}

#[derive(Clone)]
pub(super) struct MoveOrigin {
    pub(super) node: NodeId,
    /// The parameter the origin was read from and the move is written back
    /// to — `ravel_core::registry::position_param`, so a node is dragged by
    /// whichever parameter it declares `ParamRole::Position`. `None` for a
    /// node whose template declares no position, which only a `points`
    /// offset moves.
    ///
    /// The **template's** declaration, carried whole rather than by key: a
    /// node saved before the parameter existed has no value of its own, and
    /// the default is both the origin the evaluator placed its geometry at
    /// and the shape (`Channel2` / `Channel3`, keyframes or not) the write
    /// has to produce.
    pub(super) position: Option<Parameter>,
    pub(super) center: (f32, f32),
    pub(super) path_points: Option<Vec<ravel_core::graph::PathPoint>>,
}

/// One network taking part in a move drag: its shape-node origins and the
/// layer-local frame the parameter writes target (REQ-LAYER-006 — each layer has
/// its own local time, so a multi-layer drag cannot share one frame).
#[derive(Clone)]
pub(super) struct MoveTarget {
    pub(super) network: NetworkPath,
    pub(super) origins: Vec<MoveOrigin>,
    pub(super) local_frame: u64,
}

/// A move gesture over one or more networks. A node selection contributes one
/// target (the open network); a multi-layer selection contributes one per
/// selected layer, and the whole gesture is still a single undo step
/// (REQ-UI-013).
#[derive(Clone)]
pub(super) struct MoveDrag {
    pub(super) pointer_start: (f32, f32),
    pub(super) targets: Vec<MoveTarget>,
    pub(super) original_document: Document,
    /// Snap candidates and the rectangle the gesture moves, both as they stood
    /// at press time. Captured once rather than recomputed per move: the
    /// candidates do not change during a drag, and reading them from the
    /// previewed document would measure the layer this gesture is moving.
    pub(super) snap: SnapTarget,
    pub(super) changed: bool,
    /// Suspends periodic auto-save for the entire lifetime of this interactive
    /// drag so an abandonable preview is never written to disk even if an
    /// external live-edit commits mid-drag.
    pub(super) _auto_save_guard: Option<Arc<AutoSaveSuspensionGuard>>,
}

/// What a gesture needs to snap: the candidate lines, and the composition-space
/// rectangle whose edges and centre are pulled onto them. `rect` is `None` when
/// the gesture has nothing measurable to align — snapping then stands down
/// rather than guessing a rectangle.
#[derive(Clone, Default)]
pub(super) struct SnapTarget {
    pub(super) lines: SnapLines,
    pub(super) rect: Option<CompRect>,
}

impl MoveDrag {
    /// Every node the gesture writes, for the invalidation hint.
    pub(super) fn node_ids(&self) -> Vec<NodeId> {
        self.targets
            .iter()
            .flat_map(|target| target.origins.iter().map(|origin| origin.node))
            .collect()
    }
}

/// The shape a drawing-tool drag creates (REQ-UI-011 unit 5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ShapeDrawKind {
    Rect,
    Ellipse,
    Polygon,
    Star,
}

impl ShapeDrawKind {
    /// Exhaustive on purpose: a tool added without an answer here would
    /// silently draw nothing.
    pub(super) fn from_tool(tool: ravel_ui::ToolKind) -> Option<Self> {
        match tool {
            ravel_ui::ToolKind::Rect => Some(Self::Rect),
            ravel_ui::ToolKind::Ellipse => Some(Self::Ellipse),
            ravel_ui::ToolKind::Polygon => Some(Self::Polygon),
            ravel_ui::ToolKind::Star => Some(Self::Star),
            ravel_ui::ToolKind::Select
            | ravel_ui::ToolKind::Pen
            | ravel_ui::ToolKind::Hand
            | ravel_ui::ToolKind::Zoom => None,
        }
    }

    pub(super) fn type_key(self) -> &'static str {
        match self {
            Self::Rect => ravel_nodes::keys::TYPE_SHAPE_RECT,
            Self::Ellipse => ravel_nodes::keys::TYPE_SHAPE_ELLIPSE,
            Self::Polygon => ravel_nodes::keys::TYPE_SHAPE_POLYGON,
            Self::Star => ravel_nodes::keys::TYPE_SHAPE_STAR,
        }
    }

    /// Whether the shape is radially symmetric, and so drawn from its centre
    /// out rather than corner to corner (`TOOLX-4`).
    pub(super) fn is_radial(self) -> bool {
        match self {
            Self::Rect | Self::Ellipse => false,
            Self::Polygon | Self::Star => true,
        }
    }
}

/// Drag-derived shape extents in comp space: `center` plus the half extents
/// (rect half width/height, ellipse radii, and for a radial shape the outer
/// radius in both components).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct DragGeometry {
    pub(super) center: (f32, f32),
    pub(super) half: (f32, f32),
}

/// State of a created-but-uncommitted shape drag.
#[derive(Clone)]
pub(super) struct CreatedShape {
    pub(super) network: NetworkPath,
    pub(super) node: NodeId,
    /// Last applied geometry: a release at zero extent cancels instead of
    /// committing an invisible zero-size shape.
    pub(super) geo: DragGeometry,
}

/// Shape-tool drag. The node is created on the first mouse move, not on
/// mouse-down, so a plain click leaves the document (and the selection)
/// untouched.
#[derive(Clone)]
pub(super) struct ShapeDrag {
    pub(super) kind: ShapeDrawKind,
    /// Comp-space drag start.
    pub(super) start: (f32, f32),
    /// Selection from before the creation, restored on Escape cancel.
    pub(super) previous_selection: CanvasSelection,
    pub(super) original_document: Document,
    /// Candidates for the drawing pointer. The drawn rectangle is not known
    /// until the move, so only the lines are captured here and the moving
    /// "rectangle" is the pointer itself.
    pub(super) snap_lines: SnapLines,
    pub(super) created: Option<CreatedShape>,
}

#[derive(Clone)]
pub(super) struct PenSession {
    pub(super) network: NetworkPath,
    pub(super) node: NodeId,
    pub(super) previous_selection: CanvasSelection,
    pub(super) original_document: Document,
    pub(super) active_point: Option<usize>,
    pub(super) drag_start: (f32, f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathHandleKind {
    Point,
    InTangent,
    OutTangent,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ViewerPointerHint {
    #[default]
    Empty,
    Drawing,
    MovableBody,
    PathAnchor,
    PathTangent,
    PenClose,
    /// Layer shell scale, on the ↖↘ diagonal.
    ResizeUpLeftDownRight,
    /// Layer shell scale, on the ↗↙ diagonal.
    ResizeUpRightDownLeft,
    /// Layer shell scale, horizontal edge grip.
    ResizeLeftRight,
    /// Layer shell scale, vertical edge grip.
    ResizeUpDown,
    /// Layer shell rotation, in the ring outside a corner grip.
    Rotate,
    /// The layer shell's anchor marker.
    ShellAnchor,
    /// The Hand tool: the picture can be dragged from anywhere.
    Hand,
    /// The Zoom tool: click or drag out a rectangle.
    Zoom,
}

impl ViewerPointerHint {
    pub(super) fn cursor(self) -> CursorStyle {
        match self {
            Self::Empty => CursorStyle::Arrow,
            // The Zoom tool aims at a point, like the drawing tools do.
            // GPUI-CE has no magnifier cursor and no custom bitmaps.
            Self::Drawing | Self::PathTangent | Self::Zoom => CursorStyle::Crosshair,
            // GPUI-CE has no generic `Move` cursor. OpenHand communicates the
            // same grab-to-move affordance and matches the Node Editor. The
            // Hand tool is the literal case: the press closes it into
            // `ClosedHand` through `viewer_drag_cursor`.
            Self::MovableBody | Self::Hand => CursorStyle::OpenHand,
            // Both anchors are "a point you can pick up"; one glyph for both
            // keeps the promise consistent across overlays.
            Self::PathAnchor | Self::ShellAnchor => CursorStyle::PointingHand,
            Self::PenClose => CursorStyle::DragCopy,
            // The scale grips finally have a gesture behind them, which is
            // what `M1-correctness/pointer-feedback.md` was waiting for before
            // assigning `Resize*` (a cursor is a promise about what works).
            Self::ResizeUpLeftDownRight => CursorStyle::ResizeUpLeftDownRight,
            Self::ResizeUpRightDownLeft => CursorStyle::ResizeUpRightDownLeft,
            Self::ResizeLeftRight => CursorStyle::ResizeLeftRight,
            Self::ResizeUpDown => CursorStyle::ResizeUpDown,
            // GPUI-CE has no rotation cursor and no custom bitmaps, so the 24
            // built-ins have to supply a stand-in. `DragLink` is the only one
            // whose glyph carries a curved arrow — it reads as "turn" rather
            // than "move", and nothing else in the Viewer uses it.
            Self::Rotate => CursorStyle::DragLink,
        }
    }
}

/// The cursor a guide promises: it moves across itself and nowhere else, so the
/// glyph names the one axis the drag writes.
pub(super) fn guide_hint(axis: GuideAxis) -> ViewerPointerHint {
    match axis {
        GuideAxis::Vertical => ViewerPointerHint::ResizeLeftRight,
        GuideAxis::Horizontal => ViewerPointerHint::ResizeUpDown,
    }
}

pub(super) fn viewer_pointer_hint_transition(
    current: ViewerPointerHint,
    next: ViewerPointerHint,
    dragging: bool,
) -> Option<ViewerPointerHint> {
    (!dragging && current != next).then_some(next)
}

pub(super) fn viewer_drag_cursor(
    pan: bool,
    moving: bool,
    drawing_shape: bool,
    drawing_pen: bool,
    path_handle: Option<PathHandleKind>,
    held_hint: Option<ViewerPointerHint>,
) -> Option<CursorStyle> {
    // A shell grip and a guide both keep the cursor the pointer showed before
    // the press: the gesture is the one the hover promised, so changing the
    // glyph mid-drag would only unsay it.
    if let Some(hint) = held_hint {
        return Some(hint.cursor());
    }
    if pan || moving || path_handle == Some(PathHandleKind::Point) {
        Some(CursorStyle::ClosedHand)
    } else if drawing_shape || drawing_pen || path_handle.is_some() {
        Some(CursorStyle::Crosshair)
    } else {
        None
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ViewerBackgroundMode {
    #[default]
    Composition,
    Checkerboard,
    Solid,
}

/// The preview resolution factor as the toolbar names it.
///
/// While the effective factor differs from the selected one — which only
/// `VRES-4`'s adaptive downgrade can cause — **both** are shown, so a coarse
/// preview is never read as the factor the user asked for. When they agree,
/// only one is shown: a permanent `1/2 → 1/2` would train the user to ignore
/// exactly the signal that matters.
///
/// The pair is one locale key with placeholders rather than a `format!` of
/// translated fragments, because the order of the two is a language's choice
/// (`docs/dev/add-locale.md`). Public for the same reason
/// `properties::read_only_value` is: the lib unit tests run with an empty
/// i18n store, so the coverage lives in the `localized_display_text` binary.
pub fn resolution_label(selected: ViewerResolution, effective: ViewerResolution) -> String {
    if effective == selected {
        return t!(selected.label_key());
    }
    t!("viewer.resolution_effective")
        .replace("{selected}", &t!(selected.label_key()))
        .replace("{effective}", &t!(effective.label_key()))
}

impl ViewerBackgroundMode {
    pub(super) const ALL: [Self; 3] = [Self::Composition, Self::Checkerboard, Self::Solid];

    pub(super) fn label_key(self) -> &'static str {
        match self {
            Self::Composition => "viewer.background_composition",
            Self::Checkerboard => "viewer.background_checkerboard",
            Self::Solid => "viewer.background_solid",
        }
    }
}

/// One in-flight overlay handle drag. The context captured at press time is
/// what [`overlay::ViewerOverlay::drag`] reads, so every move recomputes the
/// edit from the original state instead of compounding onto its own preview.
#[derive(Clone)]
pub(super) struct OverlayHandleDrag {
    pub(super) handle: OverlayHandle,
    pub(super) press_context: OverlayContext,
    /// The zero-delta edit, kept so the gesture can tell whether its target
    /// still exists after another panel changes the document.
    pub(super) press_edit: OverlayEdit,
    pub(super) pointer_start: (f32, f32),
    pub(super) original_document: Document,
    /// Snap candidates and the shell's bbox at press time. `rect` is `None`
    /// for the grips that move a single point — they snap that point instead,
    /// through [`snap_target_for_handle`].
    pub(super) snap: SnapTarget,
    /// Invalidation the applied edits ask for, committed with the gesture.
    pub(super) invalidation: InvalidationHint,
    pub(super) changed: bool,
}

/// A guide being dragged out of a ruler or moved.
///
/// Creating and moving are the same gesture: a guide dragged out of a ruler is
/// inserted into the preview document at press time, so from the first move on
/// there is only ever "the guide at this index is being placed".
#[derive(Clone)]
pub(super) struct GuideDrag {
    pub(super) comp: CompId,
    /// Index into `Composition::guides`.
    pub(super) index: usize,
    pub(super) axis: GuideAxis,
    /// The guide's position when the gesture pressed.
    pub(super) origin: f32,
    pub(super) pointer_start: (f32, f32),
    /// Candidates, with this guide left out — a line is always within zero of
    /// itself, so leaving it in would pin the drag to its start.
    pub(super) lines: SnapLines,
    pub(super) original_document: Document,
    /// Whether this gesture created the guide. A new guide released back over
    /// the ruler leaves the document exactly as it was rather than committing
    /// an undo step for a guide the user put back.
    pub(super) created: bool,
    pub(super) changed: bool,
}

pub(super) struct ViewerContent {
    pub(super) image: Option<Arc<RenderImage>>,
    pub(super) gpu_frame: Option<GpuFrameBuffer>,
    pub(super) error: Option<SharedString>,
    pub(super) composition_resolution: Option<(u32, u32)>,
    /// The evaluated frame behind the picture, while the pixel readout is on
    /// (`INSP-3`). Blank and error frames have none — there is no composite to
    /// report values from.
    pub(super) linear: Option<Arc<FrameBuffer>>,
}

/// Split a published [`ViewerFrame`] into durable panel content. Black is
/// painted as a quad, so Blank and Error do not allocate composition-sized
/// textures.
pub(super) fn viewer_content(vf: ViewerFrame) -> ViewerContent {
    match vf {
        ViewerFrame::Frame {
            image,
            composition_resolution,
            linear,
        } => ViewerContent {
            // Already BGRA and already wrapped — the conversion ran on the
            // evaluation worker (HIGH-08).
            image: Some(image.into_image()),
            gpu_frame: None,
            error: None,
            composition_resolution: Some(composition_resolution),
            linear,
        },
        ViewerFrame::GpuFrame {
            frame,
            composition_resolution,
            linear,
        } => ViewerContent {
            image: None,
            gpu_frame: Some(frame),
            error: None,
            composition_resolution: Some(composition_resolution),
            linear,
        },
        ViewerFrame::Blank {
            composition_resolution,
        } => ViewerContent {
            image: None,
            gpu_frame: None,
            error: None,
            composition_resolution,
            linear: None,
        },
        ViewerFrame::Error {
            message,
            composition_resolution,
        } => ViewerContent {
            image: None,
            gpu_frame: None,
            error: Some(message),
            composition_resolution,
            linear: None,
        },
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Debug)]
pub(super) struct PathOverlay {
    /// Control points in composition space (the layer shell applied).
    pub(super) points: Vec<PathPoint>,
    pub(super) closed: bool,
    /// The shell is the identity, so composition space equals node-local
    /// space and a handle drag translates 1:1 into the `points` parameter.
    pub(super) shell_identity: bool,
}
