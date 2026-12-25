use super::{NARROW, Page, room};
use crate::{
    chart::{Band, ChartData, Series},
    model::Model,
    text::{self, ActiveLang as _, Lang},
    theme::{ActiveTheme as _, Theme},
    ui::{
        self, button, dim, figures, heading, icon, panel, problem, row, segmented, strong, toggle,
    },
};
use gpui::{AnyElement, Context, IntoElement, Window, div, prelude::*, px};
use nd_core::{MonitorState, MonitorWarning, Outage, Range, Severity, SpeedSource, now};

const DAY: i64 = 86_400_000;

impl Page {
    pub(super) fn history(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (t, lang) = (cx.theme(), cx.lang());
        self.fill_charts(&t, lang, cx);
        let model = self.model.read(cx);
        let on = model.settings.monitor.enabled;
        let status = &model.monitor;
        let (title, note) = if on {
            let (title, advice) = text::monitor_state(status.state, lang);
            let since = status
                .since
                .filter(|_| status.state != MonitorState::Pending)
                .map(|since| {
                    format!(
                        "{} {}.",
                        lang.pick("Since", "Din"),
                        text::moment(since, now(), lang)
                    )
                });
            (
                title,
                [Some(advice.to_string()), since]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" "),
            )
        } else {
            (
                lang.pick("History", "Istoric"),
                lang.pick(
                    "Turn on the monitor and the app notes every outage, with the proof your provider asks for.",
                    "Pornește monitorul și aplicația notează fiecare cădere, cu dovezile pe care le cere furnizorul.",
                )
                .to_string(),
            )
        };
        let mut actions = Vec::new();
        if on {
            actions.push(
                button("now", lang.pick("Check now", "Verifică acum"))
                    .icon("refresh")
                    .busy(status.measuring)
                    .on_click(cx, self.act(|m, _| m.engine.check_monitor_now()))
                    .into_any_element(),
            );
        }
        let head = ui::screen_head(title, note.trim().to_string(), actions, cx);
        let mut parts = vec![head.into_any_element()];
        parts.extend(status.warning.map(|warning| {
            let text = match warning {
                MonitorWarning::LogLocked { .. } => lang.pick(
                    "Another program holds the log open, probably Excel. Close it there; nothing is lost meanwhile.",
                    "Alt program ține jurnalul deschis, probabil Excel. Închide-l acolo; între timp nu se pierde nimic.",
                ),
                MonitorWarning::DataLimit => lang.pick(
                    "Today's data limit is reached. Speed probes start again tomorrow, the checks go on.",
                    "S-a atins limita de date pe azi. Probele de viteză reîncep mâine, verificările continuă.",
                ),
            };
            problem(text, None, cx).into_any_element()
        }));
        parts.push(self.monitor_switch(lang, cx));
        parts.push(self.latency_panel(room(window).0 < NARROW, lang, cx));
        parts.push(self.outage_panel(lang, cx));
        parts.push(self.speed_panel(lang, cx));
        self.scrolling(parts)
    }

    fn monitor_switch(&self, lang: Lang, cx: &Context<Self>) -> AnyElement {
        let model = self.model.read(cx);
        let on = model.settings.monitor.enabled;
        let entity = self.model.clone();
        let note = if on {
            let used = text::data((model.monitor.data_today_mb.max(0.0) * 1e6) as u64, lang);
            match lang {
                Lang::En => {
                    format!("Stays in the tray when you close the window. Used {used} today.")
                }
                Lang::Ro => {
                    format!("Rămâne lângă ceas când închizi fereastra. A folosit {used} azi.")
                }
            }
        } else {
            lang.pick(
                "Checks the line every half minute, also with the window closed.",
                "Verifică linia la fiecare jumătate de minut, și cu fereastra închisă.",
            )
            .into()
        };
        let name = lang.pick("Monitor the connection", "Monitorizează conexiunea");
        let control = toggle("monitor", name, on, false, cx, move |on, _, cx| {
            entity.update(cx, |m, cx| {
                m.change_settings(|s| s.monitor.enabled = on, cx)
            });
        });
        panel(cx)
            .child(row(strong(name), note, control, true, cx))
            .into_any_element()
    }

    fn latency_panel(&self, narrow: bool, lang: Lang, cx: &Context<Self>) -> AnyElement {
        let t = cx.theme();
        let model = self.model.read(cx);
        let entity = self.model.clone();
        let ranges = [
            (Range::Day, lang.pick("Day", "Zi")),
            (Range::Week, lang.pick("Week", "Săptămână")),
            (Range::Month, lang.pick("Month", "Lună")),
            (Range::Year, lang.pick("Year", "An")),
        ];
        let name = lang.pick("Range", "Interval");
        let choose = segmented(
            "range",
            name,
            372.0,
            &ranges,
            model.range,
            cx,
            move |range, _, cx| {
                entity.update(cx, |m, cx| m.set_range(range, cx));
            },
        );
        let has = model.history.value.as_ref().is_some_and(|h| {
            // Fewer points than this do not make a line.
            h.latency.iter().filter(|p| p.internet_ms.is_some()).count() > 2
        });
        let body = if has {
            div()
                .h(px(210.))
                .child(self.latency.clone())
                .into_any_element()
        } else {
            let (name, note) = match (&model.history.value, model.history.error) {
                (_, Some(error)) => (text::error(error, lang), ""),
                (None, None) => (lang.pick("Reading the history", "Se citește istoricul"), ""),
                _ => (
                    lang.pick(
                        "Nothing recorded in this range",
                        "Nimic înregistrat în acest interval",
                    ),
                    lang.pick(
                        "With the monitor on, the first points show up within minutes.",
                        "Cu monitorul pornit, primele puncte apar în câteva minute.",
                    ),
                ),
            };
            ui::empty("history", name, note, None, cx).into_any_element()
        };
        let key = |color, name: &'static str| {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(div().w(px(14.)).h(px(3.)).rounded_full().bg(color))
                .child(dim(name, cx))
        };
        let keys = || {
            div()
                .flex()
                .items_center()
                .gap(px(16.))
                .child(key(t.series[1], "Internet"))
                .child(key(t.series[0], "Router"))
        };
        panel(cx)
            .px(px(18.))
            .pt(px(12.))
            .pb(px(14.))
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .child(heading(lang.pick("Response times", "Timpi de răspuns")))
                    .when(!narrow, |d| d.child(keys()))
                    .child(div().ml_auto().child(choose)),
            )
            .when(narrow, |d| d.child(keys()))
            .child(body)
            .into_any_element()
    }

    fn outage_panel(&self, lang: Lang, cx: &Context<Self>) -> AnyElement {
        let t = cx.theme();
        let model = self.model.read(cx);
        let days = self.report_days;
        let list: Vec<&Outage> = model.outages.value.iter().flatten().collect();
        let row = |o: &&Outage| {
            let lasted = o.end.map_or_else(
                || lang.pick("still going on", "încă în curs").to_string(),
                |end| text::duration(end - o.start, lang),
            );
            let color = if o.state.severity() == Severity::Error {
                t.bad
            } else {
                t.warn
            };
            let place = o.segment.map_or("", |s| text::segment(s, lang));
            div()
                .flex()
                .items_center()
                .gap(px(14.))
                .min_h(px(42.))
                .border_t_1()
                .border_color(t.line)
                .child(div().size(px(8.)).rounded_full().flex_none().bg(color))
                .child(
                    figures(text::moment(o.start, now(), lang))
                        .w(px(130.))
                        .flex_none(),
                )
                .child(strong(text::outage(o.state, lang)).flex_1())
                .child(div().w(px(180.)).flex_none().text_color(t.dim).child(place))
                .when(o.vpn, |d| d.child(dim("VPN", cx)))
                .child(figures(lasted).w(px(110.)).flex_none().text_right())
        };
        let shown = 12;
        let more = list.len().saturating_sub(shown);
        let body = if list.is_empty() {
            let text = if model.outages.value.is_none() {
                lang.pick("Reading", "Se citește")
            } else {
                lang.pick("No outage recorded.", "Nicio cădere înregistrată.")
            };
            div()
                .py(px(12.))
                .border_t_1()
                .border_color(t.line)
                .text_color(t.dim)
                .child(text)
        } else {
            div()
                .children(list.iter().take(shown).map(row))
                .when(more > 0, |d| {
                    let text = text::count(
                        more as i64,
                        ("older one is in the log.", "older ones are in the log."),
                        ("mai veche e în jurnal.", "mai vechi sunt în jurnal."),
                        lang,
                    );
                    d.child(dim(text, cx).py(px(10.)).border_t_1().border_color(t.line))
                })
        };
        let import = (model.engine.can_import_net_watch() && !model.demo).then(|| {
            button("import", lang.pick("Import Net Watch", "Importă Net Watch"))
                .on_click(cx, self.act(|m: &mut Model, cx| m.import_net_watch(cx)))
        });
        panel(cx)
            .px(px(18.))
            .pt(px(12.))
            .pb(px(4.))
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(heading(lang.pick("Outages", "Căderi")))
                    .child(div().flex_1())
                    .children(import)
                    .child(
                        button("log", lang.pick("Open the log", "Deschide jurnalul"))
                            .icon("open")
                            .on_click(cx, self.act(|m, cx| m.open_log(cx))),
                    )
                    .child(
                        button(
                            "provider",
                            lang.pick("Report for the provider", "Raport pentru furnizor"),
                        )
                        .icon("copy")
                        .on_click(cx, self.act(move |m, cx| m.copy_provider_report(days, cx))),
                    ),
            )
            .child(body)
            .into_any_element()
    }

    fn speed_panel(&self, lang: Lang, cx: &Context<Self>) -> AnyElement {
        let model = self.model.read(cx);
        let has = model
            .history
            .value
            .as_ref()
            .is_some_and(|h| !h.speed.is_empty());
        let t = cx.theme();
        let note = lang.pick(
            "Dots are your tests, the line is the small probes of the monitor.",
            "Punctele sunt testele tale, linia sunt probele mici ale monitorului.",
        );
        panel(cx)
            .px(px(18.))
            .pt(px(14.))
            .pb(px(14.))
            .gap(px(4.))
            .child(heading(lang.pick("Download speed", "Viteza de descărcare")))
            .when(has, |d| {
                d.child(dim(note, cx))
                    .child(div().mt(px(8.)).h(px(170.)).child(self.speeds.clone()))
            })
            .when(!has, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .py(px(8.))
                        .child(icon("speed", 18.0, t.dim))
                        .child(dim(
                            lang.pick(
                                "No speed measured in this range.",
                                "Nicio viteză măsurată în acest interval.",
                            ),
                            cx,
                        )),
                )
            })
            .into_any_element()
    }

    fn fill_charts(&self, t: &Theme, lang: Lang, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        let Some(history) = &model.history.value else {
            return;
        };
        let days = match model.range {
            Range::Day => 1,
            Range::Week => 7,
            Range::Month => 30,
            Range::Year => 365,
        };
        let to = model.history.at;
        let from = to - days * DAY;
        let bands = model
            .outages
            .value
            .iter()
            .flatten()
            .filter(|o| o.end.unwrap_or(to) > from)
            .map(|o| Band {
                from: o.start,
                to: o.end.unwrap_or(to),
                color: if o.state.severity() == Severity::Error {
                    t.bad
                } else {
                    t.warn
                },
            })
            .collect();
        let latency = ChartData {
            series: vec![
                Series {
                    name: "Internet",
                    color: t.series[1],
                    points: history
                        .latency
                        .iter()
                        .map(|p| (p.at, p.internet_ms))
                        .collect(),
                    filled: true,
                    dots: false,
                },
                Series {
                    name: "Router",
                    color: t.series[0],
                    points: history
                        .latency
                        .iter()
                        .map(|p| (p.at, p.router_ms))
                        .collect(),
                    filled: false,
                    dots: false,
                },
            ],
            bands,
            from,
            to,
            unit: "ms",
            least: 20.0,
        };
        let of = |test: bool| {
            history
                .speed
                .iter()
                .filter(move |p| match p.source {
                    SpeedSource::Test => test,
                    // One line is enough: IPv6 follows it, and the report has both.
                    SpeedSource::MonitorV4 => !test,
                    SpeedSource::MonitorV6 => false,
                })
                .map(|p| (p.at, Some(p.download_mbps)))
                .collect()
        };
        let speeds = ChartData {
            series: vec![
                Series {
                    name: lang.pick("Monitor", "Monitor"),
                    color: t.series[0],
                    points: of(false),
                    filled: false,
                    dots: false,
                },
                Series {
                    name: lang.pick("Test", "Test"),
                    color: t.series[1],
                    points: of(true),
                    filled: false,
                    dots: true,
                },
            ],
            bands: Vec::new(),
            from,
            to,
            unit: "Mb/s",
            // A line of 0.1 Mb/s still fills its chart.
            least: 0.1,
        };
        self.latency.update(cx, |c, cx| c.show(latency, cx));
        self.speeds.update(cx, |c, cx| c.show(speeds, cx));
    }
}
