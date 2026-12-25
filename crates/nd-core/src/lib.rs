//! Network Doctor engine. No UI dependencies and no text for the user: every
//! result is a number, an enum or an address, and the app words it. See API.md.

mod demo;
mod diagnose;
mod dns;
mod engine;
mod http;
mod job;
mod ping;
mod speed;
#[cfg(test)]
mod live;
mod sys;
mod tools;
mod types;

pub use engine::{Engine, StartOptions, elevated_entry};
pub use job::{Cancel, Job};
pub use types::*;
