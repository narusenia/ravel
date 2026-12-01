---
paths:
  - "AGENTS.md"
  - "CLAUDE.md"
  - "README.md"
  - "README_ja.md"
  - "docs/**/*.md"
---

# Documentation rules

- Treat current implementation as authoritative when older planning documents
  disagree with code, and update stale documentation encountered in task scope.
- Check whether behavior or architecture changes affect requirements,
  specifications, implementation plans, locale assets, or keybinding assets.
  `docs/dev/doc-checklist.md` maps each kind of change to the documents it
  obliges — walk it before opening a pull request.
- Update affected documentation in the same change.
- A new requirement is not discoverable until it is listed in
  `docs/requirements/overview.md`. Add the row in the same change that adds the
  `## REQ-*` section; `mise run docs:check` fails otherwise.
- A unit's state and dependencies live in exactly one place: the table in its
  milestone's `docs/implementation/M*/README.md`. Do not copy the state into
  the plan, `roadmap.md`, or `backlog.md` — a second copy goes stale and costs
  every parallel pull request a merge conflict. A unit's own pull request does
  not edit the table or `issues/`; the caller records the merge afterwards.
- Keep `AGENTS.md` concise and durable. Put task-specific plans in
  `docs/implementation/`.
- When a change alters a public API, a registration path (node processors,
  panels, commands), or an asset format (locales, keybindings, workspaces,
  themes, `.ravprj`), update the matching how-to page in `docs/dev/` in the
  same change. Those pages carry the checklists contributors follow, so a
  stale one silently costs the next person a failed `mise run check`.
- Separate the roles: `.agents/rules/` states what must hold, `docs/dev/`
  states how to do it, `docs/agent-api-reference.md` is the per-crate entry index (modules and the
  types to start from; no signatures, the source and rustdoc are authoritative),
  `docs/specifications/` states intended behaviour, and
  `docs/ui-impl-status.md` states what actually works today. Do not duplicate
  the same content across two of them.
- Keep `CLAUDE.md` as the thin `@AGENTS.md` import so repository guidance has a
  single canonical entry point.
- Do not describe planned features as implemented behavior.
