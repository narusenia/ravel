// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Embedded asset source: Ravel's own icons and startup artwork, with a
//! fallback to the gpui-component icon set.
//!
//! Ravel icons are vendored Lucide SVGs (ISC licensed, see
//! `assets/icons/LICENSE`) and small project-specific glyphs under
//! `assets/icons/`. Only icons that are actually used are embedded. The
//! `ui-design-impl` skill documents the vendoring procedure.
//!
//! `assets/splash/` holds the startup artwork [`crate::splash`] draws. It is
//! embedded rather than read from disk because the splash is the first thing
//! painted, before any path resolution has happened.

use std::borrow::Cow;

use gpui::{AssetSource, Result, SharedString};
use gpui_component::IconNamed;
use ravel_core::registry::NodeCategory;
use ravel_ui::panel::PanelKind;
use rust_embed::RustEmbed;

/// Ravel-vendored icons and the startup splash artwork, embedded at compile
/// time.
///
/// The splash pattern is deliberately narrow. `assets/splash/` also holds
/// `ravel-mark.svg`, the logo mark on its own, which is there for a future
/// application icon and is *not* what the splash draws — the mark is already
/// part of the artwork. `splash/*.png` leaves it out, so nothing in the binary
/// can start resolving it by accident and no unused bytes ride along.
#[derive(RustEmbed)]
#[folder = "../../assets"]
#[include = "icons/**/*.svg"]
#[include = "splash/*.png"]
struct RavelEmbed;

/// Serves Ravel icons first, then falls back to the gpui-component asset set
/// so built-in widget icons (chevrons, checks, …) resolve too.
pub struct RavelAssets;

impl AssetSource for RavelAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(file) = RavelEmbed::get(path) {
            return Ok(Some(file.data));
        }
        gpui_kit_assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut entries: Vec<SharedString> = RavelEmbed::iter()
            .filter(|p| p.starts_with(path))
            .map(|p| p.to_string().into())
            .collect();
        entries.extend(gpui_kit_assets::Assets.list(path)?);
        Ok(entries)
    }
}

/// Ravel-specific icons (vendored Lucide icons and project glyphs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RavelIcon {
    Outliner,
    NodeGraph,
    Timeline,
    Viewer,
    Dopesheet,
    Properties,
    MediaBin,
    CurveEditor,
    Waveform,
    Vectorscope,
    Histogram,
    Parade,
    TextEditor,
    ShaderEditor,
    LuaConsole,
    RenderQueue,
    AttributeSpreadsheet,
    /// Viewer toolbar: fit the composition to the panel.
    ZoomFit,
    /// Viewer toolbar: 100% (one comp pixel per screen pixel).
    ZoomActualSize,
    /// Viewer toolbar: proportional grid overlay.
    GridOverlay,
    /// Viewer toolbar: action/title safe-area overlay.
    SafeAreas,
    /// Viewer toolbar: rulers and user guides.
    Rulers,
    /// Viewer toolbar: selection bounding-box overlay.
    GeometryBounds,
    /// Viewer toolbar: geometry point markers.
    GeometryPoints,
    /// Viewer toolbar: geometry path outlines.
    GeometryPaths,
    /// Viewer toolbar: geometry attribute visualisation (arrows, index
    /// labels, group colours).
    GeometryAttributes,
    /// Viewer toolbar: field visualisation.
    FieldOverlay,
    /// Timeline transport: jump to the first frame.
    SkipBack,
    /// Timeline transport: step one frame backward.
    StepBack,
    /// Timeline transport: start playback.
    Play,
    /// Timeline transport: pause playback.
    Pause,
    /// Timeline transport: stop playback.
    Stop,
    /// Timeline transport: step one frame forward.
    StepForward,
    /// Timeline transport: jump to the final frame.
    SkipForward,
    /// Timeline zoom: fit the entire composition duration.
    TimelineFit,
    /// Timeline view switcher: layer bar view.
    TimelineBars,
    /// Curve graph: Bezier interpolation.
    InterpolationBezier,
    /// Curve graph: linear interpolation.
    InterpolationLinear,
    /// Curve graph: step interpolation.
    InterpolationStep,
    /// Node editor toolbar: the graph flows left to right.
    FlowHorizontal,
    /// Node editor toolbar: the graph flows top to bottom.
    FlowVertical,
    /// Node editor toolbar: auto-layout the nodes.
    AlignNodes,
    /// Node editor toolbar: show the parameter values in the node bodies.
    ParamValues,
    /// Keyframe toggle: no key at the current frame (hollow ◇).
    Diamond,
    /// Keyframe toggle: a key sits at the current frame (filled ◆).
    DiamondFilled,
    /// Port toggle: parameter not exposed as an input port (○).
    Circle,
    /// Port toggle: parameter exposed, no connection (◎).
    CircleDot,
    /// Port toggle: parameter exposed and driven by an edge (●).
    CircleFilled,
    /// Declaration toggle: parameter not part of the project's external
    /// contract (□).
    Square,
    /// Declaration toggle: parameter declared as a project input (■).
    SquareFilled,
    /// Tool toolbar: select tool (V).
    ToolSelect,
    /// Tool toolbar: pen tool (P).
    ToolPen,
    /// Tool toolbar: rectangle tool (R).
    ToolRect,
    /// Tool toolbar: ellipse tool (E).
    ToolEllipse,
    /// Tool toolbar: hand / pan tool (H).
    ToolHand,
    /// Tool toolbar: zoom tool (Z).
    ToolZoom,
    /// MediaBin row fallback: a still-image asset.
    MediaStill,
    /// Detached window title bar: keep the window above the others.
    AlwaysOnTop,
    /// Node header/menu: `constant`.
    NodeConstant,
    /// Node header/menu: `constant.color`.
    NodeConstantColor,
    /// Node header/menu: `constant.vec2`.
    NodeConstantVec2,
    /// Node header/menu: `constant.vec3`.
    NodeConstantVec3,
    /// Node header/menu: `constant.vec4`.
    NodeConstantVec4,
    /// Node header/menu: `media`.
    NodeMedia,
    /// Node header/menu: `layer.ref`.
    NodeLayerRef,
    NodeLayerInfo,
    NodeCompInfo,
    /// Node header/menu: `subnet`.
    NodeSubnet,
    /// Node header/menu: `merge`.
    NodeMerge,
    /// Node header/menu: `math.scalar`.
    NodeMathScalar,
    /// Node header/menu: `math.remap`.
    NodeMathRemap,
    /// Node header/menu: `math.curve`.
    NodeMathCurve,
    /// Node header/menu: `vector.construct.vec2`.
    NodeVectorConstructVec2,
    /// Node header/menu: `vector.construct.vec3`.
    NodeVectorConstructVec3,
    /// Node header/menu: `vector.construct.vec4`.
    NodeVectorConstructVec4,
    /// Node header/menu: `vector.split.*` (every arity).
    NodeVectorSplit,
    /// Node header/menu: `vector.swizzle.*` (every arity).
    NodeVectorSwizzle,
    /// Node header/menu: `vector.length`.
    NodeVectorLength,
    /// Node header/menu: `vector.normalize.*` (every arity).
    NodeVectorNormalize,
    /// Node header/menu: `vector.dot`.
    NodeVectorDot,
    /// Node header/menu: `vector.cross.*` (every arity).
    NodeVectorCross,
    /// Node header/menu: `geometry.transform`.
    NodeGeometryTransform,
    /// Node header/menu: `geometry.merge`.
    NodeGeometryMerge,
    /// Node header/menu: `geometry.connect`.
    NodeGeometryConnect,
    /// Node header/menu: `geometry.sort`.
    NodeGeometrySort,
    /// Node header/menu: `geometry.group_index`.
    NodeGeometryGroupIndex,
    /// Node header/menu: `geometry.repeat`.
    NodeGeometryRepeat,
    /// Node header/menu: `geometry.distribute`.
    NodeGeometryDistribute,
    /// Node header/menu: `geometry.bend`.
    NodeGeometryBend,
    /// Node header/menu: `geometry.twist`.
    NodeGeometryTwist,
    /// Node header/menu: `geometry.taper`.
    NodeGeometryTaper,
    /// Node header/menu: `geometry.blast`.
    NodeGeometryBlast,
    /// Node header/menu: `geometry.resample`.
    NodeGeometryResample,
    /// Node header/menu: `geometry.measure`.
    NodeGeometryMeasure,
    /// Node header/menu: `geometry.switch`.
    NodeGeometrySwitch,
    /// Node header/menu: `geometry.null`.
    NodeGeometryNull,
    /// Node header/menu: `geometry.iterate`.
    NodeGeometryIterate,
    NodeGeometryFromImage,
    /// Node header/menu: `mesh.box`.
    NodeMeshBox,
    /// Node header/menu: `mesh.sphere`.
    NodeMeshSphere,
    /// Node header/menu: `mesh.cylinder`.
    NodeMeshCylinder,
    /// Node header/menu: `mesh.plane`.
    NodeMeshPlane,
    /// Node header/menu: `mesh.import`.
    NodeMeshImport,
    /// Node header/menu: `scene.add`.
    NodeSceneAdd,
    /// Node header/menu: `scene.merge`.
    NodeSceneMerge,
    /// Node header/menu: `scene.camera`.
    NodeSceneCamera,
    /// Node header/menu: `scene.light`.
    NodeSceneLight,
    /// Node header/menu: `scene.render`.
    NodeSceneRender,
    /// Node header/menu: `blur`.
    NodeBlur,
    /// Node header/menu: `transform`.
    NodeTransform,
    /// Node header/menu: `color_correct`.
    NodeColorCorrect,
    /// Node header/menu: `comp.solid`.
    NodeCompSolid,
    /// Node header/menu: `comp.fill`.
    NodeCompFill,
    /// Node header/menu: `comp.tint`.
    NodeCompTint,
    /// Node header/menu: `comp.alpha`.
    NodeCompAlpha,
    /// Node header/menu: `comp.brightness_contrast`.
    NodeCompBrightnessContrast,
    /// Node header/menu: `comp.hue_saturation`.
    NodeCompHueSaturation,
    /// Node header/menu: `comp.levels`.
    NodeCompLevels,
    /// Node header/menu: `comp.curves`.
    NodeCompCurves,
    /// Node header/menu: `comp.lift_gamma_gain`.
    NodeCompLiftGammaGain,
    /// Node header/menu: `comp.hsl_curves`.
    NodeCompHslCurves,
    /// Node header/menu: `comp.directional_blur`.
    NodeCompDirectionalBlur,
    /// Node header/menu: `comp.radial_blur`.
    NodeCompRadialBlur,
    /// Node header/menu: `comp.sharpen`.
    NodeCompSharpen,
    /// Node header/menu: `comp.warp`.
    NodeCompWarp,
    /// Node header/menu: `comp.lens_distortion`.
    NodeCompLensDistortion,
    /// Node header/menu: `comp.ripple`.
    NodeCompRipple,
    /// Node header/menu: `comp.mirror`.
    NodeCompMirror,
    /// Node header/menu: `comp.tile`.
    NodeCompTile,
    /// Node header/menu: `comp.mask`.
    NodeCompMask,
    /// Node header/menu: `comp.key`.
    NodeCompKey,
    /// Node header/menu: `comp.gradient`.
    NodeCompGradient,
    /// Node header/menu: `comp.noise`.
    NodeCompNoise,
    /// Node header/menu: `comp.fractal`.
    NodeCompFractal,
    /// Node header/menu: `comp.checkerboard`.
    NodeCompCheckerboard,
    /// Node header/menu: `comp.glow`.
    NodeCompGlow,
    /// Node header/menu: `comp.drop_shadow`.
    NodeCompDropShadow,
    /// Node header/menu: `comp.stroke`.
    NodeCompStroke,
    /// Node header/menu: `comp.emboss`.
    NodeCompEmboss,
    /// Node header/menu: `comp.time_remap`.
    NodeCompTimeRemap,
    /// Node header/menu: `comp.freeze_frame`.
    NodeCompFreezeFrame,
    /// Node header/menu: `comp.frame_blend`.
    NodeCompFrameBlend,
    /// Node header/menu: `rasterize`.
    NodeRasterize,
    /// Node header/menu: `shape.rect`.
    NodeShapeRect,
    /// Node header/menu: `shape.ellipse`.
    NodeShapeEllipse,
    /// Node header/menu: `shape.polygon`.
    NodeShapePolygon,
    /// Node header/menu: `shape.star`.
    NodeShapeStar,
    /// Node header/menu: `shape.line`.
    NodeShapeLine,
    /// Node header/menu: `shape.grid`.
    NodeShapeGrid,
    /// Node header/menu: `shape.custom_path`.
    NodeShapeCustomPath,
    /// Node header/menu: `scatter.grid`.
    NodeScatterGrid,
    /// Node header/menu: `scatter.circular`.
    NodeScatterCircular,
    /// Node header/menu: `scatter.path_array`.
    NodeScatterPathArray,
    /// Node header/menu: `scatter.scatter`.
    NodeScatterScatter,
    /// Node header/menu: `scatter.points`.
    NodeScatterPoints,
    /// Node header/menu: `particle.simulate`.
    NodeParticleSimulate,
    /// Node header/menu: `attribute.set`.
    NodeAttributeSet,
    /// Node header/menu: `attribute.delete`.
    NodeAttributeDelete,
    /// Node header/menu: `attribute.promote`.
    NodeAttributePromote,
    /// Node header/menu: `attribute.transfer`.
    NodeAttributeTransfer,
    /// Node header/menu: `attribute.path_sample`.
    NodeAttributePathSample,
    /// Node header/menu: `attribute.curveu`.
    NodeAttributeCurveU,
    /// Node header/menu: `style.fill`.
    NodeStyleFill,
    /// Node header/menu: `style.stroke`.
    NodeStyleStroke,
    /// Node header/menu: `style.dash`.
    NodeStyleDash,
    /// Node header/menu: `field.noise`.
    NodeFieldNoise,
    /// Node header/menu: `field.direction_to`.
    NodeFieldDirectionTo,
    /// Node header/menu: `field.curl_noise`.
    NodeFieldCurlNoise,
    /// Node header/menu: `field.gradient`.
    NodeFieldGradient,
    /// Node header/menu: `field.radial`.
    NodeFieldRadial,
    /// Node header/menu: `field.falloff`.
    NodeFieldFalloff,
    /// Node header/menu: `field.curve_remap`.
    NodeFieldCurveRemap,
    /// Node header/menu: `field.ramp` and `color.ramp` — one icon for the
    /// ramp family, the way the vector arities share theirs.
    NodeFieldRamp,
    /// Node header/menu: `field.expression`.
    NodeFieldExpression,
    /// A parameter driven by an expression (Properties row badge). Shares the
    /// `field.expression` glyph: both mean "this value comes from a formula".
    Expression,
    /// Node header/menu: `field.add`.
    NodeFieldAdd,
    /// Node header/menu: `field.multiply`.
    NodeFieldMultiply,
    /// Node header/menu: `field.max`.
    NodeFieldMax,
    /// Node header/menu: `field.blend`.
    NodeFieldBlend,
    /// Node header/menu: `field.length`.
    NodeFieldLength,
    /// Node header/menu: `field.angle`.
    NodeFieldAngle,
    /// Node header/menu: `field.component`.
    NodeFieldComponent,
    /// Node header/menu: `field.compose.vec2`.
    NodeFieldComposeVec2,
    /// Node header/menu: `field.compose.vec3`.
    NodeFieldComposeVec3,
    /// Node header/menu: `field.compose.vec4`.
    NodeFieldComposeVec4,
    /// Node header/menu: `field.attribute`.
    NodeFieldAttribute,
    /// Node header/menu: `field.time`.
    NodeFieldTime,
    /// Node header/menu: `field.constant`.
    NodeFieldConstant,
    /// Node header/menu: `field.apply`.
    NodeFieldApply,
    /// Node header/menu: `text.font`.
    NodeTextFont,
    /// Node header/menu: `text.layout`.
    NodeTextLayout,
    /// Node header/menu: `text.to_path`.
    NodeTextToPath,
    /// Node header/menu: `text.on_path`.
    NodeTextOnPath,
    /// Category fallback: `NodeCategory::Geometry`.
    CategoryGeometry,
    /// Category fallback: `NodeCategory::Scene`.
    CategoryScene,
    /// Category fallback: `NodeCategory::Field`.
    CategoryField,
    /// Category fallback: `NodeCategory::Image`.
    CategoryImage,
    /// Category fallback: `NodeCategory::Color`.
    CategoryColor,
    /// Category fallback: `NodeCategory::Time`.
    CategoryTime,
    /// Category fallback: `NodeCategory::Utility`.
    CategoryUtility,
}

impl RavelIcon {
    pub fn for_panel(kind: PanelKind) -> Self {
        match kind {
            PanelKind::Outliner => Self::Outliner,
            PanelKind::NodeGraph => Self::NodeGraph,
            PanelKind::Timeline => Self::Timeline,
            PanelKind::Viewer => Self::Viewer,
            PanelKind::Dopesheet => Self::Dopesheet,
            PanelKind::Properties => Self::Properties,
            PanelKind::MediaBin => Self::MediaBin,
            PanelKind::CurveEditor => Self::CurveEditor,
            PanelKind::Waveform => Self::Waveform,
            PanelKind::Vectorscope => Self::Vectorscope,
            PanelKind::Histogram => Self::Histogram,
            PanelKind::Parade => Self::Parade,
            PanelKind::TextEditor => Self::TextEditor,
            PanelKind::ShaderEditor => Self::ShaderEditor,
            PanelKind::LuaConsole => Self::LuaConsole,
            PanelKind::RenderQueue => Self::RenderQueue,
            PanelKind::AttributeSpreadsheet => Self::AttributeSpreadsheet,
        }
    }

    pub fn for_tool(tool: ravel_ui::ToolKind) -> Self {
        match tool {
            ravel_ui::ToolKind::Select => Self::ToolSelect,
            ravel_ui::ToolKind::Pen => Self::ToolPen,
            ravel_ui::ToolKind::Rect => Self::ToolRect,
            ravel_ui::ToolKind::Ellipse => Self::ToolEllipse,
            // The node-header glyphs stand in for tool icons: the shapes are
            // the same and a second pair of assets would only drift.
            ravel_ui::ToolKind::Polygon => Self::NodeShapePolygon,
            ravel_ui::ToolKind::Star => Self::NodeShapeStar,
            ravel_ui::ToolKind::Hand => Self::ToolHand,
            ravel_ui::ToolKind::Zoom => Self::ToolZoom,
        }
    }

    /// Default icon of a node category; the fallback for node types without
    /// their own entry in [`RavelIcon::for_node_type`].
    pub fn for_category(category: NodeCategory) -> Self {
        match category {
            NodeCategory::Geometry => Self::CategoryGeometry,
            NodeCategory::Scene => Self::CategoryScene,
            NodeCategory::Field => Self::CategoryField,
            NodeCategory::Image => Self::CategoryImage,
            NodeCategory::Color => Self::CategoryColor,
            NodeCategory::Time => Self::CategoryTime,
            NodeCategory::Utility => Self::CategoryUtility,
        }
    }

    /// Icon of a node type, keyed on its template `type_key`.
    ///
    /// The category is passed in rather than derived from the `type_key`
    /// prefix because the taxonomy does not follow the prefixes (`blur`,
    /// `transform`, and `color_correct` are unprefixed Image/Color nodes and
    /// `layer.ref` is Utility): every caller — the header painter, the
    /// add-node menus, the Outliner — already holds the template's category.
    /// An unknown `type_key` (user-defined or future node) falls back to its
    /// category's default icon, or to the generic node icon when the category
    /// is unknown too, so a missing entry never breaks the build or the
    /// drawing.
    pub fn for_node_type(type_key: &str, category: Option<NodeCategory>) -> Self {
        match type_key {
            "constant" => Self::NodeConstant,
            "constant.color" => Self::NodeConstantColor,
            "constant.vec2" => Self::NodeConstantVec2,
            "constant.vec3" => Self::NodeConstantVec3,
            "constant.vec4" => Self::NodeConstantVec4,
            "media" => Self::NodeMedia,
            "layer.ref" => Self::NodeLayerRef,
            "layer.info" => Self::NodeLayerInfo,
            "comp.info" => Self::NodeCompInfo,
            "subnet" => Self::NodeSubnet,
            "merge" => Self::NodeMerge,
            "math.scalar" => Self::NodeMathScalar,
            "math.remap" => Self::NodeMathRemap,
            "math.curve" => Self::NodeMathCurve,
            "vector.construct.vec2" => Self::NodeVectorConstructVec2,
            "vector.construct.vec3" => Self::NodeVectorConstructVec3,
            "vector.construct.vec4" => Self::NodeVectorConstructVec4,
            // One icon per family: the arity is in the label, and the node
            // shape (output count) already reads as different.
            "vector.split.vec2" | "vector.split.vec3" | "vector.split.vec4" => {
                Self::NodeVectorSplit
            }
            "vector.swizzle.vec2" | "vector.swizzle.vec3" | "vector.swizzle.vec4" => {
                Self::NodeVectorSwizzle
            }
            "vector.length" => Self::NodeVectorLength,
            "vector.normalize.vec2" | "vector.normalize.vec3" | "vector.normalize.vec4" => {
                Self::NodeVectorNormalize
            }
            "vector.dot" => Self::NodeVectorDot,
            "vector.cross.vec2" | "vector.cross.vec3" => Self::NodeVectorCross,
            "geometry.transform" => Self::NodeGeometryTransform,
            "geometry.merge" => Self::NodeGeometryMerge,
            "geometry.connect" => Self::NodeGeometryConnect,
            "geometry.sort" => Self::NodeGeometrySort,
            "geometry.group_index" => Self::NodeGeometryGroupIndex,
            "geometry.repeat" => Self::NodeGeometryRepeat,
            "geometry.distribute" => Self::NodeGeometryDistribute,
            "geometry.bend" => Self::NodeGeometryBend,
            "geometry.twist" => Self::NodeGeometryTwist,
            "geometry.taper" => Self::NodeGeometryTaper,
            "geometry.blast" => Self::NodeGeometryBlast,
            "geometry.resample" => Self::NodeGeometryResample,
            "geometry.measure" => Self::NodeGeometryMeasure,
            "geometry.switch" => Self::NodeGeometrySwitch,
            "geometry.null" => Self::NodeGeometryNull,
            "geometry.iterate" => Self::NodeGeometryIterate,
            "geometry.from_image" => Self::NodeGeometryFromImage,
            "mesh.box" => Self::NodeMeshBox,
            "mesh.sphere" => Self::NodeMeshSphere,
            "mesh.cylinder" => Self::NodeMeshCylinder,
            "mesh.plane" => Self::NodeMeshPlane,
            "mesh.import" => Self::NodeMeshImport,
            "scene.add" => Self::NodeSceneAdd,
            "scene.merge" => Self::NodeSceneMerge,
            "scene.camera" => Self::NodeSceneCamera,
            "scene.light" => Self::NodeSceneLight,
            "scene.render" => Self::NodeSceneRender,
            "blur" => Self::NodeBlur,
            "transform" => Self::NodeTransform,
            "color_correct" => Self::NodeColorCorrect,
            "comp.solid" => Self::NodeCompSolid,
            "comp.fill" => Self::NodeCompFill,
            "comp.tint" => Self::NodeCompTint,
            "comp.alpha" => Self::NodeCompAlpha,
            "comp.brightness_contrast" => Self::NodeCompBrightnessContrast,
            "comp.hue_saturation" => Self::NodeCompHueSaturation,
            "comp.levels" => Self::NodeCompLevels,
            "comp.curves" => Self::NodeCompCurves,
            "comp.lift_gamma_gain" => Self::NodeCompLiftGammaGain,
            "comp.hsl_curves" => Self::NodeCompHslCurves,
            "comp.directional_blur" => Self::NodeCompDirectionalBlur,
            "comp.radial_blur" => Self::NodeCompRadialBlur,
            "comp.sharpen" => Self::NodeCompSharpen,
            "comp.warp" => Self::NodeCompWarp,
            "comp.lens_distortion" => Self::NodeCompLensDistortion,
            "comp.ripple" => Self::NodeCompRipple,
            "comp.mirror" => Self::NodeCompMirror,
            "comp.tile" => Self::NodeCompTile,
            "comp.mask" => Self::NodeCompMask,
            "comp.key" => Self::NodeCompKey,
            "comp.time_remap" => Self::NodeCompTimeRemap,
            "comp.freeze_frame" => Self::NodeCompFreezeFrame,
            "comp.frame_blend" => Self::NodeCompFrameBlend,
            "comp.gradient" => Self::NodeCompGradient,
            "comp.noise" => Self::NodeCompNoise,
            "comp.fractal" => Self::NodeCompFractal,
            "comp.checkerboard" => Self::NodeCompCheckerboard,
            "comp.glow" => Self::NodeCompGlow,
            "comp.drop_shadow" => Self::NodeCompDropShadow,
            "comp.stroke" => Self::NodeCompStroke,
            "comp.emboss" => Self::NodeCompEmboss,
            "rasterize" => Self::NodeRasterize,
            "shape.rect" => Self::NodeShapeRect,
            "shape.ellipse" => Self::NodeShapeEllipse,
            "shape.polygon" => Self::NodeShapePolygon,
            "shape.star" => Self::NodeShapeStar,
            "shape.line" => Self::NodeShapeLine,
            "shape.grid" => Self::NodeShapeGrid,
            "shape.custom_path" => Self::NodeShapeCustomPath,
            "scatter.grid" => Self::NodeScatterGrid,
            "scatter.circular" => Self::NodeScatterCircular,
            "scatter.path_array" => Self::NodeScatterPathArray,
            "scatter.scatter" => Self::NodeScatterScatter,
            "scatter.points" => Self::NodeScatterPoints,
            "particle.simulate" => Self::NodeParticleSimulate,
            "attribute.set" => Self::NodeAttributeSet,
            "attribute.delete" => Self::NodeAttributeDelete,
            "attribute.promote" => Self::NodeAttributePromote,
            "attribute.transfer" => Self::NodeAttributeTransfer,
            "attribute.path_sample" => Self::NodeAttributePathSample,
            "attribute.curveu" => Self::NodeAttributeCurveU,
            "style.fill" => Self::NodeStyleFill,
            "style.stroke" => Self::NodeStyleStroke,
            "style.dash" => Self::NodeStyleDash,
            "field.noise" => Self::NodeFieldNoise,
            "field.direction_to" => Self::NodeFieldDirectionTo,
            "field.curl_noise" => Self::NodeFieldCurlNoise,
            "field.gradient" => Self::NodeFieldGradient,
            "field.radial" => Self::NodeFieldRadial,
            "field.falloff" => Self::NodeFieldFalloff,
            "field.curve_remap" => Self::NodeFieldCurveRemap,
            "field.ramp" | "color.ramp" => Self::NodeFieldRamp,
            "field.expression" => Self::NodeFieldExpression,
            "field.add" => Self::NodeFieldAdd,
            "field.multiply" => Self::NodeFieldMultiply,
            "field.max" => Self::NodeFieldMax,
            "field.blend" => Self::NodeFieldBlend,
            // The field transforms share the glyphs of their value-domain
            // twins: `field.length` does to a column what `vector.length`
            // does to a wire value, and so on down the family.
            "field.length" => Self::NodeFieldLength,
            "field.angle" => Self::NodeFieldAngle,
            "field.component" => Self::NodeFieldComponent,
            "field.compose.vec2" => Self::NodeFieldComposeVec2,
            "field.compose.vec3" => Self::NodeFieldComposeVec3,
            "field.compose.vec4" => Self::NodeFieldComposeVec4,
            "field.attribute" => Self::NodeFieldAttribute,
            "field.time" => Self::NodeFieldTime,
            "field.constant" => Self::NodeFieldConstant,
            "field.apply" => Self::NodeFieldApply,
            "text.font" => Self::NodeTextFont,
            "text.layout" => Self::NodeTextLayout,
            "text.to_path" => Self::NodeTextToPath,
            "text.on_path" => Self::NodeTextOnPath,
            _ => category.map(Self::for_category).unwrap_or(Self::NodeGraph),
        }
    }
}

impl RavelIcon {
    /// The asset path of this icon.
    ///
    /// The inherent method is the one Ravel's own code calls. It exists
    /// because two traits want the same name: `ravel_widgets::IconPath` (for
    /// [`ravel_widgets::Icon`]) and `gpui_component::IconNamed` (for the
    /// components still borrowed). Both delegate here, and a call site that
    /// says `.icon_path()` is unambiguous with either or both in scope.
    pub fn icon_path(self) -> SharedString {
        match self {
            Self::Outliner => "icons/node-tree.svg",
            Self::NodeGraph => "icons/flow-chart.svg",
            Self::Timeline => "icons/stack-line.svg",
            Self::Viewer => "icons/slideshow-3-line.svg",
            Self::Dopesheet => "icons/ravel-diamond.svg",
            Self::Properties => "icons/equalizer-3-line.svg",
            Self::MediaBin => "icons/folder-video-line.svg",
            Self::CurveEditor => "icons/ravel-curve-editor.svg",
            Self::Waveform => "icons/voiceprint-line.svg",
            Self::Vectorscope => "icons/focus-3-line.svg",
            Self::Histogram => "icons/bar-chart-line.svg",
            Self::Parade => "icons/bar-chart-grouped-line.svg",
            Self::TextEditor => "icons/text.svg",
            Self::ShaderEditor => "icons/code-s-slash-line.svg",
            Self::LuaConsole => "icons/terminal-box-line.svg",
            Self::RenderQueue => "icons/movie-2-line.svg",
            Self::AttributeSpreadsheet => "icons/table-line.svg",
            Self::ZoomFit => "icons/fullscreen-line.svg",
            Self::ZoomActualSize => "icons/aspect-ratio-line.svg",
            Self::GridOverlay => "icons/grid-line.svg",
            Self::SafeAreas => "icons/artboard-2-line.svg",
            Self::Rulers => "icons/ruler-line.svg",
            Self::GeometryBounds => "icons/shape-line.svg",
            Self::GeometryPoints => "icons/record-circle-line.svg",
            Self::GeometryPaths => "icons/ravel-geometry-paths.svg",
            Self::GeometryAttributes => "icons/price-tag-3-line.svg",
            Self::FieldOverlay => "icons/windy-line.svg",
            Self::SkipBack => "icons/rewind-start-line.svg",
            Self::StepBack => "icons/skip-back-line.svg",
            Self::Play => "icons/play-line.svg",
            Self::Pause => "icons/pause-line.svg",
            Self::Stop => "icons/stop-line.svg",
            Self::StepForward => "icons/skip-forward-line.svg",
            Self::SkipForward => "icons/forward-end-line.svg",
            Self::TimelineFit => "icons/expand-horizontal-line.svg",
            Self::TimelineBars => "icons/ravel-timeline-bars.svg",
            Self::InterpolationBezier => "icons/ravel-interpolation-bezier.svg",
            Self::InterpolationLinear => "icons/ravel-interpolation-linear.svg",
            Self::InterpolationStep => "icons/ravel-interpolation-step.svg",
            Self::FlowHorizontal => "icons/arrow-left-right-line.svg",
            Self::FlowVertical => "icons/arrow-up-down-line.svg",
            Self::AlignNodes => "icons/align-item-horizontal-center-line.svg",
            Self::ParamValues => "icons/list-view.svg",
            Self::Diamond => "icons/ravel-diamond.svg",
            Self::DiamondFilled => "icons/ravel-diamond-filled.svg",
            Self::Circle => "icons/circle-line.svg",
            Self::CircleDot => "icons/record-circle-line.svg",
            Self::CircleFilled => "icons/circle-fill.svg",
            Self::Square => "icons/square-line.svg",
            Self::SquareFilled => "icons/square-fill.svg",
            Self::ToolSelect => "icons/cursor-line.svg",
            Self::ToolPen => "icons/pen-nib-line.svg",
            Self::ToolRect => "icons/rectangle-line.svg",
            Self::ToolEllipse => "icons/circle-line.svg",
            Self::ToolHand => "icons/hand.svg",
            Self::ToolZoom => "icons/zoom-in-line.svg",
            Self::MediaStill => "icons/image-line.svg",
            Self::AlwaysOnTop => "icons/pushpin-2-line.svg",
            Self::NodeConstant => "icons/equal-line.svg",
            Self::NodeConstantColor => "icons/palette-line.svg",
            Self::NodeConstantVec2 => "icons/ravel-vec2.svg",
            Self::NodeConstantVec3 => "icons/ravel-vec3.svg",
            Self::NodeConstantVec4 => "icons/apps-2-line.svg",
            Self::NodeMedia => "icons/film-line.svg",
            Self::NodeLayerRef => "icons/ravel-layer-ref.svg",
            Self::NodeLayerInfo => "icons/ravel-layer-info.svg",
            // The composition itself: the frame everything else sits in.
            Self::NodeCompInfo => "icons/ravel-comp-info.svg",
            Self::NodeSubnet => "icons/instance-line.svg",
            Self::NodeMerge => "icons/git-merge-line.svg",
            Self::NodeMathScalar => "icons/calculator-line.svg",
            Self::NodeMathRemap => "icons/ravel-remap.svg",
            Self::NodeMathCurve => "icons/ravel-curve-editor.svg",
            Self::NodeVectorConstructVec2 => "icons/ravel-vec2.svg",
            Self::NodeVectorConstructVec3 => "icons/ravel-vec3.svg",
            Self::NodeVectorConstructVec4 => "icons/apps-2-line.svg",
            Self::NodeVectorSplit => "icons/git-fork-line.svg",
            Self::NodeVectorSwizzle => "icons/shuffle-line.svg",
            Self::NodeVectorLength => "icons/expand-width-line.svg",
            Self::NodeVectorNormalize => "icons/ravel-normalize.svg",
            Self::NodeVectorDot => "icons/record-circle-line.svg",
            Self::NodeVectorCross => "icons/close-line.svg",
            Self::NodeGeometryTransform => "icons/drag-move-line.svg",
            Self::NodeGeometryMerge => "icons/ravel-geometry-merge.svg",
            Self::NodeGeometryConnect => "icons/share-line.svg",
            Self::NodeGeometrySort => "icons/sort-asc.svg",
            Self::NodeGeometryGroupIndex => "icons/hashtag.svg",
            Self::NodeGeometryRepeat => "icons/file-copy-line.svg",
            Self::NodeGeometryDistribute => "icons/ravel-geometry-distribute.svg",
            Self::NodeGeometryBend => "icons/arrow-turn-forward-line.svg",
            Self::NodeGeometryTwist => "icons/clockwise-line.svg",
            Self::NodeGeometryTaper => "icons/ravel-geometry-taper.svg",
            Self::NodeGeometryBlast => "icons/ravel-geometry-blast.svg",
            Self::NodeGeometryResample => "icons/ravel-geometry-resample.svg",
            Self::NodeGeometryMeasure => "icons/ruler-2-line.svg",
            Self::NodeGeometrySwitch => "icons/toggle-line.svg",
            Self::NodeGeometryNull => "icons/indeterminate-circle-line.svg",
            Self::NodeGeometryIterate => "icons/loop-right-line.svg",
            Self::NodeGeometryFromImage => "icons/landscape-line.svg",
            Self::NodeMeshBox => "icons/box-3-line.svg",
            Self::NodeMeshSphere => "icons/ravel-mesh-sphere.svg",
            Self::NodeMeshCylinder => "icons/ravel-mesh-cylinder.svg",
            Self::NodeMeshPlane => "icons/ravel-mesh-plane.svg",
            Self::NodeMeshImport => "icons/import-line.svg",
            Self::NodeSceneAdd => "icons/ravel-scene-add.svg",
            Self::NodeSceneMerge => "icons/ravel-scene-merge.svg",
            Self::NodeSceneCamera => "icons/vidicon-line.svg",
            Self::NodeSceneLight => "icons/lightbulb-line.svg",
            Self::NodeSceneRender => "icons/clapperboard-line.svg",
            Self::NodeBlur => "icons/drop-line.svg",
            Self::NodeTransform => "icons/drag-move-2-line.svg",
            Self::NodeColorCorrect => "icons/contrast-2-line.svg",
            Self::NodeCompSolid => "icons/square-fill.svg",
            Self::NodeCompFill => "icons/paint-line.svg",
            Self::NodeCompTint => "icons/palette-line.svg",
            Self::NodeCompAlpha => "icons/ravel-comp-alpha.svg",
            Self::NodeCompBrightnessContrast => "icons/contrast-line.svg",
            Self::NodeCompHueSaturation => "icons/color-filter-line.svg",
            Self::NodeCompLevels => "icons/bar-chart-line.svg",
            Self::NodeCompCurves => "icons/ravel-curve-editor.svg",
            Self::NodeCompLiftGammaGain => "icons/equalizer-line.svg",
            Self::NodeCompHslCurves => "icons/pulse-line.svg",
            Self::NodeCompDirectionalBlur => "icons/ravel-comp-directional-blur.svg",
            Self::NodeCompRadialBlur => "icons/loader-line.svg",
            Self::NodeCompSharpen => "icons/ravel-comp-sharpen.svg",
            Self::NodeCompWarp => "icons/ravel-comp-warp.svg",
            Self::NodeCompLensDistortion => "icons/camera-lens-line.svg",
            Self::NodeCompRipple => "icons/ravel-comp-ripple.svg",
            Self::NodeCompMirror => "icons/flip-horizontal-line.svg",
            Self::NodeCompTile => "icons/layout-grid-line.svg",
            Self::NodeCompMask => "icons/crop-line.svg",
            Self::NodeCompKey => "icons/filter-line.svg",
            Self::NodeCompTimeRemap => "icons/speed-line.svg",
            Self::NodeCompFreezeFrame => "icons/snowflake-line.svg",
            Self::NodeCompFrameBlend => "icons/film-line.svg",
            Self::NodeCompGradient => "icons/ravel-gradient.svg",
            Self::NodeCompNoise => "icons/ravel-noise.svg",
            Self::NodeCompFractal => "icons/ravel-fractal.svg",
            Self::NodeCompCheckerboard => "icons/ravel-checkerboard.svg",
            Self::NodeCompGlow => "icons/sparkling-line.svg",
            Self::NodeCompDropShadow => "icons/shadow-line.svg",
            Self::NodeCompStroke => "icons/brush-line.svg",
            Self::NodeCompEmboss => "icons/contrast-drop-line.svg",
            Self::NodeRasterize => "icons/image-download-line.svg",
            Self::NodeShapeRect => "icons/rectangle-line.svg",
            Self::NodeShapeEllipse => "icons/circle-line.svg",
            Self::NodeShapePolygon => "icons/pentagon-line.svg",
            Self::NodeShapeStar => "icons/star-line.svg",
            Self::NodeShapeLine => "icons/ravel-shape-line.svg",
            // Shares the lattice glyph with `scatter.grid`: both are grids,
            // and the vendored set has no second one.
            Self::NodeShapeGrid => "icons/grid-line.svg",
            Self::NodeShapeCustomPath => "icons/pen-nib-line.svg",
            Self::NodeScatterGrid => "icons/grid-line.svg",
            Self::NodeScatterCircular => "icons/ravel-scatter-circular.svg",
            Self::NodeScatterPathArray => "icons/route-line.svg",
            Self::NodeScatterScatter => "icons/bubble-chart-line.svg",
            Self::NodeScatterPoints => "icons/git-commit-line.svg",
            Self::NodeParticleSimulate => "icons/ravel-particle-simulate.svg",
            Self::NodeAttributeSet => "icons/price-tag-3-line.svg",
            Self::NodeAttributeDelete => "icons/eraser-line.svg",
            Self::NodeAttributePromote => "icons/arrow-up-double-line.svg",
            Self::NodeAttributeTransfer => "icons/ravel-attribute-transfer.svg",
            Self::NodeAttributePathSample => "icons/ravel-attribute-path-sample.svg",
            Self::NodeAttributeCurveU => "icons/ravel-attribute-curve-u.svg",
            // The style family shares glyphs with the nodes it is closest to:
            // `field.apply` (which modulates the same attributes) and
            // `shape.custom_path` (whose outline is what a stroke draws).
            Self::NodeStyleFill => "icons/paint-line.svg",
            Self::NodeStyleStroke => "icons/mark-pen-line.svg",
            Self::NodeStyleDash => "icons/separator.svg",
            Self::NodeFieldNoise => "icons/ravel-noise.svg",
            Self::NodeFieldDirectionTo => "icons/navigation-line.svg",
            Self::NodeFieldCurlNoise => "icons/ravel-field-curl-noise.svg",
            Self::NodeFieldGradient => "icons/ravel-gradient.svg",
            Self::NodeFieldRadial => "icons/focus-2-line.svg",
            Self::NodeFieldFalloff => "icons/ravel-field-falloff.svg",
            Self::NodeFieldCurveRemap => "icons/ravel-curve-editor.svg",
            // A ramp is the colour node of the field family; it shares the
            // palette glyph with the Color category rather than vendoring a
            // near-identical gradient icon.
            Self::NodeFieldRamp => "icons/ravel-gradient.svg",
            Self::NodeFieldExpression => "icons/formula.svg",
            Self::Expression => "icons/formula.svg",
            Self::NodeFieldAdd => "icons/add-line.svg",
            Self::NodeFieldMultiply => "icons/close-line.svg",
            Self::NodeFieldMax => "icons/skip-up-line.svg",
            Self::NodeFieldBlend => "icons/contrast-line.svg",
            Self::NodeFieldLength => "icons/expand-width-line.svg",
            // A sweep from a centre reads as an angle; the vendored set has
            // no protractor.
            Self::NodeFieldAngle => "icons/compasses-2-line.svg",
            Self::NodeFieldComponent => "icons/git-fork-line.svg",
            Self::NodeFieldComposeVec2 => "icons/ravel-vec2.svg",
            Self::NodeFieldComposeVec3 => "icons/ravel-vec3.svg",
            Self::NodeFieldComposeVec4 => "icons/apps-2-line.svg",
            Self::NodeFieldAttribute => "icons/price-tag-3-line.svg",
            // The clock the Time category is already drawn with, and an
            // equals sign for the constant.
            Self::NodeFieldTime => "icons/timer-line.svg",
            Self::NodeFieldConstant => "icons/equal-line.svg",
            Self::NodeFieldApply => "icons/ravel-field-apply.svg",
            // The same glyph the Text Editor panel uses: a letterform is what
            // a font is, in both places.
            Self::NodeTextFont => "icons/font-size.svg",
            Self::NodeTextLayout => "icons/align-left.svg",
            Self::NodeTextToPath => "icons/ravel-text-to-path.svg",
            // The same glyph `attribute.path_sample` uses: both walk arc
            // length along a path.
            Self::NodeTextOnPath => "icons/route-line.svg",
            Self::CategoryGeometry => "icons/shapes-line.svg",
            Self::CategoryScene => "icons/box-3-line.svg",
            Self::CategoryField => "icons/windy-line.svg",
            Self::CategoryImage => "icons/image-line.svg",
            Self::CategoryColor => "icons/color-filter-line.svg",
            Self::CategoryTime => "icons/time-line.svg",
            Self::CategoryUtility => "icons/wrench-line.svg",
        }
        .into()
    }
}

impl ravel_widgets::IconPath for RavelIcon {
    fn icon_path(self) -> SharedString {
        RavelIcon::icon_path(self)
    }
}

impl IconNamed for RavelIcon {
    fn path(self) -> SharedString {
        RavelIcon::icon_path(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ravel_widgets::UiIcon;

    #[test]
    fn every_panel_icon_is_embedded() {
        for kind in PanelKind::ALL {
            let path = RavelIcon::for_panel(kind).icon_path();
            assert!(
                RavelEmbed::get(path.as_ref()).is_some(),
                "missing embedded icon for {kind:?}: {path}"
            );
        }
    }

    /// Every built-in node template resolves to its own embedded icon —
    /// a typo'd `type_key` would silently fall back to the category
    /// default, so the test asserts the explicit entry, not just
    /// embeddability.
    #[test]
    fn every_node_template_icon_is_embedded() {
        let mut registry = ravel_core::registry::NodeRegistry::new();
        ravel_core::registry::builtin::register_builtins(&mut registry);
        for template in registry.all_templates() {
            let icon = RavelIcon::for_node_type(&template.type_key, Some(template.category));
            assert_ne!(
                icon,
                RavelIcon::for_category(template.category),
                "{} fell back to its category default — is the type_key in for_node_type?",
                template.type_key
            );
            let path = icon.path();
            assert!(
                RavelEmbed::get(path.as_ref()).is_some(),
                "missing embedded icon for {}: {path}",
                template.type_key
            );
        }
    }

    /// An unknown `type_key` (user-defined or future node) falls back to
    /// the category default, and to the generic node icon when even the
    /// category is unknown.
    #[test]
    fn unknown_node_type_falls_back_to_category_default() {
        assert_eq!(
            RavelIcon::for_node_type("user.my_node", Some(NodeCategory::Field)),
            RavelIcon::for_category(NodeCategory::Field)
        );
        assert_eq!(
            RavelIcon::for_node_type("user.my_node", Some(NodeCategory::Geometry)),
            RavelIcon::for_category(NodeCategory::Geometry)
        );
        assert_eq!(
            RavelIcon::for_node_type("user.my_node", None),
            RavelIcon::NodeGraph
        );
    }

    #[test]
    fn every_category_icon_is_embedded() {
        for category in [
            NodeCategory::Geometry,
            NodeCategory::Scene,
            NodeCategory::Field,
            NodeCategory::Image,
            NodeCategory::Color,
            NodeCategory::Time,
            NodeCategory::Utility,
        ] {
            let path = RavelIcon::for_category(category).path();
            assert!(
                RavelEmbed::get(path.as_ref()).is_some(),
                "missing embedded category icon for {category:?}: {path}"
            );
        }
    }

    /// Every shape-named glyph resolves, wherever it lives. Nine of the
    /// fourteen exist only in `gpui-kit-assets`, so this is also the test that
    /// the fallback chain in [`RavelAssets::load`] still reaches it — drop
    /// that fallback and nine icons go blank with no other complaint.
    #[test]
    fn every_ui_glyph_resolves_through_the_asset_source() {
        for icon in UiIcon::ALL {
            let path = icon.icon_path();
            let loaded = RavelAssets
                .load(path.as_ref())
                .unwrap_or_else(|e| panic!("loading {path}: {e}"));
            assert!(loaded.is_some(), "no asset for {icon:?} at {path}");
        }
    }

    #[test]
    fn timeline_transport_icons_are_embedded() {
        for icon in [
            RavelIcon::SkipBack,
            RavelIcon::StepBack,
            RavelIcon::Play,
            RavelIcon::Pause,
            RavelIcon::Stop,
            RavelIcon::StepForward,
            RavelIcon::SkipForward,
            RavelIcon::TimelineFit,
            RavelIcon::TimelineBars,
            RavelIcon::InterpolationBezier,
            RavelIcon::InterpolationLinear,
            RavelIcon::InterpolationStep,
            RavelIcon::FlowHorizontal,
            RavelIcon::FlowVertical,
            RavelIcon::AlignNodes,
            RavelIcon::ParamValues,
        ] {
            let path = icon.path();
            assert!(
                RavelEmbed::get(path.as_ref()).is_some(),
                "missing embedded timeline icon: {path}"
            );
        }
    }

    #[test]
    fn window_chrome_icons_are_embedded() {
        let path = RavelIcon::AlwaysOnTop.path();
        assert!(
            RavelEmbed::get(path.as_ref()).is_some(),
            "missing embedded window chrome icon: {path}"
        );
    }

    /// Every tool has an icon of its own, and it is embedded.
    ///
    /// The toolbar is a row of glyphs with no text, so two tools sharing one
    /// makes the strip unreadable — and a missing file renders as nothing at
    /// all. The tools come from the command table so a new one is covered
    /// without being listed again.
    #[test]
    fn every_tool_has_its_own_embedded_icon() {
        let mut seen = std::collections::HashSet::new();
        for tool in ravel_ui::command::CommandId::all().filter_map(ravel_ui::ToolKind::from_command)
        {
            let icon = RavelIcon::for_tool(tool);
            let path = icon.path();
            assert!(
                seen.insert(path.clone()),
                "{tool:?} shares its icon with another tool: {path}"
            );
            assert!(
                RavelEmbed::get(path.as_ref()).is_some(),
                "missing embedded icon for {tool:?}: {path}"
            );
        }
        assert_eq!(seen.len(), 8, "a tool fell out of the command table");
    }

    #[test]
    fn license_is_vendored_alongside_icons() {
        // ISC attribution must travel with the vendored SVGs.
        assert!(
            std::path::Path::new(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../assets/icons/LICENSE"
            ))
            .exists()
        );
    }
}
