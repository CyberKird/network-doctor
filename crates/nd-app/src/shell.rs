//! The window around the screens: title bar, navigation, messages and questions.

use crate::{
    app,
    bench::Bench,
    model::{Confirm, Model, ModelEvent, Screen, Tone, UpdateState},
    scene::{
        governor::Tier,
        map::{Health, LinkKind},
        stage::{Flow, Line, Stage},
    },
    screens::{MARGIN, Page, SIDE},
    text::{ActiveLang as _, Lang},
    theme::{ActiveTheme as _, BODY, FONT},
    ui::{self, Kind, button, focus_ring, icon, snappy},
};
use gpui::{
    AnimationExt as _, App, BoxShadow, Context, Entity, FocusHandle, FontWeight, IntoElement,
    KeyBinding, MouseButton, Render, Role, SpringAnimation, StyleRefinement, Subscription, Window,
    WindowControlArea, actions, deferred, div, point, prelude::*, px,
};
use nd_core::{AdapterKind, Severity, SpeedPhase, Verdict};
use std::time::Duration;

/// Height of the title bar.
pub const BAR: f32 = 44.0;
const ITEM: f32 = 38.0;

actions!(
    shell,
    [
        NextFocus,
        PreviousFocus,
        Refresh,
        Dismiss,
        NextScreen,
        PreviousScreen
    ]
);

#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = shell, no_json)]
struct GoTo(usize);

pub fn keys() -> Vec<KeyBinding> {
    let mut keys = vec![
        KeyBinding::new("tab", NextFocus, None),
        KeyBinding::new("shift-tab", PreviousFocus, None),
        KeyBinding::new("f5", Refresh, None),
        KeyBinding::new("escape", Dismiss, None),
        KeyBinding::new("ctrl-tab", NextScreen, None),
        KeyBinding::new("ctrl-shift-tab", PreviousScreen, None),
    ];
    let numbers = if cfg!(target_os = "macos") {
        [
            "cmd-1", "cmd-2", "cmd-3", "cmd-4", "cmd-5", "cmd-6", "cmd-7", "cmd-8", "cmd-9",
        ]
    } else {
        [
            "ctrl-1", "ctrl-2", "ctrl-3", "ctrl-4", "ctrl-5", "ctrl-6", "ctrl-7", "ctrl-8",
            "ctrl-9",
        ]
    };
    keys.extend(
        numbers
            .into_iter()
            .enumerate()
            .map(|(i, key)| KeyBinding::new(key, GoTo(i), None)),
    );
    keys
}

pub struct Shell {
    pub model: Entity<Model>,
    pub page: Entity<Page>,
    pub stage: Entity<Stage>,
    nav: Entity<Navigation>,
    focus: FocusHandle,
    yes: FocusHandle,
    no: FocusHandle,
    asking: bool,
    /// Where the focus goes back to after a question.
    before: Option<FocusHandle>,
    pub bench: Option<Bench>,
    _watch: Vec<Subscription>,
}

impl Shell {
    pub fn new(model: Entity<Model>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let view = model.read(cx).view;
        let stage = cx.new(|cx| Stage::new(view.graphics, view.tier, window, cx));
        let page = cx.new(|cx| Page::new(model.clone(), stage.clone(), cx));
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let watch = vec![
            cx.observe_in(&model, window, Self::model_changed),
            cx.subscribe_in(&model, window, Self::on_model),
            cx.observe_window_activation(window, |this, window, cx| {
                this.update_stage(window, cx);
                if window.is_window_active() {
                    app::follow_system(cx);
                    this.model.update(cx, |m, cx| m.check_if_older(30_000, cx));
                }
                cx.notify();
            }),
            cx.observe_window_visibility(window, |this, _, window, cx| {
                this.update_stage(window, cx)
            }),
            cx.observe_window_appearance(window, |_, _, cx| app::apply_look(cx)),
            cx.observe_window_bounds(window, |_, window, cx| app::remember_window(window, cx)),
            cx.observe_global_in::<crate::theme::Theme>(window, |this, window, cx| {
                this.stage.update(cx, |s, cx| s.refresh(window, cx));
                this.page.update(cx, |_, cx| cx.notify());
                this.nav.update(cx, |_, cx| cx.notify());
                cx.notify();
            }),
        ];
        let mut this = Self {
            nav: cx.new(|cx| Navigation::new(model.clone(), cx)),
            model,
            page,
            stage,
            focus,
            yes: cx.focus_handle(),
            no: cx.focus_handle(),
            asking: false,
            before: None,
            bench: None,
            _watch: watch,
        };
        this.update_line(window, cx);
        this.update_stage(window, cx);
        this
    }

    fn model_changed(&mut self, model: Entity<Model>, window: &mut Window, cx: &mut Context<Self>) {
        let asks = model.read(cx).confirm.is_some();
        if asks && !self.asking {
            self.before = window.focused(cx);
            let safe = if model.read(cx).confirm.as_ref().is_some_and(|c| c.danger) {
                &self.no
            } else {
                &self.yes
            };
            window.focus(&safe.clone(), cx);
        } else if !asks && self.asking {
            let back = self.before.take().unwrap_or(self.focus.clone());
            window.focus(&back, cx);
        }
        self.asking = asks;
        self.update_line(window, cx);
        cx.notify();
    }

    fn on_model(
        &mut self,
        _: &Entity<Model>,
        event: &ModelEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ModelEvent::Checked(quick) => {
                self.update_line(window, cx);
                let ms = quick
                    .internet_ms
                    .or(quick.router_ms.filter(|_| quick.online));
                self.stage.update(cx, |s, cx| s.probe(ms, window, cx));
            }
            ModelEvent::Screen => {
                self.update_stage(window, cx);
                window.focus(&self.focus.clone(), cx);
            }
            ModelEvent::Speed => {
                let speed = &self.model.read(cx).speed;
                let flow = speed
                    .now
                    .filter(|s| speed.running && s.phase != SpeedPhase::Latency);
                let flow = flow.map(|s| Flow {
                    mbps: s.mbps,
                    down: s.phase == SpeedPhase::Download,
                });
                self.stage.update(cx, |s, cx| s.set_flow(flow, window, cx));
            }
            ModelEvent::Look => {
                app::apply_look(cx);
                self.update_line(window, cx);
            }
            ModelEvent::Alert { .. } => {}
        }
    }

    /// Animates only what can be seen: the map on the screens that have it, while this is the
    /// window in use. A running speed test keeps moving next to another window.
    fn update_stage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        let screen = model.screen;
        let shown = matches!(screen, Screen::Home | Screen::Repair | Screen::Speed);
        let used = window.is_window_active() || model.speed.running || self.bench.is_some();
        let seen = window.is_visible() && shown;
        let saving = cx.power_mode() == gpui::PowerMode::LowPower;
        self.stage.update(cx, |s, cx| {
            s.set_saving_power(saving, cx);
            s.set_visible(seen && used, window, cx);
        });
        if !shown {
            self.stage.read(cx).release();
        }
        if screen != Screen::Wifi {
            self.page.read(cx).spectrum.read(cx).release();
        }
        let tier = self.stage.read(cx).tier();
        if tier != Tier::Flat && self.model.read(cx).view.tier != Some(tier) {
            self.model
                .update(cx, |m, cx| m.change_view(|v| v.tier = Some(tier), cx));
        }
    }

    fn update_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let line = line(self.model.read(cx));
        self.stage.update(cx, |s, cx| s.set_line(line, window, cx));
    }

    fn move_focus(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.asking {
            // Only the two answers can be reached while a question is open.
            let next = if self.yes.is_focused(window) {
                &self.no
            } else {
                &self.yes
            };
            window.focus(&next.clone(), cx);
        } else if back {
            window.focus_prev(cx);
        } else {
            window.focus_next(cx);
        }
    }

    fn step_screen(&mut self, by: usize, cx: &mut Context<Self>) {
        if !self.asking {
            self.model.update(cx, |m, cx| {
                let at = Screen::ALL.iter().position(|s| *s == m.screen).unwrap_or(0);
                m.go(Screen::ALL[(at + by) % Screen::ALL.len()], cx);
            });
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.model.update(cx, |m, cx| match m.screen {
            Screen::Diagnostics => m.diagnose(cx),
            Screen::Repair => m.plan_repair(cx),
            Screen::Wifi => m.load_wifi(true, cx),
            Screen::Adapters => m.load_adapters(cx),
            Screen::History => m.engine.check_monitor_now(),
            _ => m.check(cx),
        });
    }

    fn title_bar(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        let lang = cx.lang();
        let control =
            |id: &'static str, name: &'static str, icon_name: &'static str, area, close: bool| {
                div()
                    .id(id)
                    .role(Role::Button)
                    .aria_label(name)
                    .window_control_area(area)
                    // Or Windows gets the answer of the drag area below, and the click moves nothing.
                    .occlude()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(46.))
                    .h(px(32.))
                    .hover(move |s| {
                        if close {
                            s.bg(gpui::rgb(0xc42b1c))
                        } else {
                            s.bg(t.text.opacity(0.08))
                        }
                    })
                    .child(icon(icon_name, 18.0, t.text))
            };
        let maximized = window.is_maximized();
        div()
            .id("title-bar")
            .window_control_area(WindowControlArea::Drag)
            .flex()
            .flex_none()
            .items_start()
            .justify_end()
            .h(px(BAR))
            .w_full()
            .when(cfg!(windows), |d| {
                d.child(control(
                    "min",
                    lang.pick("Minimize", "Minimizează"),
                    "win-min",
                    WindowControlArea::Min,
                    false,
                ))
                .child(control(
                    "max",
                    lang.pick("Maximize", "Maximizează"),
                    if maximized { "win-restore" } else { "win-max" },
                    WindowControlArea::Max,
                    false,
                ))
                .child(control(
                    "close",
                    lang.pick("Close", "Închide"),
                    "cross",
                    WindowControlArea::Close,
                    true,
                ))
            })
    }

    fn toasts(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        let lang = cx.lang();
        let model = self.model.clone();
        // At home the main buttons are at the bottom, and a message must not cover them.
        let bottom = if model.read(cx).screen == Screen::Home {
            122.
        } else {
            20.
        };
        div()
            .absolute()
            .right(px(MARGIN))
            .bottom(px(bottom))
            .flex()
            .flex_col()
            .items_end()
            .gap(px(8.))
            .children(self.model.read(cx).toasts.iter().map(|toast| {
                let (mark, color) = match toast.tone {
                    Tone::Good => ("check", t.good),
                    Tone::Bad => ("warn", t.bad),
                };
                let (id, model) = (toast.id, model.clone());
                let back = if t.dark { t.raised } else { t.panel };
                div()
                    .id(("toast", id as usize))
                    .role(Role::Status)
                    .occlude()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .max_w(px(430.))
                    .pl(px(14.))
                    .pr(px(8.))
                    .py(px(9.))
                    .rounded(px(10.))
                    .bg(back)
                    .border_1()
                    .border_color(t.line)
                    .shadow(shadow(18.0, 0.22))
                    .line_height(px(20.))
                    .child(icon(mark, 18.0, color))
                    .child(div().flex_1().child(toast.text.clone()))
                    .child(
                        div()
                            .id(("close-toast", id as usize))
                            .role(Role::Button)
                            .aria_label(lang.pick("Close", "Închide"))
                            .tab_index(0)
                            .p(px(5.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(move |s| s.bg(t.hover))
                            .focus_visible(focus_ring(&t, back))
                            .child(icon("cross", 15.0, t.dim))
                            .on_click(move |_, _, cx| {
                                model.update(cx, |m, cx| m.close_toast(id, cx))
                            }),
                    )
                    .with_animation(("toast-in", id as usize), ease(200), |d, x| {
                        d.opacity(x).mb(px(-10.0 * (1.0 - x)))
                    })
            }))
    }

    fn question(&self, confirm: &Confirm, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        let lang = cx.lang();
        let (yes, no, outside) = (self.model.clone(), self.model.clone(), self.model.clone());
        let blurred = cfg!(windows) && self.stage.read(cx).tier() == Tier::High;
        let back = if t.dark { t.panel } else { t.bg };
        let answer = |model: Entity<Model>, answer: bool| {
            move |window: &mut Window, cx: &mut App| {
                model.update(cx, |m, cx| m.answer_confirm(answer, window, cx));
            }
        };
        let (agree, refuse, leave) = (answer(yes, true), answer(no, false), answer(outside, false));
        let dialog = div()
            .id("question")
            .role(Role::AlertDialog)
            .aria_label(confirm.title.clone())
            .aria_description(confirm.body.clone())
            .occlude()
            .w(px(460.))
            .p(px(24.))
            .rounded(px(14.))
            .bg(back)
            .border_1()
            .border_color(t.line)
            .shadow(shadow(44.0, 0.34))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .text_size(px(20.))
                    .line_height(px(27.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(confirm.title.clone()),
            )
            .child(
                div()
                    .line_height(px(22.))
                    .text_color(t.dim)
                    .child(confirm.body.clone()),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .mt(px(10.))
                    .child(
                        button("no", lang.pick("Cancel", "Renunță"))
                            .on_click(cx, move |_, window, cx| refuse(window, cx))
                            .track_focus(&self.no),
                    )
                    .child(
                        button("yes", confirm.action.clone())
                            .kind(if confirm.danger {
                                Kind::Danger
                            } else {
                                Kind::Primary
                            })
                            .on_click(cx, move |_, window, cx| agree(window, cx))
                            .track_focus(&self.yes),
                    ),
            )
            .with_animation("question-in", ease(170), |d, x| {
                d.opacity(x).mt(px(14.0 * (1.0 - x)))
            });
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, move |_, window, cx| leave(window, cx))
            .when(blurred, |d| {
                #[cfg(windows)]
                let d = d.child(
                    gpui::surface(gpui::SurfaceSource::Backdrop {
                        radius: px(9.),
                        corner: px(0.),
                    })
                    .absolute()
                    .inset_0(),
                );
                d
            })
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .bg(gpui::black().opacity(if t.dark { 0.42 } else { 0.24 })),
            )
            .child(dialog)
    }
}

pub fn ease(ms: u64) -> gpui::Animation {
    gpui::Animation::new(Duration::from_millis(ms)).with_easing(|x| 1.0 - (1.0 - x).powi(3))
}

fn shadow(blur: f32, strength: f32) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: gpui::black().opacity(strength),
        offset: point(px(0.), px(blur * 0.3)),
        blur_radius: px(blur),
        spread_radius: px(0.),
        inset: false,
    }]
}

/// Turns what is known about the connection into what the map shows.
fn line(model: &Model) -> Line {
    let first_link = match model.active_adapter().map(|a| a.kind) {
        Some(AdapterKind::Wifi) => LinkKind::Wireless,
        _ => LinkKind::Cable,
    };
    let verdict = if model.screen == Screen::Repair && !model.repairing.plan.busy {
        model.repairing.plan.value.as_ref().map(|p| p.verdict)
    } else {
        model.quick.value.map(|q| q.verdict)
    };
    use Health::{Bad, Good, Poor, Unknown};
    let (health, broken) = match verdict {
        None => ([Unknown; 4], None),
        Some(Verdict::Good | Verdict::PingBlocked) => ([Good; 4], None),
        Some(Verdict::NoNetwork) => ([Good, Unknown, Unknown, Unknown], Some(0)),
        Some(Verdict::RouterSilent) => ([Good, Bad, Unknown, Unknown], Some(0)),
        Some(Verdict::NoInternet) => ([Good, Good, Bad, Unknown], Some(1)),
        Some(Verdict::LoginPage) => ([Good, Poor, Unknown, Unknown], Some(1)),
        Some(Verdict::DnsDown) => ([Good, Good, Good, Bad], None),
        Some(Verdict::UnstableToRouter) => ([Good, Poor, Good, Good], None),
        Some(Verdict::UnstableBeyondRouter | Verdict::HighLatency) => {
            ([Good, Good, Poor, Poor], None)
        }
    };
    Line {
        health,
        broken,
        first_link,
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        let full = || StyleRefinement::default().size_full();
        let confirm = self.model.read(cx).confirm.clone();
        let screen = self.model.read(cx).screen;
        div()
            .id("shell")
            .key_context("Shell")
            .track_focus(&self.focus)
            .on_action(
                cx.listener(|this, _: &NextFocus, window, cx| this.move_focus(false, window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &PreviousFocus, window, cx| {
                    this.move_focus(true, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &Refresh, _, cx| this.refresh(cx)))
            .on_action(cx.listener(|this, _: &NextScreen, _, cx| this.step_screen(1, cx)))
            .on_action(cx.listener(|this, _: &PreviousScreen, _, cx| {
                this.step_screen(Screen::ALL.len() - 1, cx);
            }))
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| {
                this.model
                    .update(cx, |m, cx| m.answer_confirm(false, window, cx));
            }))
            .on_action(cx.listener(|this, go: &GoTo, _, cx| {
                if !this.asking {
                    this.model.update(cx, |m, cx| m.go(Screen::ALL[go.0], cx));
                }
            }))
            .relative()
            .size_full()
            .flex()
            .bg(t.bg)
            .text_color(t.text)
            .font_family(FONT)
            .text_size(BODY)
            .line_height(px(22.))
            .child(
                div()
                    .w(px(SIDE))
                    .h_full()
                    .flex_none()
                    .child(self.nav.clone().cached(full())),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(self.title_bar(window, cx))
                    .child(
                        div().flex_1().min_h_0().w_full().child(
                            div()
                                .size_full()
                                .child(self.page.clone().cached(full()))
                                .with_animation(("screen", screen as usize), ease(160), |d, x| {
                                    d.opacity(0.35 + 0.65 * x).pt(px(7.0 * (1.0 - x)))
                                }),
                        ),
                    ),
            )
            .child(deferred(self.toasts(cx)))
            .children(confirm.map(|confirm| deferred(self.question(&confirm, cx)).with_priority(1)))
    }
}

/// The list of screens and the state of the connection.
struct Navigation {
    model: Entity<Model>,
    _watch: Subscription,
    seen: (Screen, Option<Verdict>, bool, bool),
}

impl Navigation {
    fn new(model: Entity<Model>, cx: &mut Context<Self>) -> Self {
        let watch = cx.observe(&model, |this, model, cx| {
            // Most changes do not concern the navigation, so it is not drawn again for them.
            let seen = Self::look(model.read(cx));
            if this.seen != seen {
                this.seen = seen;
                cx.notify();
            }
        });
        Self {
            seen: Self::look(model.read(cx)),
            model,
            _watch: watch,
        }
    }

    fn look(model: &Model) -> (Screen, Option<Verdict>, bool, bool) {
        let update = matches!(
            model.update,
            UpdateState::Available(_) | UpdateState::Ready(..)
        );
        (
            model.screen,
            model.quick.value.map(|q| q.verdict),
            update,
            model.speed.running,
        )
    }
}

pub fn screen_name(screen: Screen, lang: Lang) -> (&'static str, &'static str) {
    match screen {
        Screen::Home => ("home", lang.pick("Home", "Acasă")),
        Screen::Diagnostics => ("diagnostics", lang.pick("Diagnostics", "Diagnostic")),
        Screen::Repair => ("repair", lang.pick("Fix my internet", "Repară-mi netul")),
        Screen::Speed => ("speed", lang.pick("Speed", "Viteză")),
        Screen::Wifi => ("wifi", "Wi-Fi"),
        Screen::History => ("history", lang.pick("History", "Istoric")),
        Screen::Tools => ("tools", lang.pick("Tools", "Unelte")),
        Screen::Adapters => ("adapters", lang.pick("Adapters", "Adaptoare")),
        Screen::Settings => ("settings", lang.pick("Settings", "Setări")),
    }
}

impl Render for Navigation {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (t, lang) = (cx.theme(), cx.lang());
        let (chosen, verdict, update, testing) = self.seen;
        let at = Screen::ALL.iter().position(|s| *s == chosen).unwrap_or(0);
        let (color, state) = match verdict.map(Verdict::severity) {
            None | Some(Severity::Neutral) => (t.dim, lang.pick("Checking", "Se verifică")),
            Some(Severity::Good) => (t.good, lang.pick("Connected", "Conectat")),
            Some(Severity::Warning) => (
                t.warn,
                lang.pick("Connected, with trouble", "Conectat, cu probleme"),
            ),
            Some(Severity::Error) if verdict == Some(Verdict::DnsDown) => {
                (t.bad, lang.pick("DNS fails", "DNS-ul nu merge"))
            }
            Some(Severity::Error) => (t.bad, lang.pick("No internet", "Fără internet")),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.side)
            .text_color(t.text)
            .child(
                div()
                    .id("brand")
                    .window_control_area(WindowControlArea::Drag)
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .h(px(62.))
                    .px(px(20.))
                    .child(icon("mark", 20.0, t.good))
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(FontWeight::BOLD)
                            .child("Network Doctor"),
                    ),
            )
            .child(
                div()
                    .id("screens")
                    .role(Role::Navigation)
                    .relative()
                    .flex()
                    .flex_col()
                    .px(px(10.))
                    .child(
                        div()
                            .absolute()
                            .left(px(10.))
                            .right(px(10.))
                            .h(px(ITEM))
                            .rounded(px(8.))
                            .bg(if t.dark { t.raised } else { t.hover })
                            .with_spring(
                                "chosen",
                                SpringAnimation::new(snappy())
                                    .to(px(ITEM * at as f32))
                                    .with_epsilon(0.2),
                                |d, top| d.top(top),
                            ),
                    )
                    .children(Screen::ALL.iter().enumerate().map(|(i, &screen)| {
                        let (icon_name, name) = screen_name(screen, lang);
                        let here = i == at;
                        let model = self.model.clone();
                        div()
                            .id(("screen", i))
                            .role(Role::Tab)
                            .aria_label(name)
                            .aria_selected(here)
                            .aria_keyshortcuts(format!("Control+{}", i + 1))
                            .tab_index(0)
                            .relative()
                            .flex()
                            .items_center()
                            .gap(px(11.))
                            .h(px(ITEM))
                            .px(px(11.))
                            .rounded(px(8.))
                            .cursor_pointer()
                            .font_weight(if here {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .when(!here, |d| d.hover(move |s| s.bg(t.text.opacity(0.05))))
                            .focus_visible(focus_ring(&t, t.side))
                            .child(icon(icon_name, 19.0, if here { t.text } else { t.dim }))
                            .child(name)
                            .when(screen == Screen::Speed && testing, |d| {
                                d.child(div().ml_auto().size(px(7.)).rounded_full().bg(t.accent))
                            })
                            .when(screen == Screen::Settings && update, |d| {
                                d.child(div().ml_auto().size(px(7.)).rounded_full().bg(t.accent))
                            })
                            .on_click(move |_, _, cx| model.update(cx, |m, cx| m.go(screen, cx)))
                    })),
            )
            .child(div().flex_1())
            .child(
                div()
                    .id("state")
                    .role(Role::Status)
                    .aria_label(state)
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .px(px(20.))
                    .h(px(54.))
                    .child(div().size(px(8.)).flex_none().rounded_full().bg(color))
                    .child(ui::dim(state, cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_screen_has_a_name_in_both_languages() {
        for screen in Screen::ALL {
            for lang in [Lang::En, Lang::Ro] {
                assert!(!screen_name(screen, lang).1.is_empty());
            }
        }
    }
}
