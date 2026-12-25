use super::Page;
use crate::{
    model::{Confirm, UpdateState},
    scene::governor::{Preference, Tier},
    text::{self, ActiveLang as _, Lang},
    theme::ActiveTheme as _,
    ui::{self, Kind, button, panel, row, segmented, strong, toggle},
};
use gpui::{AnyElement, Context, IntoElement, SharedString, div, prelude::*, px};
use nd_core::{Language, Motion, Theme as ThemeChoice};
use std::rc::Rc;

const SOURCE: &str = "https://github.com/CyberKird/network-doctor";
const CHOICE: f32 = 324.0;

impl Page {
    pub(super) fn settings(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let lang = cx.lang();
        let head = ui::screen_head(lang.pick("Settings", "Setări"), "", Vec::new(), cx);
        let parts = vec![
            head.into_any_element(),
            group("Router", self.router_rows(lang, cx), cx),
            group(
                lang.pick("Appearance", "Aspect"),
                self.look_rows(lang, cx),
                cx,
            ),
            group("Monitor", self.monitor_rows(lang, cx), cx),
            group(
                lang.pick("Version", "Versiune"),
                self.version_rows(lang, cx),
                cx,
            ),
        ];
        self.scrolling(parts)
    }

    fn router_rows(&self, lang: Lang, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let model = self.model.read(cx);
        let saved = model.password == Some(true);
        let note = if model.password_unreadable {
            lang.pick(
                "The saved one can no longer be read. Type it again.",
                "Cea salvată nu mai poate fi citită. Scrie-o din nou.",
            )
        } else if saved {
            lang.pick(
                "Saved, encrypted on this computer.",
                "Salvată criptat pe acest calculator.",
            )
        } else {
            lang.pick(
                "With it saved, the main button also copies it.",
                "Dacă o salvezi, butonul principal o și copiază.",
            )
        };
        let input = self.password.clone();
        let hidden = input.read(cx).is_hidden();
        let empty = input.read(cx).text().is_empty();
        let placeholder = if saved {
            lang.pick("Type a new one", "Scrie una nouă")
        } else {
            lang.pick("Router password", "Parola routerului")
        };
        input.update(cx, |input, _| input.set_placeholder(placeholder));
        let model = self.model.clone();
        let field = input.clone();
        let save = button("save", lang.pick("Save", "Salvează"))
            .disabled(empty)
            .on_click(cx, move |_, window, cx| {
                let password = field.read(cx).text().to_string();
                field.update(cx, |field, cx| field.reset(window, cx));
                model.update(cx, |m, cx| m.save_password(Some(password), cx));
            });
        let look = button(
            "look",
            if hidden {
                lang.pick("Show", "Arată")
            } else {
                lang.pick("Hide", "Ascunde")
            },
        )
        .kind(Kind::Quiet)
        .on_click(cx, move |_, _, cx| {
            input.update(cx, |input, cx| input.set_hidden(!hidden, cx))
        });
        let delete = saved.then(|| {
            button("forget", lang.pick("Delete", "Șterge")).kind(Kind::Quiet).on_click(
                cx,
                self.act(move |m, cx| {
                    m.confirm = Some(Confirm {
                        title: lang.pick("Delete the router password?", "Ștergi parola routerului?").into(),
                        body: lang
                            .pick(
                                "The main button will still open the router, but will not copy the password.",
                                "Butonul principal va deschide în continuare routerul, dar nu va mai copia parola.",
                            )
                            .into(),
                        action: lang.pick("Delete", "Șterge").into(),
                        danger: true,
                        run: Rc::new(|m, _, cx| m.save_password(None, cx)),
                    });
                    cx.notify();
                }),
            )
        });
        let control = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(div().w(px(180.)).child(self.password.clone()))
            .child(look)
            .child(save)
            .children(delete);
        let name = strong(lang.pick("Router password", "Parola routerului"));
        vec![row(name, note, control, true, cx).into_any_element()]
    }

    fn look_rows(&self, lang: Lang, cx: &Context<Self>) -> Vec<AnyElement> {
        let settings = self.model.read(cx).settings.clone();
        let graphics = self.model.read(cx).view.graphics;
        let system = lang.pick("System", "Ca sistemul");

        let model = self.model.clone();
        let languages = [
            (Language::System, system),
            (Language::En, "English"),
            (Language::Ro, "Română"),
        ];
        let name = lang.pick("Language", "Limbă");
        let language = segmented(
            "language",
            name,
            CHOICE,
            &languages,
            settings.language,
            cx,
            move |v, _, cx| {
                model.update(cx, |m, cx| m.change_settings(|s| s.language = v, cx));
            },
        );
        let model = self.model.clone();
        let themes = [
            (ThemeChoice::System, system),
            (ThemeChoice::Light, lang.pick("Light", "Luminoasă")),
            (ThemeChoice::Dark, lang.pick("Dark", "Întunecată")),
        ];
        let name = lang.pick("Theme", "Temă");
        let theme = segmented(
            "theme",
            name,
            CHOICE,
            &themes,
            settings.theme,
            cx,
            move |v, _, cx| {
                model.update(cx, |m, cx| m.change_settings(|s| s.theme = v, cx));
            },
        );
        let model = self.model.clone();
        let motions = [
            (Motion::System, system),
            (Motion::On, lang.pick("On", "Pornite")),
            (Motion::Off, lang.pick("Off", "Oprite")),
        ];
        let name = lang.pick("Animations", "Animații");
        let motion = segmented(
            "motion",
            name,
            CHOICE,
            &motions,
            settings.motion,
            cx,
            move |v, _, cx| {
                model.update(cx, |m, cx| m.change_settings(|s| s.motion = v, cx));
            },
        );
        let model = self.model.clone();
        let stage = self.stage.clone();
        let choices = [
            (Preference::Auto, "Auto"),
            (Preference::High, lang.pick("High", "Înalt")),
            (Preference::Economy, lang.pick("Economy", "Economic")),
            (Preference::Flat, lang.pick("No 3D", "Fără 3D")),
        ];
        let name = lang.pick("3D quality", "Calitate 3D");
        let quality = segmented(
            "quality",
            name,
            CHOICE,
            &choices,
            graphics,
            cx,
            move |v, window, cx| {
                stage.update(cx, |s, cx| s.set_preference(v, window, cx));
                model.update(cx, |m, cx| m.change_view(|view| view.graphics = v, cx));
            },
        );
        let stage = self.stage.read(cx);
        let drawn = match (stage.is_flat(), stage.tier()) {
            (true, _) | (_, Tier::Flat) => lang.pick("flat drawing", "desen 2D"),
            (_, Tier::Low) => lang.pick("economy", "economic"),
            (_, Tier::Medium) => lang.pick("medium", "mediu"),
            (_, Tier::High) => lang.pick("high", "înalt"),
        };
        let note = match lang {
            Lang::En => format!("Auto measures this computer and picks for it. Now: {drawn}."),
            Lang::Ro => format!("Auto măsoară calculatorul și alege potrivit. Acum: {drawn}."),
        };
        vec![
            row(
                strong(lang.pick("Language", "Limbă")),
                "",
                language,
                true,
                cx,
            )
            .into_any_element(),
            row(strong(lang.pick("Theme", "Temă")), "", theme, false, cx).into_any_element(),
            row(
                strong(lang.pick("Animations", "Animații")),
                "",
                motion,
                false,
                cx,
            )
            .into_any_element(),
            row(
                strong(lang.pick("3D quality", "Calitate 3D")),
                note,
                quality,
                false,
                cx,
            )
            .into_any_element(),
        ]
    }

    fn monitor_rows(&self, lang: Lang, cx: &Context<Self>) -> Vec<AnyElement> {
        let model = self.model.read(cx);
        let monitor = model.settings.monitor;
        let autostart = model.autostart;
        let entity = self.model.clone();
        let name = lang.pick("Monitor the connection", "Monitorizează conexiunea");
        let on = toggle(
            "monitor-on",
            name,
            monitor.enabled,
            false,
            cx,
            move |on, _, cx| {
                entity.update(cx, |m, cx| {
                    m.change_settings(|s| s.monitor.enabled = on, cx)
                });
            },
        );
        let mut rows = vec![
            row(
                strong(name),
                lang.pick(
                    "Closing the window leaves the app in the tray.",
                    "Când închizi fereastra, aplicația rămâne lângă ceas.",
                ),
                on,
                true,
                cx,
            )
            .into_any_element(),
        ];
        if !monitor.enabled {
            return rows;
        }
        let entity = self.model.clone();
        let name = lang.pick("Notifications", "Notificări");
        let notify = toggle(
            "notify",
            name,
            monitor.notify,
            false,
            cx,
            move |on, _, cx| {
                entity.update(cx, |m, cx| m.change_settings(|s| s.monitor.notify = on, cx));
            },
        );
        let note = lang.pick(
            "When the internet goes down and when it comes back.",
            "Când cade internetul și când revine.",
        );
        rows.push(row(strong(name), note, notify, false, cx).into_any_element());

        let entity = self.model.clone();
        let name = lang.pick("Start with the system", "Pornește odată cu sistemul");
        let start = toggle("autostart", name, autostart, false, cx, move |on, _, cx| {
            entity.update(cx, |m, cx| m.set_autostart(on, cx));
        });
        let note = lang.pick(
            "Hidden in the tray, without a window.",
            "Ascunsă lângă ceas, fără fereastră.",
        );
        rows.push(row(strong(name), note, start, false, cx).into_any_element());

        let entity = self.model.clone();
        let every = [
            (0, lang.pick("Never", "Niciodată")),
            (60, "1 h"),
            (30, "30 min"),
            (10, "10 min"),
        ];
        let name = lang.pick("Speed probes", "Probe de viteză");
        let chosen = every
            .iter()
            .map(|e| e.0)
            .find(|e| *e == monitor.speed_minutes)
            .unwrap_or(10);
        let probes = segmented(
            "probes",
            name,
            CHOICE,
            &every,
            chosen,
            cx,
            move |v, _, cx| {
                entity.update(cx, |m, cx| {
                    m.change_settings(|s| s.monitor.speed_minutes = v, cx)
                });
            },
        );
        let limit = u64::from(monitor.daily_limit_mb) * 1_000_000;
        let note = match (monitor.daily_limit_mb, lang) {
            (0, _) => lang
                .pick("About 2 MB each.", "Cam 2 MB fiecare.")
                .to_string(),
            (_, Lang::En) => format!(
                "About 2 MB each, at most {} a day.",
                text::data(limit, lang)
            ),
            (_, Lang::Ro) => format!(
                "Cam 2 MB fiecare, cel mult {} pe zi.",
                text::data(limit, lang)
            ),
        };
        rows.push(row(strong(name), note, probes, false, cx).into_any_element());
        rows
    }

    fn version_rows(&self, lang: Lang, cx: &Context<Self>) -> Vec<AnyElement> {
        let model = self.model.read(cx);
        let look = lang.pick("Check now", "Caută acum");
        let (note, label): (SharedString, &str) = match &model.update {
            UpdateState::Idle => (
                lang.pick("Not checked yet", "Nu s-a verificat încă").into(),
                look,
            ),
            UpdateState::Checking => (lang.pick("Checking", "Se verifică").into(), look),
            UpdateState::Latest => (
                lang.pick("This is the latest version", "Ai ultima versiune")
                    .into(),
                look,
            ),
            UpdateState::Available(u) => (
                match lang {
                    Lang::En => format!("Version {} is available", u.version),
                    Lang::Ro => format!("E disponibilă versiunea {}", u.version),
                }
                .into(),
                if u.installable {
                    lang.pick("Download", "Descarcă")
                } else {
                    lang.pick("Open the page", "Deschide pagina")
                },
            ),
            UpdateState::Downloading(u, percent) => (
                match lang {
                    Lang::En => format!("Downloading version {}: {percent}%", u.version),
                    Lang::Ro => format!("Se descarcă versiunea {}: {percent}%", u.version),
                }
                .into(),
                lang.pick("Downloading", "Se descarcă"),
            ),
            UpdateState::Ready(u, _) => (
                match lang {
                    Lang::En => format!(
                        "Version {} is ready. The app closes and opens again.",
                        u.version
                    ),
                    Lang::Ro => format!(
                        "Versiunea {} e gata. Aplicația se închide și se redeschide.",
                        u.version
                    ),
                }
                .into(),
                lang.pick("Install", "Instalează"),
            ),
            UpdateState::Failed(error) => (
                text::error(*error, lang).into(),
                lang.pick("Try again", "Încearcă din nou"),
            ),
        };
        let waiting = matches!(
            model.update,
            UpdateState::Checking | UpdateState::Downloading(..)
        );
        let offer = matches!(
            model.update,
            UpdateState::Available(_) | UpdateState::Ready(..)
        );
        let act = button("update", label)
            .busy(waiting)
            .kind(if offer { Kind::Primary } else { Kind::Neutral })
            .on_click(cx, self.act(|m, cx| m.act_on_update(cx)));
        let entity = self.model.clone();
        let name = lang.pick("Look for updates at start", "Caută actualizări la pornire");
        let auto = toggle(
            "auto-update",
            name,
            model.settings.check_updates,
            false,
            cx,
            move |on, _, cx| {
                entity.update(cx, |m, cx| m.change_settings(|s| s.check_updates = on, cx));
            },
        );
        let open = button("source", lang.pick("Open", "Deschide"))
            .icon("open")
            .on_click(cx, |_, _, cx| cx.open_url(SOURCE));
        let log = button("logs", lang.pick("Open the folder", "Deschide folderul"))
            .on_click(cx, self.act(|m, cx| cx.reveal_path(&m.engine.log_dir())));
        vec![
            row(
                strong(format!("Network Doctor {}", env!("CARGO_PKG_VERSION"))),
                note,
                act,
                true,
                cx,
            )
            .into_any_element(),
            row(
                strong(name),
                lang.pick(
                    "Nothing is downloaded or installed until you say so.",
                    "Nu se descarcă și nu se instalează nimic până nu vrei tu.",
                ),
                auto,
                false,
                cx,
            )
            .into_any_element(),
            row(
                strong(lang.pick("Log for support", "Jurnal pentru suport")),
                lang.pick(
                    "Errors with their details, no passwords.",
                    "Erorile cu detaliile lor, fără parole.",
                ),
                log,
                false,
                cx,
            )
            .into_any_element(),
            row(
                strong(lang.pick("Source code", "Cod sursă")),
                lang.pick("Free software, GPL-3.0", "Program liber, GPL-3.0"),
                open,
                false,
                cx,
            )
            .into_any_element(),
        ]
    }
}

fn group(name: &'static str, rows: Vec<AnyElement>, cx: &Context<Page>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(strong(name).pl(px(2.)).text_color(cx.theme().dim))
        .child(panel(cx).children(rows))
        .into_any_element()
}
