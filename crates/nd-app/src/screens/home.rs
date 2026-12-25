use super::{MARGIN, Page, room};
use crate::{
    model::Screen,
    text::{self, ActiveLang as _, Lang},
    theme::ActiveTheme as _,
    ui::{self, button, dim, figures, focus_ring, icon},
};
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, FontWeight, IntoElement, Role, SharedString,
    Stateful, Window, div, prelude::*, px,
};
use nd_core::{AdapterKind, Severity, Verdict, now};

const WIDEST: f32 = 1500.0;

impl Page {
    pub(super) fn home(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (t, lang) = (cx.theme(), cx.lang());
        let (wide, high) = room(window);
        let wide = wide.min(WIDEST);
        let model = self.model.read(cx);
        let quick = model.quick.value;
        let verdict = quick.map(|q| q.verdict);
        let severity = verdict.map_or(Severity::Neutral, Verdict::severity);
        let broken = matches!(severity, Severity::Error | Severity::Warning);

        let (title, advice) = match (verdict, model.quick.error) {
            (_, Some(_)) => (
                lang.pick("The check did not finish", "Verificarea nu s-a terminat"),
                lang.pick(
                    "Try again. Details are in the log.",
                    "Încearcă din nou. Detaliile sunt în jurnal.",
                ),
            ),
            (Some(verdict), None) => text::verdict(verdict, lang),
            (None, None) => (
                lang.pick("Checking the connection", "Se verifică conexiunea"),
                "",
            ),
        };
        let checked = quick.map(|q| {
            format!(
                "{} {}",
                lang.pick("Checked at", "Verificat la"),
                text::moment(q.at, now(), lang)
            )
        });
        let head = div()
            .flex()
            .flex_none()
            .items_start()
            .justify_between()
            .gap(px(24.))
            .min_h(px(78.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .gap(px(5.))
                    .child(ui::title(title))
                    .when(!advice.is_empty(), |d| {
                        d.child(
                            div()
                                .max_w(px(600.))
                                .line_height(px(21.))
                                .text_color(t.dim)
                                .child(advice),
                        )
                    })
                    .when(advice.is_empty(), |d| {
                        d.children(checked.map(|text| dim(text, cx)))
                    }),
            )
            .child(
                button("check", lang.pick("Check again", "Verifică din nou"))
                    .icon("refresh")
                    .busy(model.quick.busy)
                    .on_click(cx, self.act(|m, cx| m.check(cx))),
            );

        // Not taller than the things on it need, so their names stay close.
        let stage_high = (high - 336.0).min(wide * 0.36).clamp(190.0, 560.0);
        let places = self.stage.read(cx).label_places(wide, stage_high);
        let width = wide * 0.235;
        let names = div()
            .relative()
            .flex_none()
            .mx(px(-MARGIN))
            .h(px(50.))
            .children(self.names(lang, cx).into_iter().zip(places).map(
                |((name, note, bad), place)| {
                    div()
                        .absolute()
                        .left(px(wide * place - width / 2.0))
                        .w(px(width))
                        .flex()
                        .flex_col()
                        .items_center()
                        .child(ui::strong(name))
                        .child(
                            figures(note)
                                .text_color(if bad { t.bad } else { t.dim })
                                .text_size(px(14.))
                                .truncate(),
                        )
                },
            ));

        let gateway = quick.and_then(|q| q.gateway);
        let note: SharedString = match (gateway, model.password, lang) {
            (Some(gateway), Some(true), Lang::En) => {
                format!("Opens {gateway} and copies the password").into()
            }
            (Some(gateway), Some(true), Lang::Ro) => {
                format!("Deschide {gateway} și copiază parola").into()
            }
            (Some(gateway), _, Lang::En) => {
                format!("Opens {gateway}. No password saved yet").into()
            }
            (Some(gateway), _, Lang::Ro) => {
                format!("Deschide {gateway}. Nicio parolă salvată").into()
            }
            (None, ..) if model.quick.busy => lang
                .pick("Looking for the router", "Se caută routerul")
                .into(),
            (None, ..) => lang
                .pick("No router on this network", "Niciun router în rețea")
                .into(),
        };
        let speed: SharedString = if model.speed.running {
            lang.pick("Running now", "Rulează acum").into()
        } else if let Some(r) = model.speed.result.value {
            format!(
                "{} {}",
                lang.pick("Last:", "Ultima:"),
                text::speed_text(r.download_mbps, lang)
            )
            .into()
        } else {
            lang.pick(
                "Download, upload, response",
                "Descărcare, încărcare, răspuns",
            )
            .into()
        };
        let actions = div()
            .flex()
            .flex_none()
            .gap(px(12.))
            .child(
                tile(
                    "router",
                    "router",
                    lang.pick("Restart the router", "Repornește routerul"),
                    note,
                    true,
                    cx,
                    self.act(|m, cx| m.open_router(cx)),
                )
                .flex_grow(1.3),
            )
            .child(tile(
                "repair",
                "repair",
                lang.pick("Fix my internet", "Repară-mi netul"),
                if broken {
                    lang.pick("Finds the broken link", "Găsește veriga ruptă")
                        .into()
                } else {
                    lang.pick("Checks every link", "Verifică fiecare verigă")
                        .into()
                },
                false,
                cx,
                self.act(|m, cx| m.go(Screen::Repair, cx)),
            ))
            .child(tile(
                "speed",
                "speed",
                lang.pick("Test the speed", "Testează viteza"),
                speed,
                false,
                cx,
                self.act(|m, cx| {
                    m.go(Screen::Speed, cx);
                    if !m.speed.running {
                        m.toggle_speed(cx);
                    }
                }),
            ));

        div()
            .size_full()
            .max_w(px(WIDEST))
            .mx_auto()
            .px(px(MARGIN))
            .pt(px(8.))
            .pb(px(28.))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(head)
            .child(div().flex_1())
            .child(self.map(stage_high))
            .child(names)
            .child(div().flex_1())
            .child(actions)
            .into_any_element()
    }

    /// Name and measurement below each thing on the map, and whether the trouble is there.
    fn names(&self, lang: Lang, cx: &App) -> [(&'static str, SharedString, bool); 4] {
        let model = self.model.read(cx);
        let quick = model.quick.value;
        let silent = lang.pick("no answer", "nu răspunde");
        let ms = |value: Option<f32>| value.map(|v| format!("{} ms", text::ms(v, lang)));
        let computer = match model.active_adapter().map(|a| a.kind) {
            Some(AdapterKind::Wifi) => lang.pick("on Wi-Fi", "pe Wi-Fi"),
            Some(AdapterKind::Ethernet) => lang.pick("by cable", "prin cablu"),
            None if model.adapters.value.is_none() => "",
            None => lang.pick("not connected", "neconectat"),
        };
        let router = match quick {
            None => String::new(),
            Some(q) => match (q.gateway, ms(q.router_ms)) {
                (Some(_), Some(ms)) => ms,
                (Some(_), None) if q.online => lang.pick("ignores ping", "ignoră pingul").into(),
                (Some(_), None) => silent.into(),
                (None, _) => lang.pick("not found", "negăsit").into(),
            },
        };
        // The monitor knows the first hops of the provider; the quick check does not.
        let hop = model
            .monitor
            .sample
            .as_ref()
            .and_then(|s| s.hops.iter().find(|h| h.number > 1)?.ms);
        let provider = match quick {
            None => String::new(),
            Some(q) if q.online => {
                ms(hop).unwrap_or_else(|| lang.pick("the line works", "linia merge").into())
            }
            Some(_) => lang.pick("not reached", "nu se ajunge la el").into(),
        };
        let internet = match quick {
            None => String::new(),
            Some(q) if q.verdict == Verdict::DnsDown => {
                lang.pick("DNS fails", "DNS-ul nu merge").into()
            }
            Some(q) => match ms(q.internet_ms) {
                Some(ms) => ms,
                None if q.online => lang.pick("works", "merge").into(),
                None => silent.into(),
            },
        };
        let trouble = |verdict| quick.is_some_and(|q| q.verdict == verdict);
        [
            (
                lang.pick("This computer", "Calculatorul tău"),
                computer.into(),
                trouble(Verdict::NoNetwork),
            ),
            ("Router", router.into(), trouble(Verdict::RouterSilent)),
            (
                lang.pick("Provider", "Furnizor"),
                provider.into(),
                trouble(Verdict::NoInternet),
            ),
            ("Internet", internet.into(), trouble(Verdict::DnsDown)),
        ]
    }
}

/// A wide button with a second line that says what will happen.
fn tile(
    id: &'static str,
    icon_name: &'static str,
    name: &'static str,
    note: SharedString,
    primary: bool,
    cx: &App,
    handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let t = cx.theme();
    let (back, hover, ink) = if primary {
        (t.accent, t.accent_hover, t.on_accent)
    } else {
        (t.panel, t.raised, t.text)
    };
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(name)
        .aria_description(note.clone())
        .tab_index(0)
        .flex()
        .flex_1()
        .flex_basis(px(0.))
        .min_w_0()
        .items_center()
        .gap(px(12.))
        .h(px(82.))
        .px(px(15.))
        .rounded(px(12.))
        .bg(back)
        .border_1()
        .border_color(if primary { back } else { t.line })
        .text_color(ink)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .active(|s| s.opacity(0.86))
        .focus_visible(focus_ring(&t, t.bg))
        .child(icon(icon_name, 24.0, ink))
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .child(
                    div()
                        .text_size(px(if primary { 17.5 } else { 15.5 }))
                        .line_height(px(23.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .child(name),
                )
                .child(
                    figures(note)
                        .text_size(px(13.5))
                        .line_height(px(19.))
                        .text_color(if primary { ink.opacity(0.86) } else { t.dim })
                        .line_clamp(2),
                ),
        )
        .on_click(handler)
}
