#[cfg(not(target_arch = "wasm32"))]
use anyhow::Result;

#[cfg(not(target_arch = "wasm32"))]
fn main() -> Result<()> {
    #[cfg(feature = "recalc-formualizer")]
    if agent_spreadsheet::native_host::is_host_invocation() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()?;
        return runtime.block_on(async {
            agent_spreadsheet::native_host::run_if_requested().await?;
            Ok(())
        });
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(agent_spreadsheet::cli::run())
}

#[cfg(target_arch = "wasm32")]
fn main() {
    eprintln!("agent-spreadsheet is unsupported on wasm32 targets");
    std::process::exit(1);
}
