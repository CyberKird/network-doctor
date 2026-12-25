//! What lives longer than the window: the model, the icon next to the clock, and how the window
//! comes and goes.

use crate::{
    Options,
    bench::Bench,
    model::{Model, ModelEvent},
    shell::{self, Shell},
    sys,
    text::{self, ActiveLang as _, Lang},
    theme::{self, Theme},
    tray::{Tray, TrayEvent, TrayLook},
};
use gpui::{
    App, AppContext as _, Bounds, DisplayId, Entity, Global, Pixels, SystemNotification, Task,
    TitlebarOptions, Window, WindowAppearance, WindowBounds, WindowHandle, WindowOptions, point,
    px, size,
};
use nd_core::{MonitorState, Motion, Severity, Theme as ThemeChoice, WindowPlacement};
use std::{rc::Rc, time::Duration};

const NORMAL: (f32, f32) = (1080.0, 760.0);
const LEAST: (f32, f32) = (900.0, 660.0);

struct Running {
    model: Entity<Model>,
    window: Option<WindowHandle<Shell>>,
    opening: bool,
    tray: Option<Tray>,
    options: Rc<Options>,
    saving: Option<Task<()>>,
}

impl Global for Running {}

pub fn start(engine: nd_core::Engine, options: Options, cx: &mut App) {
    cx.text_system()
        .add_fonts(theme::fonts())
        .expect("the fonts of the app");
    cx.bind_keys(shell::keys());
    cx.bind_keys(crate::input::keys());
    cx.set_app_identity("com.cyberkird.networkdoctor", "Network Doctor");
    cx.set_global(Lang::En);
    cx.set_global(Theme::dark());

    let options = Rc::new(options);
    let fake = options.fake.clone();
    let model = cx.new(|cx| Model::new(engine, options.demo, fake, cx));
    let tray = Tray::new(&options.suffix()).map(|(tray, events)| {
        cx.spawn(async move |cx| {
            while let Ok(event) = events.recv().await {
                cx.update(|cx| on_tray(event, cx));
            }
        })
        .detach();
        tray
    });
    cx.set_global(Running {
        model: model.clone(),
        window: None,
        opening: false,
        tray,
        options: options.clone(),
        saving: None,
    });
    model.update(cx, |m, cx| {
        options.apply(m);
        cx.notify();
    });
    apply_look(cx);

    cx.observe(&model, |_, cx| update_tray(cx)).detach();
    cx.subscribe(&model, |_, event, cx| {
        if let ModelEvent::Alert { title, body } = event {
            cx.show_system_notification(SystemNotification {
                tag: "monitor".into(),
                title: title.clone(),
                body: body.clone(),
                actions: Vec::new(),
            });
        }
    })
    .detach();
    cx.on_system_notification_response(|_, cx| open_window(cx));
    // Probes on the map: only while somebody looks at it.
    crate::model::every(model.downgrade(), Duration::from_secs(5), cx, |cx| {
        cx.update(|cx| {
            let running = cx.global::<Running>();
            let (model, window) = (running.model.clone(), running.window);
            let looking = window.is_some_and(|w| w.is_active(cx) == Some(true));
            if looking && model.read(cx).screen == crate::model::Screen::Home {
                model.update(cx, |m, cx| m.check_if_older(4_500, cx));
            }
        });
    });
    cx.on_app_quit(|cx| {
        cx.global::<Running>().model.read(cx).engine.shutdown();
        async {}
    })
    .detach();

    model.update(cx, |m, cx| m.start(cx));
    update_tray(cx);
    if !options.tray {
        open_window(cx);
    }
}

fn on_tray(event: TrayEvent, cx: &mut App) {
    let model = cx.global::<Running>().model.clone();
    match event {
        TrayEvent::Open => open_window(cx),
        TrayEvent::Check => model.read(cx).engine.check_monitor_now(),
        TrayEvent::Quit => cx.quit(),
    }
}

/// The icon is there while the monitor runs, because then the app outlives its window.
fn update_tray(cx: &mut App) {
    let lang = cx.lang();
    let running = cx.global::<Running>();
    let Some(tray) = &running.tray else { return };
    let model = running.model.read(cx);
    if !model.settings.monitor.enabled {
        tray.hide();
        return;
    }
    let state = model.monitor.state;
    let severity = if state == MonitorState::Pending {
        Severity::Good
    } else {
        state.severity()
    };
    tray.show(TrayLook {
        tip: format!("Network Doctor: {}", text::monitor_state(state, lang).0),
        open: lang.pick("Open Network Doctor", "Deschide Network Doctor"),
        check: lang.pick("Check now", "Verifică acum"),
        quit: lang.pick("Quit", "Ieși"),
        severity,
    });
}

pub fn open_window(cx: &mut App) {
    let running = cx.global::<Running>();
    if let Some(window) = running.window
        && window
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
    {
        return;
    }
    if cx.global::<Running>().opening {
        return;
    }
    cx.global_mut::<Running>().opening = true;
    let (model, options) = {
        let running = cx.global::<Running>();
        (running.model.clone(), running.options.clone())
    };
    let saved = model.read(cx).settings.window;
    let quiet = options.background;
    let (window_bounds, display_id) = placement(options.bounds(), saved, cx);
    let window = WindowOptions {
        window_bounds: Some(window_bounds),
        display_id,
        titlebar: Some(TitlebarOptions {
            title: Some("Network Doctor".into()),
            appears_transparent: true,
            ..Default::default()
        }),
        window_min_size: Some(size(px(LEAST.0), px(LEAST.1))),
        focus: !quiet,
        // Whoever took the picture shows it, where it is in nobody's way.
        show: !quiet,
        // The measurements need the real rate even though the test window has no focus.
        inactive_frame_interval: if options.bench.is_some() {
            None
        } else {
            WindowOptions::default().inactive_frame_interval
        },
        app_id: Some("network-doctor".into()),
        ..Default::default()
    };
    let bench = options.bench.clone();
    let opened = cx.open_window(window, move |window, cx| {
        window.on_window_should_close(cx, |window, cx| closing(window, cx));
        cx.new(|cx| {
            let mut shell = Shell::new(model, window, cx);
            if let Some(plan) = bench {
                shell.bench = Some(Bench::new(plan));
                Bench::start(window, cx);
            }
            shell
        })
    });
    cx.spawn(async move |cx| {
        let window = opened.await;
        cx.update(|cx| {
            let running = cx.global_mut::<Running>();
            running.opening = false;
            match window {
                Ok(window) => {
                    running.window = Some(window);
                    if !quiet {
                        window
                            .update(cx, |_, window, _| window.activate_window())
                            .ok();
                    }
                }
                Err(error) => {
                    let model = running.model.clone();
                    let engine = model.read(cx).engine.clone();
                    engine.log("window", &format!("{error:#}"));
                    cx.quit();
                }
            }
        });
    })
    .detach();
}

/// With the monitor on, only the window goes away.
fn closing(window: &mut Window, cx: &mut App) -> bool {
    save_window(window, cx);
    let running = cx.global_mut::<Running>();
    running.window = None;
    let stays = running.tray.is_some();
    let model = running.model.clone();
    let (monitored, hinted) = {
        let settings = &model.read(cx).settings;
        (settings.monitor.enabled, settings.tray_hint_shown)
    };
    if !(stays && monitored) {
        cx.quit();
        return true;
    }
    if !hinted {
        let lang = cx.lang();
        cx.show_system_notification(SystemNotification {
            tag: "tray".into(),
            title: lang
                .pick(
                    "Network Doctor keeps watching",
                    "Network Doctor supraveghează în continuare",
                )
                .into(),
            body: lang
                .pick(
                    "You find it next to the clock. Right click it to quit.",
                    "Îl găsești lângă ceas. Clic dreapta pe el ca să ieși.",
                )
                .into(),
            actions: Vec::new(),
        });
        model.update(cx, |m, cx| {
            m.change_settings(|s| s.tray_hint_shown = true, cx)
        });
    }
    true
}

/// A moment after the last move, so dragging does not write to the disk all the time.
pub fn remember_window(window: &Window, cx: &mut App) {
    let handle = window.window_handle();
    let timer = cx.background_executor().timer(Duration::from_millis(800));
    let task = cx.spawn(async move |cx| {
        timer.await;
        handle
            .update(cx, |_, window, cx| save_window(window, cx))
            .ok();
    });
    if cx.has_global::<Running>() {
        cx.global_mut::<Running>().saving = Some(task);
    }
}

fn save_window(window: &Window, cx: &mut App) {
    let bounds = window.window_bounds();
    let maximized = matches!(
        bounds,
        WindowBounds::Maximized(_) | WindowBounds::Fullscreen(_)
    );
    let bounds = bounds.get_bounds();
    let placement = WindowPlacement {
        x: bounds.origin.x.into(),
        y: bounds.origin.y.into(),
        width: bounds.size.width.into(),
        height: bounds.size.height.into(),
        maximized,
    };
    let model = cx.global::<Running>().model.clone();
    if model.read(cx).settings.window != Some(placement) {
        model.update(cx, |m, _| {
            m.settings = m.engine.update_settings(|s| s.window = Some(placement))
        });
    }
}

/// The place it had, if enough of it is still on a monitor; otherwise the middle. The monitor has
/// to be named, or the window opens on the main one.
fn placement(
    wanted: Option<Bounds<Pixels>>,
    saved: Option<WindowPlacement>,
    cx: &App,
) -> (WindowBounds, Option<DisplayId>) {
    let displays = cx.displays();
    let screens: Vec<_> = displays.iter().map(|d| d.visible_bounds()).collect();
    let home = |bounds| reachable(bounds, &screens).map(|at| displays[at].id());
    if let Some(bounds) = wanted {
        return (WindowBounds::Windowed(bounds), home(bounds));
    }
    let centered = Bounds::centered(None, size(px(NORMAL.0), px(NORMAL.1)), cx);
    let Some(saved) = saved else {
        return (WindowBounds::Windowed(centered), None);
    };
    let bounds = Bounds::new(
        point(px(saved.x), px(saved.y)),
        size(px(saved.width.max(LEAST.0)), px(saved.height.max(LEAST.1))),
    );
    let display = home(bounds);
    let bounds = if display.is_some() { bounds } else { centered };
    let bounds = if saved.maximized {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    };
    (bounds, display)
}

/// The monitor on which the title bar can be grabbed: at least 120 by 40 pixels of it.
fn reachable(window: Bounds<Pixels>, screens: &[Bounds<Pixels>]) -> Option<usize> {
    let bar = Bounds::new(window.origin, size(window.size.width, px(40.)));
    screens
        .iter()
        .enumerate()
        .map(|(i, screen)| (i, screen.intersect(&bar).size))
        .filter(|(_, part)| part.width >= px(120.) && part.height >= px(40.))
        .max_by(|a, b| f32::from(a.1.width).total_cmp(&f32::from(b.1.width)))
        .map(|(i, _)| i)
}

/// Settings that follow the system may have changed while the window was in the back.
pub fn follow_system(cx: &mut App) {
    apply_look(cx);
}

/// Language, theme and motion from the settings, or from the system.
pub fn apply_look(cx: &mut App) {
    let model = cx.global::<Running>().model.clone();
    let settings = &model.read(cx).settings;
    let (language, choice, motion) = (settings.language, settings.theme, settings.motion);
    let dark = match choice {
        ThemeChoice::Dark => true,
        ThemeChoice::Light => false,
        ThemeChoice::System => {
            matches!(
                cx.window_appearance(),
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            )
        }
    };
    let lang = Lang::resolve(language, &sys::locale());
    let theme = if dark { Theme::dark() } else { Theme::light() };
    let calm = match motion {
        Motion::On => false,
        Motion::Off => true,
        Motion::System => sys::reduce_motion(),
    };
    cx.set_reduce_motion(calm);
    if cx.lang() != lang {
        cx.set_global(lang);
        cx.set_global(theme);
        cx.refresh_windows();
    } else if *cx.global::<Theme>() != theme {
        cx.set_global(theme);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    #[test]
    fn a_window_left_on_a_missing_monitor_is_not_restored_there() {
        let one = [area(0., 0., 1920., 1040.)];
        assert_eq!(reachable(area(200., 100., 1000., 700.), &one), Some(0));
        assert_eq!(reachable(area(1790., 100., 1000., 700.), &one), Some(0));
        assert_eq!(reachable(area(1850., 100., 1000., 700.), &one), None);
        assert_eq!(reachable(area(2500., 100., 1000., 700.), &one), None);
        assert_eq!(reachable(area(200., -60., 1000., 700.), &one), None);
        let two = [one[0], area(1920., 0., 1920., 1080.)];
        assert_eq!(reachable(area(2500., 100., 1000., 700.), &two), Some(1));
    }
}
