//! The agent in the app. It does the user's tasks with the models of AI providers, and works
//! in the browser through the same tools as an agent from outside: [`airlock_core::Toolbox`]
//! is all it has. So whatever the engine asks about, hides or refuses, it does here as well.

pub mod price;
pub mod wire;
