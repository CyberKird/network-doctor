//! The right side of the window: one screen at a time.

mod adapters;
mod diagnostics;
mod history;
mod home;
mod repair;
mod settings;
mod speed;
mod tools;
mod wifi;

use crate::{
    chart::Chart,
    input::TextInput,
    model::{Model, Screen},
    scene::{spectrum::Spectrum, stage::Stage},
    text::ActiveLang as _,
    theme::ActiveTheme as _,
};
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, Entity, IntoElement, Render, ScrollHandle,
    StyleRefinement, Subscription, Window, div, prelude::*, px,
};
use nd_core::Band;

/// Width of the navigation on the left.
pub const SIDE: f32 = 204.0;
pub const MARGIN: f32 = 32.0;

pub struct Page {
    model: Entity<Model>,
    pub stage: Entity<Stage>,
    pub spectrum: Entity<Spectrum>,
    latency: Entity<Chart>,
    speeds: Entity<Chart>,
    password: Entity<TextInput>,
    band: Option<Band>,
    report_days: u32,
    pub scroll: ScrollHandle,
    screen: Screen,
    flat: bool,
    _watch: [Subscription; 2],
}

impl Page {
    pub fn new(model: Entity<Model>, stage: Entity<Stage>, cx: &mut Context<Self>) -> Self {
        let tier = stage.read(cx).tier();
        let hint = cx.tr("Type a new one", "Scrie una nouă");
        Self {
            _watch: [
                cx.observe(&model, |this, model, cx| {
                    let screen = model.read(cx).screen;
                    if this.screen != screen {
                        this.screen = screen;
                        this.scroll = ScrollHandle::new();
                    }
                    cx.notify();
                }),
                cx.observe(&stage, |this, stage, cx| {
                    // In flat mode the map repaints itself; the page only cares when the way
                    // it is drawn changed, because the names below it move.
                    let flat = stage.read(cx).is_flat();
                    if this.flat != flat {
                        this.flat = flat;
                        cx.notify();
                    }
                }),
            ],
            flat: stage.read(cx).is_flat(),
            screen: model.read(cx).screen,
            model,
            stage,
            spectrum: cx.new(|_| Spectrum::new(tier)),
            latency: cx.new(|_| Chart::new()),
            speeds: cx.new(|_| Chart::new()),
            password: cx.new(|cx| TextInput::new(hint, true, cx)),
            band: None,
            report_days: 30,
            scroll: ScrollHandle::new(),
        }
    }

    /// A click handler that acts on the model.
    fn act(
        &self,
        act: impl Fn(&mut Model, &mut Context<Model>) + 'static,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        let model = self.model.clone();
        move |_, _, cx| model.update(cx, |model, cx| act(model, cx))
    }

    /// The map, from one edge of the page to the other.
    fn map(&self, high: f32) -> Div {
        div()
            .relative()
            .flex_none()
            .mx(px(-MARGIN))
            .h(px(high))
            .child(
                self.stage
                    .clone()
                    .cached(StyleRefinement::default().size_full()),
            )
    }

    fn scrolling(&self, content: Vec<AnyElement>) -> AnyElement {
        div()
            .id("page")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(
                div()
                    .w_full()
                    .max_w(px(1180.))
                    .mx_auto()
                    .px(px(MARGIN))
                    .pt(px(8.))
                    .pb(px(32.))
                    .flex()
                    .flex_col()
                    .gap(px(18.))
                    .children(content),
            )
            .into_any_element()
    }
}

/// Below this width two panels do not fit next to each other.
const NARROW: f32 = 780.0;

/// Size of the area right of the navigation and below the title bar.
fn room(window: &Window) -> (f32, f32) {
    let size = window.viewport_size();
    (
        f32::from(size.width) - SIDE,
        f32::from(size.height) - crate::shell::BAR,
    )
}

impl Render for Page {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match self.model.read(cx).screen {
            Screen::Home => self.home(window, cx),
            Screen::Diagnostics => self.diagnostics(window, cx),
            Screen::Repair => self.repair(window, cx),
            Screen::Speed => self.speed(window, cx),
            Screen::Wifi => self.wifi(window, cx),
            Screen::History => self.history(window, cx),
            Screen::Tools => self.tools(cx),
            Screen::Adapters => self.adapters(cx),
            Screen::Settings => self.settings(cx),
        };
        div().size_full().text_color(cx.theme().text).child(content)
    }
}
