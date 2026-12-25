use super::Page;
use crate::{
    model::{AdapterWork, Confirm, Model},
    text::{self, ActiveLang as _, Lang},
    theme::ActiveTheme as _,
    ui::{self, button, dim, icon, panel, problem, strong, toggle},
};
use gpui::{AnyElement, Context, IntoElement, div, prelude::*, px};
use nd_core::{Adapter, AdapterId, AdapterKind, AdapterStatus};
use std::rc::Rc;

impl Page {
    pub(super) fn adapters(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let lang = cx.lang();
        let model = self.model.read(cx);
        let slot = &model.adapters;
        let head = ui::screen_head(
            lang.pick("Network adapters", "Adaptoare de rețea"),
            lang.pick(
                "Performance mode turns off the power saving of the driver, for shorter delays.",
                "Modul performanță oprește economia de energie a driverului, pentru întârzieri mai mici.",
            ),
            vec![
                button("refresh", lang.pick("Refresh", "Reîmprospătează"))
                    .icon("refresh")
                    .busy(slot.busy)
                    .on_click(cx, self.act(|m, cx| m.load_adapters(cx)))
                    .into_any_element(),
            ],
            cx,
        );
        let list = match &slot.value {
            None => {
                let text = match slot.error {
                    Some(error) => text::error(error, lang),
                    None => lang.pick("Reading the adapters", "Se citesc adaptoarele"),
                };
                panel(cx).child(ui::empty("adapters", text, "", None, cx))
            }
            Some(list) if list.is_empty() => {
                let name = lang.pick(
                    "No network adapter found",
                    "Nu s-a găsit niciun adaptor de rețea",
                );
                let note = lang.pick(
                    "The driver may be missing. Install it from the site of the computer's maker.",
                    "Poate lipsește driverul. Instalează-l de pe site-ul producătorului calculatorului.",
                );
                panel(cx).child(ui::empty("adapters", name, note, None, cx))
            }
            Some(list) => panel(cx).children(
                list.iter()
                    .enumerate()
                    .map(|(i, a)| self.adapter(i, a, lang, cx)),
            ),
        };
        let mut parts = vec![head.into_any_element()];
        if let Some(error) = slot.error.filter(|_| slot.value.is_some()) {
            parts.push(problem(text::error(error, lang), None, cx).into_any_element());
        }
        parts.push(list.into_any_element());
        self.scrolling(parts)
    }

    fn adapter(&self, i: usize, a: &Adapter, lang: Lang, cx: &Context<Self>) -> AnyElement {
        let t = cx.theme();
        let model = self.model.read(cx);
        let busy = model.adapter_work.is_some();
        let work = model
            .adapter_work
            .as_ref()
            .filter(|(id, _)| *id == a.id)
            .map(|(_, w)| *w);
        let on = a.status != AdapterStatus::Disabled;
        let live = a.status == AdapterStatus::Connected;
        let status = match work {
            Some(AdapterWork::TurningOn) => lang.pick("Turning on", "Se pornește").into(),
            Some(AdapterWork::TurningOff) => lang.pick("Turning off", "Se oprește").into(),
            Some(AdapterWork::Boosting) => lang.pick("Applying", "Se aplică").into(),
            Some(AdapterWork::Reverting) => lang.pick("Reverting", "Se revine").into(),
            None => text::adapter_status(a.status, a.link_bps, lang),
        };
        let kind = if a.kind == AdapterKind::Wifi {
            "wifi"
        } else {
            "adapters"
        };

        let adapter = a.clone();
        let entity = self.model.clone();
        let switch = toggle(("on", i), a.name.clone(), on, busy, cx, move |on, _, cx| {
            entity.update(cx, |m, cx| {
                if on {
                    m.change_adapter(adapter.id.clone(), AdapterWork::TurningOn, cx);
                } else if adapter.status == AdapterStatus::Connected {
                    ask_off(m, &adapter, lang, cx);
                } else {
                    m.change_adapter(adapter.id.clone(), AdapterWork::TurningOff, cx);
                }
            });
        });
        let (id, boosted) = (a.id.clone(), a.boosted);
        let boost = cfg!(windows).then(|| {
            let label = if boosted {
                lang.pick("Original settings", "Setări inițiale")
            } else {
                lang.pick("Performance mode", "Mod performanță")
            };
            button(("boost", i), label)
                .busy(busy)
                .disabled(!on)
                .on_click(
                    cx,
                    self.act(move |m, cx| ask_boost(m, &id, boosted, lang, cx)),
                )
                .w(px(158.))
        });
        div()
            .flex()
            .items_center()
            .gap(px(16.))
            .min_h(px(70.))
            .px(px(18.))
            .when(i > 0, |d| d.border_t_1().border_color(t.line))
            .child(icon(kind, 22.0, if live { t.good } else { t.dim }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(strong(a.name.clone()).truncate())
                    .child(dim(a.description.clone(), cx).truncate()),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w(px(146.))
                    .flex_none()
                    .child(ui::figures(status))
                    .when(boosted, |d| {
                        d.child(dim(
                            lang.pick("Performance mode on", "Mod performanță activ"),
                            cx,
                        ))
                    }),
            )
            .children(boost)
            .child(switch)
            .into_any_element()
    }
}

fn ask_off(m: &mut Model, adapter: &Adapter, lang: Lang, cx: &mut Context<Model>) {
    let name = &adapter.name;
    let what = if adapter.only_connection {
        lang.pick(
            "It is the only active connection. You stay offline until you turn it back on here.",
            "E singura conexiune activă. Rămâi fără internet până îl pornești la loc de aici.",
        )
    } else {
        lang.pick(
            "It is connected. Downloads and calls that go through it are cut off.",
            "E conectat. Descărcările și apelurile care trec prin el se întrerup.",
        )
    };
    let id = adapter.id.clone();
    m.confirm = Some(Confirm {
        title: match lang {
            Lang::En => format!("Turn off “{name}”?"),
            Lang::Ro => format!("Oprești „{name}”?"),
        }
        .into(),
        body: format!("{what} {}", text::admin_note(lang)).into(),
        action: lang.pick("Turn off", "Oprește").into(),
        danger: true,
        run: Rc::new(move |m, _, cx| m.change_adapter(id.clone(), AdapterWork::TurningOff, cx)),
    });
    cx.notify();
}

fn ask_boost(m: &mut Model, id: &AdapterId, boosted: bool, lang: Lang, cx: &mut Context<Model>) {
    let id = id.clone();
    let work = if boosted {
        AdapterWork::Reverting
    } else {
        AdapterWork::Boosting
    };
    let title = if boosted {
        lang.pick(
            "Go back to the original settings?",
            "Revii la setările inițiale?",
        )
    } else {
        lang.pick("Turn on performance mode?", "Pornești modul performanță?")
    };
    let cost = lang.pick(
        "The adapter restarts, so the network drops for a few seconds.",
        "Adaptorul repornește, așa că rețeaua cade câteva secunde.",
    );
    m.confirm = Some(Confirm {
        title: title.into(),
        body: format!("{cost} {}", text::admin_note(lang)).into(),
        action: lang.pick("Apply", "Aplică").into(),
        danger: false,
        run: Rc::new(move |m, _, cx| m.change_adapter(id.clone(), work, cx)),
    });
    cx.notify();
}
