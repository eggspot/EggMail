use std::fmt;

use serde::{Deserialize, Serialize};

const READABLE: f64 = 4.5;
const VISIBLE: f64 = 3.0;
const STEPS: u32 = 50;
const BLACK: Color = Color { red: 0, green: 0, blue: 0 };
const WHITE: Color = Color { red: 255, green: 255, blue: 255 };

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThemeColors {
    pub accent: String,
    pub background: String,
    pub surface: String,
    pub text: String,
    #[serde(default)]
    pub on_accent: Option<String>,
    #[serde(default)]
    pub muted: Option<String>,
    #[serde(default)]
    pub border: Option<String>,
    #[serde(default)]
    pub danger: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct Palette {
    pub background: String,
    pub surface: String,
    pub surface_raised: String,
    pub border: String,
    pub text: String,
    pub muted: String,
    pub accent: String,
    pub on_accent: String,
    pub accent_soft: String,
    pub on_accent_soft: String,
    pub selected: String,
    pub unread: String,
    pub flag: String,
    pub danger: String,
    pub danger_soft: String,
    pub on_danger_soft: String,
    pub success_soft: String,
    pub on_success_soft: String,
    pub warning_soft: String,
    pub on_warning_soft: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CheckedPalette {
    pub palette: Palette,
    pub corrected: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum ThemeError {
    #[error("the color {name} must be written like #1a73e8, not {value}")]
    NotAColor { name: String, value: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Color {
    red: u8,
    green: u8,
    blue: u8,
}

impl Color {
    fn read(name: &str, value: &str) -> Result<Self, ThemeError> {
        let part = |range: std::ops::Range<usize>| value.get(range).and_then(|hex| u8::from_str_radix(hex, 16).ok());
        let is_written_well =
            value.len() == 7 && value.starts_with('#') && value[1..].bytes().all(|b| b.is_ascii_hexdigit());
        match (part(1..3), part(3..5), part(5..7)) {
            (Some(red), Some(green), Some(blue)) if is_written_well => Ok(Self { red, green, blue }),
            _ => Err(ThemeError::NotAColor { name: name.to_owned(), value: value.to_owned() }),
        }
    }

    fn mixed(self, other: Self, percent: u32) -> Self {
        let mix = |own: u8, other: u8| {
            let sum = u32::from(own) * (100 - percent) + u32::from(other) * percent;
            u8::try_from((sum + 50) / 100).unwrap_or(u8::MAX)
        };
        Self { red: mix(self.red, other.red), green: mix(self.green, other.green), blue: mix(self.blue, other.blue) }
    }

    fn luminance(self) -> f64 {
        let linear = |part: u8| {
            let part = f64::from(part) / 255.0;
            if part <= 0.040_45 { part / 12.92 } else { ((part + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * linear(self.red) + 0.7152 * linear(self.green) + 0.0722 * linear(self.blue)
    }

    fn contrast(self, other: Self) -> f64 {
        let (one, two) = (self.luminance(), other.luminance());
        (one.max(two) + 0.05) / (one.min(two) + 0.05)
    }

    fn against(self, grounds: &[Self], wanted: f64) -> Self {
        let is_enough = |color: Self| grounds.iter().all(|ground| color.contrast(*ground) >= wanted);
        if is_enough(self) {
            return self;
        }

        let weakest = |end: Self| grounds.iter().map(|ground| end.contrast(*ground)).fold(f64::INFINITY, f64::min);
        let end = if weakest(BLACK) >= weakest(WHITE) { BLACK } else { WHITE };
        let steps = (1..=STEPS).map(|step| self.mixed(end, step * 100 / STEPS));
        steps.into_iter().find(|color| is_enough(*color)).unwrap_or(end)
    }
}

impl fmt::Display for Color {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02x}{:02x}{:02x}", self.red, self.green, self.blue)
    }
}

#[uniffi::export]
pub fn palette_of(colors: &ThemeColors) -> Result<CheckedPalette, ThemeError> {
    let mut corrected = Vec::new();
    let mut checked = |name: &str, color: Color, grounds: &[Color], wanted: f64| {
        let readable = color.against(grounds, wanted);
        if readable != color {
            corrected.push(name.to_owned());
        }

        readable
    };
    let optional =
        |name: &str, value: &Option<String>| value.as_deref().map(|value| Color::read(name, value)).transpose();
    let background = Color::read("background", &colors.background)?;
    let surface = Color::read("surface", &colors.surface)?;
    let grounds = [background, surface];
    let text = checked("text", Color::read("text", &colors.text)?, &grounds, READABLE);
    let is_dark = surface.luminance() < text.luminance();
    let muted = optional("muted", &colors.muted)?.unwrap_or_else(|| text.mixed(surface, 35));
    let muted = checked("muted", muted, &grounds, READABLE);
    let accent = checked("accent", Color::read("accent", &colors.accent)?, &grounds, VISIBLE);
    let best_on = |ground: Color| if WHITE.contrast(ground) >= BLACK.contrast(ground) { WHITE } else { BLACK };
    let on_accent = optional("onAccent", &colors.on_accent)?.unwrap_or_else(|| best_on(accent));
    let on_accent = checked("onAccent", on_accent, &[accent], READABLE);
    let danger = optional("danger", &colors.danger)?;
    let danger = danger.unwrap_or(if is_dark { rgb(0xff9d94) } else { rgb(0xa3231a) });
    let danger = checked("danger", danger, &grounds, READABLE);
    let soft = |color: Color| surface.mixed(color, if is_dark { 22 } else { 14 });
    let on_soft = |color: Color| color.against(&[soft(color)], READABLE);
    let (success, warning) = if is_dark { (rgb(0x7ee08f), rgb(0xf5c75a)) } else { (rgb(0x17692d), rgb(0x7a4b00)) };
    let palette = Palette {
        background: background.to_string(),
        surface: surface.to_string(),
        surface_raised: surface.mixed(text, 5).to_string(),
        border: optional("border", &colors.border)?.unwrap_or_else(|| surface.mixed(text, 15)).to_string(),
        text: text.to_string(),
        muted: muted.to_string(),
        accent: accent.to_string(),
        on_accent: on_accent.to_string(),
        accent_soft: soft(accent).to_string(),
        on_accent_soft: on_soft(accent).to_string(),
        selected: surface.mixed(accent, if is_dark { 16 } else { 9 }).to_string(),
        unread: accent.to_string(),
        flag: warning.against(&grounds, VISIBLE).to_string(),
        danger: danger.to_string(),
        danger_soft: soft(danger).to_string(),
        on_danger_soft: on_soft(danger).to_string(),
        success_soft: soft(success).to_string(),
        on_success_soft: on_soft(success).to_string(),
        warning_soft: soft(warning).to_string(),
        on_warning_soft: on_soft(warning).to_string(),
    };
    Ok(CheckedPalette { palette, corrected })
}

fn rgb(value: u32) -> Color {
    let [_, red, green, blue] = value.to_be_bytes();
    Color { red, green, blue }
}
