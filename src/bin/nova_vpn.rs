//! NOVAVPN binary entry point.
//!
//! Build with: cargo build --features vpn --bin nova-vpn
//! Run with:   cargo run --features vpn --bin nova-vpn -- <subcommand>

use nova::nova_vpn::cli::run_cli;
use std::process;

#[tokio::main]
async fn main() {
    if let Err(e) = run_cli().await {
        eprintln!("nova-vpn: {e}");
        process::exit(1);
    }
}
