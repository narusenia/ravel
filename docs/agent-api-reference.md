# Ravel API map for coding agents

An entry index: which crate and module to open for a task, and the one or two
types to start from. It carries no signatures. **The source is authoritative**;
read the module, or run `cargo doc -p <crate> --no-deps --open`, for the real
shapes. Paths are workspace-relative. Behaviour lives in
`docs/specifications/`, what works today in `docs/ui-impl-status.md`, and
the how-to checklists in `docs/dev/`.

## Cross-cutting conventions

- **Immutability**: `Graph` mutations return a new `Graph` (`imbl` + `Arc`
  structural sharing). Never mutate a graph in place.
- **Undo**: `UndoStack<T>` snapshots whole states; a graph / composition edit
  is atomic per snapshot.
- **Data flow**: everything crossing a node port implements `NodeData` and is
  matched by `DataTypeId`.
- **Compositing**: FrameBuffers are straight (unpremultiplied) alpha, RGBA f32.
- **Time**: animation keyframes live in layer-local frames; the network
  boundary node (`comp.network`) rewrites the `EvalContext` to
  `comp_frame - start_frame + in_frame`.
- **i18n**: user-visible text goes through `t!` / `ravel_i18n::translate`,
  with entries in `assets/locales/{en,ja}.toml`. Headless layers emit locale
  keys; the GPUI layer translates at render.
- **Verification**: `mise run check`; `scripts/review-gate.sh --mark` records
  the pre-PR review marker.

## ravel-core

Graph, evaluator, data model, runtimes. Depends on no other Ravel crate.

| Module | Entry points | Notes |
|---|---|---|
| `id` | `NodeId` `EdgeId` `CompId` `LayerId` `AssetId` | u64 newtypes; `AssetId::UNSET` references nothing |
| `types` | `NodeData` `DataTypeId` `FrameBuffer` `ParameterValue` | data types and the category traits |
| `color` | colour spaces, transfer functions, the one quantiser | `CM-1`; no other code quantises pixels |
| `cache_budget` | the memory budget authority | `CACHE-3` |
| `graph` | `Graph` `Node` `Edge` `NodeMetadata` | immutable DAG, `imbl` structural sharing |
| `eval` | `Evaluator` `EvalContext` | pull evaluation with dirty notification; `eval/sim.rs` is stateful simulation |
| `animation` | `AnimationChannel` `IntChannel` `KeyframeCurve` `IntKeyframeCurve` `StepCurve` | channels, exact integer channels, interpolation, blending |
| `expression` | `Scope` `Program` | the expression language: lexer, parser, vocabulary, highlight |
| `param_curve` `param_ramp` | `CurveParam` `RampParam` | scalar transfer curves; colour ramps |
| `edit` | `EditOp` and its apply path | typed edit operations on a `Document`; `docs/dev/add-edit-operation.md` |
| `exposed` | exposed-parameter declarations | apply and listing; `REQ-PROJ-006` |
| `subgraph_template` | reusable subnet templates | the serialisable form |
| `composition` | `Document` `Composition` `Layer` | layer-network model; compile of the shell chain; version upgrade passes (`*_upgrade.rs`) |
| `network` | `net.in` / `net.out` conventions | `REQ-LAYER-002` |
| `geometry` | `Geometry` attribute container, fields | attributes, containers, field WGSL, triangulation, deform |
| `scene` | cameras, lights, matrices | 3D scenes |
| `text` | font resolution and layout | `REQ-MOGRAPH-004` |
| `registry` | `NodeRegistry` `NodeTemplate` | template model and minimal editing/migration contract (`registry/builtin.rs`) |
| `undo` | `UndoStack` | undo/redo |
| `media` | encode types | shared encode request types |
| `runtime` | `EvalService` `FrameCache` render worker, playback clock | background evaluation, output-stage frame cache (`CACHE-5`), render queue, transport |
| `logging` | tracing setup (behind the off-by-default `logging` feature; `ravel-app` and `ravel-cli` enable it) | |

## ravel-nodes

Built-in node templates, CPU/GPU processors, and WGSL shaders. Adding one:
`docs/dev/add-node.md`. `builtin` + `registry` register 142 types as paired
`(NodeTemplate, ProcessorFactory)` entries alongside plugin-ready `ProcessorRegistry`.

| Module | Family |
|---|---|
| `registry` `builtin` `keys` | `NodeCatalog`, `ProcessorRegistry`, `BuiltinNode`, `register_builtins` (142 types), shared node/param key constants |
| `constant` `math` `vector` `color` `color_correct` `blur` `merge` `transform` `style` | scalar / vector / image basics |
| `comp/` | layer-compositing effects (matte, key, grade, distort, stylize, tile, time, solid, ...) |
| `shape/` `rasterize/` `scatter/` `field/` `attribute/` | procedural geometry |
| `geometry` `geometry_ops` `mesh_primitives` `iterate` `particle` | geometry operators and simulation |
| `scene` `scene_render/` `model/` | 3D scene build, render, OBJ / glTF import |
| `text` | text and text-on-path |
| `media` `layer_ref` `layer_info` `comp_info` `subnet` `net` | document-facing nodes |
| `display` | `DisplayTransform` (linear to display, `CM-7`) |
| `eval_hooks` `gpu_util` | `GpuEvalHooks`; GPU/CPU residency helpers (`ensure_cpu`, `ensure_gpu`) |
| `transform_section` | the shared transform parameter section |
| `shaders/` | WGSL sources |

## ravel-gpu

Shared wgpu device and compute / raster plumbing.

| Module | Entry points |
|---|---|
| `device` | the shared device and queue |
| `compute` `raster` `dispatch` `binding` | `ComputePipeline`, `RasterPipeline`, workgroup helpers |
| `shader` `translate` | `ShaderManager`, `validate_wgsl`, `translate_wgsl` |
| `texture_pool` `buffer_pool` `texture_desc` | `TexturePool`, `BufferPool`, `LruBudget` |
| `frame` `geometry` `scene_pass` | `GpuFrameBuffer`, `GpuGeometry`, scene passes |
| `transfer` `staging` `interop` | upload / readback, platform texture sharing |
| `vram_allowance` | `VramAllowance` |
| `error` | `GpuError` |

## ravel-media

FFmpeg-backed decode / encode, plus the FFmpeg-free render writers.

| Module | Entry points |
|---|---|
| `decoder` `format` `color_probe` `audio_sample` | decode, format detection, colour probing |
| `image_seq` | image-sequence input |
| `encoder` `encode/` | encoders; `encode/sequence.rs` (PNG / EXR sequences) and `encode/wav.rs` (`WavWriter`) need no FFmpeg; `encode/probe.rs` reports availability |
| `hwaccel/` | hardware decode devices and transfer |
| `frame_cache` | decoded-frame cache |
| `error` | error type |

## ravel-audio

Mixing and offline mixdown; CPAL output sits behind the default-on `playback` feature.

| Module | Entry points |
|---|---|
| `mixer` | `Mixer` `Track` `TrackGain` |
| `engine` `device` | `AudioEngine` `AudioCommand`, `OutputConfig` |
| `mixdown` | document to mixer-track mapping |
| `offline` | offline range mixdown used by a render |
| `export` | shared offline soundtrack staging and atomic WAV export (`prepare_soundtrack`, `PendingAudio`, `PreparedAudio`) |
| `resampler` `effects` `sync` `waveform` | resampling, effects, `SyncClock`, `WaveformData` |

## ravel-i18n

One file, `crates/ravel-i18n/src/lib.rs`: `init`, `translate`, `set_locale`,
`current_locale`, `available_locales`, `locale_display_name`, and the `t!`
macro. Locale data is `assets/locales/*.toml`; recipe in
`docs/dev/add-locale.md`.

## ravel-ui

Headless shell state (no GPUI).

| Module | Entry points |
|---|---|
| `shell` | `AppShell` `CommandOutcome`; the command path |
| `command` | `CommandId` `ToolKind` |
| `keybindings` | `KeyBindings` `KeyChord` and the parser |
| `menu` `panel` `preset` `layout` `layout_doc` `window` | menus, panel kinds, workspace presets, layout document, window placement |
| `document` `invalidation` | document handle, invalidation hints |
| `properties/` | property model per target (node, layer, composition, exposed, expression, media asset) |
| `panels/` | headless panel models (timeline, viewer, outliner, media bin, render queue, attribute spreadsheet, layer selection) |
| `node_editor` `node_search` `node_locale` | graph editor model, palette ranking, locale keys for nodes |
| `keyframes` `export` | keyframe editing, export request types |

## ravel-dock

Docking UI for the v2 layout model; `examples/gallery` runs it without the app.

| Module | Entry points |
|---|---|
| `dock` | `DockRoot` `DockEvent` `AreaAction` |
| `content` | `PaneContent` |
| `layout_math` `path` | `DropZone`, split / tab geometry and paths |

## ravel-widgets

Ravel's own widgets and the design tokens. Checklist: `docs/dev/add-widget.md`.

| Module | Entry points |
|---|---|
| `tokens` `theme` | design tokens, `ActiveTokens` |
| `button` `checkbox` `input` `menu` `number_input` `scrub_input` `tooltip` `icon` | basic parts (`Button` `Checkbox` `DropdownMenu` `Menu` `MenuButton` `MenuItem` `Input` `NumberInput` `ScrubInput` `Icon`) and `init` |
| `color_picker` | `ColorPicker` |
| `curve_editor` `curve_view` `param_curve_editor` `param_ramp_editor` | curve / ramp editor geometry and parts |
| `expression_editor` `expression_completion` | expression editor and completion |
| `fonts` | bundled font registration |

## ravel-project

The `.ravprj` container and the settings layers.

| Module | Entry points |
|---|---|
| `container` `manifest` `graph_doc` | the container, its manifest, the document body |
| `migration` | format migration, run on load |
| `settings` | the settings layers (`default`, `global`, `project`) |
| `ui_state` | `ui_state.json` |
| `paths` `atomic_write` `timestamp` | path resolution, atomic writes |
| `subgraph_template` | `*.ravtpl` read / write |

Persistence checklist: `docs/dev/persistence.md`.

## ravel-app

GPUI host, windows, docking and the concrete panels.
Rules: `.agents/rules/gpui.md`.

| Module | Entry points |
|---|---|
| `workspace` `window_host` `workspace_layouts` `layout_persist` `title_bar` `splash` | windows, docking host, workspace presets |
| `project_state/` | `ProjectState` coordinator and `DocumentState`, `ViewerDisplayState`, `GpuDeviceSession`, `EvalSession`, `PersistenceState` |
| `panels/` | concrete panels (`node_editor/`, `properties/`, `timeline/`, `viewer/`, outliner, media bin, render queue, attribute spreadsheet) |
| `node_editor/` | canvas painting, viewport, palette, hover popover |
| `playback` `audio/` | transport controller, audio hookup |
| `media/` | import, thumbnails, cache, file watching |
| `export` `export_dialog` | render export |
| `app_settings` `settings_dialog` `themes` `theme_tokens` `keybindings` `fonts` `assets` | settings, themes, bundled assets |
| `live_edit/` | the attach protocol behind `ravel-cli mcp --attach` |
| `composition_form` `node_locale` `trace` | composition dialog, node text, tracing |

New panel: `docs/dev/add-panel.md`. New command: `docs/dev/add-command.md`.

## ravel-cli

The `ravel-cli` binary: headless render, listings, interactive, MCP server.
Contract: `docs/dev/render-cli.md`, `docs/dev/mcp-cli.md`.

| Module | Entry points |
|---|---|
| `args` `plan` `execute` `report` `error` | argument parsing, render plan, execution, report, exit codes |
| `listing` `params` | `list` subcommands (`comps`, `params`, `codecs`) |
| `interactive` `mcp` `live` | interactive mode, stdio MCP server, attach client |
| `audio` | render audio path |
