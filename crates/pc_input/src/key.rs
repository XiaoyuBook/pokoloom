/// 键盘上的一个位置，与输入法和键盘布局无关。名称同浏览器的 `KeyboardEvent.code`。
///
/// 只收录可以设成键位的键，另加 [`Key::ESCAPE`] 和 [`Key::TAB`]。Ctrl、Alt、Win、F1–F12 等
/// 不在其中，永远归电脑。
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Key(u8);

/// 名称与第一套扫描码，带 `E0` 前缀的写成 `0xE0xx`。
#[rustfmt::skip]
const KEYS: &[(&str, u16)] = &[
    ("Escape", 0x01), ("Tab", 0x0F),
    ("Backquote", 0x29), ("Digit1", 0x02), ("Digit2", 0x03), ("Digit3", 0x04), ("Digit4", 0x05),
    ("Digit5", 0x06), ("Digit6", 0x07), ("Digit7", 0x08), ("Digit8", 0x09), ("Digit9", 0x0A),
    ("Digit0", 0x0B), ("Minus", 0x0C), ("Equal", 0x0D), ("Backspace", 0x0E),
    ("KeyQ", 0x10), ("KeyW", 0x11), ("KeyE", 0x12), ("KeyR", 0x13), ("KeyT", 0x14), ("KeyY", 0x15),
    ("KeyU", 0x16), ("KeyI", 0x17), ("KeyO", 0x18), ("KeyP", 0x19), ("BracketLeft", 0x1A),
    ("BracketRight", 0x1B), ("Backslash", 0x2B),
    ("CapsLock", 0x3A), ("KeyA", 0x1E), ("KeyS", 0x1F), ("KeyD", 0x20), ("KeyF", 0x21),
    ("KeyG", 0x22), ("KeyH", 0x23), ("KeyJ", 0x24), ("KeyK", 0x25), ("KeyL", 0x26),
    ("Semicolon", 0x27), ("Quote", 0x28), ("Enter", 0x1C),
    ("ShiftLeft", 0x2A), ("IntlBackslash", 0x56), ("KeyZ", 0x2C), ("KeyX", 0x2D), ("KeyC", 0x2E),
    ("KeyV", 0x2F), ("KeyB", 0x30), ("KeyN", 0x31), ("KeyM", 0x32), ("Comma", 0x33),
    ("Period", 0x34), ("Slash", 0x35), ("ShiftRight", 0x36), ("Space", 0x39),
    ("Insert", 0xE052), ("Delete", 0xE053), ("Home", 0xE047), ("End", 0xE04F), ("PageUp", 0xE049),
    ("PageDown", 0xE051),
    ("ArrowUp", 0xE048), ("ArrowDown", 0xE050), ("ArrowLeft", 0xE04B), ("ArrowRight", 0xE04D),
    ("NumpadDivide", 0xE035), ("NumpadMultiply", 0x37), ("NumpadSubtract", 0x4A),
    ("NumpadAdd", 0x4E), ("NumpadEnter", 0xE01C), ("NumpadDecimal", 0x53), ("Numpad0", 0x52),
    ("Numpad1", 0x4F), ("Numpad2", 0x50), ("Numpad3", 0x51), ("Numpad4", 0x4B), ("Numpad5", 0x4C),
    ("Numpad6", 0x4D), ("Numpad7", 0x47), ("Numpad8", 0x48), ("Numpad9", 0x49),
];

impl Key {
    /// 暂停并松开全部按键。不能设成键位。
    pub const ESCAPE: Self = Self(0);
    /// 把鼠标取回电脑，或交给主机。不能设成键位。
    pub const TAB: Self = Self(1);

    /// 可以设成键位的全部按键。
    pub fn bindable() -> impl Iterator<Item = Self> {
        (2..KEYS.len()).map(|index| Self(index as u8))
    }
    /// 名称不认识，或不能设成键位时为空。
    pub fn named(name: &str) -> Option<Self> {
        Self::bindable().find(|key| key.name() == name)
    }
    pub fn name(self) -> &'static str {
        KEYS[usize::from(self.0)].0
    }
    /// 从系统报告的扫描码得到按键。
    pub fn scanned(code: u32, extended: bool) -> Option<Self> {
        let code = match code & 0xFF {
            // 右 Shift 没有前缀，但 Windows 仍把它标成扩展键。
            0x36 if extended => 0x36,
            code if extended => 0xE000 | code,
            code => code,
        };
        let index = KEYS.iter().position(|(_, scan)| u32::from(*scan) == code);
        index.map(|index| Self(index as u8))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_scan_codes_are_unique_and_lead_back() {
        for (index, (name, scan)) in KEYS.iter().enumerate() {
            let key = Key(index as u8);
            let extended = scan >> 8 == 0xE0;
            assert_eq!(
                Key::scanned(u32::from(*scan & 0xFF), extended),
                Some(key),
                "{name}"
            );
            assert_eq!(Key::named(name), (index >= 2).then_some(key), "{name}");
        }
        assert_eq!((Key::ESCAPE.name(), Key::TAB.name()), ("Escape", "Tab"));
        // 这些键归电脑：Ctrl、Alt、Win、F1、F12、NumLock、PrintScreen。
        for (code, extended) in [
            (0x1D, false),
            (0x1D, true),
            (0x38, false),
            (0x38, true),
            (0x5B, true),
            (0x3B, false),
            (0x58, false),
            (0x45, true),
            (0x37, true),
        ] {
            assert_eq!(Key::scanned(code, extended), None, "{code:#x}");
        }
        assert_eq!(Key::scanned(0x36, true), Key::named("ShiftRight"));
    }
}
