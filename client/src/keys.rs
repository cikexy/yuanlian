use egui::Key;

/// Maps an egui physical key to the W3C `event.code` name expected by the agent.
pub fn code_for_key(key: Key) -> Option<&'static str> {
    use Key::*;
    Some(match key {
        A => "KeyA",
        B => "KeyB",
        C => "KeyC",
        D => "KeyD",
        E => "KeyE",
        F => "KeyF",
        G => "KeyG",
        H => "KeyH",
        I => "KeyI",
        J => "KeyJ",
        K => "KeyK",
        L => "KeyL",
        M => "KeyM",
        N => "KeyN",
        O => "KeyO",
        P => "KeyP",
        Q => "KeyQ",
        R => "KeyR",
        S => "KeyS",
        T => "KeyT",
        U => "KeyU",
        V => "KeyV",
        W => "KeyW",
        X => "KeyX",
        Y => "KeyY",
        Z => "KeyZ",
        Num0 => "Digit0",
        Num1 => "Digit1",
        Num2 => "Digit2",
        Num3 => "Digit3",
        Num4 => "Digit4",
        Num5 => "Digit5",
        Num6 => "Digit6",
        Num7 => "Digit7",
        Num8 => "Digit8",
        Num9 => "Digit9",
        F1 => "F1",
        F2 => "F2",
        F3 => "F3",
        F4 => "F4",
        F5 => "F5",
        F6 => "F6",
        F7 => "F7",
        F8 => "F8",
        F9 => "F9",
        F10 => "F10",
        F11 => "F11",
        F12 => "F12",
        F13 => "F13",
        F14 => "F14",
        F15 => "F15",
        F16 => "F16",
        F17 => "F17",
        F18 => "F18",
        F19 => "F19",
        F20 => "F20",
        F21 => "F21",
        F22 => "F22",
        F23 => "F23",
        F24 => "F24",
        ArrowUp => "ArrowUp",
        ArrowDown => "ArrowDown",
        ArrowLeft => "ArrowLeft",
        ArrowRight => "ArrowRight",
        Escape => "Escape",
        Tab => "Tab",
        Backspace => "Backspace",
        Enter => "Enter",
        Space => "Space",
        Insert => "Insert",
        Delete => "Delete",
        Home => "Home",
        End => "End",
        PageUp => "PageUp",
        PageDown => "PageDown",
        Minus => "Minus",
        Plus => "NumpadAdd",
        Equals => "Equal",
        Comma => "Comma",
        Period => "Period",
        Slash => "Slash",
        Backslash => "Backslash",
        Semicolon => "Semicolon",
        Quote => "Quote",
        Backtick => "Backquote",
        OpenBracket => "BracketLeft",
        CloseBracket => "BracketRight",
        // Logical-key fallbacks (used only when no physical key is reported).
        Colon => "Semicolon",
        Pipe => "Backslash",
        Questionmark => "Slash",
        Exclamationmark => "Digit1",
        OpenCurlyBracket => "BracketLeft",
        CloseCurlyBracket => "BracketRight",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_letters_digits_and_navigation() {
        assert_eq!(code_for_key(Key::A), Some("KeyA"));
        assert_eq!(code_for_key(Key::Q), Some("KeyQ"));
        assert_eq!(code_for_key(Key::Num0), Some("Digit0"));
        assert_eq!(code_for_key(Key::Enter), Some("Enter"));
        assert_eq!(code_for_key(Key::ArrowLeft), Some("ArrowLeft"));
        assert_eq!(code_for_key(Key::F12), Some("F12"));
        assert_eq!(code_for_key(Key::F25), None);
    }

    #[test]
    fn maps_punctuation_to_us_codes() {
        assert_eq!(code_for_key(Key::Semicolon), Some("Semicolon"));
        assert_eq!(code_for_key(Key::Equals), Some("Equal"));
        assert_eq!(code_for_key(Key::Minus), Some("Minus"));
        assert_eq!(code_for_key(Key::Backtick), Some("Backquote"));
        assert_eq!(code_for_key(Key::OpenBracket), Some("BracketLeft"));
        assert_eq!(code_for_key(Key::CloseBracket), Some("BracketRight"));
        assert_eq!(code_for_key(Key::Plus), Some("NumpadAdd"));
    }
}
