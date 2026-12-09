# Ravel repository guide

## Project overview

Ravel is a Rust desktop application for video editing and procedural motion
graphics. Its core model is an immutable node DAG. The timeline model is an
After Effects-style `Composition` containing ordered `Layer`s; each layer is
a shell (time placement, transform, opacity, blend mode) that owns one node
network (the layer-network model, REQ-LAYER). The shell's compositing chain
is compiled into synthetic DAG nodes; layer networks are evaluated
recursively through the network boundary node.

Treat the implementation as authoritative when older planning documents differ
from the code. In particular, do not assume the earlier Track/Clip timeline
model is still current.

## Repository map

One line per crate: what lives there. The invariants each crate must keep are
in `.agents/rules/` (see **Path-specific rules**), not here.

- `crates/ravel-core`: immutable graph, evaluator, data types, animation,
  Composition/Layer model, geometry containers, undo, and runtimes
- `crates/ravel-geometry`: procedural geometry kernels (`ops`, `deform`,
  `distribute`, `repeat`, `triangulate` / `earcut`), fields, and WGSL field
  codegen
- `crates/ravel-text`: pure-Rust font library and text shaping/layout engine
  (`ttf-parser`, `rustybuzz`, `unicode-bidi`, `unicode-linebreak`)
- `crates/ravel-nodes`: built-in CPU/GPU node processors and WGSL shaders,
  directly under `src/` with a module directory only where one node family
  needs several files (`shape/`, `rasterize/`, `scatter/`, `field/`,
  `attribute/`, `comp/`). There is no `builtin/` directory
- `crates/ravel-gpu`: shared wgpu device, compute pipelines, shader management,
  texture pooling, and transfers
- `crates/ravel-media`: FFmpeg-backed media decode/encode, hardware
  acceleration, format detection, image sequences, and the FFmpeg-free render
  writers (PNG / EXR sequences and the 32-bit float `WavWriter`)
- `crates/ravel-audio`: mixing, resampling, synchronization, effects, waveform
  generation, the document → mixer track mapping (`mixdown`), and the offline
  range mixdown a render uses (`offline`). CPAL output sits behind the
  default-on `playback` feature
- `crates/ravel-i18n`: locale loading and the `t!` translation macro
- `crates/ravel-ui`: headless shell state, commands, keybindings, panels,
  properties, menus, and workspace presets
- `crates/ravel-dock`: the docking UI for the v2 layout model (split/tab
  rendering, splitter drag, tab drag-and-drop, `PaneContent`). `examples/gallery`
  exercises it without the application
- `crates/ravel-widgets`: Ravel's own widget layer and the design tokens
  (`tokens.rs`), the parameter editors and curve-editor geometry, and `fonts.rs`.
  `docs/dev/add-widget.md` is the checklist for adding one; `examples/gallery`
  renders every widget and token in both palettes without the application
- `crates/ravel-project`: the `.ravprj` container, format migration and legacy
  document upgrades, the settings layers, UI state, and atomic writes
- `crates/ravel-app`: GPUI host, windows and docking, concrete panels, the
  widgets that still borrow from gpui-component, and the entry point
- `crates/ravel-cli`: the `ravel-cli` binary — headless rendering
  (`ravel-cli render`), the machine-readable enumerations
  (`ravel-cli list comps | params | codecs`), `ravel-cli interactive`, and
  the stdio MCP server (`ravel-cli mcp`).
  Releases ship **two** binaries, `ravel` and `ravel-cli`
- `assets`: locales, keybindings, workspace preset data, and the bundled UI
  fonts (`assets/fonts/`)
- `docs/requirements`: product requirements
- `docs/specifications`: architecture, data model, and UI specifications
- `docs/implementation`: per-feature implementation plans, grouped by
  milestone (`M{n}-*/`). `roadmap.md` lists the milestones; each milestone's
  `README.md` table is the **only** place a unit's state and dependencies live
  (ADR-0001). `backlog.md` holds only items with no plan yet. The earliest
  TASK-ID-generation plans in `M0-foundation/` (`task-*.md`) are provenance only
- `docs/adr`: design-decision records (the template and ADR-0001)
- `issues`: audit findings split by severity (`high`, `medium`, `low`), indexed
  by `issues/README.md`, which covers **open findings only**. Known debt,
  performance problems, and bugs live here rather than in the plans. Resolved
  findings move to `issues/closed/` (indexed by `issues/closed/README.md`) with
  their original write-up intact plus a `**解決済み**` line recording the fix

Important references:

- `docs/README.md` (**documentation index** — which document plays which role)
- `docs/dev/` (how-to pages with checklists: add a node, add a panel, add a
  widget, add a command, add locale strings, change persistence, testing,
  workflow)
- `docs/agent-api-reference.md` (per-crate entry index for coding agents; no signatures, the source is authoritative)
- `docs/specifications/architecture.md`
- `docs/specifications/data-model.md`
- `docs/specifications/ui-spec.md` (UI spec index; per-view specs live in
  `docs/specifications/ui/`)
- `docs/ui-impl-status.md` (what actually works today, per panel)
- `docs/gpui-ui-guide.md`
- `docs/implementation/roadmap.md` (the milestones; each links to its
  `M{n}-*/README.md` unit table — start there to find work, or run
  `scripts/docs.sh id <ID>`)
- `docs/implementation/backlog.md` (items with no plan yet)
- `docs/adr/0001-docs-structure.md` (why the docs are laid out this way)
- `docs/adr/0002-remove-crash-journal.md` (why there is no operation journal)
- `docs/implementation/M0-foundation/layer-network-model.md` (per-layer node network
  model, implemented; requirements in `docs/requirements/REQ-LAYER.md`)

## Path-specific rules

Shared rules live under `.agents/rules/`. Before editing files, read every rule
whose `paths` frontmatter matches the files in scope. Claude Code discovers the
same rules through `.claude/rules`; Codex and other agents should follow this
instruction explicitly.

- `.agents/rules/rust.md`: Rust, Cargo, architecture, crate boundaries
  (which crate may depend on what, and how the CLI is built), and verification
- `.agents/rules/gpui.md`: GPUI usage, the command path, focus ownership, and
  the UI stack's crate boundaries (`ravel-app`, `ravel-ui`, `ravel-dock`,
  `ravel-widgets`)
- `.agents/rules/ux.md`: the twelve UX invariants (selection ownership, undo
  granularity, keyboard reach, motion budget, token literals)
- `.agents/rules/documentation.md`: documentation consistency rules

**This file is an index, not a manual.** It stays at or under 200 lines and
each rule file does too; `mise run docs:check` enforces both (`ux.md` is the
one documented exception — the check says why). Anything longer belongs in a
rule file (what must hold), `docs/dev/` (how to do it), or
`docs/specifications/` (intended behaviour) — `documentation.md` states the
split. When a rule moves, **its reason moves with it**; a rule with the reason
stripped off gets deleted again by the next person who cannot see why.

Repository-specific reusable workflows and framework references live under
`.agents/skills/`. Invoke or load a matching skill when the task falls within
its description.

## Design gate

A change that spans multiple crates, multiple panels, or reworks a subsystem
(command dispatch, focus, evaluation, persistence) requires an implementation
plan in `docs/implementation/` before code is written. The plan states the
problem, the target architecture, reviewable implementation units, and
per-phase completion criteria — use
`docs/implementation/M0-foundation/gpui-command-focus-refactor.md` as the template.
Small fixes and single-panel features do not need a plan.

## Verification and review

- `mise run check` is the canonical verification entry point (fmt, pattern
  lint, clippy with denied warnings, workspace tests). CI runs the same tasks;
  `mise run hooks:install` enables the git hooks. pre-commit is light
  (`lint:patterns`, `fmt`, and `docs:check` when `*.md` is staged); the full
  `cargo clippy --workspace --all-targets` runs on **pre-push**, where it can
  exceed two minutes on a cold target directory — give `git push` a 10-minute
  tool timeout. Run the app with `mise run dev` (the `dev-interactive` profile
  optimises the heavy crates; plain `dev` builds them at opt-level 0).
- `mise run docs:check` verifies documentation consistency (relative links,
  index coverage, issue counts). `scripts/docs.sh` also searches the docs by
  role and resolves unit / issue IDs — the `ravel-docs` skill drives it.
- In a fresh clone or a **new `git worktree`**, run `mise trust` once first:
  `mise.toml` is untrusted at a path mise has not seen, and every `mise run`
  fails with `Config files … are not trusted` before any task executes.
- `scripts/lint-patterns.sh` mechanically enforces the grep-detectable
  anti-patterns from `.agents/rules/`. Never weaken it to pass; add a
  justified entry to `scripts/lint-patterns.allow` only when the rule file
  documents the exception.
- To check behaviour in the running app, drive it through `ravel-cli mcp
  --attach` and screenshots; `docs/dev/testing.md` has the steps, including
  restoring the global settings it changes.
- Run the `ravel-review` skill on the diff before opening a pull request. It
  walks the context-dependent invariants (render purity, focus ownership,
  command-path singularity) that the lint cannot see.

## Git and change hygiene

- Preserve user changes and unrelated worktree modifications.
- Worktrees live at `<repo>/.worktrees/<name>` — nowhere else. `/.worktrees/` is
  gitignored. Run `mise run worktree:seed-target` in a fresh worktree before its
  first build: it clones the main `target/` copy-on-write instead of recompiling
  every dependency. Never point worktrees at one shared target directory
  (`mise.toml` says why). Any `ravel-worktrees/…` sibling directory is a
  leftover from an older convention: do not create new ones and do not assume a
  path that is not in `git worktree list`.
- Remove a worktree from the main checkout, never from inside the worktree being
  removed — `git worktree remove` succeeds and then every later command in the
  same shell fails with `fatal: Unable to read current working directory`.
- Do not commit, push, or open a pull request unless the user asks.
- When commits are requested, use one logical concept per commit and an English
  one-line Conventional Commit message:
  `feat:`, `fix:`, `refactor:`, `docs:`, `test:`, `chore:`, `perf:`, or `ci:`.
- Branch names use the same semantic prefix followed by a concrete kebab-case
  description, for example `fix/node-editor-shortcuts`.
- Do not put task IDs, issue numbers, review provenance, or agent names in commit
  messages unless the user explicitly requests them.

## Definition of done

A change is complete when:

- the requested behavior is implemented without unrelated changes;
- relevant tests cover the behavior or the lack of an automated test is stated;
- formatting and appropriate targeted checks pass;
- broader tests are run when the risk warrants them;
- errors and platform constraints are handled explicitly;
- affected documentation, locale data, and assets are updated; and
- the final handoff reports changed files, verification performed, and any
  remaining limitations.
