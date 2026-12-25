use super::{Page, room};
use crate::{
    chart,
    model::Screen,
    text::{self, ActiveLang as _, Lang},
    theme::ActiveTheme as _,
    ui::{self, Kind, button, dim, figures, panel, problem, strong},
};
use gpui::{
    AnyElement, Context, Hsla, IntoElement, SharedString, Window, div, prelude::*, px, relative,
};
use nd_core::{Error, SpeedPhase, SpeedProgress, now};

/// Below this a page of news takes most of a minute, and the user should hear why.
const VERY_SLOW: f32 = 1.0;

impl Page {
    pub(super) fn speed(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let lang = cx.lang();
        let (_, high) = room(window);
        let model = self.model.read(cx);
        let run = &model.speed;
        let step = run.now.filter(|_| run.running);
        let has_result = run.result.value.is_some();

        let (title, note) = self.speed_words(lang, cx);
        let press = if run.running {
            lang.pick("Stop", "Oprește")
        } else if has_result {
            lang.pick("Test again", "Testează din nou")
        } else {
            lang.pick("Start the test", "Pornește testul")
        };
        let head = ui::screen_head(
            title,
            note,
            vec![
                button("speed-test", press)
                    .kind(if run.running {
                        Kind::Neutral
                    } else {
                        Kind::Primary
                    })
                    .busy(run.stopping)
                    .on_click(cx, self.act(|m, cx| m.toggle_speed(cx)))
                    .into_any_element(),
            ],
            cx,
        )
        // The line about slow connections comes later and must not push the map down.
        .min_h(px(78.));
        let bar = div().h(px(3.)).when(run.running, |d| {
            d.child(ui::progress("speed-progress", step.map_or(0.02, share), cx))
        });
        let trouble = run
            .trouble
            .filter(|_| !run.running)
            .map(|trouble| self.speed_trouble(trouble, lang, cx));
        let map_high = high - if trouble.is_some() { 480.0 } else { 420.0 };

        let mut parts = vec![head.into_any_element(), bar.into_any_element()];
        parts.push(self.map(map_high.clamp(170.0, 380.0)).into_any_element());
        parts.extend(trouble);
        parts.push(self.speed_cards(lang, cx));
        if let Some(result) = run
            .result
            .value
            .filter(|r| !run.running && !r.interrupted && run.trouble.is_none())
        {
            let at = text::moment(result.at, now(), lang);
            parts.push(
                dim(
                    format!("{} {at}", lang.pick("Measured at", "Măsurat la")),
                    cx,
                )
                .into_any_element(),
            );
        }
        self.scrolling(parts)
    }

    /// Says what happens now, how long it has been going and that data still moves.
    fn speed_words(&self, lang: Lang, cx: &Context<Self>) -> (SharedString, SharedString) {
        let run = &self.model.read(cx).speed;
        if run.running {
            let step = run.now;
            let title = match step {
                _ if run.stopping => lang.pick("Stopping", "Se oprește"),
                None => lang.pick(
                    "Connecting to the test server",
                    "Se conectează la serverul de test",
                ),
                Some(s) => match s.phase {
                    SpeedPhase::Latency => lang.pick(
                        "Measuring the response at rest",
                        "Se măsoară răspunsul în repaus",
                    ),
                    SpeedPhase::Download => {
                        lang.pick("Measuring the download", "Se măsoară descărcarea")
                    }
                    SpeedPhase::Upload => {
                        lang.pick("Measuring the upload", "Se măsoară încărcarea")
                    }
                },
            };
            let mut note = String::new();
            if let Some(s) = step.filter(|s| s.phase != SpeedPhase::Latency) {
                let time = text::duration(i64::from(s.elapsed_ms), lang);
                let moved = text::data(s.bytes, lang);
                note = match (s.phase, lang) {
                    _ if s.bytes == 0 => lang
                        .pick("Waiting for the first data", "Se așteaptă primele date")
                        .into(),
                    (SpeedPhase::Download, Lang::En) => format!("{moved} received in {time}."),
                    (SpeedPhase::Download, Lang::Ro) => format!("{moved} primiți în {time}."),
                    (_, Lang::En) => format!("{moved} sent in {time}."),
                    (_, Lang::Ro) => format!("{moved} trimiși în {time}."),
                };
                if s.bytes > 0 && s.mbps < VERY_SLOW && s.elapsed_ms > 2_000 {
                    note.push(' ');
                    note.push_str(lang.pick(
                        "The line is very slow, so this takes longer. You can stop at any time and keep what was measured.",
                        "Linia e foarte lentă, așa că durează mai mult. Poți opri oricând și păstrezi ce s-a măsurat.",
                    ));
                }
            }
            return (title.into(), note.into());
        }
        if run.trouble.is_none() && run.result.value.is_some_and(|r| r.interrupted) {
            return (
                lang.pick("Incomplete test", "Test incomplet").into(),
                lang.pick(
                    "It ended early, so the numbers below are a rough guide.",
                    "S-a încheiat mai devreme, așa că cifrele de mai jos sunt orientative.",
                )
                .into(),
            );
        }
        match run.result.value.filter(|_| run.trouble.is_none()) {
            Some(r) if r.download_mbps < VERY_SLOW => (
                lang.pick("The line works, but is very slow", "Linia merge, dar e foarte lentă").into(),
                lang.pick(
                    "Messages and mail get through. Pages with pictures and calls hardly do. Restart the router, then test again.",
                    "Trec mesajele și e-mailurile. Paginile cu poze și apelurile, cu greu. Repornește routerul, apoi testează din nou.",
                )
                .into(),
            ),
            Some(r) => match r.grade {
                Some(grade) => {
                    let (letter, meaning) = text::grade(grade, lang);
                    let title = lang.pick("Behaviour under load:", "Comportament sub încărcare:");
                    (format!("{title} {letter}").into(), meaning.into())
                }
                None => (lang.pick("Test done", "Test încheiat").into(), "".into()),
            },
            None => (
                lang.pick("How fast is the line", "Cât de rapidă e linia").into(),
                lang.pick(
                    "Measures download, upload and how much calls and games suffer meanwhile. A fast line uses a few hundred MB, a slow one very little.",
                    "Măsoară descărcarea, încărcarea și cât suferă apelurile și jocurile între timp. O linie rapidă consumă câteva sute de MB, una lentă foarte puțin.",
                )
                .into(),
            ),
        }
    }

    fn speed_trouble(&self, trouble: Error, lang: Lang, cx: &Context<Self>) -> AnyElement {
        match trouble {
            Error::Offline => problem(
                lang.pick(
                    "There is no internet right now, so there is nothing to measure.",
                    "Acum nu e internet, așa că nu e ce măsura.",
                ),
                Some(
                    button("why", lang.pick("Find out why", "Află de ce"))
                        .on_click(cx, self.act(|m, cx| m.go(Screen::Repair, cx)))
                        .into_any_element(),
                ),
                cx,
            )
            .into_any_element(),
            error => problem(text::error(error, lang), None, cx).into_any_element(),
        }
    }

    fn speed_cards(&self, lang: Lang, cx: &Context<Self>) -> AnyElement {
        let t = cx.theme();
        let run = &self.model.read(cx).speed;
        let step = run.now.filter(|_| run.running);
        let done = run
            .result
            .value
            .filter(|_| !run.running && run.trouble.is_none());
        let card = |name: &'static str,
                    phase: SpeedPhase,
                    color: Hsla,
                    trace: &Vec<f32>,
                    value: Option<f32>| {
            let live = step
                .filter(|s| s.phase == phase && s.bytes > 0)
                .map(|s| s.mbps);
            // The download keeps its number while the upload runs.
            let finished = (step.is_some_and(|s| s.phase == SpeedPhase::Upload)
                && phase == SpeedPhase::Download)
                .then(|| crate::model::settled(trace))
                .flatten();
            let body = match live.or(value).or(finished) {
                Some(mbps) => {
                    let (number, unit) = text::speed(mbps, lang);
                    ui::value(number, unit, 34.0, cx).into_any_element()
                }
                None if done.is_some_and(|r| !r.interrupted) => div()
                    .mt(px(8.))
                    .child(lang.pick("could not be measured", "nu s-a putut măsura"))
                    .into_any_element(),
                None if run.running => div().into_any_element(),
                None => div()
                    .mt(px(8.))
                    .text_color(t.dim)
                    .child(lang.pick("Not measured yet", "Nemăsurată încă"))
                    .into_any_element(),
            };
            panel(cx)
                .flex_1()
                .flex_basis(px(0.))
                .min_w_0()
                .h(px(164.))
                .relative()
                .overflow_hidden()
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .h(px(74.))
                        .child(chart::trace(trace.clone(), color)),
                )
                .child(
                    div()
                        .relative()
                        .p(px(18.))
                        .child(strong(name).text_color(t.dim))
                        .child(body),
                )
        };
        let bars = [
            (
                lang.pick("At rest", "În repaus"),
                done.and_then(|r| r.idle_ms),
            ),
            (
                lang.pick("Downloading", "La descărcare"),
                done.and_then(|r| r.download_ms),
            ),
            (
                lang.pick("Uploading", "La încărcare"),
                done.and_then(|r| r.upload_ms),
            ),
        ];
        let measured = longest_of(&bars);
        let longest = measured.unwrap_or(1.0).max(1.0);
        let idle = bars[0].1;
        let response = panel(cx)
            .flex_grow(1.35)
            .flex_basis(px(0.))
            .min_w_0()
            .h(px(164.))
            .p(px(18.))
            .gap(px(10.))
            .child(strong(lang.pick("Response time", "Timp de răspuns")).text_color(t.dim))
            .when(measured.is_none() && !run.running, |d| {
                d.gap(px(8.)).child(
                    div()
                        .text_color(t.dim)
                        .child(lang.pick("Not measured yet", "Nemăsurat încă")),
                )
            })
            .children(
                bars.into_iter()
                    .filter(|_| measured.is_some() || run.running)
                    .map(|(name, ms)| {
                        let waits = ms.zip(idle).is_some_and(|(ms, idle)| ms - idle >= 60.0);
                        let time =
                            ms.map_or_else(String::new, |ms| format!("{} ms", text::ms(ms, lang)));
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .text_size(px(14.))
                            .child(div().w(px(94.)).flex_none().whitespace_nowrap().child(name))
                            .child(
                                div().flex_1().h(px(6.)).rounded_full().bg(t.sunken).child(
                                    div()
                                        .h_full()
                                        .rounded_full()
                                        .bg(if waits { t.warn } else { t.series[1] })
                                        .w(relative(ms.map_or(0.0, |ms| (ms / longest).max(0.03)))),
                                ),
                            )
                            .child(figures(time).w(px(62.)).flex_none().text_right())
                    }),
            );
        let download = done.map(|r| r.download_mbps);
        let upload = done.and_then(|r| r.upload_mbps);
        div()
            .flex()
            .gap(px(14.))
            .child(card(
                lang.pick("Download", "Descărcare"),
                SpeedPhase::Download,
                t.series[1],
                &run.trace[0],
                download,
            ))
            .child(card(
                lang.pick("Upload", "Încărcare"),
                SpeedPhase::Upload,
                t.series[2],
                &run.trace[1],
                upload,
            ))
            .child(response)
            .into_any_element()
    }
}

fn longest_of(bars: &[(&str, Option<f32>)]) -> Option<f32> {
    bars.iter().filter_map(|b| b.1).reduce(f32::max)
}

/// How far the whole test is.
fn share(step: SpeedProgress) -> f32 {
    let part = (step.elapsed_ms as f32 / step.total_ms.max(1) as f32).min(1.0);
    match step.phase {
        SpeedPhase::Latency => 0.08 * part,
        SpeedPhase::Download => 0.08 + 0.46 * part,
        SpeedPhase::Upload => 0.54 + 0.46 * part,
    }
}
