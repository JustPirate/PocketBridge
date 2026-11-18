#![allow(dead_code)]
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::sync::RwLock;

// ----------------------------------------------------------------------------
// Built-in Theme Presets
// ----------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemePreset {
    DefaultLinux,
    TokyoNight,
    Cyberpunk,
    MatrixGreen,
    NordicFrost,
    HighContrastDark,
}

impl ThemePreset {
    pub fn all() -> &'static [ThemePreset] {
        &[
            ThemePreset::DefaultLinux,
            ThemePreset::TokyoNight,
            ThemePreset::Cyberpunk,
            ThemePreset::MatrixGreen,
            ThemePreset::NordicFrost,
            ThemePreset::HighContrastDark,
        ]
    }

    pub fn name(&self) -> &'static str {
        match self {
            ThemePreset::DefaultLinux => "Default Linux Systems",
            ThemePreset::TokyoNight => "Tokyo Night",
            ThemePreset::Cyberpunk => "Cyberpunk 2077",
            ThemePreset::MatrixGreen => "Matrix Green",
            ThemePreset::NordicFrost => "Nordic Frost",
            ThemePreset::HighContrastDark => "High Contrast Dark",
        }
    }

    pub fn description(&self) -> &'static str {
        match self {
            ThemePreset::DefaultLinux => "Cyan / White / Dark Gray — Restrained sysadmin aesthetic",
            ThemePreset::TokyoNight => {
                "Deep Slate / Soft Pastels / Neon Cyan & Magenta — Modern dark IDE"
            }
            ThemePreset::Cyberpunk => {
                "Neon Yellow / Hot Pink / Electric Cyan — High-tech dystopian vibe"
            }
            ThemePreset::MatrixGreen => {
                "Phosphor Green / Black — Pure 1999 hacker terminal console"
            }
            ThemePreset::NordicFrost => {
                "Glacier Blue / Snow White / Slate Gray — Calm Arctic minimalism"
            }
            ThemePreset::HighContrastDark => {
                "Pure Black / Stark White / High-vis Yellow — Maximum accessibility"
            }
        }
    }

    pub fn next(&self) -> ThemePreset {
        let all = Self::all();
        let idx = all.iter().position(|p| p == self).unwrap_or(0);
        all[(idx + 1) % all.len()]
    }

    pub fn prev(&self) -> ThemePreset {
        let all = Self::all();
        let idx = all.iter().position(|p| p == self).unwrap_or(0);
        all[(idx + all.len() - 1) % all.len()]
    }

    pub fn to_palette(self) -> ThemePalette {
        match self {
            ThemePreset::DefaultLinux => ThemePalette {
                name: self.name().to_string(),
                preset: self,
                accent: Color::Cyan,
                background: Color::Reset,
                foreground: Color::White,
                muted: Color::DarkGray,
                secondary: Color::Gray,
                success: Color::Green,
                warning: Color::Yellow,
                error: Color::Red,
                info: Color::Blue,
                border_focused: Color::Cyan,
            },
            ThemePreset::TokyoNight => ThemePalette {
                name: self.name().to_string(),
                preset: self,
                accent: Color::Rgb(122, 162, 247), // Soft neon blue #7aa2f7
                background: Color::Rgb(26, 27, 38), // Deep slate #1a1b26
                foreground: Color::Rgb(192, 202, 245), // Pastel white #c0caf5
                muted: Color::Rgb(86, 95, 137),    // Slate muted #565f89
                secondary: Color::Rgb(154, 165, 206), // Pastel lavender #9aacce
                success: Color::Rgb(158, 206, 106), // Soft pastel green #9ece6a
                warning: Color::Rgb(224, 175, 104), // Warm peach #e0af68
                error: Color::Rgb(247, 118, 142),  // Coral red #f7768e
                info: Color::Rgb(187, 154, 247),   // Neon magenta #bb9af7
                border_focused: Color::Rgb(122, 162, 247),
            },
            ThemePreset::Cyberpunk => ThemePalette {
                name: self.name().to_string(),
                preset: self,
                accent: Color::Rgb(254, 237, 0), // Neon Yellow #feed00
                background: Color::Rgb(13, 2, 33), // Dark violet/black #0d0221
                foreground: Color::Rgb(0, 240, 255), // Electric Cyan #00f0ff
                muted: Color::Rgb(113, 39, 130), // Dark violet #712782
                secondary: Color::Rgb(255, 0, 128), // Hot Pink #ff0080
                success: Color::Rgb(0, 255, 159), // Neon Mint #00ff9f
                warning: Color::Rgb(254, 237, 0), // Neon Yellow
                error: Color::Rgb(255, 0, 60),   // Laser Red #ff003c
                info: Color::Rgb(0, 240, 255),   // Electric Cyan
                border_focused: Color::Rgb(254, 237, 0), // Neon Yellow
            },
            ThemePreset::MatrixGreen => ThemePalette {
                name: self.name().to_string(),
                preset: self,
                accent: Color::Rgb(0, 255, 65), // Phosphor Green #00ff41
                background: Color::Rgb(13, 17, 13), // Terminal Matrix Black #0d110d
                foreground: Color::Rgb(0, 235, 60), // Phosphor Bright Green #00eb3c
                muted: Color::Rgb(0, 89, 23),   // Dark phosphor green #005917
                secondary: Color::Rgb(0, 143, 36), // Medium matrix green #008f24
                success: Color::Rgb(0, 255, 65), // Phosphor Green
                warning: Color::Rgb(164, 219, 0), // Amber green #a4db00
                error: Color::Rgb(255, 50, 50), // Red alert #ff3232
                info: Color::Rgb(50, 200, 150), // Emerald phosphor
                border_focused: Color::Rgb(0, 255, 65),
            },
            ThemePreset::NordicFrost => ThemePalette {
                name: self.name().to_string(),
                preset: self,
                accent: Color::Rgb(136, 192, 208), // Glacier Blue #88c0d0
                background: Color::Rgb(46, 52, 64), // Polar Night Slate #2e3440
                foreground: Color::Rgb(236, 239, 244), // Snow White #eceff4
                muted: Color::Rgb(76, 86, 106),    // Polar Gray #4c566a
                secondary: Color::Rgb(216, 222, 233), // Frost Light Gray #d8dee9
                success: Color::Rgb(163, 190, 140), // Aurora Green #a3be8c
                warning: Color::Rgb(235, 203, 139), // Aurora Yellow #ebcb8b
                error: Color::Rgb(191, 97, 106),   // Aurora Red #bf616a
                info: Color::Rgb(129, 161, 193),   // Aurora Deep Frost #81a1c1
                border_focused: Color::Rgb(136, 192, 208),
            },
            ThemePreset::HighContrastDark => ThemePalette {
                name: self.name().to_string(),
                preset: self,
                accent: Color::Rgb(255, 255, 0), // Stark Pure Yellow
                background: Color::Rgb(0, 0, 0), // Pure Black
                foreground: Color::Rgb(255, 255, 255), // Pure White
                muted: Color::Rgb(128, 128, 128), // Medium Gray
                secondary: Color::Rgb(200, 200, 200), // Light Gray
                success: Color::Rgb(0, 255, 0),  // Pure Green
                warning: Color::Rgb(255, 255, 0), // Pure Yellow
                error: Color::Rgb(255, 0, 0),    // Pure Red
                info: Color::Rgb(0, 255, 255),   // Pure Cyan
                border_focused: Color::Rgb(255, 255, 0),
            },
        }
    }
}

// ----------------------------------------------------------------------------
// Color Serde Helper
// ----------------------------------------------------------------------------

mod color_serde {
    use super::*;

    pub fn serialize<S>(color: &Color, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let s = match color {
            Color::Reset => "reset".to_string(),
            Color::Black => "black".to_string(),
            Color::Red => "red".to_string(),
            Color::Green => "green".to_string(),
            Color::Yellow => "yellow".to_string(),
            Color::Blue => "blue".to_string(),
            Color::Magenta => "magenta".to_string(),
            Color::Cyan => "cyan".to_string(),
            Color::Gray => "gray".to_string(),
            Color::DarkGray => "darkgray".to_string(),
            Color::White => "white".to_string(),
            Color::Rgb(r, g, b) => format!("#{:02x}{:02x}{:02x}", r, g, b),
            other => format!("{other:?}").to_lowercase(),
        };
        serializer.serialize_str(&s)
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Color, D::Error>
    where
        D: Deserializer<'de>,
    {
        let s = String::deserialize(deserializer)?;
        let trimmed = s.trim().to_lowercase();
        match trimmed.as_str() {
            "reset" => Ok(Color::Reset),
            "black" => Ok(Color::Black),
            "red" => Ok(Color::Red),
            "green" => Ok(Color::Green),
            "yellow" => Ok(Color::Yellow),
            "blue" => Ok(Color::Blue),
            "magenta" => Ok(Color::Magenta),
            "cyan" => Ok(Color::Cyan),
            "gray" => Ok(Color::Gray),
            "darkgray" => Ok(Color::DarkGray),
            "white" => Ok(Color::White),
            hex if hex.starts_with('#') && hex.len() == 7 => {
                let r = u8::from_str_radix(&hex[1..3], 16).map_err(serde::de::Error::custom)?;
                let g = u8::from_str_radix(&hex[3..5], 16).map_err(serde::de::Error::custom)?;
                let b = u8::from_str_radix(&hex[5..7], 16).map_err(serde::de::Error::custom)?;
                Ok(Color::Rgb(r, g, b))
            }
            _ => Ok(Color::Reset),
        }
    }
}

// ----------------------------------------------------------------------------
// Theme Palette Structure
// ----------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemePalette {
    pub name: String,
    pub preset: ThemePreset,
    #[serde(with = "color_serde")]
    pub accent: Color,
    #[serde(with = "color_serde")]
    pub background: Color,
    #[serde(with = "color_serde")]
    pub foreground: Color,
    #[serde(with = "color_serde")]
    pub muted: Color,
    #[serde(with = "color_serde")]
    pub secondary: Color,
    #[serde(with = "color_serde")]
    pub success: Color,
    #[serde(with = "color_serde")]
    pub warning: Color,
    #[serde(with = "color_serde")]
    pub error: Color,
    #[serde(with = "color_serde")]
    pub info: Color,
    #[serde(with = "color_serde")]
    pub border_focused: Color,
}

impl Default for ThemePalette {
    fn default() -> Self {
        ThemePreset::DefaultLinux.to_palette()
    }
}

impl ThemePalette {
    pub fn default_linux() -> Self {
        ThemePreset::DefaultLinux.to_palette()
    }

    pub fn to_header_style(&self) -> Style {
        Style::default()
            .fg(self.foreground)
            .bg(self.background)
            .add_modifier(Modifier::BOLD)
    }

    pub fn to_active_tab_style(&self) -> Style {
        Style::default()
            .fg(self.accent)
            .add_modifier(Modifier::BOLD)
    }

    pub fn to_inactive_tab_style(&self) -> Style {
        Style::default().fg(self.muted)
    }

    pub fn to_label_style(&self) -> Style {
        Style::default().fg(self.secondary)
    }

    pub fn to_value_style(&self) -> Style {
        Style::default().fg(self.foreground)
    }

    pub fn to_selected_style(&self) -> Style {
        Style::default()
            .fg(self.accent)
            .add_modifier(Modifier::REVERSED | Modifier::BOLD)
    }

    pub fn to_border_focused_style(&self) -> Style {
        Style::default().fg(self.border_focused)
    }

    pub fn to_border_normal_style(&self) -> Style {
        Style::default().fg(self.muted)
    }

    pub fn badge_ok(&self, text: &str) -> Span<'static> {
        Span::styled(
            format!(" {text} "),
            Style::default()
                .fg(Color::Black)
                .bg(self.success)
                .add_modifier(Modifier::BOLD),
        )
    }

    pub fn badge_warn(&self, text: &str) -> Span<'static> {
        Span::styled(
            format!(" {text} "),
            Style::default()
                .fg(Color::Black)
                .bg(self.warning)
                .add_modifier(Modifier::BOLD),
        )
    }

    pub fn badge_err(&self, text: &str) -> Span<'static> {
        Span::styled(
            format!(" {text} "),
            Style::default()
                .fg(Color::White)
                .bg(self.error)
                .add_modifier(Modifier::BOLD),
        )
    }

    pub fn badge_neutral(&self, text: &str) -> Span<'static> {
        Span::styled(
            format!(" {text} "),
            Style::default().fg(self.foreground).bg(self.muted),
        )
    }

    pub fn badge_accent(&self, text: &str) -> Span<'static> {
        Span::styled(
            format!(" {text} "),
            Style::default()
                .fg(Color::Black)
                .bg(self.accent)
                .add_modifier(Modifier::BOLD),
        )
    }

    pub fn render_mini_bar(&self, ratio: f64, width: usize) -> Span<'static> {
        let clamped = ratio.clamp(0.0, 1.0);
        let filled = (clamped * width as f64).round() as usize;
        let empty = width.saturating_sub(filled);

        let color = if clamped > 0.85 {
            self.error
        } else if clamped > 0.65 {
            self.warning
        } else {
            self.success
        };

        Span::styled(
            format!("[{}{}]", "█".repeat(filled), "░".repeat(empty)),
            Style::default().fg(color),
        )
    }
}

// ----------------------------------------------------------------------------
// Global Active Theme Synchronization
// ----------------------------------------------------------------------------

pub static THEME_TEST_MUTEX: std::sync::Mutex<()> = std::sync::Mutex::new(());
static ACTIVE_THEME: RwLock<Option<ThemePalette>> = RwLock::new(None);
static ACTIVE_BORDER_STYLE: RwLock<Option<crate::config::BorderStyle>> = RwLock::new(None);

pub fn set_active_theme(palette: &ThemePalette) {
    let mut lock = ACTIVE_THEME.write().unwrap_or_else(|e| e.into_inner());
    *lock = Some(palette.clone());
}

pub fn active_theme() -> ThemePalette {
    let lock = ACTIVE_THEME.read().unwrap_or_else(|e| e.into_inner());
    if let Some(t) = lock.as_ref() {
        return t.clone();
    }
    ThemePalette::default_linux()
}

pub fn set_active_border_style(style: crate::config::BorderStyle) {
    let mut lock = ACTIVE_BORDER_STYLE
        .write()
        .unwrap_or_else(|e| e.into_inner());
    *lock = Some(style);
}

pub fn active_border_style() -> crate::config::BorderStyle {
    let lock = ACTIVE_BORDER_STYLE
        .read()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(s) = *lock {
        return s;
    }
    crate::config::BorderStyle::Rounded
}

pub fn active_border_type() -> ratatui::widgets::BorderType {
    active_border_style().to_ratatui()
}

// Color accessors referencing active theme
pub fn color_accent() -> Color {
    active_theme().accent
}
pub fn color_bg() -> Color {
    active_theme().background
}
pub fn color_fg() -> Color {
    active_theme().foreground
}
pub fn color_muted() -> Color {
    active_theme().muted
}
pub fn color_secondary() -> Color {
    active_theme().secondary
}
pub fn color_success() -> Color {
    active_theme().success
}
pub fn color_warning() -> Color {
    active_theme().warning
}
pub fn color_error() -> Color {
    active_theme().error
}
pub fn color_info() -> Color {
    active_theme().info
}
pub fn color_border_focused() -> Color {
    active_theme().border_focused
}

// Static constant fallbacks for compatibility
pub const COLOR_BG: Color = Color::Reset;
pub const COLOR_FG: Color = Color::White;
pub const COLOR_MUTED: Color = Color::DarkGray;
pub const COLOR_SECONDARY: Color = Color::Gray;
pub const COLOR_ACCENT: Color = Color::Cyan;
pub const COLOR_SUCCESS: Color = Color::Green;
pub const COLOR_WARNING: Color = Color::Yellow;
pub const COLOR_ERROR: Color = Color::Red;
pub const COLOR_INFO: Color = Color::Blue;

// Dynamic style functions delegating to active theme
pub fn style_header() -> Style {
    active_theme().to_header_style()
}

pub fn style_active_tab() -> Style {
    active_theme().to_active_tab_style()
}

pub fn style_inactive_tab() -> Style {
    active_theme().to_inactive_tab_style()
}

pub fn style_label() -> Style {
    active_theme().to_label_style()
}

pub fn style_value() -> Style {
    active_theme().to_value_style()
}

pub fn style_selected() -> Style {
    active_theme().to_selected_style()
}

pub fn style_border_focused() -> Style {
    active_theme().to_border_focused_style()
}

pub fn style_border_normal() -> Style {
    active_theme().to_border_normal_style()
}

pub fn block_styled<'a>(title: impl Into<ratatui::text::Line<'a>>) -> ratatui::widgets::Block<'a> {
    ratatui::widgets::Block::default()
        .borders(ratatui::widgets::Borders::ALL)
        .border_type(active_border_type())
        .border_style(style_border_normal())
        .title(title)
}

pub fn block_focused<'a>(title: impl Into<ratatui::text::Line<'a>>) -> ratatui::widgets::Block<'a> {
    ratatui::widgets::Block::default()
        .borders(ratatui::widgets::Borders::ALL)
        .border_type(active_border_type())
        .border_style(style_border_focused())
        .title(title)
}

// ----------------------------------------------------------------------------
// Visual Formatting & Badges
// ----------------------------------------------------------------------------

pub fn badge_ok(text: &str) -> Span<'static> {
    let t = active_theme();
    Span::styled(
        format!(" {text} "),
        Style::default()
            .fg(Color::Black)
            .bg(t.success)
            .add_modifier(Modifier::BOLD),
    )
}

pub fn badge_warn(text: &str) -> Span<'static> {
    let t = active_theme();
    Span::styled(
        format!(" {text} "),
        Style::default()
            .fg(Color::Black)
            .bg(t.warning)
            .add_modifier(Modifier::BOLD),
    )
}

pub fn badge_err(text: &str) -> Span<'static> {
    let t = active_theme();
    Span::styled(
        format!(" {text} "),
        Style::default()
            .fg(Color::White)
            .bg(t.error)
            .add_modifier(Modifier::BOLD),
    )
}

pub fn badge_neutral(text: &str) -> Span<'static> {
    let t = active_theme();
    Span::styled(
        format!(" {text} "),
        Style::default().fg(t.foreground).bg(t.muted),
    )
}

pub fn badge_accent(text: &str) -> Span<'static> {
    let t = active_theme();
    Span::styled(
        format!(" {text} "),
        Style::default()
            .fg(Color::Black)
            .bg(t.accent)
            .add_modifier(Modifier::BOLD),
    )
}

pub fn format_bytes(bytes: u64) -> String {
    const KIB: u64 = 1024;
    const MIB: u64 = KIB * 1024;
    const GIB: u64 = MIB * 1024;

    if bytes >= GIB {
        format!("{:.1} GiB", bytes as f64 / GIB as f64)
    } else if bytes >= MIB {
        format!("{:.1} MiB", bytes as f64 / MIB as f64)
    } else if bytes >= KIB {
        format!("{:.1} KiB", bytes as f64 / KIB as f64)
    } else {
        format!("{} B", bytes)
    }
}

pub fn format_duration(ms: f64) -> String {
    if ms >= 1000.0 {
        format!("{:.2} s", ms / 1000.0)
    } else {
        format!("{:.1} ms", ms)
    }
}

pub fn render_mini_bar(ratio: f64, width: usize) -> Span<'static> {
    let t = active_theme();
    let clamped = ratio.clamp(0.0, 1.0);
    let filled = (clamped * width as f64).round() as usize;
    let empty = width.saturating_sub(filled);

    let color = if clamped > 0.85 {
        t.error
    } else if clamped > 0.65 {
        t.warning
    } else {
        t.success
    };

    Span::styled(
        format!("[{}{}]", "█".repeat(filled), "░".repeat(empty)),
        Style::default().fg(color),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_all_presets_valid_and_distinct() {
        let presets = ThemePreset::all();
        assert_eq!(presets.len(), 6);

        for p in presets {
            let palette = p.to_palette();
            assert_eq!(palette.preset, *p);
            assert!(!palette.name.is_empty());
        }
    }

    #[test]
    fn test_preset_cycle() {
        let first = ThemePreset::DefaultLinux;
        assert_eq!(first.next(), ThemePreset::TokyoNight);
        assert_eq!(first.prev(), ThemePreset::HighContrastDark);

        let mut curr = first;
        for _ in 0..6 {
            curr = curr.next();
        }
        assert_eq!(curr, first);
    }

    #[test]
    fn test_set_active_theme_updates_styles() {
        let _guard = THEME_TEST_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
        let tokyo = ThemePreset::TokyoNight.to_palette();
        set_active_theme(&tokyo);

        let active = active_theme();
        assert_eq!(active.name, "Tokyo Night");
        assert_eq!(color_accent(), Color::Rgb(122, 162, 247));
        assert_eq!(style_active_tab().fg, Some(Color::Rgb(122, 162, 247)));

        let matrix = ThemePreset::MatrixGreen.to_palette();
        set_active_theme(&matrix);
        assert_eq!(color_accent(), Color::Rgb(0, 255, 65));
        assert_eq!(style_active_tab().fg, Some(Color::Rgb(0, 255, 65)));

        // Reset to default
        set_active_theme(&ThemePalette::default_linux());
    }

    #[test]
    fn test_theme_palette_serde_roundtrip() {
        let cyberpunk = ThemePreset::Cyberpunk.to_palette();
        let json = serde_json::to_string(&cyberpunk).unwrap();
        let deserialized: ThemePalette = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.preset, ThemePreset::Cyberpunk);
        assert_eq!(deserialized.accent, Color::Rgb(254, 237, 0));
    }
}
