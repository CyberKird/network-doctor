//! The few controls every screen is made of.

use crate::theme::{ActiveTheme as _, BODY, HEADING, SMALL, TITLE, Theme, tabular};
use gpui::{
    AnimationExt as _, AnyElement, App, AssetSource, BoxShadow, ClickEvent, Div, ElementId,
    FontWeight, Hsla, IntoElement, Role, SharedString, SpringAnimation, SpringConfig, Stateful,
    StyleRefinement, Svg, Toggled, Window, div, point, prelude::*, px, svg,
};
use std::borrow::Cow;

pub struct Assets;

macro_rules! icons {
    ($($name:literal),* $(,)?) => {
        const ICONS: &[(&str, &[u8])] =
            &[$(($name, include_bytes!(concat!("../assets/icons/", $name, ".svg")))),*];
    };
}

icons!(
    "home",
    "diagnostics",
    "repair",
    "speed",
    "wifi",
    "history",
    "tools",
    "adapters",
    "settings",
    "copy",
    "open",
    "check",
    "cross",
    "warn",
    "skip",
    "refresh",
    "router",
    "computer",
    "cable",
    "down",
    "up",
    "eye",
    "win-min",
    "win-max",
    "win-restore",
    "mark",
);

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        Ok(ICONS
            .iter()
            .find(|(name, _)| *name == path)
            .map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, _: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(ICONS.iter().map(|(name, _)| (*name).into()).collect())
    }
}

pub fn icon(name: &'static str, size: f32, color: Hsla) -> Svg {
    svg()
        .path(name)
        .size(px(size))
        .flex_none()
        .text_color(color)
}

/// Quick, without a bounce that would read as playful.
pub fn snappy() -> SpringConfig {
    SpringConfig::new(520.0, 44.0, 1.0)
}

/// Two pixels of ring, two pixels away, only for the keyboard.
pub fn focus_ring(
    theme: &Theme,
    around: Hsla,
) -> impl FnOnce(StyleRefinement) -> StyleRefinement + use<> {
    let color = theme.accent;
    move |style| {
        let ring = |color, spread| BoxShadow {
            color,
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(spread),
            inset: false,
        };
        style.shadow(vec![ring(color, 4.0), ring(around, 2.0)])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Primary,
    Neutral,
    Quiet,
    Danger,
}

pub struct Button {
    id: ElementId,
    label: SharedString,
    kind: Kind,
    icon: Option<&'static str>,
    busy: bool,
    disabled: bool,
    around: Option<Hsla>,
}

pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button {
        id: id.into(),
        label: label.into(),
        kind: Kind::Neutral,
        icon: None,
        busy: false,
        disabled: false,
        around: None,
    }
}

impl Button {
    pub fn kind(mut self, kind: Kind) -> Self {
        self.kind = kind;
        self
    }

    pub fn icon(mut self, icon: &'static str) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Keeps the focus and ignores presses.
    pub fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_click(
        self,
        cx: &App,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Stateful<Div> {
        let t = cx.theme();
        let (back, hover, text) = match self.kind {
            Kind::Primary => (t.accent, t.accent_hover, t.on_accent),
            Kind::Neutral => (t.raised, t.hover, t.text),
            Kind::Quiet => (t.raised.opacity(0.0), t.raised, t.text),
            Kind::Danger => (
                t.danger,
                t.danger.blend(gpui::black().opacity(0.12)),
                t.on_danger,
            ),
        };
        let still = self.busy || self.disabled;
        div()
            .id(self.id)
            .role(Role::Button)
            .aria_label(self.label.clone())
            .aria_disabled(self.disabled)
            .tab_index(0)
            .h(px(36.))
            .px(px(if self.icon.is_some() { 13. } else { 15. }))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .rounded(px(8.))
            .bg(back)
            .text_color(text)
            .text_size(BODY)
            .font_weight(FontWeight::MEDIUM)
            .whitespace_nowrap()
            .focus_visible(focus_ring(&t, self.around.unwrap_or(t.bg)))
            .when(!still, |d| {
                d.cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .active(|s| s.opacity(0.82))
            })
            .when(self.disabled, |d| d.opacity(0.45))
            .children(self.icon.map(|name| icon(name, 17.0, text)))
            .child(self.label)
            .on_click(move |event, window, cx| {
                if !still {
                    handler(event, window, cx);
                }
            })
    }
}

pub fn panel(cx: &App) -> Div {
    let t = cx.theme();
    div()
        .flex()
        .flex_col()
        .rounded(px(12.))
        .bg(t.panel)
        .border_1()
        .border_color(t.line)
}

pub fn title(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(TITLE)
        .line_height(px(31.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}

pub fn heading(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(HEADING)
        .line_height(px(23.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}

pub fn strong(text: impl Into<SharedString>) -> Div {
    div().font_weight(FontWeight::MEDIUM).child(text.into())
}

pub fn dim(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_color(cx.theme().dim)
        .text_size(SMALL)
        .line_height(px(19.))
        .child(text.into())
}

/// Digits that keep their place.
pub fn figures(text: impl Into<SharedString>) -> Div {
    div().font_features(tabular()).child(text.into())
}

/// A large value with a small unit.
pub fn value(
    text: impl Into<SharedString>,
    unit: impl Into<SharedString>,
    size: f32,
    cx: &App,
) -> Div {
    div()
        .flex()
        .items_baseline()
        .gap(px(size * 0.2))
        .child(
            figures(text)
                .text_size(px(size))
                .line_height(px(size * 1.12))
                .font_weight(FontWeight::SEMIBOLD),
        )
        .child(
            div()
                .text_size(px((size * 0.52).max(13.5)))
                .text_color(cx.theme().dim)
                .child(unit.into()),
        )
}

/// The head of a screen: what it says, and what to do, on one line.
pub fn screen_head(
    name: impl Into<SharedString>,
    note: impl Into<SharedString>,
    actions: Vec<AnyElement>,
    cx: &App,
) -> Div {
    let note = note.into();
    div()
        .flex()
        .items_start()
        .justify_between()
        .gap(px(24.))
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .gap(px(4.))
                .child(title(name).id("heading").role(Role::Heading))
                .when(!note.is_empty(), |d| {
                    d.child(
                        div()
                            .text_color(cx.theme().dim)
                            .line_height(px(21.))
                            .max_w(px(620.))
                            .child(note),
                    )
                }),
        )
        .child(div().flex().flex_none().gap(px(8.)).children(actions))
}

/// Choices side by side, with a piece that slides under the chosen one.
pub fn segmented<
    T: Copy + PartialEq + 'static,
    F: Fn(T, &mut Window, &mut App) + Clone + 'static,
>(
    id: &'static str,
    name: &'static str,
    width: f32,
    choices: &[(T, &'static str)],
    chosen: T,
    cx: &App,
    handler: F,
) -> impl IntoElement + use<T, F> {
    let t = cx.theme();
    let at = choices.iter().position(|(v, _)| *v == chosen).unwrap_or(0);
    let step = (width - 6.0) / choices.len() as f32;
    let place = px(3.0 + step * at as f32);
    let count = choices.len();
    div()
        .id(id)
        .role(Role::RadioGroup)
        .aria_label(name)
        .relative()
        .flex()
        .flex_none()
        .w(px(width))
        .h(px(36.))
        .p(px(3.))
        .rounded(px(9.))
        .bg(t.sunken)
        .child(
            div()
                .absolute()
                .top(px(3.))
                .h(px(30.))
                .w(px(step))
                .rounded(px(6.5))
                .bg(if t.dark { t.hover } else { t.panel })
                .when(!t.dark, |d| {
                    d.shadow(vec![BoxShadow {
                        color: gpui::black().opacity(0.12),
                        offset: point(px(0.), px(1.)),
                        blur_radius: px(2.),
                        spread_radius: px(0.),
                        inset: false,
                    }])
                })
                .with_spring(
                    (id, count),
                    SpringAnimation::new(snappy()).to(place).with_epsilon(0.2),
                    |d, left| d.left(left),
                ),
        )
        .children(choices.iter().enumerate().map(|(i, &(value, label))| {
            let handler = handler.clone();
            div()
                .id((id, i))
                .role(Role::RadioButton)
                .aria_label(label)
                .aria_toggled(if i == at {
                    Toggled::True
                } else {
                    Toggled::False
                })
                .tab_index(0)
                .relative()
                .w(px(step))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.5))
                .text_size(px(14.))
                .font_weight(FontWeight::MEDIUM)
                .whitespace_nowrap()
                .text_color(if i == at { t.text } else { t.dim })
                .cursor_pointer()
                .hover(move |s| s.text_color(t.text))
                .focus_visible(focus_ring(&t, t.panel))
                .child(label)
                .on_click(move |_, window, cx| handler(value, window, cx))
        }))
}

pub fn toggle(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    on: bool,
    busy: bool,
    cx: &App,
    handler: impl Fn(bool, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let t = cx.theme();
    div()
        .id(id)
        .role(Role::Switch)
        .aria_label(name)
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .tab_index(0)
        .flex_none()
        .w(px(42.))
        .h(px(24.))
        .rounded_full()
        .bg(if on { t.accent } else { t.hover })
        .when(busy, |d| d.opacity(0.5))
        .when(!busy, |d| d.cursor_pointer())
        .focus_visible(focus_ring(&t, t.panel))
        .child(
            div()
                .mt(px(3.))
                .size(px(18.))
                .rounded_full()
                .bg(if on {
                    t.on_accent
                } else {
                    t.text.opacity(0.75)
                })
                .with_spring(
                    "thumb",
                    SpringAnimation::new(snappy())
                        .to(px(if on { 21. } else { 3. }))
                        .with_epsilon(0.1),
                    |d, left| d.ml(left),
                ),
        )
        .on_click(move |_, window, cx| {
            if !busy {
                handler(!on, window, cx);
            }
        })
}

/// A row of a settings-like list: words on the left, controls on the right.
pub fn row(
    name: impl IntoElement,
    note: impl Into<SharedString>,
    control: impl IntoElement,
    first: bool,
    cx: &App,
) -> Div {
    let t = cx.theme();
    let note = note.into();
    div()
        .flex()
        .items_center()
        .gap(px(20.))
        .min_h(px(64.))
        .px(px(18.))
        .py(px(11.))
        .when(!first, |d| d.border_t_1().border_color(t.line))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(name)
                .when(!note.is_empty(), |d| d.child(dim(note, cx))),
        )
        .child(control)
}

/// Nothing to show, and what to do about it.
pub fn empty(
    icon_name: &'static str,
    name: impl Into<SharedString>,
    note: impl Into<SharedString>,
    action: Option<AnyElement>,
    cx: &App,
) -> Div {
    let t = cx.theme();
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .p(px(40.))
        .child(icon(icon_name, 28.0, t.dim))
        .child(heading(name).mt(px(8.)).text_center())
        .child(
            div()
                .max_w(px(440.))
                .text_center()
                .text_color(t.dim)
                .line_height(px(21.))
                .child(note.into()),
        )
        .children(action.map(|a| div().mt(px(14.)).child(a)))
}

/// A line that names a problem and offers the way out.
pub fn problem(text: impl Into<SharedString>, action: Option<AnyElement>, cx: &App) -> Div {
    let t = cx.theme();
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .px(px(16.))
        .py(px(11.))
        .rounded(px(10.))
        .bg(t.bad.opacity(0.1))
        .child(icon("warn", 18.0, t.bad))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .line_height(px(21.))
                .child(text.into()),
        )
        .children(action)
}

/// A thin line that fills.
pub fn progress(id: &'static str, share: f32, cx: &App) -> Div {
    let t = cx.theme();
    div()
        .h(px(3.))
        .w_full()
        .rounded_full()
        .overflow_hidden()
        .bg(t.sunken)
        .child(
            div()
                .h_full()
                .w_full()
                .rounded_full()
                .bg(t.accent)
                .with_spring(
                    id,
                    SpringAnimation::new(SpringConfig::new(160.0, 26.0, 1.0))
                        .to(gpui::AnimationPhase(share))
                        .with_epsilon(0.002),
                    |d, share| d.w(gpui::relative(share.0.clamp(0.0, 1.0))),
                ),
        )
}
