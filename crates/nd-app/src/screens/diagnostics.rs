use super::{NARROW, Page, room};
use crate::{
    report,
    text::{self, ActiveLang as _, Lang},
    theme::{ActiveTheme as _, MONO},
    ui::{self, Kind, button, dim, figures, heading, icon, panel, problem, strong},
};
use gpui::{
    AnyElement, Context, Hsla, IntoElement, SharedString, Window, div, prelude::*, px, relative,
};
use nd_core::{DiagnosisStep, Reading, Target, Verdict, now};

const TARGETS: [Target; 4] = [
    Target::Router,
    Target::Cloudflare,
    Target::Google,
    Target::Website,
];

impl Page {
    pub(super) fn diagnostics(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let lang = cx.lang();
        let narrow = room(window).0 < NARROW;
        let model = self.model.read(cx);
        let run = &model.diagnosing.result;
        let found = run.value.as_ref();
        let (title, advice): (&str, &str) = if run.busy {
            (
                lang.pick("Measuring the connection", "Se măsoară conexiunea"),
                "",
            )
        } else {
            match found {
                Some(d) if d.verdict == Verdict::Good => (
                    lang.pick(
                        "Stable connection, no loss",
                        "Conexiune stabilă, fără pierderi",
                    ),
                    "",
                ),
                Some(d) => text::verdict(d.verdict, lang),
                None => (lang.pick("Diagnostics", "Diagnostic"), ""),
            }
        };
        let head = ui::screen_head(
            title,
            advice,
            vec![
                button(
                    "copy-report",
                    lang.pick("Copy the report", "Copiază raportul"),
                )
                .icon("copy")
                .disabled(found.is_none())
                .on_click(cx, self.act(|m, cx| m.copy_report(cx)))
                .into_any_element(),
                button("run", lang.pick("Run again", "Rulează din nou"))
                    .kind(Kind::Primary)
                    .busy(run.busy)
                    .on_click(cx, self.act(|m, cx| m.diagnose(cx)))
                    .into_any_element(),
            ],
            cx,
        );
        let error = run
            .error
            .filter(|_| !run.busy)
            .map(|e| problem(text::error(e, lang), None, cx));
        let mut parts = vec![head.into_any_element()];
        parts.extend(error.map(IntoElement::into_any_element));
        parts.push(
            div()
                .flex()
                .when(narrow, |d| d.flex_col())
                .when(!narrow, |d| d.items_start())
                .gap(px(16.))
                .child(self.readings(narrow, lang, cx))
                .child(self.dns_panel(narrow, lang, cx))
                .into_any_element(),
        );
        parts.push(self.ip_panel(lang, cx));
        self.scrolling(parts)
    }

    /// While it runs, rows fill as answers come in; before that they keep their place.
    fn readings(&self, narrow: bool, lang: Lang, cx: &Context<Self>) -> AnyElement {
        let t = cx.theme();
        let model = self.model.read(cx);
        let run = &model.diagnosing.result;
        let found = run.value.as_ref().filter(|_| !run.busy);
        let steps = &model.diagnosing.steps;
        let reading = |target: Target| -> Option<Reading> {
            match found {
                Some(d) => d.readings.iter().find(|r| r.target == target).copied(),
                None => steps.iter().find_map(|s| match s {
                    DiagnosisStep::Reading(r) if r.target == target => Some(*r),
                    _ => None,
                }),
            }
        };
        let dns_works = match found {
            Some(d) => Some(d.dns_works),
            None => steps.iter().find_map(|s| match s {
                DiagnosisStep::Dns { works } => Some(*works),
                _ => None,
            }),
        };
        let online = found.is_some_and(|d| d.online);
        let cell = |text: SharedString, color: Hsla, width: f32| {
            figures(text)
                .w(px(width))
                .flex_none()
                .text_right()
                .whitespace_nowrap()
                .text_color(color)
        };
        let line = || {
            div()
                .flex()
                .items_center()
                .h(px(42.))
                .border_t_1()
                .border_color(t.line)
        };
        let row = |target: Target| {
            let r = reading(target);
            let address = r
                .and_then(|r| r.address)
                .filter(|_| target != Target::Website);
            let (ms, color) = match r {
                None => (String::new(), t.dim),
                Some(Reading { ms: Some(ms), .. }) => (
                    format!("{} ms", text::ms(ms, lang)),
                    if ms >= 100.0 { t.warn } else { t.text },
                ),
                // A router that ignores ping is not broken while the internet works.
                Some(_) if online && target == Target::Router => {
                    (lang.pick("ignores ping", "ignoră pingul").into(), t.dim)
                }
                Some(_) => (lang.pick("no answer", "fără răspuns").into(), t.bad),
            };
            let answered = r.filter(|r| r.ms.is_some());
            let loss = answered.map_or_else(String::new, |r| {
                format!("{}%", text::number(r.loss_pct, 0, lang))
            });
            let jitter = answered.map_or_else(String::new, |r| {
                format!("{} ms", text::number(r.jitter_ms, 1, lang))
            });
            let grade = |bad: bool| if bad { t.warn } else { t.text };
            line()
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .items_baseline()
                        .gap(px(8.))
                        .child(strong(text::target(target, lang)).whitespace_nowrap())
                        .children(address.map(|a| {
                            figures(a.to_string())
                                .text_color(t.dim)
                                .text_size(px(13.5))
                                .truncate()
                        })),
                )
                .child(cell(ms.into(), color, 92.))
                .child(cell(
                    loss.into(),
                    grade(answered.is_some_and(|r| r.loss_pct >= 5.0)),
                    64.,
                ))
                .child(cell(
                    jitter.into(),
                    grade(answered.is_some_and(|r| r.jitter_ms >= 30.0)),
                    66.,
                ))
        };
        let when = found.map(|d| {
            let at = text::moment(d.at, now(), lang);
            dim(format!("{} {at}", lang.pick("Run at", "Rulat la")), cx)
        });
        panel(cx)
            .when(!narrow, |d| d.flex_grow(1.45).flex_basis(px(0.)))
            .min_w_0()
            .px(px(18.))
            .pt(px(14.))
            .pb(px(6.))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .justify_between()
                    .child(heading(lang.pick("Response times", "Timpi de răspuns")))
                    .children(when),
            )
            .child(
                div()
                    .flex()
                    .h(px(34.))
                    .items_center()
                    .text_size(px(13.5))
                    .child(
                        div()
                            .flex_1()
                            .text_color(t.dim)
                            .child(lang.pick("Target", "Țintă")),
                    )
                    .child(cell(lang.pick("Response", "Răspuns").into(), t.dim, 92.))
                    .child(cell(lang.pick("Loss", "Pierderi").into(), t.dim, 64.))
                    .child(cell("Jitter".into(), t.dim, 66.)),
            )
            .children(TARGETS.map(row))
            .child(
                line()
                    .child(strong(
                        lang.pick("Site names (DNS)", "Numele site-urilor (DNS)"),
                    ))
                    .child(div().ml_auto().children(dns_works.map(|works| {
                        if works {
                            div().child(lang.pick("are found", "se găsesc"))
                        } else {
                            div()
                                .text_color(t.bad)
                                .child(lang.pick("are not found", "nu se găsesc"))
                        }
                    }))),
            )
            .into_any_element()
    }

    fn ip_panel(&self, lang: Lang, cx: &Context<Self>) -> AnyElement {
        let t = cx.theme();
        let model = self.model.read(cx);
        let run = &model.diagnosing.result;
        let interfaces = match run.value.as_ref().filter(|_| !run.busy) {
            Some(d) => Some(d.interfaces.as_slice()),
            None => model.diagnosing.steps.iter().find_map(|s| match s {
                DiagnosisStep::IpConfig(list) => Some(list.as_slice()),
                _ => None,
            }),
        };
        let copy = button("copy-ip", lang.pick("Copy", "Copiază"))
            .icon("copy")
            .disabled(interfaces.is_none())
            .on_click(
                cx,
                self.act(move |m, cx| {
                    if let Some(d) = &m.diagnosing.result.value {
                        let text = report::interfaces(&d.interfaces, lang);
                        let said = lang.pick(
                            "The IP configuration is copied.",
                            "Configurația IP e copiată.",
                        );
                        m.copy(text, said, cx);
                    }
                }),
            );
        let body = match interfaces {
            None => dim(lang.pick("Reading", "Se citește"), cx),
            Some([]) => dim(
                lang.pick("No connected interface.", "Nicio interfață conectată."),
                cx,
            ),
            Some(list) => div()
                .rounded(px(8.))
                .bg(t.sunken)
                .p(px(14.))
                .font_family(MONO)
                .text_size(px(13.))
                .line_height(px(20.))
                .overflow_hidden()
                .children(report::interfaces(list, lang).lines().map(|l| {
                    div()
                        .whitespace_nowrap()
                        .min_h(px(20.))
                        .child(SharedString::from(l.to_string()))
                })),
        };
        panel(cx)
            .px(px(18.))
            .py(px(14.))
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(heading(lang.pick("IP configuration", "Configurația IP")))
                    .child(copy),
            )
            .child(body)
            .into_any_element()
    }

    fn dns_panel(&self, narrow: bool, lang: Lang, cx: &Context<Self>) -> AnyElement {
        let t = cx.theme();
        let model = self.model.read(cx);
        let rows = &model.dns_rows;
        let slowest = rows.iter().filter_map(|r| r.ms).fold(1.0, f32::max);
        let advice = (!model.dns.busy && !rows.is_empty())
            .then(|| dns_advice(rows, lang))
            .flatten();
        let label = if rows.is_empty() {
            lang.pick("Compare", "Compară")
        } else {
            lang.pick("Again", "Din nou")
        };
        let hint = match model.dns.error {
            Some(error) => text::error(error, lang),
            None => lang.pick(
                "Compare your DNS server with the public ones and see which answers fastest from where you are.",
                "Compară serverul tău DNS cu cele publice și vezi care răspunde mai repede de la tine.",
            ),
        };
        let row = |r: &nd_core::DnsRow| {
            let time = r.ms.map_or_else(
                || lang.pick("no answer", "fără răspuns").to_string(),
                |ms| format!("{} ms", text::ms(ms, lang)),
            );
            let bar = relative(r.ms.map_or(0.0, |ms| (ms / slowest).max(0.02)));
            div()
                .flex()
                .flex_col()
                .gap(px(5.))
                .py(px(7.))
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(px(8.))
                        .child(
                            strong(text::dns_provider(r.provider, lang))
                                .when(r.current, |d| d.text_color(t.good)),
                        )
                        .when(r.current, |d| {
                            d.child(dim(lang.pick("in use", "folosit acum"), cx))
                        })
                        .child(figures(time).ml_auto()),
                )
                .child(
                    div().h(px(5.)).w_full().rounded_full().bg(t.sunken).child(
                        div()
                            .h_full()
                            .rounded_full()
                            .bg(if r.current {
                                t.accent
                            } else {
                                t.dim.opacity(0.55)
                            })
                            .w(bar),
                    ),
                )
        };
        panel(cx)
            .when(!narrow, |d| d.flex_1().flex_basis(px(0.)))
            .min_w_0()
            .px(px(18.))
            .pt(px(10.))
            .pb(px(14.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(heading(lang.pick("DNS servers", "Servere DNS")))
                    .child(
                        button("dns", label)
                            .busy(model.dns.busy)
                            .on_click(cx, self.act(|m, cx| m.benchmark_dns(cx))),
                    ),
            )
            .when(rows.is_empty() && !model.dns.busy, |d| {
                d.child(dim(hint, cx).mt(px(6.)))
            })
            .children(rows.iter().map(row))
            .children(advice.map(|text| {
                div()
                    .flex()
                    .gap(px(8.))
                    .mt(px(8.))
                    .child(icon("check", 17.0, t.good))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(14.))
                            .line_height(px(20.))
                            .child(text),
                    )
            }))
            .into_any_element()
    }
}

/// Only speaks up when switching would be felt, not over a millisecond or two.
fn dns_advice(rows: &[nd_core::DnsRow], lang: Lang) -> Option<String> {
    let Some(best) = rows.iter().find(|r| r.ms.is_some()) else {
        let text = lang.pick(
            "No DNS server answered. Check the connection first.",
            "Niciun server DNS nu a răspuns. Verifică întâi conexiunea.",
        );
        return Some(text.into());
    };
    let current = rows.iter().find(|r| r.current)?;
    let name = text::dns_provider(best.provider, lang);
    let best_ms = best.ms?;
    match current.ms {
        _ if current == best => None,
        None => {
            let ms = text::ms(best_ms, lang);
            Some(match lang {
                Lang::En => format!("Your DNS server does not answer. {name} answers in {ms} ms."),
                Lang::Ro => format!("Serverul tău DNS nu răspunde. {name} răspunde în {ms} ms."),
            })
        }
        Some(ms) if ms - best_ms >= 15.0 => {
            let gain = text::ms(ms - best_ms, lang);
            Some(match lang {
                Lang::En => format!("{name} answers {gain} ms faster than your server."),
                Lang::Ro => format!("{name} răspunde cu {gain} ms mai repede decât serverul tău."),
            })
        }
        Some(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nd_core::{DnsProvider, DnsRow};

    fn row(provider: DnsProvider, ms: Option<f32>, current: bool) -> DnsRow {
        DnsRow {
            provider,
            server: [1, 1, 1, 1].into(),
            ms,
            current,
        }
    }

    #[test]
    fn dns_advice_needs_a_gain_that_is_felt() {
        use DnsProvider::*;
        let near = [
            row(Cloudflare, Some(14.0), false),
            row(System, Some(20.0), true),
        ];
        assert_eq!(dns_advice(&near, Lang::En), None);
        let far = [
            row(Cloudflare, Some(14.0), false),
            row(System, Some(64.0), true),
        ];
        assert!(dns_advice(&far, Lang::Ro).unwrap().contains("50 ms"));
        let dead = [row(Cloudflare, Some(14.0), false), row(System, None, true)];
        assert!(
            dns_advice(&dead, Lang::En)
                .unwrap()
                .contains("does not answer")
        );
        assert!(
            dns_advice(&[row(System, None, true)], Lang::En)
                .unwrap()
                .contains("No DNS")
        );
    }
}
