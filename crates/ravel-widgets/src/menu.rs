// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Ravel's dropdown menu.
//!
//! Behaviour is borrowed from `gpui-base` and appearance is Ravel's:
//!
//! - [`gpui_base::Popover`] owns trigger measurement, anchor-point calculation,
//!   deferred rendering, window-edge snapping, open/close state keyed to the
//!   trigger's element id, outside-click dismissal, Escape dismissal (`Cancel`),
//!   and focus save/restore;
//! - each enabled [`MenuItem`] is a [`gpui_base::Button`] with `Role::MenuItem`,
//!   which owns focus, tab stops, and **one activation path for pointer, Enter
//!   and Space** (UX invariant 10, no `on_key_down`);
//! - [`MENU_CONTEXT`] is attached only to the open menu surface (not to the
//!   closed trigger) so workspace shortcuts yield while the menu is open and
//!   `Up` / `Down` move focus between items through `SelectUp` / `SelectDown`.
//!
//! All state appearance rules live in the pure functions [`menu_surface`] and
//! [`menu_item_layers`], so every state is testable without a window and the
//! gallery paints the exact same surfaces.

use std::rc::Rc;

use gpui::{
    Anchor, AnyElement, App, ClickEvent, ElementId, Entity, Hsla, InteractiveElement as _,
    IntoElement, KeyBinding, ParentElement as _, RenderOnce, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _,
    transparent_black,
};
use gpui_base::actions::{Confirm, SelectDown, SelectUp};
use gpui_base::{Button as BaseButton, Popover, PopoverState};

use crate::button::{Button, feedback_motion};
use crate::icon::{Icon, UiIcon};
use crate::theme::ActiveTokens as _;
use crate::tokens::{COMPACT_ICON_SIZE, Colors, Density, MENU_MIN_WIDTH, PRESS_MIX, RavelTheme};

/// Key context installed on an open [`DropdownMenu`] surface.
///
/// The application host excludes this context from workspace and panel
/// keybindings (the same way it excludes `ColorPickerSurface`) so single-letter
/// shortcuts and arrows stay inside the menu while it is open.
pub const MENU_CONTEXT: &str = "RavelMenu";

type MenuBuilderFn = Rc<dyn Fn(Menu, &mut Window, &mut App) -> Menu>;
type ItemClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type OpenChangeHandler = Rc<dyn Fn(&bool, &mut Window, &mut App)>;

/// Register the keyboard navigation bindings for [`MENU_CONTEXT`].
///
/// Call once during application startup (after `gpui_base::init`). Without
/// this, `Tab` / `Shift+Tab`, `Enter`, `Space`, and `Escape` still work;
/// `Up` and `Down` additionally step focus through the open menu's items.
pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("up", SelectUp, Some(MENU_CONTEXT)),
        KeyBinding::new("down", SelectDown, Some(MENU_CONTEXT)),
    ]);
}

/// The floating container's surface and frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MenuSurface {
    pub background: Hsla,
    pub border: Hsla,
}

/// One layer of a menu item's appearance.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MenuItemFace {
    pub surface: Hsla,
    pub foreground: Hsla,
}

/// Every layer a menu item installs, in resolution order.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MenuItemLayers {
    pub rest: MenuItemFace,
    /// `hover`. `None` while disabled.
    pub hover: Option<MenuItemFace>,
    /// `active`. `None` while disabled.
    pub pressed: Option<MenuItemFace>,
    /// The keyboard focus ring. `None` while disabled.
    pub focus_ring: Option<Hsla>,
    /// The `disabled` semantic layer, resolved last. `None` unless disabled.
    pub disabled: Option<MenuItemFace>,
}

/// The menu container's surface tokens.
pub fn menu_surface(colors: &Colors) -> MenuSurface {
    MenuSurface {
        background: colors.raised_surface(),
        border: colors.border,
    }
}

/// The appearance of one menu item in every state it can reach.
///
/// Uses the same state ramp as a ghost [`Button`]: transparent at rest,
/// `hover_surface()` under the pointer, one [`PRESS_MIX`] step further toward
/// `foreground` while pressed, and faded foreground with no hover/press/focus
/// layers while disabled.
pub fn menu_item_layers(disabled: bool, colors: &Colors) -> MenuItemLayers {
    let hovered_surface = colors.hover_surface();
    let pressed_surface = colors.toward_foreground(hovered_surface, PRESS_MIX);
    let face = |surface| MenuItemFace {
        surface,
        foreground: colors.foreground,
    };

    MenuItemLayers {
        rest: face(transparent_black()),
        hover: (!disabled).then(|| face(hovered_surface)),
        pressed: (!disabled).then(|| face(pressed_surface)),
        focus_ring: (!disabled).then(|| colors.focus_ring()),
        disabled: disabled.then(|| MenuItemFace {
            surface: transparent_black(),
            foreground: colors.disabled_foreground(),
        }),
    }
}

/// One clickable row in a [`Menu`].
pub struct MenuItem {
    label: SharedString,
    checked: Option<bool>,
    disabled: bool,
    on_click: Option<ItemClickHandler>,
}

impl MenuItem {
    /// A new enabled item with `label` and no checkmark state.
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            checked: None,
            disabled: false,
            on_click: None,
        }
    }

    /// Show a check column and mark this item checked when `checked` is true.
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }

    /// Refuse pointer and keyboard activation and grey the label out.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Handler invoked on pointer click, Enter, or Space.
    ///
    /// Activating an enabled item also dismisses the enclosing dropdown menu.
    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }

    /// The item's label.
    pub fn label(&self) -> &SharedString {
        &self.label
    }

    /// Whether the item carries a checkmark (`Some(true)`), an unchecked
    /// checkmark slot (`Some(false)`), or none (`None`).
    pub fn is_checked(&self) -> Option<bool> {
        self.checked
    }

    /// Whether the item is disabled.
    pub fn is_disabled(&self) -> bool {
        self.disabled
    }
}

/// One entry inside a [`Menu`].
pub enum MenuEntry {
    Item(MenuItem),
    Separator,
}

/// Declarative list of entries shown inside a [`DropdownMenu`].
pub struct Menu {
    density: Density,
    entries: Vec<MenuEntry>,
}

impl Default for Menu {
    fn default() -> Self {
        Self::new()
    }
}

impl Menu {
    /// An empty menu on the default density step.
    pub fn new() -> Self {
        Self {
            density: Density::Default,
            entries: Vec::new(),
        }
    }

    /// Use the compact row height (`row.compact`).
    pub fn compact(mut self) -> Self {
        self.density = Density::Compact;
        self
    }

    /// Set the menu's row density.
    pub fn density(mut self, density: Density) -> Self {
        self.density = density;
        self
    }

    /// Append a [`MenuItem`].
    pub fn item(mut self, item: MenuItem) -> Self {
        self.entries.push(MenuEntry::Item(item));
        self
    }

    /// Append a horizontal separator line.
    pub fn separator(mut self) -> Self {
        self.entries.push(MenuEntry::Separator);
        self
    }

    /// The entries added to this menu, in order.
    pub fn entries(&self) -> &[MenuEntry] {
        &self.entries
    }

    /// Whether any item declares a checkmark state (so a leading check column
    /// should be reserved across all items to keep labels aligned).
    pub fn has_checkmarks(&self) -> bool {
        self.entries
            .iter()
            .any(|entry| matches!(entry, MenuEntry::Item(item) if item.checked.is_some()))
    }

    /// Paint this menu's surface standalone (for galleries and static previews).
    pub fn into_surface_element(
        self,
        id_prefix: impl Into<SharedString>,
        theme: &RavelTheme,
    ) -> AnyElement {
        render_menu_surface(self, &id_prefix.into(), theme, None)
    }
}

struct InteractiveMenuSurface<'a> {
    popover: Entity<PopoverState>,
    focus_handle: &'a gpui::FocusHandle,
    window: &'a mut Window,
    cx: &'a mut App,
}

fn focus_relative_item(
    handles: &[gpui::FocusHandle],
    delta: isize,
    window: &mut Window,
    cx: &mut App,
) {
    if handles.is_empty() {
        return;
    }
    let current = handles.iter().position(|handle| handle.is_focused(window));
    let next = match current {
        Some(ix) => {
            let len = handles.len() as isize;
            ((ix as isize + delta).rem_euclid(len)) as usize
        }
        None if delta < 0 => handles.len() - 1,
        None => 0,
    };
    handles[next].focus(window, cx);
}

fn render_menu_surface(
    menu: Menu,
    id_prefix: &str,
    theme: &RavelTheme,
    mut interactive: Option<InteractiveMenuSurface<'_>>,
) -> AnyElement {
    let surface = menu_surface(&theme.colors);
    let metrics = menu.density.metrics(theme);
    let has_checkmarks = menu.has_checkmarks();
    let (enter, _leave) = feedback_motion(&theme.motion);

    // Pre-allocate keyed focus handles for every enabled item when rendered
    // interactively so `SelectDown` / `SelectUp` wrap within the menu instead
    // of escaping to controls outside it.
    let mut item_handles: Vec<(usize, gpui::FocusHandle)> = Vec::new();
    let mut max_height: Option<gpui::Pixels> = None;
    if let Some(state) = interactive.as_mut() {
        let viewport_h = state.window.viewport_size().height;
        let bound = (viewport_h - theme.spacing.lg * 2.0).max(MENU_MIN_WIDTH);
        max_height = Some(bound);
        for (ix, entry) in menu.entries.iter().enumerate() {
            if matches!(entry, MenuEntry::Item(item) if !item.disabled) {
                let key =
                    ElementId::Name(SharedString::from(format!("{id_prefix}:item:{ix}:focus")));
                let handle = state
                    .window
                    .use_keyed_state(key, state.cx, |_, cx| cx.focus_handle())
                    .read(state.cx)
                    .clone();
                item_handles.push((ix, handle));
            }
        }
    }

    let ordered_handles: Rc<[gpui::FocusHandle]> = item_handles
        .iter()
        .map(|(_, handle)| handle.clone())
        .collect::<Vec<_>>()
        .into();
    let down_handles = ordered_handles.clone();
    let up_handles = ordered_handles;
    let popover = interactive.as_ref().map(|s| s.popover.clone());
    let focus_handle = interactive.as_ref().map(|s| s.focus_handle);

    let mut container = div()
        .id(ElementId::Name(SharedString::from(format!(
            "{id_prefix}:surface"
        ))))
        .role(Role::Menu)
        .when_some(focus_handle, |this, handle| this.track_focus(handle))
        .key_context(MENU_CONTEXT)
        .on_action(move |_: &SelectDown, window, cx| {
            focus_relative_item(&down_handles, 1, window, cx);
        })
        .on_action(move |_: &SelectUp, window, cx| {
            focus_relative_item(&up_handles, -1, window, cx);
        })
        .min_w(MENU_MIN_WIDTH)
        .when_some(max_height, |this, max_h| {
            this.max_h(max_h).overflow_y_scroll()
        })
        .p(theme.spacing.xs)
        .rounded(theme.radius.radius)
        .border_1()
        .border_color(surface.border)
        .bg(surface.background)
        .flex()
        .flex_col();

    for (ix, entry) in menu.entries.into_iter().enumerate() {
        match entry {
            MenuEntry::Separator => {
                container = container.child(
                    div()
                        .w_full()
                        .my(theme.spacing.xs)
                        .border_t_1()
                        .border_color(surface.border),
                );
            }
            MenuEntry::Item(item) => {
                let layers = menu_item_layers(item.disabled, &theme.colors);
                let item_id = ElementId::Name(SharedString::from(format!("{id_prefix}:item:{ix}")));
                let on_click = item.on_click;
                let popover = popover.clone();
                let item_focus = item_handles
                    .iter()
                    .find_map(|(item_ix, handle)| (*item_ix == ix).then_some(handle));

                let mut row = BaseButton::new(item_id)
                    .role(Role::MenuItem)
                    .accessibility_label(item.label.clone())
                    .when_some(item_focus, |this, handle| this.track_focus(handle))
                    .w_full()
                    .justify_start()
                    .h(metrics.height)
                    .px(metrics.padding_x)
                    .gap(metrics.gap)
                    .rounded(theme.radius.radius)
                    .border_1()
                    .border_color(transparent_black())
                    .text_size(metrics.font_size)
                    .bg(layers.rest.surface)
                    .text_color(layers.rest.foreground)
                    .transitions(|transitions| {
                        transitions
                            .bg(enter.clone())
                            .text_color(enter.clone())
                            .border_color(enter.clone())
                    })
                    .disabled(item.disabled)
                    .tab_index(ix as isize)
                    .tab_stop(!item.disabled)
                    .when_some(layers.hover, |this, face| {
                        this.hover(move |s| s.bg(face.surface).text_color(face.foreground))
                    })
                    .when_some(layers.pressed, |this, face| {
                        this.active(move |s| s.bg(face.surface).text_color(face.foreground))
                    })
                    .when_some(layers.focus_ring, |this, ring| {
                        this.focus_visible(move |s| s.border_color(ring))
                    })
                    .styles(move |styles| {
                        styles.disabled(|style| match layers.disabled {
                            Some(face) => style.bg(face.surface).text_color(face.foreground),
                            None => style,
                        })
                    })
                    .when(has_checkmarks, |this| {
                        this.child(
                            div()
                                .w(COMPACT_ICON_SIZE)
                                .h(COMPACT_ICON_SIZE)
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(item.checked == Some(true), |slot| {
                                    slot.child(Icon::new(UiIcon::Check).size(COMPACT_ICON_SIZE))
                                }),
                        )
                    })
                    .child(div().whitespace_nowrap().child(item.label));

                if !item.disabled {
                    let activate = Rc::new(
                        move |event: &ClickEvent, window: &mut Window, cx: &mut App| {
                            if let Some(handler) = &on_click {
                                handler(event, window, cx);
                            }
                            if let Some(popover) = &popover {
                                popover.update(cx, |state, cx| state.dismiss(window, cx));
                            }
                        },
                    );
                    let click_activate = activate.clone();
                    let confirm_activate = activate;
                    row = row
                        .on_click(move |event, window, cx| click_activate(event, window, cx))
                        // `Popover` binds Enter and Space to `Confirm` on its
                        // ancestor wrapper; handling `Confirm` on each enabled
                        // item routes keyboard activation through the exact same
                        // closure as pointer click and stops `Popup` from
                        // swallowing Enter/Space to merely toggle closed.
                        .on_action(move |_: &Confirm, window, cx| {
                            let event = ClickEvent::Keyboard(gpui::KeyboardClickEvent::default());
                            confirm_activate(&event, window, cx);
                        });
                }

                container = container.child(row);
            }
        }
    }

    container.into_any_element()
}

/// A Ravel [`Button`] that opens a token-styled dropdown [`Menu`].
#[derive(IntoElement)]
pub struct DropdownMenu {
    id: SharedString,
    anchor: Anchor,
    trigger: Button,
    builder: MenuBuilderFn,
    default_open: bool,
    on_open_change: Option<OpenChangeHandler>,
}

impl DropdownMenu {
    /// Pair `trigger` with a menu builder anchored at `Anchor::TopLeft`.
    pub fn new(
        trigger: Button,
        builder: impl Fn(Menu, &mut Window, &mut App) -> Menu + 'static,
    ) -> Self {
        let id = SharedString::from(format!("dropdown-menu:{:?}", trigger.id()));
        Self {
            id,
            anchor: Anchor::TopLeft,
            trigger,
            builder: Rc::new(builder),
            default_open: false,
            on_open_change: None,
        }
    }

    /// Set which corner of the trigger the menu anchors to.
    pub fn anchor(mut self, anchor: impl Into<Anchor>) -> Self {
        self.anchor = anchor.into();
        self
    }

    /// Open the menu on first render (useful in galleries and tests).
    pub fn default_open(mut self, open: bool) -> Self {
        self.default_open = open;
        self
    }

    /// Notify when the menu opens or closes.
    pub fn on_open_change(
        mut self,
        handler: impl Fn(&bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_open_change = Some(Rc::new(handler));
        self
    }

    /// The trigger button's element id.
    pub fn trigger_id(&self) -> &ElementId {
        self.trigger.id()
    }
}

/// Attach a dropdown [`Menu`] to a [`Button`].
pub trait MenuButton: Sized {
    /// Open a dropdown menu anchored at `Anchor::TopLeft`.
    fn dropdown_menu(
        self,
        build: impl Fn(Menu, &mut Window, &mut App) -> Menu + 'static,
    ) -> DropdownMenu;

    /// Open a dropdown menu anchored at `anchor`.
    fn dropdown_menu_with_anchor(
        self,
        anchor: Anchor,
        build: impl Fn(Menu, &mut Window, &mut App) -> Menu + 'static,
    ) -> DropdownMenu;
}

impl MenuButton for Button {
    fn dropdown_menu(
        self,
        build: impl Fn(Menu, &mut Window, &mut App) -> Menu + 'static,
    ) -> DropdownMenu {
        DropdownMenu::new(self, build)
    }

    fn dropdown_menu_with_anchor(
        self,
        anchor: Anchor,
        build: impl Fn(Menu, &mut Window, &mut App) -> Menu + 'static,
    ) -> DropdownMenu {
        DropdownMenu::new(self, build).anchor(anchor)
    }
}

impl RenderOnce for DropdownMenu {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.id;
        let builder = self.builder;
        let popover_id = ElementId::Name(id.clone());
        let focus_key = ElementId::Name(SharedString::from(format!("{id}:focus")));
        let menu_focus = window
            .use_keyed_state(focus_key, cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone();

        Popover::new(popover_id)
            .anchor(self.anchor)
            .default_open(self.default_open)
            .track_focus(&menu_focus)
            .trigger(self.trigger)
            .when_some(self.on_open_change, |popover, handler| {
                popover.on_open_change(move |open, window, cx| handler(open, window, cx))
            })
            .content(move |_state, window, cx| {
                let popover_entity = cx.entity();
                let theme = cx.tokens().clone();
                let menu = (builder)(Menu::new(), window, cx);
                div().mt(theme.spacing.xs).child(render_menu_surface(
                    menu,
                    &id,
                    &theme,
                    Some(InteractiveMenuSurface {
                        popover: popover_entity,
                        focus_handle: &menu_focus,
                        window,
                        cx,
                    }),
                ))
            })
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use gpui::{Context, Render, TestAppContext};

    use super::*;
    use crate::tokens::ThemeMode;

    #[test]
    fn menu_item_layers_drop_interactive_states_when_disabled() {
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let colors = Colors::for_mode(mode);

            let enabled = menu_item_layers(false, &colors);
            assert_eq!(enabled.rest.surface, transparent_black());
            assert_eq!(enabled.rest.foreground, colors.foreground);
            assert_eq!(enabled.hover.unwrap().surface, colors.hover_surface());
            assert_eq!(
                enabled.pressed.unwrap().surface,
                colors.toward_foreground(colors.hover_surface(), PRESS_MIX),
            );
            assert_eq!(enabled.focus_ring, Some(colors.focus_ring()));
            assert!(enabled.disabled.is_none());

            let disabled = menu_item_layers(true, &colors);
            assert!(disabled.hover.is_none());
            assert!(disabled.pressed.is_none());
            assert!(disabled.focus_ring.is_none());
            assert_eq!(
                disabled.disabled.unwrap().foreground,
                colors.disabled_foreground(),
            );
        }
    }

    #[test]
    fn menu_surface_is_opaque_in_both_palettes() {
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let colors = Colors::for_mode(mode);
            let surface = menu_surface(&colors);
            assert_eq!(surface.background, colors.raised_surface());
            assert_eq!(surface.background.alpha, 1.0);
            assert_eq!(surface.border, colors.border);
        }
    }

    #[test]
    fn menu_tracks_checkmarks_and_separators() {
        let plain = Menu::new()
            .item(MenuItem::new("A"))
            .separator()
            .item(MenuItem::new("B").disabled(true));
        assert!(!plain.has_checkmarks());
        assert_eq!(plain.entries().len(), 3);

        let checkable = Menu::new()
            .item(MenuItem::new("On").checked(true))
            .item(MenuItem::new("Off").checked(false));
        assert!(checkable.has_checkmarks());
    }

    struct MenuHarness {
        default_open: bool,
        activated_first: Rc<Cell<usize>>,
        activated_second: Rc<Cell<usize>>,
        disabled_activated: Rc<Cell<usize>>,
        open_events: Rc<std::cell::RefCell<Vec<bool>>>,
    }

    impl Render for MenuHarness {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let activated_first = self.activated_first.clone();
            let activated_second = self.activated_second.clone();
            let disabled_activated = self.disabled_activated.clone();
            let open_events = self.open_events.clone();

            div()
                .size_full()
                .child(
                    Button::new("harness-menu-trigger")
                        .label("Actions")
                        .debug_selector(|| "harness-menu-trigger".to_string())
                        .dropdown_menu(move |menu, _window, _cx| {
                            let activated_first = activated_first.clone();
                            let activated_second = activated_second.clone();
                            let disabled_activated = disabled_activated.clone();
                            menu.item(MenuItem::new("First").checked(true).on_click(
                                move |_, _, _| {
                                    activated_first.set(activated_first.get() + 1);
                                },
                            ))
                            .separator()
                            .item(MenuItem::new("Blocked").disabled(true).on_click(
                                move |_, _, _| {
                                    disabled_activated.set(disabled_activated.get() + 1);
                                },
                            ))
                            .item(
                                MenuItem::new("Second")
                                    .checked(false)
                                    .on_click(move |_, _, _| {
                                        activated_second.set(activated_second.get() + 1);
                                    }),
                            )
                        })
                        .default_open(self.default_open)
                        .on_open_change(move |open, _, _| {
                            open_events.borrow_mut().push(*open);
                        }),
                )
                .child(Button::new("outside-focus-target").label("Outside"))
        }
    }

    fn press_key(cx: &mut gpui::VisualTestContext, key: &str) {
        let keystroke = gpui::Keystroke::parse(key).unwrap();
        cx.simulate_event(gpui::KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        cx.simulate_event(gpui::KeyUpEvent { keystroke });
    }

    #[gpui::test]
    fn menu_opens_navigates_with_arrows_activates_with_enter_and_dismisses(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_base::init(cx);
            init(cx);
        });

        let activated_first = Rc::new(Cell::new(0));
        let activated_second = Rc::new(Cell::new(0));
        let disabled_activated = Rc::new(Cell::new(0));
        let open_events = Rc::new(std::cell::RefCell::new(Vec::new()));

        let (_view, cx) = cx.add_window_view({
            let activated_first = activated_first.clone();
            let activated_second = activated_second.clone();
            let disabled_activated = disabled_activated.clone();
            let open_events = open_events.clone();
            move |_, _| MenuHarness {
                default_open: false,
                activated_first,
                activated_second,
                disabled_activated,
                open_events,
            }
        });

        cx.run_until_parked();
        let trigger_bounds = cx
            .debug_bounds("harness-menu-trigger")
            .expect("trigger bounds");
        cx.simulate_click(trigger_bounds.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        assert_eq!(
            open_events.borrow().last().copied(),
            Some(true),
            "clicking the trigger must open the menu"
        );

        // First Down lands on "First"; second Down skips separator and disabled
        // "Blocked" and lands on "Second". Space activates via the same handler.
        press_key(cx, "down");
        cx.run_until_parked();
        press_key(cx, "down");
        cx.run_until_parked();
        press_key(cx, "space");
        cx.run_until_parked();

        assert_eq!(activated_first.get(), 0);
        assert_eq!(
            disabled_activated.get(),
            0,
            "disabled item must be skipped during keyboard navigation"
        );
        assert_eq!(
            activated_second.get(),
            1,
            "Space must activate the second enabled item"
        );
        assert_eq!(
            open_events.borrow().last().copied(),
            Some(false),
            "activating an item must dismiss the menu"
        );
    }

    #[gpui::test]
    fn escape_dismisses_an_open_menu(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_base::init(cx);
            init(cx);
        });

        let open_events = Rc::new(std::cell::RefCell::new(Vec::new()));
        let (_view, cx) = cx.add_window_view({
            let open_events = open_events.clone();
            move |_, _| MenuHarness {
                default_open: false,
                activated_first: Rc::new(Cell::new(0)),
                activated_second: Rc::new(Cell::new(0)),
                disabled_activated: Rc::new(Cell::new(0)),
                open_events,
            }
        });

        cx.run_until_parked();
        let trigger_bounds = cx
            .debug_bounds("harness-menu-trigger")
            .expect("trigger bounds");
        cx.simulate_click(trigger_bounds.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        assert_eq!(open_events.borrow().last().copied(), Some(true));

        cx.simulate_keystrokes("escape");
        cx.run_until_parked();

        assert_eq!(
            open_events.borrow().last().copied(),
            Some(false),
            "Escape must dismiss the open menu"
        );
    }

    #[gpui::test]
    fn arrow_navigation_wraps_within_enabled_items_and_never_escapes(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_base::init(cx);
            init(cx);
        });

        let activated_first = Rc::new(Cell::new(0));
        let activated_second = Rc::new(Cell::new(0));
        let open_events = Rc::new(std::cell::RefCell::new(Vec::new()));

        let (_view, cx) = cx.add_window_view({
            let activated_first = activated_first.clone();
            let activated_second = activated_second.clone();
            let open_events = open_events.clone();
            move |_, _| MenuHarness {
                default_open: false,
                activated_first,
                activated_second,
                disabled_activated: Rc::new(Cell::new(0)),
                open_events,
            }
        });

        cx.run_until_parked();
        let trigger_bounds = cx
            .debug_bounds("harness-menu-trigger")
            .expect("trigger bounds");
        cx.simulate_click(trigger_bounds.center(), gpui::Modifiers::none());
        cx.run_until_parked();

        // Down 3 times on a 2-enabled-item menu wraps back to "First" instead
        // of moving focus to "outside-focus-target".
        press_key(cx, "down");
        cx.run_until_parked();
        press_key(cx, "down");
        cx.run_until_parked();
        press_key(cx, "down");
        cx.run_until_parked();
        press_key(cx, "enter");
        cx.run_until_parked();

        assert_eq!(
            activated_first.get(),
            1,
            "Down past the last enabled item must wrap to the first item"
        );
        assert_eq!(activated_second.get(), 0);
    }
}
