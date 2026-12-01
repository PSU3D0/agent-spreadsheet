use agent_spreadsheet_mcp::{CliArgs, ServerConfig, run_server};
use clap::Parser;
use std::time::Duration;
use tracing_subscriber::EnvFilter;

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let result = runtime.block_on(async {
        #[cfg(feature = "recalc-formualizer")]
        if agent_spreadsheet::native_host::run_if_requested().await? {
            return Ok(());
        }
        init_tracing();
        let cli = CliArgs::parse();
        let config = ServerConfig::from_args(cli)?;
        run_server(config).await
    });
    // Bounded runtime shutdown avoids hanging on tokio::io::stdin()'s
    // uninterruptible blocking read thread when exiting on SIGTERM/SIGINT.
    runtime.shutdown_timeout(Duration::from_millis(250));
    result
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(true)
        .with_writer(std::io::stderr)
        .try_init();
}
