// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Customizable keybinding system.
//!
//! A keybinding maps a [`KeyChord`] (a key plus its modifier set) to a
//! [`CommandId`]. Bindings are loaded from TOML or JSON definition files (see
//! [`parser`]) so users can fully customize shortcuts and ship NLE presets.
//! Conflict detection prevents a single chord from being bound to two
//! different commands.

pub mod parser;

use crate::command::CommandId;
use std::collections::HashMap;
use std::fmt;
use std::str::FromStr;

/// Keyboard modifier set for a chord.
///
/// `command` corresponds to the platform "primary" modifier rendered as `Cmd`
/// on macOS and `Ctrl` on Windows/Linux; `control` is the literal Control key.
/// Definition files may use `Cmd`/`Super`/`Meta` for `command` and `Ctrl` for
/// `control`. Keeping them distinct lets a single binding file express
/// platform-correct shortcuts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Modifiers {
    /// Platform primary modifier (Cmd on macOS, Ctrl elsewhere).
    pub command: bool,
    /// Literal Control key.
    pub control: bool,
    /// Shift key.
    pub shift: bool,
    /// Alt / Option key.
    pub alt: bool,
}

impl Modifiers {
    /// No modifiers.
    pub const NONE: Modifiers = Modifiers {
        command: false,
        control: false,
        shift: false,
        alt: false,
    };

    /// Returns `true` if no modifier is set.
    pub fn is_empty(self) -> bool {
        self == Modifiers::NONE
    }
}

/// A named (non-character) key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NamedKey {
    Space,
    Enter,
    Tab,
    Escape,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    /// Function key F1–F24.
    Function(u8),
}

/// The non-modifier portion of a chord.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    /// A printable character key (normalized to lowercase).
    Char(char),
    /// A named key.
    Named(NamedKey),
}

/// A full key chord: a key plus its active modifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyChord {
    /// Active modifiers.
    pub modifiers: Modifiers,
    /// The triggering key.
    pub key: Key,
}

impl KeyChord {
    /// Builds a chord from modifiers and a key.
    pub fn new(modifiers: Modifiers, key: Key) -> Self {
        Self { modifiers, key }
    }

    /// Formats this chord for human display on the given platform
    /// (`LOW-APP-25`).
    ///
    /// Unlike [`fmt::Display`], which is the canonical asset/serialization
    /// format (`Cmd+S` on every platform), this renders the primary modifier
    /// (`command`) as `Cmd+` on macOS and `Ctrl+` on Windows/Linux so users on
    /// non-macOS systems read the key they actually press.
    pub fn display_for_platform(self, is_macos: bool) -> String {
        let mut out = String::new();
        let m = self.modifiers;
        if is_macos {
            if m.command {
                out.push_str("Cmd+");
            }
            if m.control {
                out.push_str("Ctrl+");
            }
        } else if m.command || m.control {
            out.push_str("Ctrl+");
        }
        if m.alt {
            out.push_str("Alt+");
        }
        if m.shift {
            out.push_str("Shift+");
        }
        match self.key {
            Key::Char(c) => out.push(c.to_ascii_uppercase()),
            Key::Named(named) => out.push_str(&named_key_label(named)),
        }
        out
    }

    /// Formats this chord for human display on the current target platform.
    pub fn display_label(self) -> String {
        self.display_for_platform(cfg!(target_os = "macos"))
    }
}

/// Error returned when a chord string cannot be parsed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ChordParseError {
    /// The chord string was empty.
    #[error("empty key chord")]
    Empty,
    /// A modifier or key token was not recognized.
    #[error("unrecognized key token: {0}")]
    UnknownToken(String),
    /// The chord had modifiers but no terminal key.
    #[error("key chord '{0}' has no key after its modifiers")]
    MissingKey(String),
}

impl FromStr for KeyChord {
    type Err = ChordParseError;

    /// Parses a chord such as `"Ctrl+Shift+Z"` or `"Space"`.
    ///
    /// Tokens are `+`-separated. All leading tokens are treated as modifiers;
    /// the final token is the key.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return Err(ChordParseError::Empty);
        }

        let tokens: Vec<&str> = trimmed.split('+').map(str::trim).collect();
        let (key_token, modifier_tokens) = tokens
            .split_last()
            .expect("split always yields at least one token");

        if key_token.is_empty() {
            return Err(ChordParseError::MissingKey(trimmed.to_owned()));
        }

        let mut modifiers = Modifiers::NONE;
        for token in modifier_tokens {
            match token.to_ascii_lowercase().as_str() {
                "cmd" | "command" | "super" | "meta" | "win" => modifiers.command = true,
                "ctrl" | "control" => modifiers.control = true,
                "shift" => modifiers.shift = true,
                "alt" | "option" | "opt" => modifiers.alt = true,
                "" => return Err(ChordParseError::MissingKey(trimmed.to_owned())),
                _ => return Err(ChordParseError::UnknownToken((*token).to_owned())),
            }
        }

        let key = parse_key(key_token)?;
        Ok(KeyChord::new(modifiers, key))
    }
}

fn parse_key(token: &str) -> Result<Key, ChordParseError> {
    let named = match token.to_ascii_lowercase().as_str() {
        "space" => Some(NamedKey::Space),
        "enter" | "return" => Some(NamedKey::Enter),
        "tab" => Some(NamedKey::Tab),
        "escape" | "esc" => Some(NamedKey::Escape),
        "backspace" => Some(NamedKey::Backspace),
        "delete" | "del" => Some(NamedKey::Delete),
        "left" => Some(NamedKey::Left),
        "right" => Some(NamedKey::Right),
        "up" => Some(NamedKey::Up),
        "down" => Some(NamedKey::Down),
        "home" => Some(NamedKey::Home),
        "end" => Some(NamedKey::End),
        "pageup" | "pgup" => Some(NamedKey::PageUp),
        "pagedown" | "pgdn" => Some(NamedKey::PageDown),
        _ => None,
    };
    if let Some(named) = named {
        return Ok(Key::Named(named));
    }

    // Function keys: F1..F24
    if let Some(rest) = token.strip_prefix(['F', 'f'])
        && let Ok(n) = rest.parse::<u8>()
        && (1..=24).contains(&n)
    {
        return Ok(Key::Named(NamedKey::Function(n)));
    }

    // Single character key.
    let mut chars = token.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => Ok(Key::Char(c.to_ascii_lowercase())),
        _ => Err(ChordParseError::UnknownToken(token.to_owned())),
    }
}

impl fmt::Display for KeyChord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let m = self.modifiers;
        if m.command {
            f.write_str("Cmd+")?;
        }
        if m.control {
            f.write_str("Ctrl+")?;
        }
        if m.alt {
            f.write_str("Alt+")?;
        }
        if m.shift {
            f.write_str("Shift+")?;
        }
        match self.key {
            Key::Char(c) => write!(f, "{}", c.to_ascii_uppercase()),
            Key::Named(named) => write!(f, "{}", named_key_label(named)),
        }
    }
}

fn named_key_label(named: NamedKey) -> String {
    match named {
        NamedKey::Space => "Space".to_owned(),
        NamedKey::Enter => "Enter".to_owned(),
        NamedKey::Tab => "Tab".to_owned(),
        NamedKey::Escape => "Escape".to_owned(),
        NamedKey::Backspace => "Backspace".to_owned(),
        NamedKey::Delete => "Delete".to_owned(),
        NamedKey::Left => "Left".to_owned(),
        NamedKey::Right => "Right".to_owned(),
        NamedKey::Up => "Up".to_owned(),
        NamedKey::Down => "Down".to_owned(),
        NamedKey::Home => "Home".to_owned(),
        NamedKey::End => "End".to_owned(),
        NamedKey::PageUp => "PageUp".to_owned(),
        NamedKey::PageDown => "PageDown".to_owned(),
        NamedKey::Function(n) => format!("F{n}"),
    }
}

/// A conflict between two commands bound to the same chord.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyConflict {
    /// The contested chord.
    pub chord: KeyChord,
    /// The command already bound to the chord.
    pub existing: CommandId,
    /// The command that attempted to take the chord.
    pub incoming: CommandId,
}

/// Error returned by [`KeyBindings::bind`] when a chord is already taken.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("key chord '{}' is already bound to '{}' (cannot bind '{}')", .0.chord, .0.existing, .0.incoming)]
pub struct ConflictError(pub KeyConflict);

/// One keybinding confined to a GPUI key context (e.g. `"Viewer"`,
/// `"Timeline"`, `"NodeEditor"`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ScopedBinding {
    /// GPUI key context name.
    pub context: String,
    /// Triggering chord.
    pub chord: KeyChord,
    /// Command dispatched when pressed inside `context`.
    pub command: CommandId,
}

/// A set of chord-to-command bindings (global workspace bindings plus
/// context-scoped panel bindings).
#[derive(Debug, Clone, Default)]
pub struct KeyBindings {
    map: HashMap<KeyChord, CommandId>,
    scoped: Vec<ScopedBinding>,
}

impl KeyBindings {
    /// Creates an empty binding set.
    pub fn new() -> Self {
        Self::default()
    }

    /// Binds `chord` globally to `command`, returning an error if the chord is
    /// already bound to a different command. Re-binding a chord to the same
    /// command is a no-op success.
    pub fn bind(&mut self, chord: KeyChord, command: CommandId) -> Result<(), ConflictError> {
        if let Some(&existing) = self.map.get(&chord) {
            if existing != command {
                return Err(ConflictError(KeyConflict {
                    chord,
                    existing,
                    incoming: command,
                }));
            }
            return Ok(());
        }
        self.map.insert(chord, command);
        Ok(())
    }

    /// Binds `chord` to `command` within `context`, returning an error if the
    /// same `(context, chord)` is already bound to a different command.
    pub fn bind_scoped(
        &mut self,
        context: impl Into<String>,
        chord: KeyChord,
        command: CommandId,
    ) -> Result<(), ConflictError> {
        let context = context.into();
        if let Some(existing) = self
            .scoped
            .iter()
            .find(|entry| entry.context == context && entry.chord == chord)
        {
            if existing.command != command {
                return Err(ConflictError(KeyConflict {
                    chord,
                    existing: existing.command,
                    incoming: command,
                }));
            }
            return Ok(());
        }
        self.scoped.push(ScopedBinding {
            context,
            chord,
            command,
        });
        Ok(())
    }

    /// Binds `chord` globally to `command`, replacing any previous binding.
    ///
    /// Crate-private on purpose: it is [`Self::bind`] with the conflict check
    /// removed, so a public version would be a way to bypass
    /// [`ConflictError`] — the invariant that one chord names one command —
    /// without noticing. The only caller is
    /// [`parser::overlay_user_toml`](crate::keybindings::parser::overlay_user_toml),
    /// which has already established that the chord is free in the set it is
    /// filling. Callers outside this crate use `bind` and handle the error.
    pub(crate) fn force_bind(&mut self, chord: KeyChord, command: CommandId) {
        self.map.insert(chord, command);
    }

    /// Binds `chord` to `command` within `context`, replacing any previous
    /// binding for the same `(context, chord)`.
    pub(crate) fn force_bind_scoped(
        &mut self,
        context: String,
        chord: KeyChord,
        command: CommandId,
    ) {
        if let Some(existing) = self
            .scoped
            .iter_mut()
            .find(|entry| entry.context == context && entry.chord == chord)
        {
            existing.command = command;
            return;
        }
        self.scoped.push(ScopedBinding {
            context,
            chord,
            command,
        });
    }

    /// Resolves a global chord to its bound command, if any.
    pub fn resolve(&self, chord: &KeyChord) -> Option<CommandId> {
        self.map.get(chord).copied()
    }

    /// Resolves a chord within `context` to its bound command, if any.
    pub fn resolve_in(&self, context: &str, chord: &KeyChord) -> Option<CommandId> {
        self.scoped
            .iter()
            .find(|entry| entry.context == context && &entry.chord == chord)
            .map(|entry| entry.command)
    }

    /// Returns the number of global bindings.
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// Returns the number of context-scoped bindings.
    pub fn scoped_len(&self) -> usize {
        self.scoped.len()
    }

    /// Returns `true` if there are no global or scoped bindings.
    pub fn is_empty(&self) -> bool {
        self.map.is_empty() && self.scoped.is_empty()
    }

    /// Iterates over all global bindings.
    pub fn iter(&self) -> impl Iterator<Item = (&KeyChord, CommandId)> {
        self.map.iter().map(|(c, cmd)| (c, *cmd))
    }

    /// Iterates over all context-scoped bindings in declaration order.
    pub fn scoped_iter(&self) -> impl Iterator<Item = &ScopedBinding> {
        self.scoped.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_modifier_chord() {
        let chord: KeyChord = "Ctrl+Shift+Z".parse().unwrap();
        assert!(chord.modifiers.control);
        assert!(chord.modifiers.shift);
        assert!(!chord.modifiers.command);
        assert_eq!(chord.key, Key::Char('z'));
    }

    #[test]
    fn parses_cmd_aliases_to_command_modifier() {
        for s in ["Cmd+S", "Super+S", "Meta+S", "Win+S"] {
            let chord: KeyChord = s.parse().unwrap();
            assert!(chord.modifiers.command, "{s} should set command");
            assert_eq!(chord.key, Key::Char('s'));
        }
    }

    #[test]
    fn parses_named_and_function_keys() {
        assert_eq!(
            "Space".parse::<KeyChord>().unwrap().key,
            Key::Named(NamedKey::Space)
        );
        assert_eq!(
            "Shift+Delete".parse::<KeyChord>().unwrap().key,
            Key::Named(NamedKey::Delete)
        );
        assert_eq!(
            "F5".parse::<KeyChord>().unwrap().key,
            Key::Named(NamedKey::Function(5))
        );
    }

    #[test]
    fn rejects_empty_and_unknown() {
        assert_eq!("".parse::<KeyChord>().unwrap_err(), ChordParseError::Empty);
        assert!(matches!(
            "Ctrl+Boop".parse::<KeyChord>().unwrap_err(),
            ChordParseError::UnknownToken(_)
        ));
        assert!(matches!(
            "Frobnicate+A".parse::<KeyChord>().unwrap_err(),
            ChordParseError::UnknownToken(_)
        ));
    }

    #[test]
    fn case_insensitive_and_roundtrips_display() {
        let chord: KeyChord = "ctrl+shift+z".parse().unwrap();
        assert_eq!(chord.to_string(), "Ctrl+Shift+Z");
        let reparsed: KeyChord = chord.to_string().parse().unwrap();
        assert_eq!(chord, reparsed);
    }

    #[test]
    fn binding_detects_conflict() {
        let mut kb = KeyBindings::new();
        let chord: KeyChord = "Ctrl+Z".parse().unwrap();
        kb.bind(chord, CommandId::EditUndo).unwrap();
        // Same command -> ok.
        kb.bind(chord, CommandId::EditUndo).unwrap();
        // Different command -> conflict.
        let err = kb.bind(chord, CommandId::EditRedo).unwrap_err();
        assert_eq!(err.0.existing, CommandId::EditUndo);
        assert_eq!(err.0.incoming, CommandId::EditRedo);
    }

    #[test]
    fn resolve_returns_bound_command() {
        let mut kb = KeyBindings::new();
        let chord: KeyChord = "Cmd+S".parse().unwrap();
        kb.bind(chord, CommandId::FileSave).unwrap();
        assert_eq!(kb.resolve(&chord), Some(CommandId::FileSave));
        let other: KeyChord = "Cmd+O".parse().unwrap();
        assert_eq!(kb.resolve(&other), None);
    }

    #[test]
    fn force_bind_overrides() {
        let mut kb = KeyBindings::new();
        let chord: KeyChord = "Ctrl+Z".parse().unwrap();
        kb.bind(chord, CommandId::EditUndo).unwrap();
        kb.force_bind(chord, CommandId::EditRedo);
        assert_eq!(kb.resolve(&chord), Some(CommandId::EditRedo));
        assert_eq!(kb.len(), 1);
    }

    /// `Display` is the persisted asset spelling (`Cmd+S` everywhere);
    /// `display_for_platform` switches the primary modifier for UI rendering
    /// (`LOW-APP-25`).
    #[test]
    fn display_keeps_storage_format_while_platform_display_branches() {
        let save: KeyChord = "Cmd+S".parse().unwrap();
        assert_eq!(save.to_string(), "Cmd+S");
        assert_eq!(save.display_for_platform(true), "Cmd+S");
        assert_eq!(save.display_for_platform(false), "Ctrl+S");

        let save_as: KeyChord = "Cmd+Shift+S".parse().unwrap();
        assert_eq!(save_as.to_string(), "Cmd+Shift+S");
        assert_eq!(save_as.display_for_platform(true), "Cmd+Shift+S");
        assert_eq!(save_as.display_for_platform(false), "Ctrl+Shift+S");

        let plain: KeyChord = "Alt+1".parse().unwrap();
        assert_eq!(plain.display_for_platform(true), "Alt+1");
        assert_eq!(plain.display_for_platform(false), "Alt+1");
    }

    #[test]
    fn scoped_bindings_allow_same_chord_in_distinct_contexts_and_detect_same_context_conflict() {
        let mut kb = KeyBindings::new();
        let dup: KeyChord = "Cmd+D".parse().unwrap();
        kb.bind_scoped("NodeEditor", dup, CommandId::EditDuplicate)
            .unwrap();
        kb.bind_scoped("Timeline", dup, CommandId::EditDuplicate)
            .unwrap();
        assert_eq!(kb.scoped_len(), 2);
        assert_eq!(
            kb.resolve_in("NodeEditor", &dup),
            Some(CommandId::EditDuplicate)
        );
        assert_eq!(
            kb.resolve_in("Timeline", &dup),
            Some(CommandId::EditDuplicate)
        );
        assert_eq!(kb.resolve_in("Viewer", &dup), None);

        let err = kb
            .bind_scoped("NodeEditor", dup, CommandId::EditDelete)
            .unwrap_err();
        assert_eq!(err.0.existing, CommandId::EditDuplicate);
        assert_eq!(err.0.incoming, CommandId::EditDelete);
    }
}
