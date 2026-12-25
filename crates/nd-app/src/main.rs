#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod scene;
mod sys;
mod theme;

use gpui::*;
use scene::{governor::Preference, map::{Health, LinkKind}, stage::{Line, Stage}};
use theme::Theme;

struct Spike(Entity<Stage>);
impl Render for Spike {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.global::<Theme>();
        div().size_full().bg(t.bg).flex().flex_col().justify_center().child(div().h(px(360.)).w_full().child(self.0.clone()))
    }
}

fn main() {
    let arg = |name: &str| std::env::args().any(|a| a == name);
    gpui_platform::application().run(move |cx: &mut App| {
        cx.set_global(if arg("light") { Theme::light() } else { Theme::dark() });
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: point(px(3900.), px(40.)), size: size(px(1080.), px(760.)) })),
            focus: false,
            ..Default::default()
        };
        let flat = arg("flat"); let broken = arg("broken"); let wifi = arg("wifi");
        cx.open_window(options, move |window, cx| {
            let stage = cx.new(|cx| Stage::new(if flat { Preference::Flat } else { Preference::High }, None, window, cx));
            stage.update(cx, |s, cx| {
                let mut health = [Health::Good; 4];
                if broken { health[1] = Health::Good; health[2] = Health::Bad; health[3] = Health::Bad; }
                s.set_line(Line { health, broken: broken.then_some(1), first_link: if wifi { LinkKind::Wireless } else { LinkKind::Cable } }, window, cx);
                for ms in [12., 14., 11., 30., 13., 12., 90., 15., 12., 11., 13., 12.] { s.probe(Some(ms), window, cx); }
            });
            cx.new(|_| Spike(stage))
        }).detach();
    });
}
