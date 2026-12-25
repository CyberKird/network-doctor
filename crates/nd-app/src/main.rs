#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod bench;
mod chart;
mod fake;
mod input;
mod model;
mod report;
mod scene;
mod screens;
mod shell;
mod sys;
mod text;
mod theme;
mod tray;
mod ui;

use fake::Fake;
use gpui::{Bounds, Pixels, QuitMode, point, px, size};
use model::{Model, Screen};
use nd_core::{Engine, Language, Motion, StartOptions, Theme};
use scene::governor::Preference;
use std::path::PathBuf;

/// The command line. All but `--tray` are for development and screenshots.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Started with the system: no window.
    pub tray: bool,
    pub demo: bool,
    pub fake: Option<Fake>,
    data_dir: Option<PathBuf>,
    screen: Option<Screen>,
    theme: Option<Theme>,
    language: Option<Language>,
    motion: Option<Motion>,
    graphics: Option<Preference>,
    /// x, y, width and height of the window.
    place: Option<[f32; 4]>,
    /// Never takes the focus.
    pub background: bool,
    start_test: bool,
    pub bench: Option<bench::Plan>,
}

impl Options {
    fn parse(mut words: impl Iterator<Item = String>) -> Self {
        let mut o = Self::default();
        while let Some(word) = words.next() {
            match word.as_str() {
                "--tray" => o.tray = true,
                "--demo" => o.demo = true,
                "--background" => o.background = true,
                "--test-speed" => o.start_test = true,
                name if name.starts_with("--") => {
                    let value = words.next().unwrap_or_default();
                    match name {
                        "--fake" => o.fake = Fake::parse(&value),
                        "--data-dir" => o.data_dir = Some(value.into()),
                        "--screen" => o.screen = screen(&value),
                        "--bench" => o.bench = bench::Plan::parse(&value),
                        "--theme" => o.theme = named(&value),
                        "--language" => o.language = named(&value),
                        "--motion" => o.motion = named(&value),
                        "--graphics" => o.graphics = named(&value),
                        "--place" => {
                            let numbers: Vec<f32> =
                                value.split(',').filter_map(|n| n.parse().ok()).collect();
                            o.place = numbers.try_into().ok();
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        o
    }

    pub fn bounds(&self) -> Option<Bounds<Pixels>> {
        self.place
            .map(|[x, y, w, h]| Bounds::new(point(px(x), px(y)), size(px(w), px(h))))
    }

    /// Copies with their own data do not count as the running app.
    pub fn suffix(&self) -> String {
        match (&self.data_dir, self.demo) {
            (Some(dir), _) => {
                use std::hash::{DefaultHasher, Hash, Hasher};
                let mut hasher = DefaultHasher::new();
                dir.hash(&mut hasher);
                format!(".{:x}", hasher.finish())
            }
            (None, true) => format!(".demo{}", std::process::id()),
            (None, false) => String::new(),
        }
    }

    pub fn apply(&self, model: &mut Model) {
        if let Some(screen) = self.screen {
            model.screen = screen;
        }
        if let Some(graphics) = self.graphics {
            model.view.graphics = graphics;
        }
        if self.theme.is_some() || self.language.is_some() || self.motion.is_some() {
            model.settings = model.engine.update_settings(|s| {
                s.theme = self.theme.unwrap_or(s.theme);
                s.language = self.language.unwrap_or(s.language);
                s.motion = self.motion.unwrap_or(s.motion);
            });
        }
        model.start_test = self.start_test;
    }
}

fn named<T: serde::de::DeserializeOwned>(text: &str) -> Option<T> {
    serde_json::from_value(serde_json::Value::String(text.into())).ok()
}

fn screen(name: &str) -> Option<Screen> {
    Screen::ALL
        .into_iter()
        .find(|s| shell::screen_name(*s, text::Lang::En).0 == name)
}

fn main() {
    // Repairs run this same program again, elevated, for one task.
    if let Some(code) = nd_core::elevated_entry() {
        std::process::exit(code);
    }
    let options = Options::parse(std::env::args().skip(1));
    if tray::show_running(&options.suffix()) {
        return;
    }
    sys::keep_frames_on_time();
    let engine = if options.demo {
        Engine::demo()
    } else {
        Engine::start(StartOptions {
            data_dir: options.data_dir.clone(),
            ..Default::default()
        })
    };
    gpui_platform::application()
        .with_assets(ui::Assets)
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx| app::start(engine, options, cx));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Options {
        Options::parse(line.split(' ').map(String::from))
    }

    #[test]
    fn the_command_line_is_forgiving() {
        assert!(parse("--tray").tray);
        let o =
            parse("--demo --fake speed=0.05 --screen speed --theme light --place 10,20,900,660");
        assert_eq!(o.fake, Some(Fake::Speed(0.05)));
        assert_eq!(o.screen, Some(Screen::Speed));
        assert_eq!(o.theme, Some(Theme::Light));
        assert_eq!(o.place, Some([10.0, 20.0, 900.0, 660.0]));
        let o = parse("--nonsense --theme purple x");
        assert_eq!(o.theme, None);
    }

    #[test]
    fn test_copies_do_not_count_as_the_running_app() {
        assert_eq!(parse("").suffix(), "");
        assert_ne!(
            parse("--data-dir C:/a").suffix(),
            parse("--data-dir C:/b").suffix()
        );
        assert!(!parse("--demo").suffix().is_empty());
    }
}
