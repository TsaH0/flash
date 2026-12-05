//! Crossterm events to core events.

use crossterm::event::{self as ct, KeyEventKind, KeyModifiers};
use dragon_core::{Event, KeyCode, KeyEvent, Modifiers};

/// Modifiers a key can carry that the core has no name for (kitty
/// reports them): such a chord is dropped, never delivered as the bare key
/// (Stage 10b #12).
const UNNAMED: KeyModifiers = KeyModifiers::SUPER
    .union(KeyModifiers::HYPER)
    .union(KeyModifiers::META);

/// Converts a crossterm event to a core event. `None` for key releases,
/// for chords with Super, Hyper or Meta, and for events the editor does
/// not use (mouse, focus, unmapped keys).
pub fn convert(event: &ct::Event) -> Option<Event> {
    match event {
        ct::Event::Key(key) if key.modifiers.intersects(UNNAMED) => None,
        ct::Event::Key(key) if key.kind != KeyEventKind::Release => {
            let mut modifiers = Modifiers {
                shift: key.modifiers.contains(KeyModifiers::SHIFT),
                ctrl: key.modifiers.contains(KeyModifiers::CONTROL),
                alt: key.modifiers.contains(KeyModifiers::ALT),
            };
            let code = match key.code {
                ct::KeyCode::Char(c) => KeyCode::Char(c),
                ct::KeyCode::Enter => KeyCode::Enter,
                ct::KeyCode::Tab => KeyCode::Tab,
                ct::KeyCode::BackTab => {
                    modifiers.shift = true;
                    KeyCode::Tab
                }
                ct::KeyCode::Backspace => KeyCode::Backspace,
                ct::KeyCode::Delete => KeyCode::Delete,
                ct::KeyCode::Left => KeyCode::Left,
                ct::KeyCode::Right => KeyCode::Right,
                ct::KeyCode::Up => KeyCode::Up,
                ct::KeyCode::Down => KeyCode::Down,
                ct::KeyCode::Home => KeyCode::Home,
                ct::KeyCode::End => KeyCode::End,
                ct::KeyCode::PageUp => KeyCode::PageUp,
                ct::KeyCode::PageDown => KeyCode::PageDown,
                ct::KeyCode::Esc => KeyCode::Esc,
                ct::KeyCode::F(n) => KeyCode::F(n),
                _ => return None,
            };
            Some(Event::Key(KeyEvent::new(code, modifiers)))
        }
        ct::Event::Paste(text) => Some(Event::Paste { text: text.clone() }),
        ct::Event::Resize(width, height) => Some(Event::Resize {
            width: *width,
            height: *height,
        }),
        // Focus reporting (`CSI ?1004h`, Stage 13a-2).
        ct::Event::FocusGained => Some(Event::Focus { gained: true }),
        ct::Event::FocusLost => Some(Event::Focus { gained: false }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{
        self as ct, KeyCode as CtKey, KeyEvent as CtKeyEvent, KeyEventKind, KeyEventState,
        KeyModifiers,
    };
    use dragon_core::{Event, KeyCode, KeyEvent, Modifiers};

    use super::convert;

    fn plain(code: KeyCode) -> Event {
        Event::Key(KeyEvent::plain(code))
    }

    fn ct_key(code: CtKey, modifiers: KeyModifiers) -> ct::Event {
        ct::Event::Key(CtKeyEvent::new(code, modifiers))
    }

    #[test]
    fn convert_maps_keys() {
        assert_eq!(
            convert(&ct_key(CtKey::Char('x'), KeyModifiers::NONE)),
            Some(plain(KeyCode::Char('x')))
        );
        assert_eq!(
            convert(&ct_key(
                CtKey::Right,
                KeyModifiers::SHIFT | KeyModifiers::CONTROL | KeyModifiers::ALT
            )),
            Some(Event::Key(KeyEvent::new(
                KeyCode::Right,
                Modifiers {
                    shift: true,
                    ctrl: true,
                    alt: true
                }
            )))
        );
        assert_eq!(
            convert(&ct_key(CtKey::BackTab, KeyModifiers::SHIFT)),
            Some(Event::Key(KeyEvent::new(KeyCode::Tab, Modifiers::SHIFT)))
        );
        assert_eq!(
            convert(&ct_key(CtKey::F(7), KeyModifiers::NONE)),
            Some(plain(KeyCode::F(7)))
        );
        let release = ct::Event::Key(CtKeyEvent {
            code: CtKey::Char('x'),
            modifiers: KeyModifiers::NONE,
            kind: KeyEventKind::Release,
            state: KeyEventState::NONE,
        });
        assert_eq!(convert(&release), None);
        assert_eq!(convert(&ct_key(CtKey::CapsLock, KeyModifiers::NONE)), None);
        // Focus events convert since Stage 13a-2: `focus_events_convert`.
        assert_eq!(
            convert(&ct::Event::Paste("p\nq".to_owned())),
            Some(Event::Paste {
                text: "p\nq".to_owned()
            })
        );
        assert_eq!(
            convert(&ct::Event::Resize(3, 4)),
            Some(Event::Resize {
                width: 3,
                height: 4
            })
        );
    }

    /// Stage 10b #12: a chord with a modifier the editor has no name for
    /// (Super, Hyper, Meta: kitty's `Cmd` chords) is not delivered, rather
    /// than arriving as the bare key, which would type it or run its
    /// command.
    #[test]
    fn chords_with_modifiers_the_editor_cannot_name_are_dropped() {
        for m in [KeyModifiers::SUPER, KeyModifiers::HYPER, KeyModifiers::META] {
            assert_eq!(convert(&ct_key(CtKey::Char('s'), m)), None, "{m:?}");
            assert_eq!(
                convert(&ct_key(CtKey::Char('s'), m | KeyModifiers::CONTROL)),
                None,
                "{m:?}"
            );
            assert_eq!(convert(&ct_key(CtKey::Enter, m)), None, "{m:?}");
        }
    }

    #[test]
    fn focus_events_convert() {
        assert_eq!(
            convert(&ct::Event::FocusGained),
            Some(Event::Focus { gained: true })
        );
        assert_eq!(
            convert(&ct::Event::FocusLost),
            Some(Event::Focus { gained: false })
        );
    }
}
