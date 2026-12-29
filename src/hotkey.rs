use std::{fmt, io, str::FromStr};
use windows_sys::Win32::{Foundation::HWND, UI::Input::KeyboardAndMouse::*};

pub const PRESETS: [&str; 5] = [
    "Alt+Shift+S",
    "Ctrl+Alt+S",
    "Ctrl+Shift+X",
    "Ctrl+Shift+A",
    "PrintScreen",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hotkey {
    modifiers: u32,
    key: u32,
}

impl FromStr for Hotkey {
    type Err = io::Error;

    fn from_str(text: &str) -> io::Result<Self> {
        let invalid =
            || io::Error::other(format!("Atajo inválido: «{text}». Ejemplo: Ctrl+Shift+X."));
        let mut modifiers = 0;
        let mut key = None;
        for token in text.split('+').map(|s| s.trim().to_ascii_uppercase()) {
            let flag = match token.as_str() {
                "CTRL" | "CONTROL" => MOD_CONTROL,
                "ALT" => MOD_ALT,
                "SHIFT" => MOD_SHIFT,
                "WIN" => MOD_WIN,
                _ => {
                    if key.is_some() {
                        return Err(invalid());
                    }
                    key = Some(match token.as_str() {
                        "PRINTSCREEN" | "IMPR PANT" | "PRTSC" => VK_SNAPSHOT as u32,
                        s if s.len() == 1 && s.as_bytes()[0].is_ascii_alphanumeric() => {
                            s.as_bytes()[0] as u32
                        }
                        s => {
                            let n = s
                                .strip_prefix('F')
                                .and_then(|v| v.parse::<u32>().ok())
                                .filter(|n| (1..=24).contains(n))
                                .ok_or_else(invalid)?;
                            VK_F1 as u32 + n - 1
                        }
                    });
                    continue;
                }
            };
            if modifiers & flag != 0 {
                return Err(invalid());
            }
            modifiers |= flag;
        }
        let key = key.ok_or_else(invalid)?;
        // Evita secuestrar una letra o un dígito durante la escritura normal.
        if modifiers == 0 && key != VK_SNAPSHOT as u32 && key < VK_F1 as u32 {
            return Err(invalid());
        }
        Ok(Self { modifiers, key })
    }
}

impl fmt::Display for Hotkey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (flag, label) in [
            (MOD_CONTROL, "Ctrl"),
            (MOD_ALT, "Alt"),
            (MOD_SHIFT, "Shift"),
            (MOD_WIN, "Win"),
        ] {
            if self.modifiers & flag != 0 {
                write!(f, "{label}+")?;
            }
        }
        match self.key as u16 {
            VK_SNAPSHOT => f.write_str("PrintScreen"),
            VK_F1..=VK_F24 => write!(f, "F{}", self.key - VK_F1 as u32 + 1),
            key => write!(f, "{}", key as u8 as char),
        }
    }
}

pub struct Registration {
    hwnd: HWND,
    id: i32,
    pub hotkey: Hotkey,
}

impl Registration {
    // Reservar el nuevo atajo antes de soltar el anterior permite revertir incluso
    // si la escritura del TOML falla después de RegisterHotKey.
    pub fn new(hwnd: HWND, hotkey: Hotkey, previous: Option<&Self>) -> io::Result<Self> {
        let id = if previous.is_some_and(|v| v.id == 1) {
            2
        } else {
            1
        };
        if unsafe { RegisterHotKey(hwnd, id, hotkey.modifiers | MOD_NOREPEAT, hotkey.key) } == 0 {
            return Err(io::Error::other(format!(
                "No se pudo registrar {hotkey}. Windows u otra aplicación podrían estar usándolo. Selecciona otro atajo en la bandeja. ({})",
                io::Error::last_os_error()
            )));
        }
        Ok(Self { hwnd, id, hotkey })
    }

    pub fn matches(&self, id: usize) -> bool {
        self.id as usize == id
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        unsafe {
            UnregisterHotKey(self.hwnd, self.id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_round_trip() {
        for name in PRESETS {
            let parsed: Hotkey = name.parse().unwrap();
            assert_eq!(parsed.to_string(), name);
        }
        let s: Hotkey = PRESETS[0].parse().unwrap();
        assert_eq!((s.modifiers, s.key), (MOD_ALT | MOD_SHIFT, b'S' as u32));
    }

    #[test]
    fn normalizes_modifiers_and_aliases() {
        for (s, expected) in [
            ("shift + ctrl + x", "Ctrl+Shift+X"),
            ("Impr Pant", "PrintScreen"),
            ("ALT+f9", "Alt+F9"),
            ("Win+3", "Win+3"),
        ] {
            assert_eq!(s.parse::<Hotkey>().unwrap().to_string(), expected);
        }
    }

    #[test]
    fn rejects_incomplete_and_ambiguous_shortcuts() {
        for s in [
            "",
            "Shift",
            "A",
            "Ctrl++S",
            "Ctrl+S+X",
            "Ctrl+Ctrl+A",
            "F25",
            "Alt+Bad",
        ] {
            assert!(s.parse::<Hotkey>().is_err(), "{s}");
        }
    }
}
