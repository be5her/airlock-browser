//! The Airlock engine: isolated browser sessions with an interface built for
//! language models instead of eyes.

#![recursion_limit = "256"]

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
mod session;
mod snapshot;
mod tools;

pub use action::{ActOutcome, Observation, ObserveMode, ObserveOptions, Step};
pub use config::{EngineConfig, data_dir};
pub use engine::{Engine, OpenOptions};
pub use error::{Code, Error, Result};
pub use session::Session;
pub use tools::{ToolOutput, Toolbox};
