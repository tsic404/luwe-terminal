#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub foreground: [u8; 3],
    pub background: [u8; 3],
    pub cursor: [u8; 3],
    pub ansi: [[u8; 3]; 16],
}

impl Default for Palette {
    fn default() -> Self {
        Self {
            foreground: [0xd2, 0xed, 0xfe],
            background: [0x14, 0x26, 0x38],
            cursor: [0xd2, 0xed, 0xfe],
            ansi: [
                [0x1c, 0x22, 0x2b],
                [0xe0, 0x6c, 0x75],
                [0x98, 0xc3, 0x79],
                [0xe5, 0xc0, 0x7b],
                [0x61, 0xaf, 0xef],
                [0xc6, 0x78, 0xdd],
                [0x56, 0xb6, 0xc2],
                [0xab, 0xb2, 0xbf],
                [0x5c, 0x63, 0x70],
                [0xe0, 0x6c, 0x75],
                [0x98, 0xc3, 0x79],
                [0xe5, 0xc0, 0x7b],
                [0x61, 0xaf, 0xef],
                [0xc6, 0x78, 0xdd],
                [0x56, 0xb6, 0xc2],
                [0xff, 0xff, 0xff],
            ],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shortcuts {
    pub new_tab: String,
    pub close_tab: String,
    pub paste: String,
    pub copy: String,
    pub switch_next: String,
    pub switch_previous: String,
}

impl Default for Shortcuts {
    fn default() -> Self {
        Self {
            new_tab: "Ctrl+Shift+T".to_string(),
            close_tab: "Ctrl+Shift+W".to_string(),
            paste: "Ctrl+Shift+V".to_string(),
            copy: "Ctrl+Shift+C".to_string(),
            switch_next: "Ctrl+Page_Down".to_string(),
            switch_previous: "Ctrl+Page_Up".to_string(),
        }
    }
}

/// Application preferences. These never carry desktop permissions.
#[derive(Debug, Clone, PartialEq)]
pub struct Preferences {
    pub font_family: String,
    pub font_size: f64,
    pub palette: Palette,
    pub shortcuts: Shortcuts,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            font_family: "Monospace".to_string(),
            font_size: 12.0,
            palette: Palette::default(),
            shortcuts: Shortcuts::default(),
        }
    }
}

impl Preferences {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.font_family.trim().is_empty() {
            return Err("font family must not be empty");
        }
        if !(6.0..=48.0).contains(&self.font_size) || !self.font_size.is_finite() {
            return Err("font size must be between 6 and 48");
        }
        let shortcuts = [
            &self.shortcuts.new_tab,
            &self.shortcuts.close_tab,
            &self.shortcuts.paste,
            &self.shortcuts.copy,
            &self.shortcuts.switch_next,
            &self.shortcuts.switch_previous,
        ];
        if shortcuts.iter().any(|shortcut| shortcut.trim().is_empty()) {
            return Err("shortcuts must not be empty");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_valid() {
        let preferences = Preferences::default();
        assert_eq!(preferences.validate(), Ok(()));
    }

    #[test]
    fn invalid_font_size_is_rejected() {
        let preferences = Preferences {
            font_size: 200.0,
            ..Preferences::default()
        };
        assert!(preferences.validate().is_err());
    }
}
