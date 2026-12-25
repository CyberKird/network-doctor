use super::{Page, room};
use crate::{
    model::{AdapterWork, Confirm, Model, Screen},
    text::{self, ActiveLang as _, Lang},
    theme::ActiveTheme as _,
    ui::{self, Kind, button, dim, heading, icon, panel, problem, strong},
};
use gpui::{AnyElement, Context, IntoElement, Window, div, prelude::*, px};
use nd_core::{Error, Link, LinkState, RepairAction, Verdict};
use std::rc::Rc;

const LINKS: [Link; 4] = [Link::Adapter, Link::Router, Link::Internet, Link::Dns];

impl Page {
    pub(super) fn repair(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (t, lang) = (cx.theme(), cx.lang());
        let (_, high) = room(window);
        let model = self.model.read(cx);
        let run = &model.repairing.plan;
        let checks = &model.repairing.checks;
        let plan = run.value.as_ref().filter(|_| !run.busy);
        let (title, note) = match plan {
            None if run.busy || run.error.is_none() => (
                lang.pick("Looking for the broken link", "Se caută veriga ruptă"),
                lang.pick(
                    "From this computer outwards, one link at a time.",
                    "De la calculator spre exterior, câte o verigă pe rând.",
                ),
            ),
            None => (lang.pick("The check did not finish", "Verificarea nu s-a terminat"), ""),
            Some(plan) if plan.action.is_none() && plan.verdict == Verdict::Good => (
                lang.pick("Nothing is broken", "Nu e nimic stricat"),
                lang.pick(
                    "Every link answers. If something still feels wrong, test the speed or look at the history.",
                    "Toate verigile răspund. Dacă tot ți se pare că ceva nu merge, testează viteza sau uită-te în istoric.",
                ),
            ),
            Some(plan) => text::verdict(plan.verdict, lang),
        };
        // The proposed step below already says what to do.
        let note = if plan.is_some_and(|p| p.action.is_some()) {
            ""
        } else {
            note
        };
        let head = ui::screen_head(
            title,
            note,
            vec![
                button("again", lang.pick("Check again", "Verifică din nou"))
                    .icon("refresh")
                    .busy(run.busy)
                    .on_click(cx, self.act(|m, cx| m.plan_repair(cx)))
                    .into_any_element(),
            ],
            cx,
        );

        let next = checks.len();
        let chain = panel(cx)
            .px(px(18.))
            .children(LINKS.iter().enumerate().map(|(i, &link)| {
                let state = checks.iter().find(|c| c.link == link).map(|c| c.state);
                let (mark, color, ink, note) = match state {
                    Some(LinkState::Works) => (
                        "check",
                        t.good,
                        t.dim,
                        text::link_state(link, LinkState::Works, lang),
                    ),
                    Some(LinkState::Skipped) => (
                        "skip",
                        t.dim,
                        t.dim,
                        text::link_state(link, LinkState::Skipped, lang),
                    ),
                    Some(state) => {
                        let color = if state == LinkState::LoginPage {
                            t.warn
                        } else {
                            t.bad
                        };
                        ("cross", color, color, text::link_state(link, state, lang))
                    }
                    None if run.busy && i == next => (
                        "refresh",
                        t.text,
                        t.text,
                        lang.pick("Checking", "Se verifică"),
                    ),
                    None => ("skip", t.dim.opacity(0.5), t.dim, ""),
                };
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .h(px(46.))
                    .when(i > 0, |d| d.border_t_1().border_color(t.line))
                    .child(icon(mark, 19.0, color))
                    .child(strong(text::link(link, lang)).w(px(210.)).flex_none())
                    .child(div().text_color(ink).child(note))
            }));

        let failure = run
            .error
            .filter(|_| !run.busy)
            .map(|e| problem(text::error(e, lang), None, cx));
        let step = plan
            .and_then(|plan| plan.action.clone())
            .map(|action| self.step(action, lang, cx));
        let mut parts = vec![head.into_any_element()];
        parts.push(
            self.map((high - 500.0).clamp(150.0, 280.0))
                .into_any_element(),
        );
        parts.extend(failure.map(IntoElement::into_any_element));
        parts.push(chain.into_any_element());
        parts.extend(step);
        self.scrolling(parts)
    }

    /// The one thing worth trying now.
    fn step(&self, action: RepairAction, lang: Lang, cx: &Context<Self>) -> AnyElement {
        let t = cx.theme();
        let model = self.model.read(cx);
        let (name, body, label) = describe(&action, model, lang);
        let running = match &action {
            RepairAction::Tool(id) => model.tool_running == Some(*id),
            RepairAction::EnableAdapter(_) => model.adapter_work.is_some(),
            _ => model.router_opening,
        };
        let result = match &action {
            RepairAction::Tool(id) => model.tool_results.get(id).map(|r| r.1),
            _ => None,
        };
        panel(cx)
            .p(px(18.))
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(24.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(3.))
                            .child(dim(lang.pick("What to try now", "Ce să încerci acum"), cx))
                            .child(heading(name))
                            .child(div().line_height(px(21.)).text_color(t.dim).child(body)),
                    )
                    .child(
                        button("step", label)
                            .kind(Kind::Primary)
                            .busy(running)
                            .on_click(cx, self.act(move |m, cx| take(&action, m, lang, cx))),
                    ),
            )
            .when(running, |d| {
                d.child(dim(
                    lang.pick(
                        "Working. Confirm the prompt of the system if it appears.",
                        "Se lucrează. Confirmă în fereastra sistemului dacă apare.",
                    ),
                    cx,
                ))
            })
            .children(result.filter(|_| !running).map(|result| {
                match result {
                Ok(()) => div().text_color(t.warn).child(lang.pick(
                    "Done, but the link is still broken. Restart the router, or call the provider.",
                    "Gata, dar veriga e tot ruptă. Repornește routerul sau sună la furnizor.",
                )),
                Err(Error::Declined) => {
                    div().text_color(t.dim).child(text::error(Error::Declined, lang))
                }
                Err(error) => div().text_color(t.bad).child(text::error(error, lang)),
            }
            }))
            .into_any_element()
    }
}

fn describe(
    action: &RepairAction,
    model: &Model,
    lang: Lang,
) -> (&'static str, String, &'static str) {
    match action {
        RepairAction::Tool(id) => {
            let words = text::tool(*id, lang);
            (words.name, words.body.into(), words.action)
        }
        RepairAction::EnableAdapter(id) => {
            let adapter = model.adapters.value.iter().flatten().find(|a| a.id == *id);
            let name = adapter.map_or("", |a| a.name.as_str());
            (
                lang.pick("Turn the adapter on", "Pornește adaptorul"),
                match lang {
                    Lang::En => format!("“{name}” is switched off, so the computer has no way to reach the router."),
                    Lang::Ro => format!("„{name}” e oprit, așa că nu ai cum să ajungi la router."),
                },
                lang.pick("Turn on", "Pornește"),
            )
        }
        RepairAction::ConnectNetwork => (
            lang.pick("Connect to a network", "Conectează-te la o rețea"),
            lang.pick(
                "Plug the network cable in until it clicks, or join your Wi-Fi network. Then check again.",
                "Bagă cablul de rețea până face clic sau conectează-te la Wi-Fi. Apoi verifică din nou.",
            )
            .into(),
            lang.pick("Network settings", "Setări de rețea"),
        ),
        RepairAction::OpenRouter => (
            lang.pick("Restart the router", "Repornește routerul"),
            lang.pick(
                "Its page opens in the browser, with the saved password copied. If the internet is not back in a few minutes, the problem is at the provider.",
                "Pagina lui se deschide în browser, cu parola salvată deja copiată. Dacă internetul nu revine în câteva minute, problema e la furnizor.",
            )
            .into(),
            lang.pick("Open the router", "Deschide routerul"),
        ),
        RepairAction::OpenBrowser => (
            lang.pick("Sign in to the network", "Autentifică-te în rețea"),
            lang.pick(
                "The browser opens the sign-in page of this network.",
                "Browserul deschide pagina de autentificare a rețelei.",
            )
            .into(),
            lang.pick("Open the browser", "Deschide browserul"),
        ),
    }
}

fn take(action: &RepairAction, m: &mut Model, lang: Lang, cx: &mut Context<Model>) {
    match action {
        RepairAction::Tool(id) => {
            if let Some(tool) = m.tools.iter().find(|tool| tool.id == *id).copied() {
                m.ask_tool(tool, cx);
            }
        }
        RepairAction::EnableAdapter(id) => {
            let id = id.clone();
            m.confirm = Some(Confirm {
                title: lang
                    .pick("Turn the adapter on?", "Pornești adaptorul?")
                    .into(),
                body: text::admin_note(lang).into(),
                action: lang.pick("Turn on", "Pornește").into(),
                danger: false,
                run: Rc::new(move |m, _, cx| {
                    m.change_adapter(id.clone(), AdapterWork::TurningOn, cx)
                }),
            });
            cx.notify();
        }
        RepairAction::ConnectNetwork if cfg!(windows) && !m.demo => {
            cx.open_url("ms-settings:network")
        }
        RepairAction::ConnectNetwork => m.go(Screen::Adapters, cx),
        RepairAction::OpenRouter => m.open_router(cx),
        // Any plain http page is replaced by the sign-in page; this one is empty otherwise.
        RepairAction::OpenBrowser if !m.demo => {
            cx.open_url("http://connectivitycheck.gstatic.com/generate_204");
        }
        RepairAction::OpenBrowser => {}
    }
}
