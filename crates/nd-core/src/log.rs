//! A small local file with what went wrong. Callers pass errors and exit
//! codes, never settings or passwords.

use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock, PoisonError},
};

const MAX_BYTES: u64 = 256 * 1024;
/// So that one failure cannot fill the file.
const MAX_LINE: usize = 2000;

static FOLDER: OnceLock<PathBuf> = OnceLock::new();

/// The first folder given stays for the life of the process.
pub fn init(folder: PathBuf) {
    // The tests share one process, and each removes its own folder.
    if !cfg!(test) {
        let _ = FOLDER.set(folder);
    }
}

pub fn line(area: &str, detail: &str) {
    if let Some(folder) = FOLDER.get() {
        write(folder, area, detail);
    }
}

#[cfg(windows)]
pub fn os_error(area: &str, step: &str) {
    line(area, &format!("{step}: {}", std::io::Error::last_os_error()));
}

fn write(folder: &Path, area: &str, detail: &str) {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    let file = folder.join("network-doctor.log");
    if fs::metadata(&file).is_ok_and(|m| m.len() > MAX_BYTES) {
        let _ = fs::rename(&file, folder.join("network-doctor.old.log"));
    }
    let text: String =
        detail.lines().map(str::trim).collect::<Vec<_>>().join(" | ").chars().take(MAX_LINE).collect();
    // A full or read-only disk must not turn one error into two.
    let _ = fs::create_dir_all(folder)
        .and_then(|()| OpenOptions::new().create(true).append(true).open(&file))
        .and_then(|mut f| {
            writeln!(f, "{} [{area}] {text}", jiff::Timestamp::now().strftime("%Y-%m-%dT%H:%M:%SZ"))
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_line_each_and_two_small_files() {
        let folder = crate::test_dir("log");
        write(&folder, "test", "first\r\n  second");
        let text = fs::read_to_string(folder.join("network-doctor.log")).unwrap();
        assert!(text.ends_with("Z [test] first | second\n"), "{text}");
        for _ in 0..400 {
            write(&folder, "test", &"x".repeat(5000));
        }
        let sizes: Vec<_> =
            fs::read_dir(&*folder).unwrap().map(|f| f.unwrap().metadata().unwrap().len()).collect();
        assert_eq!(sizes.len(), 2);
        assert!(sizes.iter().all(|s| *s < 300_000), "{sizes:?}");
    }
}
