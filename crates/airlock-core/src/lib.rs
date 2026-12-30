//! The Airlock engine: isolated browser sessions with an interface built for
//! language models instead of eyes.

#![recursion_limit = "256"]

mod account;
mod action;
pub mod approvals;
mod blocklist;
mod choose;
mod config;
mod control;
mod egress;
mod engine;
mod error;
mod guard;
pub mod history;
mod keys;
pub mod link;
pub mod mcp;
mod network;
pub mod recall;
mod redact;
mod relogin;
mod secrets;
mod session;
mod sign_in;
mod snapshot;
mod timing;
mod tools;
mod totp;

pub use action::{ActOutcome, Observation, ObserveMode, ObserveOptions, Step, parse_web_url};
pub use airlock_vault as vault;
pub use config::{EngineConfig, VaultConfig, data_dir};
pub use control::{Frame as ScreenFrame, Pause, SessionInfo, TabInfo, UserInput};
pub use engine::{Client, Engine, OpenOptions};
pub use error::{Code, Error, Result};
pub use guard::Kind;
pub use session::Session;
pub use sign_in::{Finish, SignedIn, sites_for};
pub use tools::{ToolOutput, Toolbox};
