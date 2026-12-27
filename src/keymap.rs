use std::collections::{BTreeMap, BTreeSet};

use egui::{Key, Modifiers};

use crate::action::Action;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeySpec {
    pub key: Key,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl KeySpec {
    fn matches(&self, key: Key, modifiers: Modifiers) -> bool {
        let ctrl = modifiers.ctrl || modifiers.command;
        self.key == key
            && self.ctrl == ctrl
            && self.shift == modifiers.shift
            && self.alt == modifiers.alt
    }

    pub fn modifiers(&self) -> Modifiers {
        Modifiers {
            alt: self.alt,
            ctrl: self.ctrl,
            shift: self.shift,
            mac_cmd: false,
            command: false,
        }
    }
}

#[derive(Clone)]
pub struct Keymap {
    pending_g: bool,
    overrides: Vec<(KeySpec, Action)>,
    overridden: BTreeSet<String>,
}

impl Keymap {
    pub fn reset_sequence(&mut self) {
        self.pending_g = false;
    }

    pub fn new() -> Self {
        Self {
            pending_g: false,
            overrides: Vec::new(),
            overridden: BTreeSet::new(),
        }
    }

    pub fn with_keys(keys: &BTreeMap<String, String>) -> Self {
        let mut map = Self::new();
        for (name, spec) in keys {
            let Some(action) = action_from_name(name) else {
                continue;
            };
            let Some(parsed) = parse_key_spec(spec) else {
                continue;
            };
            let canonical = action_name(&action).unwrap_or(name.as_str());
            map.overridden.insert(canonical.to_owned());
            map.overrides.push((parsed, action));
        }
        map
    }

    fn is_overridden(&self, name: &str) -> bool {
        self.overridden.contains(name)
    }

    pub fn resolve(
        &mut self,
        key: Key,
        modifiers: Modifiers,
        page_step: isize,
    ) -> Option<Action> {
        let ctrl = modifiers.ctrl || modifiers.command;
        let plain = !modifiers.ctrl && !modifiers.command && !modifiers.alt;
        let unmodified = plain && !modifiers.shift;
        let was_pending_g = self.pending_g;
        if key != Key::G || !plain {
            self.pending_g = false;
        }

        if was_pending_g
            && unmodified
            && key == Key::T
            && !self.is_overridden("next_tab")
        {
            self.pending_g = false;
            return Some(Action::NextTab);
        }
        if was_pending_g
            && plain
            && modifiers.shift
            && key == Key::T
            && !self.is_overridden("prev_tab")
        {
            self.pending_g = false;
            return Some(Action::PrevTab);
        }

        for (spec, action) in &self.overrides {
            if spec.matches(key, modifiers) {
                self.pending_g = false;
                return Some(action.clone());
            }
        }

        let action = self.resolve_default(key, modifiers, ctrl, plain, unmodified, page_step)?;
        if let Some(name) = action_name(&action)
            && self.is_overridden(name)
        {
            return None;
        }
        Some(action)
    }

    fn resolve_default(
        &mut self,
        key: Key,
        modifiers: Modifiers,
        ctrl: bool,
        plain: bool,
        unmodified: bool,
        page_step: isize,
    ) -> Option<Action> {
        match key {
            Key::J if unmodified => Some(Action::MoveSel(1)),
            Key::ArrowDown if plain => Some(Action::MoveSel(1)),
            Key::K if unmodified => Some(Action::MoveSel(-1)),
            Key::ArrowUp if plain => Some(Action::MoveSel(-1)),
            Key::H if unmodified => Some(Action::GoParent),
            Key::ArrowLeft | Key::Backspace if plain => Some(Action::GoParent),
            Key::L | Key::O if unmodified => Some(Action::EnterSelected),
            Key::ArrowRight if plain => Some(Action::EnterSelected),
            Key::Enter if plain => Some(Action::EnterSelected),
            Key::PageDown if plain => Some(Action::MoveSel(20)),
            Key::PageUp if plain => Some(Action::MoveSel(-20)),
            Key::Home if plain => Some(Action::MoveTo(0)),
            Key::End if plain => Some(Action::MoveTo(usize::MAX)),
            Key::G if plain && modifiers.shift => {
                self.pending_g = false;
                Some(Action::MoveTo(usize::MAX))
            }
            Key::G if plain && self.pending_g => {
                self.pending_g = false;
                Some(Action::MoveTo(0))
            }
            Key::G if plain => {
                self.pending_g = true;
                None
            }
            Key::D if ctrl && !modifiers.alt => {
                Some(Action::MoveSel(page_step.max(5)))
            }
            Key::U if ctrl && !modifiers.alt => {
                Some(Action::MoveSel(-page_step.max(5)))
            }
            Key::F if ctrl && !modifiers.alt => Some(Action::MoveSel(20)),
            Key::B if ctrl && !modifiers.alt => Some(Action::MoveSel(-20)),
            Key::R if ctrl && !modifiers.alt => Some(Action::Reload),
            Key::Y if unmodified => Some(Action::Yank { cut: false }),
            Key::X if unmodified => Some(Action::Yank { cut: true }),
            Key::P if unmodified => Some(Action::Paste),
            Key::C if ctrl && !modifiers.shift && !modifiers.alt => {
                Some(Action::Yank { cut: false })
            }
            Key::X if ctrl && !modifiers.shift && !modifiers.alt => {
                Some(Action::Yank { cut: true })
            }
            Key::V if ctrl && !modifiers.shift && !modifiers.alt => {
                Some(Action::Paste)
            }
            Key::U if unmodified => Some(Action::Undo),
            Key::E if unmodified => Some(Action::ExtractArchive),
            Key::D if unmodified => Some(Action::RequestDelete),
            Key::R if unmodified => Some(Action::StartRename),
            Key::A if ctrl && !modifiers.alt => Some(Action::SelectAll),
            Key::A if plain && modifiers.shift => Some(Action::StartNew { dir: true }),
            Key::A if unmodified => Some(Action::StartNew { dir: false }),
            Key::Space if unmodified => Some(Action::ToggleMark),
            Key::V if unmodified => Some(Action::ToggleVisualSelect),
            Key::C if unmodified => Some(Action::CopyPath { name_only: false }),
            Key::C if plain && modifiers.shift => {
                Some(Action::CopyPath { name_only: true })
            }
            Key::T if plain && modifiers.shift => Some(Action::OpenTerminal(None)),
            Key::E if plain && modifiers.shift => Some(Action::RevealInSystem(None)),
            Key::Period if plain => Some(Action::ToggleHidden),
            Key::Backslash if plain => Some(Action::ToggleThreePane),
            Key::S if unmodified => Some(Action::Tools(crate::tools::Mode::Search)),
            Key::F6 if unmodified => Some(Action::Tools(crate::tools::Mode::Sort)),
            Key::P if ctrl && modifiers.shift && !modifiers.alt => Some(Action::Tools(crate::tools::Mode::Commands)),
            Key::Questionmark | Key::Slash if plain && (modifiers.shift || key == Key::Questionmark) => Some(Action::Tools(crate::tools::Mode::Help)),
            Key::Slash if plain => Some(Action::OpenFilter),
            Key::Escape if plain => Some(Action::CloseFilterClear),
            Key::T if unmodified => Some(Action::NewTab),
            Key::T if ctrl && !modifiers.shift && !modifiers.alt => {
                Some(Action::NewTab)
            }
            Key::W if ctrl && !modifiers.shift && !modifiers.alt => {
                Some(Action::CloseTab)
            }
            Key::T if ctrl && modifiers.shift && !modifiers.alt => {
                Some(Action::ReopenTab)
            }
            Key::Tab if ctrl && !modifiers.shift && !modifiers.alt => {
                Some(Action::NextTab)
            }
            Key::Tab if ctrl && modifiers.shift && !modifiers.alt => {
                Some(Action::PrevTab)
            }
            Key::Num1 if ctrl && !modifiers.alt => Some(Action::SwitchTab(0)),
            Key::Num2 if ctrl && !modifiers.alt => Some(Action::SwitchTab(1)),
            Key::Num3 if ctrl && !modifiers.alt => Some(Action::SwitchTab(2)),
            Key::Num4 if ctrl && !modifiers.alt => Some(Action::SwitchTab(3)),
            Key::Num5 if ctrl && !modifiers.alt => Some(Action::SwitchTab(4)),
            Key::Num6 if ctrl && !modifiers.alt => Some(Action::SwitchTab(5)),
            Key::Num7 if ctrl && !modifiers.alt => Some(Action::SwitchTab(6)),
            Key::Num8 if ctrl && !modifiers.alt => Some(Action::SwitchTab(7)),
            Key::Num9 if ctrl && !modifiers.alt => Some(Action::SwitchTab(8)),
            Key::B if unmodified => Some(Action::OpenBookmarks),
            Key::B if plain && modifiers.shift => Some(Action::ToggleBookmark),
            Key::Z if unmodified => Some(Action::OpenHistory),
            Key::M if unmodified => Some(Action::ToggleMarkdownSource),
            Key::I if unmodified => Some(Action::CalcSize),
            Key::OpenBracket if unmodified => Some(Action::PrevPreviewPage),
            Key::CloseBracket if unmodified => Some(Action::NextPreviewPage),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn pending_g(&self) -> bool {
        self.pending_g
    }
}

pub fn action_from_name(name: &str) -> Option<Action> {
    Some(match name {
        "move_down" => Action::MoveSel(1),
        "move_up" => Action::MoveSel(-1),
        "go_parent" => Action::GoParent,
        "enter_selected" => Action::EnterSelected,
        "top" => Action::MoveTo(0),
        "bottom" => Action::MoveTo(usize::MAX),
        "reload" => Action::Reload,
        "toggle_hidden" => Action::ToggleHidden,
        "toggle_three_pane" => Action::ToggleThreePane,
        "toggle_mark" => Action::ToggleMark,
        "toggle_visual_select" => Action::ToggleVisualSelect,
        "select_all" => Action::SelectAll,
        "yank" => Action::Yank { cut: false },
        "cut" => Action::Yank { cut: true },
        "paste" => Action::Paste,
        "undo" => Action::Undo,
        "extract_archive" => Action::ExtractArchive,
        "request_delete" => Action::RequestDelete,
        "start_rename" => Action::StartRename,
        "start_new_file" => Action::StartNew { dir: false },
        "start_new_dir" => Action::StartNew { dir: true },
        "copy_path" => Action::CopyPath { name_only: false },
        "copy_name" => Action::CopyPath { name_only: true },
        "open_terminal" => Action::OpenTerminal(None),
        "reveal_in_system" => Action::RevealInSystem(None),
        "open_filter" => Action::OpenFilter,
        "escape" => Action::CloseFilterClear,
        "new_tab" => Action::NewTab,
        "close_tab" => Action::CloseTab,
        "reopen_tab" => Action::ReopenTab,
        "next_tab" => Action::NextTab,
        "prev_tab" => Action::PrevTab,
        "toggle_theme" => Action::ToggleTheme,
        "open_bookmarks" => Action::OpenBookmarks,
        "toggle_bookmark" => Action::ToggleBookmark,
        "open_history" => Action::OpenHistory,
        "toggle_markdown_source" => Action::ToggleMarkdownSource,
        "search" => Action::Tools(crate::tools::Mode::Search),
        "sort" => Action::Tools(crate::tools::Mode::Sort),
        "commands" => Action::Tools(crate::tools::Mode::Commands),
        "help" => Action::Tools(crate::tools::Mode::Help),
        "calc_size" => Action::CalcSize,
        "prev_preview_page" => Action::PrevPreviewPage,
        "next_preview_page" => Action::NextPreviewPage,
        _ => return None,
    })
}

pub fn action_name(action: &Action) -> Option<&'static str> {
    Some(match action {
        Action::MoveSel(1) => "move_down",
        Action::MoveSel(-1) => "move_up",
        Action::GoParent => "go_parent",
        Action::EnterSelected => "enter_selected",
        Action::MoveTo(0) => "top",
        Action::MoveTo(usize::MAX) => "bottom",
        Action::Reload => "reload",
        Action::ToggleHidden => "toggle_hidden",
        Action::ToggleThreePane => "toggle_three_pane",
        Action::ToggleMark => "toggle_mark",
        Action::ToggleVisualSelect => "toggle_visual_select",
        Action::SelectAll => "select_all",
        Action::Yank { cut: false } => "yank",
        Action::Yank { cut: true } => "cut",
        Action::Paste => "paste",
        Action::Undo => "undo",
        Action::ExtractArchive => "extract_archive",
        Action::RequestDelete => "request_delete",
        Action::StartRename => "start_rename",
        Action::StartNew { dir: false } => "start_new_file",
        Action::StartNew { dir: true } => "start_new_dir",
        Action::CopyPath { name_only: false } => "copy_path",
        Action::CopyPath { name_only: true } => "copy_name",
        Action::OpenTerminal(None) => "open_terminal",
        Action::RevealInSystem(None) => "reveal_in_system",
        Action::OpenFilter => "open_filter",
        Action::CloseFilterClear => "escape",
        Action::NewTab => "new_tab",
        Action::CloseTab => "close_tab",
        Action::ReopenTab => "reopen_tab",
        Action::NextTab => "next_tab",
        Action::PrevTab => "prev_tab",
        Action::ToggleTheme => "toggle_theme",
        Action::OpenBookmarks => "open_bookmarks",
        Action::ToggleBookmark => "toggle_bookmark",
        Action::OpenHistory => "open_history",
        Action::ToggleMarkdownSource => "toggle_markdown_source",
        Action::Tools(crate::tools::Mode::Search) => "search",
        Action::Tools(crate::tools::Mode::Sort) => "sort",
        Action::Tools(crate::tools::Mode::Commands) => "commands",
        Action::Tools(crate::tools::Mode::Help) => "help",
        Action::CalcSize => "calc_size",
        Action::PrevPreviewPage => "prev_preview_page",
        Action::NextPreviewPage => "next_preview_page",
        _ => return None,
    })
}

pub fn parse_key_spec(spec: &str) -> Option<KeySpec> {
    let spec = spec.trim();
    if spec.is_empty() {
        return None;
    }
    let parts: Vec<&str> = spec.split('+').map(str::trim).collect();
    if parts.iter().any(|part| part.is_empty()) {
        return None;
    }
    let key_part = *parts.last()?;
    let mut ctrl = false;
    let mut shift = false;
    let mut alt = false;
    for modifier in &parts[..parts.len() - 1] {
        match modifier.to_ascii_lowercase().as_str() {
            "ctrl" | "control" | "cmd" | "command" => ctrl = true,
            "shift" => shift = true,
            "alt" | "opt" | "option" => alt = true,
            _ => return None,
        }
    }
    let (key, implied_shift) = parse_key_name(key_part)?;
    Some(KeySpec {
        key,
        ctrl,
        shift: shift || implied_shift,
        alt,
    })
}

fn parse_key_name(name: &str) -> Option<(Key, bool)> {
    let chars: Vec<char> = name.chars().collect();
    if chars.len() == 1 {
        let ch = chars[0];
        if ch.is_ascii_alphabetic() {
            return Some((
                letter_key(ch.to_ascii_uppercase())?,
                ch.is_ascii_uppercase(),
            ));
        }
        if ch.is_ascii_digit() {
            return Some((digit_key(ch)?, false));
        }
        let key = match ch {
            '\\' => Key::Backslash,
            '/' => Key::Slash,
            '.' => Key::Period,
            ',' => Key::Comma,
            ';' => Key::Semicolon,
            '\'' => Key::Quote,
            '-' => Key::Minus,
            '=' => Key::Equals,
            '[' => Key::OpenBracket,
            ']' => Key::CloseBracket,
            '`' => Key::Backtick,
            _ => return None,
        };
        return Some((key, false));
    }
    let key = match name.to_ascii_lowercase().as_str() {
        "space" => Key::Space,
        "enter" | "return" => Key::Enter,
        "esc" | "escape" => Key::Escape,
        "tab" => Key::Tab,
        "backspace" => Key::Backspace,
        "up" | "arrowup" => Key::ArrowUp,
        "down" | "arrowdown" => Key::ArrowDown,
        "left" | "arrowleft" => Key::ArrowLeft,
        "right" | "arrowright" => Key::ArrowRight,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        "home" => Key::Home,
        "end" => Key::End,
        "backslash" => Key::Backslash,
        "slash" => Key::Slash,
        "period" => Key::Period,
        "delete" => Key::Delete,
        "insert" => Key::Insert,
        _ => return None,
    };
    Some((key, false))
}

fn letter_key(upper: char) -> Option<Key> {
    Some(match upper {
        'A' => Key::A,
        'B' => Key::B,
        'C' => Key::C,
        'D' => Key::D,
        'E' => Key::E,
        'F' => Key::F,
        'G' => Key::G,
        'H' => Key::H,
        'I' => Key::I,
        'J' => Key::J,
        'K' => Key::K,
        'L' => Key::L,
        'M' => Key::M,
        'N' => Key::N,
        'O' => Key::O,
        'P' => Key::P,
        'Q' => Key::Q,
        'R' => Key::R,
        'S' => Key::S,
        'T' => Key::T,
        'U' => Key::U,
        'V' => Key::V,
        'W' => Key::W,
        'X' => Key::X,
        'Y' => Key::Y,
        'Z' => Key::Z,
        _ => return None,
    })
}

fn digit_key(ch: char) -> Option<Key> {
    Some(match ch {
        '0' => Key::Num0,
        '1' => Key::Num1,
        '2' => Key::Num2,
        '3' => Key::Num3,
        '4' => Key::Num4,
        '5' => Key::Num5,
        '6' => Key::Num6,
        '7' => Key::Num7,
        '8' => Key::Num8,
        '9' => Key::Num9,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_g_resets_on_non_g_and_modified_keys() {
        let mut map = Keymap::new();
        assert_eq!(map.resolve(Key::G, Modifiers::NONE, 5), None);
        assert!(map.pending_g());
        assert_eq!(map.resolve(Key::J, Modifiers::NONE, 5), Some(Action::MoveSel(1)));
        assert!(!map.pending_g());

        assert_eq!(map.resolve(Key::G, Modifiers::NONE, 5), None);
        assert!(map.pending_g());
        assert_eq!(map.resolve(Key::J, Modifiers::ALT, 5), None);
        assert!(!map.pending_g());

        assert_eq!(map.resolve(Key::G, Modifiers::COMMAND, 5), None);
        assert!(!map.pending_g());

        assert_eq!(map.resolve(Key::G, Modifiers::NONE, 5), None);
        assert!(map.pending_g());
        assert_eq!(map.resolve(Key::G, Modifiers::SHIFT, 5), Some(Action::MoveTo(usize::MAX)));
        assert!(!map.pending_g());
    }

    #[test]
    fn gg_jumps_to_start_and_shift_g_to_end() {
        let mut map = Keymap::new();
        assert_eq!(map.resolve(Key::G, Modifiers::NONE, 5), None);
        assert_eq!(map.resolve(Key::G, Modifiers::NONE, 5), Some(Action::MoveTo(0)));
        assert!(!map.pending_g());
        assert_eq!(map.resolve(Key::G, Modifiers::SHIFT, 5), Some(Action::MoveTo(usize::MAX)));
    }

    #[test]
    fn shifted_lowercase_shortcuts_are_not_mapped() {
        let mut map = Keymap::new();
        assert_eq!(map.resolve(Key::D, Modifiers::SHIFT, 5), None);
        assert_eq!(map.resolve(Key::R, Modifiers::SHIFT, 5), None);
        assert_eq!(map.resolve(Key::Y, Modifiers::SHIFT, 5), None);
        assert_eq!(map.resolve(Key::P, Modifiers::SHIFT, 5), None);
    }

    #[test]
    fn ctrl_d_and_ctrl_u_use_page_step() {
        let mut map = Keymap::new();
        assert_eq!(map.resolve(Key::D, Modifiers::CTRL, 7), Some(Action::MoveSel(7)));
        assert_eq!(map.resolve(Key::U, Modifiers::CTRL, 7), Some(Action::MoveSel(-7)));
        assert_eq!(map.resolve(Key::D, Modifiers::COMMAND, 2), Some(Action::MoveSel(5)));
        assert_eq!(map.resolve(Key::U, Modifiers::COMMAND, 2), Some(Action::MoveSel(-5)));
        assert_eq!(map.resolve(Key::D, Modifiers::ALT, 7), None);
    }

    #[test]
    fn backslash_toggles_three_pane() {
        let mut map = Keymap::new();
        assert_eq!(
            map.resolve(Key::Backslash, Modifiers::NONE, 5),
            Some(Action::ToggleThreePane)
        );
        assert_eq!(map.resolve(Key::Backslash, Modifiers::COMMAND, 5), None);
        assert_eq!(map.resolve(Key::Backslash, Modifiers::ALT, 5), None);
    }

    #[test]
    fn mark_visual_and_select_all_shortcuts() {
        let mut map = Keymap::new();
        assert_eq!(
            map.resolve(Key::Space, Modifiers::NONE, 5),
            Some(Action::ToggleMark)
        );
        assert_eq!(
            map.resolve(Key::V, Modifiers::NONE, 5),
            Some(Action::ToggleVisualSelect)
        );
        assert_eq!(
            map.resolve(Key::A, Modifiers::CTRL, 5),
            Some(Action::SelectAll)
        );
        assert_eq!(
            map.resolve(Key::A, Modifiers::COMMAND, 5),
            Some(Action::SelectAll)
        );
        assert_eq!(
            map.resolve(Key::A, Modifiers::NONE, 5),
            Some(Action::StartNew { dir: false })
        );
        assert_eq!(
            map.resolve(Key::Space, Modifiers::SHIFT, 5),
            None
        );
    }

    #[test]
    fn developer_bridge_shortcuts() {
        let mut map = Keymap::new();
        assert_eq!(
            map.resolve(Key::C, Modifiers::NONE, 5),
            Some(Action::CopyPath { name_only: false })
        );
        assert_eq!(
            map.resolve(Key::C, Modifiers::SHIFT, 5),
            Some(Action::CopyPath { name_only: true })
        );
        assert_eq!(
            map.resolve(Key::T, Modifiers::SHIFT, 5),
            Some(Action::OpenTerminal(None))
        );
        assert_eq!(
            map.resolve(Key::E, Modifiers::SHIFT, 5),
            Some(Action::RevealInSystem(None))
        );
        assert_eq!(map.resolve(Key::T, Modifiers::NONE, 5), Some(Action::NewTab));
        assert_eq!(
            map.resolve(Key::E, Modifiers::NONE, 5),
            Some(Action::ExtractArchive)
        );
    }

    #[test]
    fn slash_and_period_open_filter_and_toggle_hidden() {
        let mut map = Keymap::new();
        assert_eq!(map.resolve(Key::Slash, Modifiers::NONE, 5), Some(Action::OpenFilter));
        assert_eq!(map.resolve(Key::Period, Modifiers::NONE, 5), Some(Action::ToggleHidden));
        assert_eq!(map.resolve(Key::Escape, Modifiers::NONE, 5), Some(Action::CloseFilterClear));
        assert_eq!(map.resolve(Key::Enter, Modifiers::NONE, 5), Some(Action::EnterSelected));
        assert_eq!(map.resolve(Key::R, Modifiers::COMMAND, 5), Some(Action::Reload));
    }

    #[test]
    fn tab_shortcuts_new_close_reopen_and_cycle() {
        let mut map = Keymap::new();
        assert_eq!(map.resolve(Key::T, Modifiers::NONE, 5), Some(Action::NewTab));
        assert_eq!(map.resolve(Key::T, Modifiers::CTRL, 5), Some(Action::NewTab));
        assert_eq!(map.resolve(Key::T, Modifiers::COMMAND, 5), Some(Action::NewTab));
        assert_eq!(map.resolve(Key::W, Modifiers::CTRL, 5), Some(Action::CloseTab));
        assert_eq!(map.resolve(Key::W, Modifiers::COMMAND, 5), Some(Action::CloseTab));
        assert_eq!(
            map.resolve(Key::T, Modifiers::CTRL | Modifiers::SHIFT, 5),
            Some(Action::ReopenTab)
        );
        assert_eq!(
            map.resolve(Key::Tab, Modifiers::CTRL, 5),
            Some(Action::NextTab)
        );
        assert_eq!(
            map.resolve(Key::Tab, Modifiers::CTRL | Modifiers::SHIFT, 5),
            Some(Action::PrevTab)
        );
    }

    #[test]
    fn gt_and_g_shift_t_switch_tabs_and_clear_pending_g() {
        let mut map = Keymap::new();
        assert_eq!(map.resolve(Key::G, Modifiers::NONE, 5), None);
        assert!(map.pending_g());
        assert_eq!(map.resolve(Key::T, Modifiers::NONE, 5), Some(Action::NextTab));
        assert!(!map.pending_g());

        assert_eq!(map.resolve(Key::G, Modifiers::NONE, 5), None);
        assert!(map.pending_g());
        assert_eq!(map.resolve(Key::T, Modifiers::SHIFT, 5), Some(Action::PrevTab));
        assert!(!map.pending_g());

        assert_eq!(map.resolve(Key::G, Modifiers::NONE, 5), None);
        assert!(map.pending_g());
        assert_eq!(map.resolve(Key::J, Modifiers::NONE, 5), Some(Action::MoveSel(1)));
        assert!(!map.pending_g());
        assert_eq!(map.resolve(Key::T, Modifiers::NONE, 5), Some(Action::NewTab));
    }

    #[test]
    fn ctrl_digits_switch_tabs() {
        let mut map = Keymap::new();
        assert_eq!(map.resolve(Key::Num1, Modifiers::CTRL, 5), Some(Action::SwitchTab(0)));
        assert_eq!(map.resolve(Key::Num2, Modifiers::COMMAND, 5), Some(Action::SwitchTab(1)));
        assert_eq!(map.resolve(Key::Num9, Modifiers::CTRL, 5), Some(Action::SwitchTab(8)));
        assert_eq!(map.resolve(Key::Num5, Modifiers::NONE, 5), None);
    }

    #[test]
    fn bookmarks_and_history_shortcuts() {
        let mut map = Keymap::new();
        assert_eq!(
            map.resolve(Key::B, Modifiers::NONE, 5),
            Some(Action::OpenBookmarks)
        );
        assert_eq!(
            map.resolve(Key::B, Modifiers::SHIFT, 5),
            Some(Action::ToggleBookmark)
        );
        assert_eq!(
            map.resolve(Key::B, Modifiers::CTRL, 5),
            Some(Action::MoveSel(-20))
        );
        assert_eq!(
            map.resolve(Key::Z, Modifiers::NONE, 5),
            Some(Action::OpenHistory)
        );
    }

    #[test]
    fn config_keys_override_default_bindings() {
        let mut keys = BTreeMap::new();
        keys.insert("new_tab".to_owned(), "n".to_owned());
        keys.insert("toggle_three_pane".to_owned(), "p".to_owned());
        keys.insert("open_history".to_owned(), "Ctrl+h".to_owned());
        keys.insert("open_bookmarks".to_owned(), "Shift+b".to_owned());
        keys.insert("toggle_bookmark".to_owned(), "Alt+m".to_owned());
        let mut map = Keymap::with_keys(&keys);

        assert_eq!(map.resolve(Key::N, Modifiers::NONE, 5), Some(Action::NewTab));
        assert_eq!(map.resolve(Key::T, Modifiers::NONE, 5), None);
        assert_eq!(map.resolve(Key::T, Modifiers::CTRL, 5), None);

        assert_eq!(
            map.resolve(Key::P, Modifiers::NONE, 5),
            Some(Action::ToggleThreePane)
        );
        assert_eq!(map.resolve(Key::Backslash, Modifiers::NONE, 5), None);

        assert_eq!(
            map.resolve(Key::H, Modifiers::CTRL, 5),
            Some(Action::OpenHistory)
        );
        assert_eq!(map.resolve(Key::Z, Modifiers::NONE, 5), None);

        assert_eq!(
            map.resolve(Key::B, Modifiers::SHIFT, 5),
            Some(Action::OpenBookmarks)
        );
        assert_eq!(
            map.resolve(Key::B, Modifiers::NONE, 5),
            None
        );
        assert_eq!(
            map.resolve(Key::M, Modifiers::ALT, 5),
            Some(Action::ToggleBookmark)
        );
        assert_eq!(
            map.resolve(Key::B, Modifiers::SHIFT, 5),
            Some(Action::OpenBookmarks)
        );
    }

    #[test]
    fn clipboard_undo_and_extract_shortcuts() {
        let mut map = Keymap::new();
        assert_eq!(
            map.resolve(Key::C, Modifiers::COMMAND, 5),
            Some(Action::Yank { cut: false })
        );
        assert_eq!(
            map.resolve(Key::X, Modifiers::CTRL, 5),
            Some(Action::Yank { cut: true })
        );
        assert_eq!(
            map.resolve(Key::V, Modifiers::COMMAND, 5),
            Some(Action::Paste)
        );
        assert_eq!(map.resolve(Key::C, Modifiers::CTRL | Modifiers::SHIFT, 5), None);
        assert_eq!(map.resolve(Key::X, Modifiers::CTRL | Modifiers::ALT, 5), None);
        assert_eq!(map.resolve(Key::V, Modifiers::CTRL | Modifiers::SHIFT, 5), None);
        assert_eq!(map.resolve(Key::U, Modifiers::NONE, 5), Some(Action::Undo));
        assert_eq!(
            map.resolve(Key::E, Modifiers::NONE, 5),
            Some(Action::ExtractArchive)
        );
    }

    #[test]
    fn config_overrides_yank_suppresses_default_ctrl_c_and_new_actions_parse() {
        let mut keys = BTreeMap::new();
        keys.insert("yank".to_owned(), "c".to_owned());
        keys.insert("undo".to_owned(), "Ctrl+z".to_owned());
        keys.insert("extract_archive".to_owned(), "Alt+e".to_owned());
        let mut map = Keymap::with_keys(&keys);
        assert_eq!(
            map.resolve(Key::C, Modifiers::NONE, 5),
            Some(Action::Yank { cut: false })
        );
        assert_eq!(map.resolve(Key::C, Modifiers::COMMAND, 5), None);
        assert_eq!(
            map.resolve(Key::Z, Modifiers::CTRL, 5),
            Some(Action::Undo)
        );
        assert_eq!(map.resolve(Key::U, Modifiers::NONE, 5), None);
        assert_eq!(
            map.resolve(Key::E, Modifiers::ALT, 5),
            Some(Action::ExtractArchive)
        );
        assert_eq!(map.resolve(Key::E, Modifiers::NONE, 5), None);
        assert_eq!(action_from_name("undo"), Some(Action::Undo));
        assert_eq!(
            action_from_name("extract_archive"),
            Some(Action::ExtractArchive)
        );
        assert_eq!(action_name(&Action::Undo), Some("undo"));
        assert_eq!(
            action_name(&Action::ExtractArchive),
            Some("extract_archive")
        );
    }

    #[test]
    fn markdown_source_toggle_default_and_config_override() {
        let mut map = Keymap::new();
        assert_eq!(
            map.resolve(Key::M, Modifiers::NONE, 5),
            Some(Action::ToggleMarkdownSource)
        );
        assert_eq!(map.resolve(Key::M, Modifiers::CTRL, 5), None);
        assert_eq!(map.resolve(Key::M, Modifiers::ALT, 5), None);
        assert_eq!(map.resolve(Key::M, Modifiers::SHIFT, 5), None);

        let mut keys = BTreeMap::new();
        keys.insert("toggle_markdown_source".to_owned(), "q".to_owned());
        let mut map = Keymap::with_keys(&keys);
        assert_eq!(
            map.resolve(Key::Q, Modifiers::NONE, 5),
            Some(Action::ToggleMarkdownSource)
        );
        assert_eq!(map.resolve(Key::M, Modifiers::NONE, 5), None);
        assert_eq!(
            action_from_name("toggle_markdown_source"),
            Some(Action::ToggleMarkdownSource)
        );
        assert_eq!(
            action_name(&Action::ToggleMarkdownSource),
            Some("toggle_markdown_source")
        );
    }

    #[test]
    fn calc_size_default_i_and_config_override() {
        let mut map = Keymap::new();
        assert_eq!(
            map.resolve(Key::I, Modifiers::NONE, 5),
            Some(Action::CalcSize)
        );
        assert_eq!(map.resolve(Key::I, Modifiers::SHIFT, 5), None);
        assert_eq!(map.resolve(Key::I, Modifiers::CTRL, 5), None);
        assert_eq!(map.resolve(Key::I, Modifiers::ALT, 5), None);
        assert_eq!(action_from_name("calc_size"), Some(Action::CalcSize));
        assert_eq!(action_name(&Action::CalcSize), Some("calc_size"));

        let mut keys = BTreeMap::new();
        keys.insert("calc_size".to_owned(), "q".to_owned());
        let mut map = Keymap::with_keys(&keys);
        assert_eq!(
            map.resolve(Key::Q, Modifiers::NONE, 5),
            Some(Action::CalcSize)
        );
        assert_eq!(map.resolve(Key::I, Modifiers::NONE, 5), None);
    }

    #[test]
    fn bracket_keys_page_pdf_preview_and_config_override() {
        let mut map = Keymap::new();
        assert_eq!(
            map.resolve(Key::OpenBracket, Modifiers::NONE, 5),
            Some(Action::PrevPreviewPage)
        );
        assert_eq!(
            map.resolve(Key::CloseBracket, Modifiers::NONE, 5),
            Some(Action::NextPreviewPage)
        );
        assert_eq!(
            map.resolve(Key::OpenBracket, Modifiers::SHIFT, 5),
            None
        );
        assert_eq!(
            map.resolve(Key::CloseBracket, Modifiers::CTRL, 5),
            None
        );
        assert_eq!(
            action_from_name("prev_preview_page"),
            Some(Action::PrevPreviewPage)
        );
        assert_eq!(
            action_from_name("next_preview_page"),
            Some(Action::NextPreviewPage)
        );
        assert_eq!(
            action_name(&Action::PrevPreviewPage),
            Some("prev_preview_page")
        );
        assert_eq!(
            action_name(&Action::NextPreviewPage),
            Some("next_preview_page")
        );

        let mut keys = BTreeMap::new();
        keys.insert("prev_preview_page".to_owned(), "p".to_owned());
        keys.insert("next_preview_page".to_owned(), "n".to_owned());
        let mut map = Keymap::with_keys(&keys);
        assert_eq!(
            map.resolve(Key::P, Modifiers::NONE, 5),
            Some(Action::PrevPreviewPage)
        );
        assert_eq!(
            map.resolve(Key::N, Modifiers::NONE, 5),
            Some(Action::NextPreviewPage)
        );
        assert_eq!(map.resolve(Key::OpenBracket, Modifiers::NONE, 5), None);
        assert_eq!(map.resolve(Key::CloseBracket, Modifiers::NONE, 5), None);
    }
}
