//! The Airlock engine: isolated browser sessions with an interface built for
//! language models instead of eyes.

#![recursion_limit = "256"]

mod account;
mod action;
mod blocklist;
mod config;
mod egress;
mod engine;
mod error;
mod keys;
pub mod mcp;
mod network;
mod redact;
mod secrets;
mod session;
mod snapshot;
mod tools;

pub use action::{ActOutcome, Observation, ObserveMode, ObserveOptions, Step, parse_web_url};
pub use airlock_vault as vault;
pub use config::{EngineConfig, VaultConfig, data_dir};
pub use engine::{Engine, OpenOptions};
pub use error::{Code, Error, Result};
pub use session::Session;
pub use tools::{ToolOutput, Toolbox};
