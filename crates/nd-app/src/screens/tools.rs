use super::Page;
use crate::{
    text::{self, ActiveLang as _},
    theme::ActiveTheme as _,
    ui::{self, button, dim, panel, strong},
};
use gpui::{AnyElement, Context, IntoElement, div, prelude::*, px};
use nd_core::{Error, Tool, ToolId, now};

/// From the gentlest to the most radical.
const ORDER: [ToolId; 8] = [
    ToolId::FlushDns,
    ToolId::RenewIp,
    ToolId::RestartAdapter,
    ToolId::PublicDns,
    ToolId::AutomaticDns,
    ToolId::RestartService,
    ToolId::ResetWinsock,
    ToolId::ResetNetwork,
];

impl Page {
    pub(super) fn tools(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let (t, lang) = (cx.theme(), cx.lang());
        let model = self.model.read(cx);
        let mut tools: Vec<Tool> = model
            .tools
            .iter()
            .filter(|tool| tool.available)
            .copied()
            .collect();
        tools.sort_by_key(|tool| ORDER.iter().position(|id| *id == tool.id));
        let order = lang.pick(
            "Try them from top to bottom, from the gentlest to the most radical.",
            "Încearcă-le de sus în jos, de la cea mai blândă la cea mai radicală.",
        );
        let admin = if tools.iter().any(|tool| tool.elevated) {
            text::admin_note(lang)
        } else {
            ""
        };
        let head = ui::screen_head(
            lang.pick("Repair tools", "Unelte de reparare"),
            format!("{order} {admin}"),
            Vec::new(),
            cx,
        );
        let row = |(i, tool): (usize, Tool)| {
            let words = text::tool(tool.id, lang);
            let running = model.tool_running == Some(tool.id);
            let outcome = model.tool_results.get(&tool.id).map(|&(at, result)| {
                let (color, said) = match result {
                    Ok(()) => (t.good, words.done),
                    Err(Error::Declined) => (t.dim, text::error(Error::Declined, lang)),
                    Err(error) => (t.bad, text::error(error, lang)),
                };
                div()
                    .mt(px(3.))
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .text_color(color)
                    .child(format!("{said} {}", text::moment(at, now(), lang)))
            });
            let waiting = (running && tool.elevated).then(|| {
                div().mt(px(3.)).text_size(px(14.)).child(lang.pick(
                    "Confirm the prompt of the system.",
                    "Confirmă în fereastra sistemului.",
                ))
            });
            let label = if running {
                lang.pick("Running", "Rulează")
            } else {
                words.action
            };
            div()
                .flex()
                .items_center()
                .gap(px(18.))
                .min_h(px(68.))
                .px(px(18.))
                .py(px(11.))
                .when(i > 0, |d| d.border_t_1().border_color(t.line))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(strong(words.name))
                        .child(dim(words.when, cx))
                        .children(outcome)
                        .children(waiting),
                )
                .child(dim(text::cost(tool.cost, lang), cx).w(px(158.)).flex_none())
                .child(
                    button(("tool", i), label)
                        .busy(running)
                        .disabled(model.tool_running.is_some() && !running)
                        .on_click(cx, self.act(move |m, cx| m.ask_tool(tool, cx)))
                        .w(px(138.)),
                )
        };
        let list = panel(cx).children(tools.into_iter().enumerate().map(row));
        self.scrolling(vec![head.into_any_element(), list.into_any_element()])
    }
}
