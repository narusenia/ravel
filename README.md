# Ravel

A desktop application for video editing and procedural motion graphics, built around an immutable node graph.

## Vision

Ravel brings procedural content creation (inspired by Houdini and Cavalry) to video editing. Everything — effects, compositing, shapes, text — is evaluated as a directed acyclic graph (DAG) of nodes. The timeline is an After Effects-style `Composition` of ordered `Layer`s, so the familiar interface and the node graph work on the same data.

### Layer-network model

Each layer is a shell (time placement, transform, opacity, blend mode) that owns **one node network**. The shell's compositing chain is compiled into synthetic DAG nodes, and layer networks are evaluated recursively through a network boundary node. Requirements: [REQ-LAYER](docs/requirements/REQ-LAYER.md).

### Capabilities

- **Procedural motion graphics** — shape generators, repeaters, scattering, fields, geometry attributes.
- **Procedural typography** — text as geometry for per-character work.
- **Audio** — mixing, waveform display, offline mixdown for renders.
- **WGSL custom shaders** — GPU effects written in WGSL.
- **Color management** — a built-in pipeline (see [REQ-RENDER](docs/requirements/REQ-RENDER.md)).
- **Headless use** — render, enumerate nodes, and drive the app from scripts or an MCP client.

What works today, per panel, is tracked in [docs/ui-impl-status.md](docs/ui-impl-status.md); planned work lives in the roadmap, not here.

## Tech Stack

| Component | Technology |
|-----------|------------|
| Language | Rust |
| UI Framework | GPUI-CE (community edition of Zed's GPUI) |
| GPU Compute | wgpu (shared with the UI backend) |
| Media I/O | FFmpeg (dynamic link) |
| Audio | CPAL + rubato |

## Binaries

Releases ship two binaries:

- `ravel` — the GUI application.
- `ravel-cli` — headless rendering (`ravel-cli render`), enumerations (`ravel-cli list comps | params | codecs`), `ravel-cli interactive`, and a stdio MCP server (`ravel-cli mcp`).

## Architecture

The workspace is split into crates (`ravel-core`, `ravel-nodes`, `ravel-gpu`, `ravel-media`, `ravel-audio`, `ravel-project`, `ravel-ui`, `ravel-dock`, `ravel-widgets`, `ravel-app`, `ravel-cli`, ...). See [docs/specifications/architecture.md](docs/specifications/architecture.md) for the architecture and [AGENTS.md](AGENTS.md) for the crate map.

## Project File

Ravel uses `.ravprj` files — zip containers with human-readable internals (RON for graphs, JSON for metadata, TOML for settings). See [docs/specifications/data-model.md](docs/specifications/data-model.md).

## Platform Support

| Platform | Status |
|----------|--------|
| macOS | Primary (Metal) |
| Windows | Builds in CI; not verified on real hardware |
| Linux | Builds in CI; not verified on real hardware |

## License

Open Core — the core engine, built-in nodes, and plugin APIs are open source (Apache 2.0 / MIT). Premium features, templates, and enterprise support are offered commercially.

## Documentation

[docs/README.md](docs/README.md) is the index of which document plays which role.

- [Requirements](docs/requirements/overview.md)
- [Architecture](docs/specifications/architecture.md)
- [Data Model](docs/specifications/data-model.md)
- [UI Specification](docs/specifications/ui-spec.md)
- [Roadmap](docs/implementation/roadmap.md)
- [Contributor how-tos](docs/dev/)
