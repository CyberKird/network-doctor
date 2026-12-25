use super::{MARGIN, Page, room};
use crate::{
    scene::spectrum::{NAME_WIDTH, axis},
    text::{self, ActiveLang as _, Lang},
    theme::ActiveTheme as _,
    ui::{self, button, dim, figures, heading, icon, panel, problem, segmented, strong},
};
use gpui::{
    AnyElement, Context, FontWeight, IntoElement, SharedString, Window, div, prelude::*, px,
    relative,
};
use nd_core::{Band, Wifi, WifiAdvice, WifiLink, WifiNetwork, WifiUnavailable};

impl Page {
    pub(super) fn wifi(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let lang = cx.lang();
        let model = self.model.read(cx);
        let (busy, error) = (model.wifi.busy, model.wifi.error);
        let label = if model.scanning {
            lang.pick("Looking", "Se caută")
        } else {
            lang.pick("Look again", "Caută din nou")
        };
        let found = model.wifi.value.clone();
        let scan = button("scan", label)
            .icon("refresh")
            .busy(busy)
            .on_click(cx, self.act(|m, cx| m.load_wifi(true, cx)))
            .into_any_element();

        let (link, networks, advice) = match found {
            None => {
                let text = match error {
                    Some(error) => text::error(error, lang),
                    None => lang.pick("Looking for networks nearby", "Se caută rețelele din jur"),
                };
                return self.scrolling(vec![
                    ui::screen_head("Wi-Fi", "", vec![scan], cx).into_any_element(),
                    panel(cx)
                        .child(ui::empty("wifi", text, "", None, cx))
                        .into_any_element(),
                ]);
            }
            Some(Wifi::Unavailable(why)) => {
                let scan = (why != WifiUnavailable::NoAdapter).then_some(scan);
                return self.scrolling(vec![
                    ui::screen_head("Wi-Fi", "", scan.into_iter().collect(), cx).into_any_element(),
                    panel(cx)
                        .child(unavailable(why, lang, cx))
                        .into_any_element(),
                ]);
            }
            Some(Wifi::Available {
                link,
                networks,
                advice,
            }) => (link, networks, advice),
        };

        let bands: Vec<Band> = [Band::Ghz2, Band::Ghz5, Band::Ghz6]
            .into_iter()
            .filter(|b| networks.iter().any(|n| n.band == *b))
            .collect();
        let own = link.as_ref().map(|l| l.band);
        let band = [self.band, own]
            .into_iter()
            .flatten()
            .find(|b| bands.contains(b))
            .or(bands.first().copied())
            .unwrap_or(Band::Ghz2);
        let tier = self.stage.read(cx).tier();
        self.spectrum
            .update(cx, |s, cx| s.show(band, &networks, tier, window, cx));

        let (title, note) = describe(link.as_ref(), lang);
        let mut parts = vec![ui::screen_head(title, note, vec![scan], cx).into_any_element()];
        parts.extend(error.map(|e| problem(text::error(e, lang), None, cx).into_any_element()));
        parts.extend(advice.map(|advice| self.tip(advice, lang, cx)));
        if networks.is_empty() {
            let name = lang.pick("No networks in reach", "Nicio rețea în raza de acoperire");
            let note = lang.pick(
                "Move closer to the router and look again.",
                "Apropie-te de router și caută din nou.",
            );
            parts.push(
                panel(cx)
                    .child(ui::empty("wifi", name, note, None, cx))
                    .into_any_element(),
            );
        } else {
            parts.push(self.air(band, &bands, link.as_ref(), room(window), lang, cx));
            parts.push(network_list(&networks, lang, cx));
        }
        self.scrolling(parts)
    }

    fn tip(&self, advice: WifiAdvice, lang: Lang, cx: &Context<Self>) -> AnyElement {
        let t = cx.theme();
        let text = match (advice, lang) {
            (WifiAdvice::Use5Ghz, Lang::En) => {
                "The same network is in reach on 5 GHz. Join it there: it is faster and less crowded.".to_string()
            }
            (WifiAdvice::Use5Ghz, Lang::Ro) => {
                "Aceeași rețea se prinde și pe 5 GHz. Conectează-te acolo: e mai rapidă și mai puțin aglomerată.".into()
            }
            (WifiAdvice::BetterChannel { current, suggested }, Lang::En) => {
                format!("Channel {current} is crowded here. Set the router to channel {suggested}, which is freer.")
            }
            (WifiAdvice::BetterChannel { current, suggested }, Lang::Ro) => {
                format!("Canalul {current} e aglomerat aici. Pune routerul pe canalul {suggested}, care e mai liber.")
            }
        };
        let open = matches!(advice, WifiAdvice::BetterChannel { .. }).then(|| {
            button(
                "open-router",
                lang.pick("Open the router", "Deschide routerul"),
            )
            .on_click(cx, self.act(|m, cx| m.open_router(cx)))
        });
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(16.))
            .py(px(10.))
            .rounded(px(10.))
            .bg(t.accent.opacity(if t.dark { 0.12 } else { 0.09 }))
            .child(icon("router", 19.0, t.good))
            .child(div().flex_1().min_w_0().line_height(px(21.)).child(text))
            .children(open)
            .into_any_element()
    }

    fn air(
        &self,
        band: Band,
        bands: &[Band],
        link: Option<&WifiLink>,
        (wide, high): (f32, f32),
        lang: Lang,
        cx: &Context<Self>,
    ) -> AnyElement {
        let t = cx.theme();
        let inside = wide.min(1180.0) - 2.0 * MARGIN - 2.0;
        let tall = (high - 440.0).clamp(230.0, 360.0);
        let own = link.filter(|l| l.band == band).map(|l| l.channel);
        let spectrum = self.spectrum.read(cx);
        let axis = axis(band).2.iter().map(|&channel| {
            let (x, y) = spectrum.channel_spot(channel, inside, tall);
            let ours = own == Some(channel);
            div()
                .absolute()
                .left(px(x - 20.))
                .top(px(y))
                .w(px(40.))
                .text_center()
                .text_size(px(13.))
                .text_color(if ours { t.good } else { t.dim })
                .when(ours, |d| d.font_weight(FontWeight::SEMIBOLD))
                .child(figures(channel.to_string()))
        });
        let names = spectrum
            .names(inside, tall)
            .into_iter()
            .map(|(hill, x, y)| {
                div()
                    .absolute()
                    .left(px(x - NAME_WIDTH / 2.0))
                    .top(px(y - 25.))
                    .w(px(NAME_WIDTH))
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .max_w_full()
                            .px(px(6.))
                            .rounded(px(5.))
                            .bg(t.panel.opacity(0.78))
                            .text_size(px(13.))
                            .line_height(px(19.))
                            .truncate()
                            .text_color(if hill.own { t.good } else { t.text })
                            .when(hill.own, |d| d.font_weight(FontWeight::SEMIBOLD))
                            .child(hill.name.clone()),
                    )
            });
        let page = cx.weak_entity();
        let choices: Vec<_> = bands.iter().map(|&b| (b, text::band(b, lang))).collect();
        let name = lang.pick("Band", "Bandă");
        let switch = (choices.len() > 1).then(|| {
            segmented(
                "band",
                name,
                84.0 * choices.len() as f32,
                &choices,
                band,
                cx,
                move |band, _, cx| {
                    page.update(cx, |page, cx| {
                        page.band = Some(band);
                        cx.notify();
                    })
                    .ok();
                },
            )
        });
        panel(cx)
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .min_h(px(54.))
                    .px(px(18.))
                    .child(heading(
                        lang.pick("Who shares the air", "Cine împarte aerul"),
                    ))
                    .children(switch),
            )
            .child(
                div()
                    .relative()
                    .h(px(tall))
                    .child(self.spectrum.clone())
                    .children(axis)
                    .children(names),
            )
            .into_any_element()
    }
}

fn unavailable(why: WifiUnavailable, lang: Lang, cx: &Context<Page>) -> impl IntoElement + use<> {
    let (name, note) = text::wifi_unavailable(why, lang);
    let action = match why {
        WifiUnavailable::NeedsLocation => Some((
            lang.pick("Open the location settings", "Deschide setările de locație"),
            "ms-settings:privacy-location",
        )),
        WifiUnavailable::RadioOff if cfg!(windows) => Some((
            lang.pick("Open the Wi-Fi settings", "Deschide setările Wi-Fi"),
            "ms-settings:network-wifi",
        )),
        _ => None,
    };
    let action = action.map(|(label, page)| {
        button("settings-page", label)
            .on_click(cx, move |_, _, cx| cx.open_url(page))
            .into_any_element()
    });
    ui::empty("wifi", name, note, action, cx)
}

fn describe(link: Option<&WifiLink>, lang: Lang) -> (SharedString, SharedString) {
    let Some(link) = link else {
        return (
            lang.pick("Not connected to Wi-Fi", "Neconectat la Wi-Fi")
                .into(),
            lang.pick(
                "The networks nearby are listed below.",
                "Rețelele din jur sunt mai jos.",
            )
            .into(),
        );
    };
    let title = if link.ssid.is_empty() {
        lang.pick("Hidden network", "Rețea ascunsă").into()
    } else {
        format!("{} {}", lang.pick("Connected to", "Conectat la"), link.ssid).into()
    };
    let mut parts = vec![
        format!("{} {}%", lang.pick("Signal", "Semnal"), link.signal_pct),
        text::band(link.band, lang).to_string(),
        format!("{} {}", lang.pick("channel", "canalul"), link.channel),
    ];
    parts.extend(link.generation.map(|g| format!("Wi-Fi {g}")));
    parts.extend(link.down_mbps.map(|down| {
        format!(
            "{} {}",
            lang.pick("link speed", "legătură de"),
            text::speed_text(down, lang)
        )
    }));
    (title, parts.join(", ").into())
}

fn network_list(networks: &[WifiNetwork], lang: Lang, cx: &Context<Page>) -> AnyElement {
    let t = cx.theme();
    let small = |text: SharedString, width: f32| {
        figures(text)
            .w(px(width))
            .flex_none()
            .text_right()
            .text_color(t.dim)
    };
    let head = div()
        .flex()
        .items_center()
        .gap(px(14.))
        .pb(px(8.))
        .text_size(px(13.5))
        .child(
            div()
                .flex_1()
                .text_color(t.dim)
                .child(lang.pick("Network", "Rețea")),
        )
        .child(small(lang.pick("Band", "Bandă").into(), 70.))
        .child(small(lang.pick("Channel", "Canal").into(), 60.))
        .child(small(lang.pick("Signal", "Semnal").into(), 190.));
    let row = |n: &WifiNetwork| {
        let name = if n.ssid.is_empty() {
            lang.pick("Hidden network", "Rețea ascunsă").to_string()
        } else {
            n.ssid.clone()
        };
        div()
            .flex()
            .items_center()
            .gap(px(14.))
            .h(px(42.))
            .border_t_1()
            .border_color(t.line)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_baseline()
                    .gap(px(8.))
                    .child(
                        strong(name)
                            .truncate()
                            .when(n.own, |d| d.text_color(t.good)),
                    )
                    .when(n.own, |d| d.child(dim(lang.pick("yours", "a ta"), cx))),
            )
            .child(small(text::band(n.band, lang).into(), 70.))
            .child(small(n.channel.to_string().into(), 60.))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(10.))
                    .w(px(190.))
                    .child(
                        div().flex_1().h(px(5.)).rounded_full().bg(t.sunken).child(
                            div()
                                .h_full()
                                .rounded_full()
                                .bg(if n.own { t.accent } else { t.dim.opacity(0.6) })
                                .w(relative(f32::from(n.signal_pct) / 100.0)),
                        ),
                    )
                    .child(
                        figures(format!("{}%", n.signal_pct))
                            .w(px(42.))
                            .text_right(),
                    ),
            )
    };
    panel(cx)
        .px(px(18.))
        .pt(px(12.))
        .pb(px(4.))
        .child(head)
        .children(networks.iter().map(row))
        .into_any_element()
}
