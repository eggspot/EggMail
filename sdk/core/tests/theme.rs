use eggmail_sdk_core::theme::{ThemeColors, ThemeError, palette_of};
use serde_json::Value;

const OWN_LOOK: &str = include_str!("../../theme/eggmail.json");

fn colors(accent: &str, background: &str, text: &str) -> ThemeColors {
    ThemeColors {
        accent: accent.to_owned(),
        background: background.to_owned(),
        surface: background.to_owned(),
        text: text.to_owned(),
        on_accent: None,
        muted: None,
        border: None,
        danger: None,
    }
}

fn luminance(color: &str) -> f64 {
    let linear = |start: usize| {
        let part = f64::from(u8::from_str_radix(&color[start..start + 2], 16).expect("a color")) / 255.0;
        if part <= 0.040_45 { part / 12.92 } else { ((part + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * linear(1) + 0.7152 * linear(3) + 0.0722 * linear(5)
}

fn contrast(one: &str, two: &str) -> f64 {
    let (one, two) = (luminance(one), luminance(two));
    (one.max(two) + 0.05) / (one.min(two) + 0.05)
}

#[test]
fn our_own_look_needs_no_correction() {
    let theme: Value = serde_json::from_str(OWN_LOOK).expect("the theme is JSON");
    for look in ["light", "dark"] {
        let colors: ThemeColors = serde_json::from_value(theme[look].clone()).expect("the colors of the theme");
        let checked = palette_of(&colors).expect("the colors are readable");
        assert_eq!(checked.corrected, Vec::<String>::new(), "{look}");
        assert_eq!(checked.palette.accent, colors.accent);
    }
}

#[test]
fn every_text_can_be_read_whatever_a_product_chooses() {
    let accents = ["#ffff00", "#00ff00", "#0000ff", "#808080", "#ff69b4", "#ffffff", "#000000"];
    let grounds = [("#ffffff", "#eeeeee"), ("#000000", "#222222"), ("#777777", "#888888"), ("#ffeb3b", "#ffffff")];
    for accent in accents {
        for (background, text) in grounds {
            let palette = palette_of(&colors(accent, background, text)).expect("colors").palette;
            let pairs = [
                (&palette.text, &palette.background),
                (&palette.muted, &palette.surface),
                (&palette.on_accent, &palette.accent),
                (&palette.on_accent_soft, &palette.accent_soft),
                (&palette.danger, &palette.background),
                (&palette.on_danger_soft, &palette.danger_soft),
                (&palette.on_success_soft, &palette.success_soft),
                (&palette.on_warning_soft, &palette.warning_soft),
            ];
            for (text, ground) in pairs {
                assert!(contrast(text, ground) >= 4.5, "{text} on {ground} with {accent} and {background}");
            }

            assert!(contrast(&palette.accent, &palette.background) >= 3.0);
        }
    }
}

#[test]
fn a_correction_is_named_and_a_wrong_color_refused() {
    let checked = palette_of(&colors("#1a73e8", "#ffffff", "#dddddd")).expect("colors");
    assert_eq!(checked.corrected, ["text"]);
    let refused = palette_of(&colors("red", "#ffffff", "#000000")).expect_err("a name is no color");
    assert_eq!(refused, ThemeError::NotAColor { name: "accent".to_owned(), value: "red".to_owned() });
}
