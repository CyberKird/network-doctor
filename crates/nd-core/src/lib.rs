//! Network Doctor engine. No UI dependencies and no text for the user: every
//! result is a number, an enum or an address, and the app words it. See API.md.

mod autostart;
mod boost;
mod demo;
mod diagnose;
mod dns;
mod engine;
mod history;
mod http;
mod job;
#[cfg(test)]
mod live;
mod log;
mod monitor;
mod ping;
mod repair;
mod secret;
#[cfg(test)]
mod slow_server;
mod speed;
mod store;
mod sys;
mod types;
mod update;
mod wifi;

pub use engine::{Engine, StartOptions, elevated_entry};
pub use job::{Cancel, Job};
pub use types::*;

/// A folder of its own for one test, emptied first and removed at the end.
#[cfg(test)]
pub(crate) fn test_dir(name: &str) -> TestDir {
    let dir = std::env::temp_dir().join(format!("nd-core-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a temporary folder");
    TestDir(dir)
}

#[cfg(test)]
pub(crate) struct TestDir(std::path::PathBuf);

#[cfg(test)]
impl std::ops::Deref for TestDir {
    type Target = std::path::Path;
    fn deref(&self) -> &std::path::Path {
        &self.0
    }
}

#[cfg(test)]
impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
