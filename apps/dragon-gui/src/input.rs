//! Translates `winit` keyboard events to `dragon_core::Event` plus GUI actions
//! (clipboard paste and live font zoom).

use dragon_core::{Event, KeyCode, KeyEvent, Modifiers};
use winit::event::{ElementState, KeyEvent as WinitKeyEvent};
use winit::keyboard::{Key, ModifiersState, NamedKey};

/// Outcome of handling one `winit` key event.
pub enum InputAction {
    /// Forward directly to `dragon_core::Editor`.
    Editor(Event),
    /// Text of more than one char from one key (a compose sequence, some
    /// layouts): typed char by char, as keys, never pasted.
    Text(String),
    /// Paste from the native system clipboard (`Ctrl+Shift+V` / `Super+V`).
    PasteClipboard,
    /// Adjust font size by delta (`+1.0` / `-1.0`, or `0.0` to reset).
    Zoom(f32),
    /// Ignored event (key release, bare modifier, etc.).
    None,
}

pub fn convert_key(ev: &WinitKeyEvent, mods: ModifiersState) -> InputAction {
    if ev.state == ElementState::Released {
        return InputAction::None;
    }

    let ctrl = mods.control_key();
    let alt = mods.alt_key();
    let shift = mods.shift_key();
    let super_key = mods.super_key();

    // Native GUI shortcuts: clipboard paste and live font zoom.
    if let Key::Character(ref s) = ev.logical_key {
        let lower = s.to_ascii_lowercase();
        if (super_key && lower == "v") || (ctrl && shift && lower == "v") {
            return InputAction::PasteClipboard;
        }
        if (ctrl || super_key) && !alt {
            match s.as_str() {
                "+" | "=" => return InputAction::Zoom(1.5),
                "-" | "_" => return InputAction::Zoom(-1.5),
                "0" => return InputAction::Zoom(0.0),
                _ => {}
            }
        }
    }

    // Drop Super/Meta chords that the core editor has no name for (matches dragon-term).
    if super_key {
        return InputAction::None;
    }

    let modifiers = Modifiers { shift, ctrl, alt };

    let code = match &ev.logical_key {
        Key::Named(named) => match named {
            NamedKey::Enter => KeyCode::Enter,
            NamedKey::Tab => KeyCode::Tab,
            NamedKey::Backspace => KeyCode::Backspace,
            NamedKey::Delete => KeyCode::Delete,
            NamedKey::ArrowLeft => KeyCode::Left,
            NamedKey::ArrowRight => KeyCode::Right,
            NamedKey::ArrowUp => KeyCode::Up,
            NamedKey::ArrowDown => KeyCode::Down,
            NamedKey::Home => KeyCode::Home,
            NamedKey::End => KeyCode::End,
            NamedKey::PageUp => KeyCode::PageUp,
            NamedKey::PageDown => KeyCode::PageDown,
            NamedKey::Escape => KeyCode::Esc,
            NamedKey::Space => KeyCode::Char(' '),
            NamedKey::F1 => KeyCode::F(1),
            NamedKey::F2 => KeyCode::F(2),
            NamedKey::F3 => KeyCode::F(3),
            NamedKey::F4 => KeyCode::F(4),
            NamedKey::F5 => KeyCode::F(5),
            NamedKey::F6 => KeyCode::F(6),
            NamedKey::F7 => KeyCode::F(7),
            NamedKey::F8 => KeyCode::F(8),
            NamedKey::F9 => KeyCode::F(9),
            NamedKey::F10 => KeyCode::F(10),
            NamedKey::F11 => KeyCode::F(11),
            NamedKey::F12 => KeyCode::F(12),
            _ => return InputAction::None,
        },
        Key::Character(s) => {
            let mut chars = s.chars();
            let Some(c) = chars.next() else {
                return InputAction::None;
            };
            if chars.next().is_some() {
                return InputAction::Text(s.to_string());
            }
            KeyCode::Char(c)
        }
        _ => return InputAction::None,
    };

    InputAction::Editor(Event::Key(KeyEvent::new(code, modifiers)))
}
