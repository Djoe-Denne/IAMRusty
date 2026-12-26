#[tokio::main]
async fn main() -> anyhow::Result<()> {
    security_invariants::require_run_env()?;
    // Heap-allocate the boot future: `run` exceeds clippy's large_futures limit.
    Box::pin(oodhive_monolith::runtime::run()).await
}
