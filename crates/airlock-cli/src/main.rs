mod account;
mod history;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use airlock_core::{Engine, EngineConfig, Toolbox, data_dir, link, mcp};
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
    /// Look at what agents did.
    #[command(subcommand)]
    History(history::HistoryCommand),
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
    /// Do not use the Airlock app. Nothing sensitive can be approved then.
    #[arg(long)]
    standalone: bool,
    /// With --standalone: keep no record of what the agent does.
    #[arg(long)]
    no_history: bool,
}

/// Finds the running app, or starts it in the background if it is installed.
async fn app() -> Option<impl link::Stream> {
    let dir = data_dir();
    if let Some(s) = link::connect(&dir).await {
        return Some(s);
    }
    let exe = std::env::current_exe().ok()?;
    let app = exe.with_file_name(format!("airlock-app{}", std::env::consts::EXE_SUFFIX));
    if !app.is_file() {
        return None;
    }
    let mut cmd = std::process::Command::new(app);
    cmd.arg("--background")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    cmd.spawn().ok()?;
    for _ in 0..60 {
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        if let Some(s) = link::connect(&dir).await {
            return Some(s);
        }
    }
    None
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
            history_days: if a.no_history {
                0
            } else {
                EngineConfig::default().history_days
            },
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
            EnvFilter::try_from_env("AIRLOCK_LOG")
                .unwrap_or_else(|_| EnvFilter::new("warn"))
                // It reads the page all the time, and is only for measuring.
                .add_directive("airlock::probe=off".parse().expect("a directive")),
        )
        .init();
    match Cli::parse().command {
        Command::Mcp(a) => {
            if !a.standalone
                && let Some(s) = app().await
            {
                if a.chrome.is_some()
                    || a.headed
                    || a.allow_trackers
                    || a.no_history
                    || !a.private_hosts.is_empty()
                {
                    eprintln!(
                        "airlock: the app is running, so its settings apply, not these options"
                    );
                }
                link::relay(s, app, tokio::io::stdin(), tokio::io::stdout()).await;
                std::process::exit(0);
            }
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
        Command::History(command) => match history::run(command, EngineConfig::default()).await {
            Ok(true) => {}
            Ok(false) => std::process::exit(2),
            Err(e) => {
                eprintln!("airlock: {}", e.message);
                std::process::exit(1);
            }
        },
    }
    // A blocked stdin read would otherwise keep the runtime alive.
    std::process::exit(0)
}
