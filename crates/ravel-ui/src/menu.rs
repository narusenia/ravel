// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Menu bar model.
//!
//! The menu bar is described declaratively as data so the same definition
//! drives the native macOS menu bar and the in-window menu used on
//! Windows/Linux. Each actionable item references a [`CommandId`]; rendering
//! resolves command [`label_key`](CommandId::label_key)s and shortcut hints
//! through the host's `t!` macro and active [`KeyBindings`].
//!
//! [`KeyBindings`]: crate::keybindings::KeyBindings

use crate::command::CommandId;
use crate::panel::{PanelKind, PanelVisibility};
use crate::preset::BuiltinPreset;

/// A single entry in a menu.
#[derive(Debug, Clone, PartialEq)]
pub enum MenuItem {
    /// An actionable command entry.
    Action {
        /// The command invoked when selected.
        command: CommandId,
        /// `Some(checked)` if the entry shows a checkbox (e.g. panel toggles).
        check: Option<bool>,
    },
    /// A horizontal separator.
    Separator,
    /// A nested submenu.
    Submenu(Menu),
}

impl MenuItem {
    /// Builds a plain action item.
    pub fn action(command: CommandId) -> Self {
        MenuItem::Action {
            command,
            check: None,
        }
    }

    /// Builds a checkable action item.
    pub fn check(command: CommandId, checked: bool) -> Self {
        MenuItem::Action {
            command,
            check: Some(checked),
        }
    }
}

/// A named menu (top-level or submenu).
#[derive(Debug, Clone, PartialEq)]
pub struct Menu {
    /// i18n label key for the menu title.
    pub label_key: &'static str,
    /// Ordered entries.
    pub items: Vec<MenuItem>,
}

impl Menu {
    /// Creates a menu from a title key and entries.
    pub fn new(label_key: &'static str, items: Vec<MenuItem>) -> Self {
        Self { label_key, items }
    }

    /// Collects every command reachable from this menu (recursively).
    pub fn commands(&self) -> Vec<CommandId> {
        let mut out = Vec::new();
        collect_commands(&self.items, &mut out);
        out
    }
}

fn collect_commands(items: &[MenuItem], out: &mut Vec<CommandId>) {
    for item in items {
        match item {
            MenuItem::Action { command, .. } => out.push(*command),
            MenuItem::Submenu(menu) => collect_commands(&menu.items, out),
            MenuItem::Separator => {}
        }
    }
}

/// The application menu bar: an ordered list of top-level menus.
#[derive(Debug, Clone, PartialEq)]
pub struct MenuBar {
    /// Top-level menus, left to right.
    pub menus: Vec<Menu>,
}

impl MenuBar {
    /// Builds the default menu bar.
    ///
    /// View-menu panel toggles reflect `visibility`; the Workspace menu marks
    /// `active_preset` as checked.
    pub fn build(visibility: &PanelVisibility, active_preset: Option<BuiltinPreset>) -> Self {
        let file = Menu::new(
            "menu.file",
            vec![
                MenuItem::action(CommandId::FileNew),
                MenuItem::action(CommandId::FileOpen),
                MenuItem::action(CommandId::FileImport),
                MenuItem::action(CommandId::FileExport),
                MenuItem::Separator,
                MenuItem::action(CommandId::FileSave),
                MenuItem::action(CommandId::FileSaveAs),
                MenuItem::Separator,
                MenuItem::action(CommandId::FileQuit),
            ],
        );

        let edit = Menu::new(
            "menu.edit",
            vec![
                MenuItem::action(CommandId::EditUndo),
                MenuItem::action(CommandId::EditRedo),
                MenuItem::Separator,
                MenuItem::action(CommandId::EditCut),
                MenuItem::action(CommandId::EditCopy),
                MenuItem::action(CommandId::EditPaste),
                MenuItem::Separator,
                MenuItem::action(CommandId::EditDelete),
                MenuItem::action(CommandId::EditDuplicate),
                MenuItem::Separator,
                // The app-wide settings dialog (REQ-PROJ-004). It sits in Edit
                // rather than a native application menu; the macOS convention
                // is revisited when `native_menu` support lands.
                MenuItem::action(CommandId::AppPreferences),
            ],
        );

        let mut view_items = vec![
            MenuItem::check(
                CommandId::ViewToggleOutliner,
                visibility.is_visible(PanelKind::Outliner),
            ),
            MenuItem::check(
                CommandId::ViewToggleTimeline,
                visibility.is_visible(PanelKind::Timeline),
            ),
            MenuItem::check(
                CommandId::ViewToggleNodeGraph,
                visibility.is_visible(PanelKind::NodeGraph),
            ),
            MenuItem::check(
                CommandId::ViewToggleViewer,
                visibility.is_visible(PanelKind::Viewer),
            ),
        ];
        #[cfg(feature = "experimental-panels")]
        view_items.push(MenuItem::check(
            CommandId::ViewToggleDopesheet,
            visibility.is_visible(PanelKind::Dopesheet),
        ));
        view_items.push(MenuItem::check(
            CommandId::ViewToggleProperties,
            visibility.is_visible(PanelKind::Properties),
        ));
        #[cfg(feature = "experimental-panels")]
        {
            view_items.push(MenuItem::check(
                CommandId::ViewToggleCurveEditor,
                visibility.is_visible(PanelKind::CurveEditor),
            ));
            view_items.push(MenuItem::check(
                CommandId::ViewToggleScopes,
                visibility.is_visible(PanelKind::Waveform),
            ));
        }
        view_items.push(MenuItem::check(
            CommandId::ViewToggleMediaBin,
            visibility.is_visible(PanelKind::MediaBin),
        ));
        #[cfg(feature = "experimental-panels")]
        {
            view_items.push(MenuItem::check(
                CommandId::ViewToggleTextEditor,
                visibility.is_visible(PanelKind::TextEditor),
            ));
            view_items.push(MenuItem::check(
                CommandId::ViewToggleShaderEditor,
                visibility.is_visible(PanelKind::ShaderEditor),
            ));
            view_items.push(MenuItem::check(
                CommandId::ViewToggleLuaConsole,
                visibility.is_visible(PanelKind::LuaConsole),
            ));
        }
        view_items.extend([
            MenuItem::check(
                CommandId::ViewToggleRenderQueue,
                visibility.is_visible(PanelKind::RenderQueue),
            ),
            MenuItem::check(
                CommandId::ViewToggleAttributeSpreadsheet,
                visibility.is_visible(PanelKind::AttributeSpreadsheet),
            ),
            MenuItem::Separator,
            // Not a `check` item: the only checkboxes the menu carries
            // come from state this headless model owns (panel visibility,
            // the active preset), and the node bodies' parameter rows are
            // application UI state the shell does not hold. The canvas
            // answers instead — the rows appear or the nodes shrink —
            // which is a stronger signal than a tick in a closed menu.
            MenuItem::action(CommandId::ViewToggleNodeParamValues),
            // Not a `check` item either: the direction is a persisted
            // setting the shell does not hold, and the canvas answers.
            MenuItem::action(CommandId::ViewToggleNodeFlowDirection),
            MenuItem::action(CommandId::ViewCycleNodeEdgeStyle),
            // Also not a `check` item, and it could not be one: it cycles
            // through three states rather than toggling, and the factor
            // lives in the application's project state, not in this
            // headless model.
            MenuItem::action(CommandId::ViewCyclePreviewResolution),
            MenuItem::action(CommandId::ViewFit),
            // Detaching had a label key and a keybinding but no menu row,
            // so it was reachable by chord alone. A panel-scoped chord can
            // shadow that one (`UX-7` binds the Timeline's split to the
            // same combination), which would have left it unreachable
            // while that panel had focus.
            MenuItem::action(CommandId::PanelDetach),
        ]);
        let view = Menu::new("menu.view", view_items);

        // Composition management (REQ-UI-013). The Outliner's buttons and
        // context menu dispatch these same commands.
        let composition = Menu::new(
            "menu.composition",
            vec![
                MenuItem::action(CommandId::CompositionNew),
                MenuItem::action(CommandId::CompositionSettings),
                MenuItem::Separator,
                MenuItem::action(CommandId::CompositionDuplicate),
                MenuItem::action(CommandId::CompositionDelete),
                MenuItem::Separator,
                // Project-level settings (REQ-PROJ-004), one menu away from the
                // composition-level settings above.
                MenuItem::action(CommandId::ProjectSettings),
                // The project's external parameter contract (REQ-PROJ-006).
                // It sits beside the project settings because both address the
                // project rather than the composition the menu is named after.
                MenuItem::action(CommandId::ProjectExposedParameters),
            ],
        );

        // Layer creation entries mirror the builtin template set
        // (REQ-LAYER-008; `CommandId::layer_template_key` is the mapping).
        let layer = Menu::new(
            "menu.layer",
            vec![
                MenuItem::action(CommandId::LayerAddSolid),
                MenuItem::action(CommandId::LayerAddShape),
                MenuItem::action(CommandId::LayerAddVideo),
                MenuItem::action(CommandId::LayerAddAudio),
                MenuItem::action(CommandId::LayerAddNull),
                MenuItem::action(CommandId::LayerAddAdjustment),
            ],
        );

        let playback = Menu::new(
            "menu.playback",
            vec![
                MenuItem::action(CommandId::PlaybackToggle),
                MenuItem::action(CommandId::PlaybackStop),
                MenuItem::Separator,
                MenuItem::action(CommandId::FrameStepBackward),
                MenuItem::action(CommandId::FrameStepForward),
                MenuItem::Separator,
                MenuItem::action(CommandId::PlaybackLoopIn),
                MenuItem::action(CommandId::PlaybackLoopOut),
                MenuItem::action(CommandId::PlaybackLoopClear),
            ],
        );

        let workspace = Menu::new(
            "menu.workspace",
            vec![
                MenuItem::check(
                    CommandId::WorkspaceEdit,
                    active_preset == Some(BuiltinPreset::Edit),
                ),
                MenuItem::check(
                    CommandId::WorkspaceNode,
                    active_preset == Some(BuiltinPreset::Node),
                ),
                MenuItem::check(
                    CommandId::WorkspaceColor,
                    active_preset == Some(BuiltinPreset::Color),
                ),
                MenuItem::check(
                    CommandId::WorkspaceMotion,
                    active_preset == Some(BuiltinPreset::Motion),
                ),
                MenuItem::Separator,
                MenuItem::action(CommandId::WorkspaceManageLayouts),
            ],
        );

        let help = Menu::new("menu.help", vec![MenuItem::action(CommandId::HelpAbout)]);

        MenuBar {
            menus: vec![
                file,
                edit,
                view,
                composition,
                layer,
                playback,
                workspace,
                help,
            ],
        }
    }

    /// Finds a top-level menu by its label key.
    pub fn menu(&self, label_key: &str) -> Option<&Menu> {
        self.menus.iter().find(|m| m.label_key == label_key)
    }

    /// Collects every command reachable from the whole bar.
    pub fn commands(&self) -> Vec<CommandId> {
        self.menus.iter().flat_map(Menu::commands).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_bar_has_expected_top_level_menus() {
        let bar = MenuBar::build(&PanelVisibility::new(), Some(BuiltinPreset::Edit));
        let titles: Vec<_> = bar.menus.iter().map(|m| m.label_key).collect();
        assert_eq!(
            titles,
            vec![
                "menu.file",
                "menu.edit",
                "menu.view",
                "menu.composition",
                "menu.layer",
                "menu.playback",
                "menu.workspace",
                "menu.help"
            ]
        );
    }

    #[test]
    fn workspace_menu_checks_active_preset() {
        let bar = MenuBar::build(&PanelVisibility::new(), Some(BuiltinPreset::Color));
        let ws = bar.menu("menu.workspace").unwrap();
        let checked: Vec<_> = ws
            .items
            .iter()
            .filter_map(|i| match i {
                MenuItem::Action {
                    command,
                    check: Some(true),
                } => Some(*command),
                _ => None,
            })
            .collect();
        assert_eq!(checked, vec![CommandId::WorkspaceColor]);
    }

    #[test]
    fn view_menu_reflects_visibility() {
        let vis = PanelVisibility::with_visible([PanelKind::Timeline]);
        let bar = MenuBar::build(&vis, None);
        let view = bar.menu("menu.view").unwrap();
        let timeline_checked = view.items.iter().any(|i| {
            matches!(
                i,
                MenuItem::Action {
                    command: CommandId::ViewToggleTimeline,
                    check: Some(true),
                }
            )
        });
        assert!(timeline_checked);
    }

    #[test]
    fn edit_and_view_menus_include_panel_commands() {
        let bar = MenuBar::build(&PanelVisibility::new(), None);
        let edit = bar.menu("menu.edit").unwrap().commands();
        let view = bar.menu("menu.view").unwrap().commands();

        assert!(edit.contains(&CommandId::EditDelete));
        assert!(edit.contains(&CommandId::EditDuplicate));
        assert!(view.contains(&CommandId::ViewFit));

        #[cfg(not(feature = "experimental-panels"))]
        for hidden in [
            CommandId::ViewToggleDopesheet,
            CommandId::ViewToggleCurveEditor,
            CommandId::ViewToggleScopes,
            CommandId::ViewToggleTextEditor,
            CommandId::ViewToggleShaderEditor,
            CommandId::ViewToggleLuaConsole,
        ] {
            assert!(
                !view.contains(&hidden),
                "placeholder panel toggle {hidden:?} must be hidden without experimental-panels"
            );
        }
    }

    /// `MED-APP-23` was a *menu* gap: the layout model and the shell could
    /// already toggle every panel, but four panels had no way in from the
    /// View menu. `every_panel_kind_is_reachable_from_a_view_toggle_command`
    /// (`shell`) guards the command side; this guards the other half, so a
    /// `view.toggle_*` command that never reaches a menu item fails here
    /// rather than shipping as an unopenable panel.
    #[test]
    fn every_view_toggle_command_appears_in_the_view_menu() {
        let bar = MenuBar::build(&PanelVisibility::new(), None);
        let view = bar.menu("menu.view").unwrap().commands();

        let toggles: Vec<CommandId> = CommandId::all()
            .filter(|cmd| cmd.as_str().starts_with("view.toggle_"))
            .filter(|cmd| {
                cfg!(feature = "experimental-panels")
                    || !matches!(
                        cmd,
                        CommandId::ViewToggleDopesheet
                            | CommandId::ViewToggleCurveEditor
                            | CommandId::ViewToggleScopes
                            | CommandId::ViewToggleTextEditor
                            | CommandId::ViewToggleShaderEditor
                            | CommandId::ViewToggleLuaConsole
                    )
            })
            .collect();
        assert!(!toggles.is_empty(), "no view.toggle_* commands at all");

        for cmd in toggles {
            assert!(
                view.contains(&cmd),
                "{} has no View menu item (see docs/dev/add-command.md)",
                cmd.as_str()
            );
        }
    }

    #[test]
    fn every_menu_command_is_known() {
        let bar = MenuBar::build(&PanelVisibility::new(), None);
        for cmd in bar.commands() {
            // Round-trips through the command table.
            assert_eq!(cmd.as_str().parse::<CommandId>().unwrap(), cmd);
        }
    }
}
