//! Colors, type and measures. Screens take everything from here.

use glam::{Vec3, vec3};
use gpui::{App, FontFeatureTag, FontFeatures, Global, Hsla, Pixels, px, rgb};
use std::borrow::Cow;

pub const FONT: &str = "Atkinson Hyperlegible Next";
pub const MONO: &str = "Atkinson Hyperlegible Mono";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    pub dark: bool,
    pub bg: Hsla,
    pub side: Hsla,
    pub panel: Hsla,
    pub raised: Hsla,
    pub hover: Hsla,
    pub sunken: Hsla,
    pub line: Hsla,
    pub text: Hsla,
    pub dim: Hsla,
    pub accent: Hsla,
    pub accent_hover: Hsla,
    pub on_accent: Hsla,
    pub good: Hsla,
    pub warn: Hsla,
    pub bad: Hsla,
    pub danger: Hsla,
    pub on_danger: Hsla,
    /// Chart lines and fills: router, internet, upload.
    pub series: [Hsla; 3],
}

impl Global for Theme {}

fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}

impl Theme {
    pub fn light() -> Self {
        Self {
            dark: false,
            bg: c(0xf3f2ee),
            side: c(0xe9e7e1),
            panel: c(0xfcfbf9),
            raised: c(0xe7e5de),
            hover: c(0xdcd9d0),
            sunken: c(0xe9e7e0),
            line: c(0xe0ddd5),
            text: c(0x1c1e1d),
            dim: c(0x5c5e59),
            accent: c(0x17684c),
            accent_hover: c(0x115540),
            on_accent: c(0xffffff),
            good: c(0x17684c),
            warn: c(0x835300),
            bad: c(0xb0302b),
            danger: c(0xb0302b),
            on_danger: c(0xffffff),
            series: [c(0x7a8a84), c(0x1f8a65), c(0x3b6fb5)],
        }
    }

    pub fn dark() -> Self {
        Self {
            dark: true,
            bg: c(0x181b1c),
            side: c(0x131617),
            panel: c(0x202425),
            raised: c(0x2c3133),
            hover: c(0x383e40),
            sunken: c(0x131617),
            line: c(0x2e3335),
            text: c(0xeeede8),
            dim: c(0xa5a9a4),
            accent: c(0x82d3b2),
            accent_hover: c(0x9ce0c4),
            on_accent: c(0x0a2119),
            good: c(0x82d3b2),
            warn: c(0xe6bd62),
            bad: c(0xf4938d),
            danger: c(0xc94c45),
            on_danger: c(0xffffff),
            series: [c(0x8b9a94), c(0x6fcba6), c(0x86aee6)],
        }
    }

    /// The colors the 3D uses for lights, in linear space.
    pub fn scene_colors(&self) -> [Vec3; 3] {
        if self.dark {
            [
                vec3(0.17, 0.66, 0.44),
                vec3(0.88, 0.52, 0.10),
                vec3(0.88, 0.15, 0.11),
            ]
        } else {
            [
                vec3(0.10, 0.50, 0.33),
                vec3(0.80, 0.42, 0.05),
                vec3(0.74, 0.09, 0.07),
            ]
        }
    }
}

pub trait ActiveTheme {
    fn theme(&self) -> Theme;
}

impl ActiveTheme for App {
    fn theme(&self) -> Theme {
        *self.global::<Theme>()
    }
}

/// Digits of one width, so numbers do not dance while they change.
pub fn tabular() -> FontFeatures {
    FontFeatures::new([(FontFeatureTag::expect_valid(*b"tnum"), 1)])
}

pub fn fonts() -> Vec<Cow<'static, [u8]>> {
    macro_rules! font {
        ($name:literal) => {
            Cow::Borrowed(include_bytes!(concat!("../assets/fonts/", $name)) as &[u8])
        };
    }
    vec![
        font!("AtkinsonNext-Regular.ttf"),
        font!("AtkinsonNext-Medium.ttf"),
        font!("AtkinsonNext-SemiBold.ttf"),
        font!("AtkinsonNext-Bold.ttf"),
        font!("AtkinsonMono-Regular.ttf"),
    ]
}

pub const BODY: Pixels = px(15.);
pub const SMALL: Pixels = px(13.5);
pub const TITLE: Pixels = px(25.);
pub const HEADING: Pixels = px(17.);

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(color: Hsla) -> f32 {
        let c = color.to_rgb();
        let l = |v: f32| {
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * l(c.r) + 0.7152 * l(c.g) + 0.0722 * l(c.b)
    }

    fn contrast(a: Hsla, b: Hsla) -> f32 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn all_text_is_readable() {
        for t in [Theme::light(), Theme::dark()] {
            for (name, text) in [
                ("text", t.text),
                ("dim", t.dim),
                ("good", t.good),
                ("warn", t.warn),
                ("bad", t.bad),
            ] {
                for (on, back) in [
                    ("bg", t.bg),
                    ("side", t.side),
                    ("panel", t.panel),
                    ("sunken", t.sunken),
                ] {
                    let ratio = contrast(text, back);
                    assert!(ratio >= 4.5, "{name} on {on}, dark {}: {ratio:.2}", t.dark);
                }
            }
            for (text, back) in [
                (t.on_accent, t.accent),
                (t.on_accent, t.accent_hover),
                (t.on_danger, t.danger),
                (t.text, t.raised),
                (t.text, t.hover),
            ] {
                assert!(contrast(text, back) >= 4.5, "{:.2}", contrast(text, back));
            }
        }
    }
}
