//! Network Doctor engine. No UI dependencies and no text for the user: every
//! result is a number, an enum or an address, and the app words it. See API.md.

mod demo;
mod engine;
mod job;
mod tools;
mod types;

pub use engine::{Engine, StartOptions, elevated_entry};
pub use job::{Cancel, Job};
pub use types::*;
