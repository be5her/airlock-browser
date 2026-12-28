mod account;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use airlock_core::{Engine, EngineConfig, Toolbox, mcp};
use clap::{Args, Parser, Subcommand};
use tracing_subscriber::EnvFilter;

/// Airlock: let AI act on the web without handing over the keys.
#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Serve the agent tools over MCP on stdin/stdout.
    Mcp(EngineArgs),
    /// Manage the accounts agents may use.
    Account {
        /// Browser binary; found automatically when omitted.
        #[arg(long, env = "AIRLOCK_CHROME", global = true)]
        chrome: Option<PathBuf>,
        /// Host that may resolve to a private or loopback address. Repeatable.
        #[arg(long = "allow-private-host", value_name = "HOST", global = true)]
        private_hosts: Vec<String>,
        #[command(subcommand)]
        command: account::AccountCommand,
    },
}

#[derive(Args)]
struct EngineArgs {
    /// Browser binary; found automatically when omitted.
    #[arg(long, env = "AIRLOCK_CHROME")]
    chrome: Option<PathBuf>,
    /// Show the browser windows.
    #[arg(long)]
    headed: bool,
    /// Host that may resolve to a private or loopback address. Repeatable.
    #[arg(long = "allow-private-host", value_name = "HOST")]
    private_hosts: Vec<String>,
    /// Let trackers and ads load.
    #[arg(long)]
    allow_trackers: bool,
}

impl From<EngineArgs> for EngineConfig {
    fn from(a: EngineArgs) -> Self {
        Self {
            executable: a.chrome,
            headless: !a.headed,
            private_hosts: a
                .private_hosts
                .iter()
                .map(|h| h.to_ascii_lowercase())
                .collect(),
            block_trackers: !a.allow_trackers,
            ..Default::default()
        }
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    // stdout belongs to the protocol.
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            EnvFilter::try_from_env("AIRLOCK_LOG").unwrap_or_else(|_| EnvFilter::new("warn")),
        )
        .init();
    match Cli::parse().command {
        Command::Mcp(a) => {
            let engine = Engine::new(a.into());
            let tools = Arc::new(Toolbox::new(engine.clone()));
            let served = tokio::select! {
                r = mcp::serve(tools, tokio::io::stdin(), tokio::io::stdout()) => r,
                _ = tokio::signal::ctrl_c() => Ok(()),
            };
            engine.shutdown().await;
            if let Err(e) = served {
                eprintln!("airlock: {e}");
                return ExitCode::FAILURE;
            }
        }
        Command::Account {
            chrome,
            private_hosts,
            command,
        } => {
            let cfg = EngineConfig {
                executable: chrome,
                private_hosts,
                ..Default::default()
            };
            if let Err(e) = account::run(command, cfg).await {
                eprintln!("airlock: {}", e.message);
                std::process::exit(1);
            }
        }
    }
    // A blocked stdin read would otherwise keep the runtime alive.
    std::process::exit(0)
}
