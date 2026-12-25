//! Settings and the engine's own data, each in one JSON file.

use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use crate::{
    boost::{LegacyBoost, Undo},
    log, secret,
    types::{Motion, Settings, Theme},
};

/// What the user does not edit, and would miss: some of it exists nowhere else.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Private {
    /// Encrypted by the system, or a note that the system keeps it.
    pub password: Option<String>,
    pub home: Option<Home>,
    /// By adapter id: the driver values from before the first boost.
    pub boosts: BTreeMap<String, Undo>,
    /// By adapter name, as version 4 saved them.
    pub legacy_boosts: BTreeMap<String, LegacyBoost>,
    pub net_watch_imported: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Home {
    pub gateway: std::net::Ipv4Addr,
    /// Half the world lives behind 192.168.1.1; this tells them apart.
    pub mac: Option<String>,
    /// The router has answered a DNS question at least once.
    #[serde(default)]
    pub has_dns: bool,
}

fn base_dir() -> Option<PathBuf> {
    let var = |name| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    if cfg!(windows) {
        var("APPDATA")
    } else if cfg!(target_os = "macos") {
        var("HOME").map(|h| h.join("Library/Application Support"))
    } else {
        var("XDG_CONFIG_HOME").or_else(|| var("HOME").map(|h| h.join(".config")))
    }
}

pub fn default_dir() -> PathBuf {
    base_dir().unwrap_or_else(std::env::temp_dir).join("NetworkDoctor")
}

/// Where version 4, the Electron app, keeps its data.
pub fn electron_dir() -> Option<PathBuf> {
    base_dir().map(|d| d.join("network-doctor"))
}

/// Written next to the target and renamed over it, so a crash leaves either the
/// old file or the new one.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let temp = path.with_extension("tmp");
    let mut file = File::create(&temp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    // On Windows an antivirus can hold the target open for a moment.
    for wait in [10, 50, 200] {
        if fs::rename(&temp, path).is_ok() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(wait));
    }
    fs::rename(&temp, path)
}

pub fn save<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    write_atomic(path, &serde_json::to_vec_pretty(value)?)
}

/// Takes what is valid. A value edited by hand into nonsense, or written by
/// another version, falls back to its default without dragging the rest along.
fn lenient<T: Default + Serialize + DeserializeOwned>(text: &str) -> Option<T> {
    let Value::Object(given) = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()? else {
        return None;
    };
    let mut base = serde_json::to_value(T::default()).ok()?;
    merge(&mut base, &mut Vec::new(), given, &|v| T::deserialize(v).is_ok());
    serde_json::from_value(base).ok()
}

/// Puts each value of `given` at `path` in `root` if the whole stays valid. Of
/// one that does not fit, the parts that do are still taken.
fn merge(
    root: &mut Value,
    path: &mut Vec<String>,
    given: serde_json::Map<String, Value>,
    valid: &dyn Fn(&Value) -> bool,
) {
    fn at<'a>(root: &'a mut Value, path: &[String]) -> Option<&'a mut serde_json::Map<String, Value>> {
        path.iter().try_fold(root, |v, key| v.get_mut(key))?.as_object_mut()
    }
    for (key, value) in given {
        let Some(place) = at(root, path) else { return };
        let before = place.insert(key.clone(), value.clone());
        if valid(root) {
            continue;
        }
        let inside = before.as_ref().is_some_and(Value::is_object);
        let Some(place) = at(root, path) else { return };
        match before {
            Some(v) => place.insert(key.clone(), v),
            None => place.remove(&key),
        };
        if let (true, Value::Object(parts)) = (inside, value) {
            path.push(key);
            merge(root, path, parts, valid);
            path.pop();
        }
    }
}

/// An antivirus or a backup can hold a file for a moment. Taking that for "no
/// file" would start over with defaults, and write them over the real data.
fn read_patiently(path: &Path) -> io::Result<Vec<u8>> {
    for wait in [20, 100, 400] {
        match fs::read(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                std::thread::sleep(std::time::Duration::from_millis(wait));
            }
            done => return done,
        }
    }
    fs::read(path)
}

/// None when there is no file. An unreadable one is copied aside first.
pub fn load<T: Default + Serialize + DeserializeOwned>(path: &Path) -> Option<T> {
    let text = match read_patiently(path) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(e) => {
            if e.kind() != io::ErrorKind::NotFound {
                log::line("settings", &format!("{}: {e}", path.display()));
            }
            return None;
        }
    };
    let value = lenient(&text);
    if value.is_none() {
        log::line("settings", &format!("{} is damaged, kept a copy", path.display()));
        let _ = fs::copy(path, path.with_extension("corrupt"));
    }
    value
}

/// Keeps numbers that end up in timers and quotas within reason.
pub fn sanitize(mut s: Settings) -> Settings {
    let m = &mut s.monitor;
    m.ping_seconds = m.ping_seconds.clamp(15, 300);
    if m.speed_minutes != 0 {
        m.speed_minutes = m.speed_minutes.clamp(5, 240);
    }
    s
}

/// Reads the data of version 4 and leaves it alone.
pub fn migrate(dir: &Path) -> Option<(Settings, Private)> {
    let text = fs::read_to_string(dir.join("settings.json")).ok()?;
    let old: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;

    let settings = Settings {
        theme: match old["theme"].as_str() {
            Some("light") => Theme::Light,
            Some("dark") => Theme::Dark,
            _ => Theme::System,
        },
        motion: match old["motion"].as_str() {
            Some("on") => Motion::On,
            Some("off") => Motion::Off,
            _ => Motion::System,
        },
        check_updates: old["autoUpdate"].as_bool().unwrap_or(true),
        ..Settings::default()
    };

    let mut private = Private::default();
    if let Some(kept) = old["routerPassword"].as_str() {
        let local_state = fs::read_to_string(dir.join("Local State")).unwrap_or_default();
        private.password =
            secret::load_electron(kept, &local_state).and_then(|p| secret::store(&p)).or_else(|| {
                log::line("migration", "the router password could not be read");
                // Kept so that the app can say so, instead of pretending there never was one.
                Some(String::new())
            });
    }
    for (name, settings) in old["boosts"].as_object().into_iter().flatten() {
        let Ok(settings) = serde_json::from_value(settings.clone()) else { continue };
        let power = serde_json::from_value(old["boostPower"][name].clone()).ok();
        private.legacy_boosts.insert(name.clone(), LegacyBoost { settings, power });
    }
    Some((settings, private))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{test_dir, types::Language};

    #[test]
    fn survives_a_round_trip_and_leaves_no_temporary_file() {
        let dir = test_dir("store");
        let path = dir.join("settings.json");
        let settings = Settings { theme: Theme::Dark, language: Language::Ro, ..Settings::default() };
        save(&path, &settings).unwrap();
        save(&path, &settings).unwrap();
        assert_eq!(load::<Settings>(&path), Some(settings));
        assert_eq!(fs::read_dir(&*dir).unwrap().count(), 1);
        assert_eq!(load::<Settings>(&dir.join("none.json")), None);
    }

    #[test]
    fn one_bad_value_does_not_cost_the_rest() {
        let s: Settings = lenient(
            "\u{feff}{\"theme\":\"blue\",\"motion\":\"off\",\"later\":1,\"check_updates\":\"yes\",\
             \"monitor\":{\"enabled\":true,\"ping_seconds\":1}}",
        )
        .unwrap();
        assert_eq!((s.theme, s.motion, s.check_updates), (Theme::System, Motion::Off, true));
        assert!(s.monitor.enabled && s.monitor.notify);
        assert_eq!(sanitize(s).monitor.ping_seconds, 15);

        let s: Settings =
            lenient(r#"{"monitor":{"enabled":true,"ping_seconds":"often","speed_minutes":60}}"#).unwrap();
        assert!(s.monitor.enabled, "one bad number does not switch the monitor off");
        assert_eq!((s.monitor.ping_seconds, s.monitor.speed_minutes), (30, 60));

        // The only record of the driver's own values.
        let p: Private =
            lenient(r#"{"home":{"gateway":"x"},"boosts":{"a":[{"keyword":"*EEE","value":"1"}],"b":7}}"#)
                .unwrap();
        assert_eq!((p.home, p.boosts.len(), p.boosts["a"].len()), (None, 1, 1));
    }

    #[cfg(windows)]
    #[test]
    fn a_file_held_for_a_moment_is_not_a_missing_one() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = test_dir("held");
        let path = dir.join("settings.json");
        save(&path, &Settings { theme: Theme::Dark, ..Settings::default() }).unwrap();
        let holder = fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(80));
            drop(holder);
        });
        assert_eq!(load::<Settings>(&path).map(|s| s.theme), Some(Theme::Dark));
        release.join().unwrap();
    }

    #[test]
    fn keeps_a_copy_of_a_damaged_file() {
        let dir = test_dir("damaged");
        let path = dir.join("data.json");
        fs::write(&path, "{\"password\":\"abc").unwrap();
        assert_eq!(load::<Private>(&path), None);
        assert_eq!(fs::read_to_string(dir.join("data.corrupt")).unwrap(), "{\"password\":\"abc");
    }

    #[test]
    fn takes_over_version_4_without_touching_it() {
        let dir = test_dir("electron");
        let text = r#"{"theme":"light","motion":"on","autoUpdate":false,"routerPassword":"AAAA",
            "boosts":{"Ethernet":[["Interrupt Moderation","Enabled"]],"Wi-Fi":[],"Bad":7},
            "boostPower":{"Wi-Fi":["SelectiveSuspend"]}}"#;
        fs::write(dir.join("settings.json"), text).unwrap();
        let (settings, private) = migrate(&dir).unwrap();
        assert_eq!(
            (settings.theme, settings.motion, settings.check_updates),
            (Theme::Light, Motion::On, false)
        );
        assert_eq!(private.password.as_deref(), Some(""), "there was one, but it cannot be read");
        assert_eq!(private.legacy_boosts.len(), 2);
        assert_eq!(private.legacy_boosts["Ethernet"].power, None);
        assert_eq!(
            private.legacy_boosts["Wi-Fi"].power.as_deref(),
            Some(&["SelectiveSuspend".to_owned()][..])
        );
        assert_eq!(fs::read_to_string(dir.join("settings.json")).unwrap(), text);
        assert_eq!(fs::read_dir(&*dir).unwrap().count(), 1);
        assert!(migrate(&dir.join("none")).is_none());
    }
}
