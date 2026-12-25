//! Starting with the system, for the current user only.

use std::{io, path::Path};

/// Tells the app to show no window.
const ARGUMENT: &str = "--tray";

fn exe() -> io::Result<std::path::PathBuf> {
    // An AppImage runs from a mount that is gone after the next restart.
    match std::env::var_os("APPIMAGE") {
        Some(path) if cfg!(target_os = "linux") => Ok(path.into()),
        _ => std::env::current_exe(),
    }
}

#[cfg(windows)]
mod system {
    use windows_registry::CURRENT_USER;

    use super::*;

    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const NAME: &str = "Network Doctor";

    pub fn command(exe: &Path) -> String {
        format!("\"{}\" {ARGUMENT}", exe.display())
    }

    /// Only an entry for this very program counts; one left by another copy starts that copy.
    pub fn enabled() -> bool {
        let entry = CURRENT_USER.open(RUN).and_then(|k| k.get_string(NAME));
        exe().is_ok_and(|e| entry.is_ok_and(|v| v.eq_ignore_ascii_case(&command(&e))))
    }

    pub fn set(on: bool) -> io::Result<()> {
        let key = CURRENT_USER.create(RUN).map_err(io::Error::from)?;
        if on {
            key.set_string(NAME, command(&exe()?)).map_err(Into::into)
        } else if key.get_string(NAME).is_ok() {
            key.remove_value(NAME).map_err(Into::into)
        } else {
            Ok(())
        }
    }
}

#[cfg(unix)]
mod system {
    use std::{fs, path::PathBuf};

    use super::*;

    const ID: &str = "com.cyberkird.networkdoctor";

    fn file() -> Option<PathBuf> {
        let home = PathBuf::from(std::env::var_os("HOME")?);
        Some(if cfg!(target_os = "macos") {
            home.join(format!("Library/LaunchAgents/{ID}.plist"))
        } else {
            let config = std::env::var_os("XDG_CONFIG_HOME").map_or(home.join(".config"), PathBuf::from);
            config.join(format!("autostart/{ID}.desktop"))
        })
    }

    pub fn command(exe: &Path) -> String {
        let exe = exe.display().to_string();
        if cfg!(target_os = "macos") {
            let exe = exe.replace('&', "&amp;").replace('<', "&lt;");
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\
                 <key>Label</key><string>{ID}</string><key>RunAtLoad</key><true/>\
                 <key>ProgramArguments</key><array><string>{exe}</string><string>{ARGUMENT}</string></array>\
                 </dict></plist>\n"
            )
        } else {
            let exe = exe.replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%");
            format!("[Desktop Entry]\nType=Application\nName=Network Doctor\nExec=\"{exe}\" {ARGUMENT}\n")
        }
    }

    pub fn enabled() -> bool {
        let entry = file().and_then(|f| fs::read_to_string(f).ok());
        exe().is_ok_and(|e| entry.is_some_and(|t| t == command(&e)))
    }

    pub fn set(on: bool) -> io::Result<()> {
        let file = file().ok_or(io::ErrorKind::NotFound)?;
        if on {
            crate::store::write_atomic(&file, command(&exe()?).as_bytes())
        } else if file.exists() {
            fs::remove_file(file)
        } else {
            Ok(())
        }
    }
}

pub use system::{enabled, set};

#[cfg(test)]
mod tests {
    use super::*;

    /// Nothing here writes: the real entry belongs to the user.
    #[test]
    fn starts_hidden_and_survives_spaces() {
        let command = system::command(Path::new("/Program Files/Network Doctor/app"));
        assert!(command.contains(ARGUMENT));
        if cfg!(windows) {
            assert_eq!(command, "\"/Program Files/Network Doctor/app\" --tray");
        }
        assert!(!enabled(), "the test program is not registered");
    }
}
