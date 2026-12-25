use egui::{Key, Modifiers};

use crate::action::Action;

pub struct Keymap {
    pending_g: bool,
}

impl Keymap {
    pub fn new() -> Self {
        Self { pending_g: false }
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
        if key != Key::G || !plain {
            self.pending_g = false;
        }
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
            Key::Slash if plain => Some(Action::OpenFilter),
            Key::Escape if plain => Some(Action::CloseFilterClear),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn pending_g(&self) -> bool {
        self.pending_g
    }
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
        assert_eq!(map.resolve(Key::T, Modifiers::NONE, 5), None);
        assert_eq!(map.resolve(Key::E, Modifiers::NONE, 5), None);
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
}
