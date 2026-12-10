// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Parameter expression row state, inline expression editor widgets, and draft
//! commit/sync logic for [`super::PropertiesGpuiPanel`].

use gpui::*;
use ravel_core::expression::Span;
use ravel_core::id::NodeId;
use ravel_i18n::t;
use ravel_ui::properties::expression::{self, ExpressionScope};
use ravel_widgets::{
    EditorState, ExpressionEditor, Icon, InputEvent, TooltipExt as _, expression_editor_state,
    set_expression_error,
};

use super::PropertiesGpuiPanel;
use super::bindings::{ExpressionBinding, FieldExpressionBinding};
use crate::assets::RavelIcon;
use crate::panels::PropertiesTarget;

#[derive(Clone, Debug, PartialEq, Default)]
pub(super) struct ExpressionRow {
    pub(super) components: Vec<Option<ExpressionComponent>>,
    /// Whether clicking the badge would attach anything.
    ///
    /// False for a row whose every component is driven by something an
    /// expression would have to destroy — a keyframe curve, a node output, an
    /// audio source, a blend. The badge is drawn dead for those rather than
    /// accepting a click that quietly does nothing.
    pub(super) attachable: bool,
}

impl ExpressionRow {
    /// Whether any component is driven — what the row badge shows.
    pub(super) fn is_attached(&self) -> bool {
        self.components.iter().any(Option::is_some)
    }

    /// Which components are driven. Editing a source does not change this, so
    /// it is the part a widget rebuild has to watch: the set of Inputs.
    pub(super) fn shape(&self) -> Vec<bool> {
        self.components.iter().map(Option::is_some).collect()
    }
}

/// Expression text the author has typed but not confirmed.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ExpressionDraft {
    pub(super) source: String,
    /// Why the draft does not compile, if it does not — recomputed on every
    /// keystroke, which is what puts the error on screen during editing.
    pub(super) error: Option<String>,
    /// Where in `source` it fails, as the compiler reported it — what an
    /// editor underlines. Always set together with `error`.
    pub(super) error_span: Option<Span>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct ExpressionComponent {
    pub(super) source: String,
    /// Why the source does not compile, if it does not.
    ///
    /// Carried from `ExpressionError`'s own `Display`, which already names the
    /// line and column. It is **not** a locale key: it quotes identifiers the
    /// author typed and spans of their own source, the same way the node
    /// description passes through untranslated.
    pub(super) error: Option<String>,
    /// Where in `source` it fails ([`ExpressionDraft::error_span`]).
    pub(super) error_span: Option<Span>,
}

/// The expression shape of every row, for the rebuild guard.
pub(super) fn expression_shape(rows: &[(String, ExpressionRow)]) -> Vec<(String, Vec<bool>)> {
    rows.iter()
        .map(|(key, row)| (key.clone(), row.shape()))
        .collect()
}

/// The expression badge shown left of a channel-backed field's label:
/// filled (theme primary) when any component is driven by an expression,
/// muted when a click would attach one, and dimmed to the border colour when
/// it would not.
///
/// Clicking it attaches an expression to every component that holds a plain
/// constant, seeded with the value already on screen, or detaches every one
/// and freezes that value — the same one-click, one-undo-step contract as the
/// keyframe toggle beside it.
///
/// The dead state is the visible half of the rule in
/// `ravel_ui::properties::expression`: attaching would overwrite whatever
/// drives the parameter, so it refuses. Drawing the badge live and swallowing
/// the click would leave the author clicking a control that never responds, so
/// the badge greys out and its tooltip says why.
pub(super) fn expression_toggle_button(
    key: &str,
    attached: bool,
    attachable: bool,
    node_id: NodeId,
    active: Hsla,
    muted: Hsla,
    disabled: Hsla,
) -> Stateful<Div> {
    // Detaching is always available once something is attached; only the
    // attach direction can be refused.
    let live = attached || attachable;
    let color = match (attached, live) {
        (true, _) => active,
        (false, true) => muted,
        (false, false) => disabled,
    };
    let key = key.to_string();
    let mut badge = div()
        .id(SharedString::from(format!("expression-toggle-{key}")))
        .flex_shrink_0()
        .w(px(14.0))
        .child(Icon::new(RavelIcon::Expression).size_3().text_color(color));
    badge = if live {
        badge
            .cursor_pointer()
            .ravel_tooltip(t!("properties.toggle.expression"))
    } else {
        badge
            .cursor_default()
            .ravel_tooltip(t!("properties.toggle.expression_blocked"))
    };
    badge.on_mouse_down(MouseButton::Left, move |_, _window, cx| {
        if !live {
            return;
        }
        let Some(project) = cx
            .try_global::<crate::project_state::ProjectStateHandle>()
            .and_then(|handle| handle.0.upgrade())
        else {
            return;
        };
        let PropertiesTarget::Nodes { network, .. } = crate::panels::properties_target(cx) else {
            return;
        };
        crate::panels::node_ops::toggle_param_expression(&project, &network, node_id, &key, cx);
    })
}

/// The expression editor under a driven row: one source box per driven
/// component, each with its compile error beneath it.
///
/// The error is shown and the box stays editable — a source that does not
/// compile is a state the document holds, not an edit to refuse. A vector
/// component that is *not* driven contributes no box, so a partially driven
/// parameter shows only the parts that have an expression.
///
/// A component with a draft shows the **draft's** error rather than the
/// document's, which is what makes the message track the text on screen while
/// it is being typed.
pub(super) fn expression_editor_body(
    key: &str,
    row: &ExpressionRow,
    inputs: &[(String, usize, ExpressionBinding)],
    drafts: &[(String, usize, ExpressionDraft)],
    mono: SharedString,
    muted: Hsla,
    danger: Hsla,
) -> Div {
    const COMPONENT_LABELS: [&str; 4] = ["x", "y", "z", "w"];
    let multi = row.components.len() > 1;
    let mut body = div().flex().flex_col().w_full().pl(px(18.0)).pb(px(2.0));

    for (component, stored) in row.components.iter().enumerate() {
        let Some(stored) = stored else {
            continue;
        };
        let Some((_, _, binding)) = inputs
            .iter()
            .find(|(k, index, _)| k == key && *index == component)
        else {
            continue;
        };
        let state = &binding.state;
        let mut line = div().flex().items_center().gap_1().w_full();
        // Axis letters are left untranslated, as everywhere else in the UI.
        if multi {
            line = line.child(
                div()
                    .flex_shrink_0()
                    .w(px(12.0))
                    .text_xs()
                    .text_color(muted)
                    .child(SharedString::from(
                        COMPONENT_LABELS
                            .get(component)
                            .copied()
                            .unwrap_or_default()
                            .to_string(),
                    )),
            );
        }
        body = body.child(
            line.child(
                div()
                    .flex_grow_1()
                    .min_w_0()
                    // Expression source is code: monospaced so operators and
                    // nesting line up, and so the column a compile error points
                    // at is countable. `font_family` replaces the family without
                    // clearing the inherited Japanese fallbacks (see
                    // `crate::fonts`), which an expression can contain through a
                    // string literal.
                    .font_family(mono.clone())
                    .child(ExpressionEditor::new(state).w_full()),
            ),
        );
        let error = drafts
            .iter()
            .find(|(k, index, _)| k == key && *index == component)
            .map_or(stored.error.as_ref(), |(_, _, draft)| draft.error.as_ref());
        if let Some(error) = error {
            body = body.child(
                div()
                    .px_1()
                    .py(px(1.0))
                    .text_xs()
                    .text_color(danger)
                    // Same family as the source above it: the message quotes
                    // fragments of the expression.
                    .font_family(mono.clone())
                    .child(SharedString::from(error.clone())),
            );
        }
    }
    body
}

impl PropertiesGpuiPanel {
    pub(super) fn build_expression_inputs(
        &mut self,
        node_ids: &[NodeId],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rows = self.expressions.rows.clone();
        for (key, row) in rows {
            for (component, stored) in row.components.iter().enumerate() {
                let Some(stored) = stored else {
                    continue;
                };
                let initial = self
                    .expression_draft(&key, component)
                    .map_or_else(|| stored.source.clone(), |draft| draft.source.clone());
                let entity = expression_editor_state(
                    initial,
                    ExpressionScope::Parameter.vocabulary(),
                    window,
                    cx,
                );
                crate::theme_tokens::track_expression_editor(&entity, cx);
                self.show_expression_error(&key, component, &entity, cx);
                let field_key = key.clone();
                let ids = node_ids.to_vec();
                let sub = cx.subscribe_in(
                    &entity,
                    window,
                    move |this, state, event: &InputEvent, _window, cx| match event {
                        InputEvent::PressEnter { .. } | InputEvent::Blur => {
                            this.commit_expression_draft(&field_key, component, &ids, cx);
                        }
                        InputEvent::Change => {
                            let source = state.read(cx).value().to_string();
                            this.note_expression_draft(&field_key, component, source, cx);
                            // The kit clears the underline on every edit, so
                            // it is put back for the new text.
                            this.show_expression_error(&field_key, component, state, cx);
                        }
                        InputEvent::Focus => {}
                    },
                );
                self.expressions.inputs.push((
                    key.clone(),
                    component,
                    ExpressionBinding { state: entity, sub },
                ));
            }
        }
    }

    /// Build the expression box of a string parameter that holds an expression.
    ///
    /// Same contract as the plain string box — Enter and blur commit, `Change`
    /// does not — plus the live error: the text is compiled in `scope` on every
    /// keystroke for the message beneath the box and the underline in it.
    pub(super) fn build_field_expression(
        &mut self,
        key: &str,
        value: &str,
        scope: ExpressionScope,
        node_ids: &[NodeId],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = expression_editor_state(value.to_string(), scope.vocabulary(), window, cx);
        crate::theme_tokens::track_expression_editor(&state, cx);
        let diagnostic = expression::compile_diagnostic_in(value, scope);
        set_expression_error(
            &state,
            diagnostic
                .as_ref()
                .map(|(message, span)| (*span, message.as_str())),
            cx,
        );
        let field_key = key.to_string();
        let ids = node_ids.to_vec();
        let sub = cx.subscribe_in(
            &state,
            window,
            move |this, state, event: &InputEvent, _window, cx| match event {
                InputEvent::PressEnter { .. } | InputEvent::Blur => {
                    let value = state.read(cx).value().to_string();
                    this.commit_string_change(&field_key, value, &ids, cx);
                }
                InputEvent::Change => {
                    let source = state.read(cx).value().to_string();
                    let diagnostic = expression::compile_diagnostic_in(&source, scope);
                    set_expression_error(
                        state,
                        diagnostic
                            .as_ref()
                            .map(|(message, span)| (*span, message.as_str())),
                        cx,
                    );
                    if let Some((_, binding)) = this
                        .fields
                        .field_expressions
                        .iter_mut()
                        .find(|(k, _)| k == &field_key)
                    {
                        binding.error = diagnostic.map(|(message, _)| message);
                    }
                    cx.notify();
                }
                InputEvent::Focus => {}
            },
        );
        self.fields.field_expressions.push((
            key.to_string(),
            FieldExpressionBinding {
                state,
                scope,
                error: diagnostic.map(|(message, _)| message),
                sub,
            },
        ));
    }

    /// The error of what one component shows — the draft's if it has one, the
    /// document's otherwise — as a span and message.
    pub(super) fn expression_error(&self, key: &str, component: usize) -> Option<(Span, String)> {
        if let Some(draft) = self.expression_draft(key, component) {
            return draft.error_span.zip(draft.error.clone());
        }
        self.expressions
            .rows
            .iter()
            .find(|(field_key, _)| field_key == key)
            .and_then(|(_, row)| row.components.get(component))
            .and_then(Option::as_ref)
            .and_then(|stored| stored.error_span.zip(stored.error.clone()))
    }

    /// Underline `expression_error` in the box.
    pub(super) fn show_expression_error(
        &self,
        key: &str,
        component: usize,
        state: &Entity<EditorState>,
        cx: &mut App,
    ) {
        let error = self.expression_error(key, component);
        set_expression_error(
            state,
            error
                .as_ref()
                .map(|(span, message)| (*span, message.as_str())),
            cx,
        );
    }

    /// The uncommitted text of one component, if the author has typed into it
    /// since its last commit.
    pub(super) fn expression_draft(&self, key: &str, component: usize) -> Option<&ExpressionDraft> {
        self.expressions
            .drafts
            .iter()
            .find(|(k, index, _)| k == key && *index == component)
            .map(|(_, _, draft)| draft)
    }

    /// The source one component holds in the document.
    pub(super) fn committed_expression(&self, key: &str, component: usize) -> Option<&str> {
        self.expressions
            .rows
            .iter()
            .find(|(field_key, _)| field_key == key)
            .and_then(|(_, row)| row.components.get(component))
            .and_then(|stored| stored.as_ref())
            .map(|stored| stored.source.as_str())
    }

    /// Record a keystroke without touching the document, and refresh the error
    /// shown beneath the box.
    ///
    /// Text that matches the document again *clears* the draft rather than
    /// storing one: the component is back to committed, so an external change
    /// may sync into it and a following blur has nothing to write.
    pub(super) fn note_expression_draft(
        &mut self,
        key: &str,
        component: usize,
        source: String,
        cx: &mut Context<Self>,
    ) {
        self.expressions
            .drafts
            .retain(|(k, index, _)| !(k == key && *index == component));
        if self.committed_expression(key, component) != Some(source.as_str()) {
            let (error, error_span) = match expression::compile_diagnostic(&source) {
                Some((message, span)) => (Some(message), Some(span)),
                None => (None, None),
            };
            self.expressions.drafts.push((
                key.to_string(),
                component,
                ExpressionDraft {
                    source,
                    error,
                    error_span,
                },
            ));
        }
        cx.notify();
    }

    /// Commit the draft of one component, if it has one.
    ///
    /// No draft means nothing was typed since the last commit, so there is
    /// nothing to write — and writing anyway is precisely the bug this guards:
    /// the box's text lags the document until the next render, so a blur after
    /// an undo would re-commit the value the undo removed.
    pub(super) fn commit_expression_draft(
        &mut self,
        key: &str,
        component: usize,
        node_ids: &[NodeId],
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self
            .expressions
            .drafts
            .iter()
            .position(|(k, i, _)| k == key && *i == component)
        else {
            return;
        };
        let (_, _, draft) = self.expressions.drafts.remove(index);
        self.commit_expression_change(key, component, draft.source, node_ids, cx);
    }

    /// Push committed expression sources into idle boxes, so an undo, a redo
    /// or an external edit reaches the text the author is looking at.
    ///
    /// `InputState::set_value` needs a `Window`, so this runs from `render`
    /// like the other widget syncs. A component with a draft is skipped: the
    /// author is mid-edit and owns the text until they confirm or discard it.
    pub(super) fn sync_expression_widgets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut updates: Vec<(String, usize, Entity<EditorState>, String)> = Vec::new();
        for (key, component, binding) in &self.expressions.inputs {
            if self.expression_draft(key, *component).is_some() {
                continue;
            }
            let Some(source) = self.committed_expression(key, *component) else {
                continue;
            };
            if binding.state.read(cx).value().as_ref() != source {
                updates.push((
                    key.clone(),
                    *component,
                    binding.state.clone(),
                    source.to_string(),
                ));
            }
        }
        for (key, component, state, value) in updates {
            state.update(cx, |state, cx| state.set_value(value, window, cx));
            // `set_value` clears the underline and emits no `Change`.
            self.show_expression_error(&key, component, &state, cx);
        }
    }

    /// Send one component's edited source to the node editor, which owns the
    /// graph and the undo step.
    ///
    /// The panel does not check whether the source compiles: a broken
    /// expression is stored, shown with its error, and evaluated as the
    /// channel default. Refusing to commit it would throw away exactly the
    /// text the author is still working on.
    pub(super) fn commit_expression_change(
        &mut self,
        key: &str,
        component: usize,
        source: String,
        node_ids: &[NodeId],
        cx: &mut Context<Self>,
    ) {
        let unchanged = self
            .expressions
            .rows
            .iter()
            .find(|(field_key, _)| field_key == key)
            .and_then(|(_, row)| row.components.get(component))
            .and_then(|stored| stored.as_ref())
            .is_some_and(|stored| stored.source == source);
        if unchanged {
            return;
        }
        let Some(node_id) = node_ids.first().copied() else {
            return;
        };
        let PropertiesTarget::Nodes { network, .. } = &self.target else {
            return;
        };
        let Some(project) = self.project.clone() else {
            return;
        };
        let network = network.clone();
        let key = key.to_string();
        cx.defer(move |cx| {
            crate::panels::node_ops::set_param_expression(
                &project, &network, node_id, &key, component, &source, cx,
            );
        });
    }
}
