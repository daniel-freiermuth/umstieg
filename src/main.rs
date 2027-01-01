mod bahn;
mod board;
mod cache;
mod checked;
mod complete;
mod db;
mod db_stations;
mod dead_ends;
mod departures;
mod efa;
mod fallback;
mod foreign_stations;
mod http;
mod keys;
mod motis;
mod openboards;
mod page;
mod plan;
mod plot;
mod reach;
mod rejseplanen;
mod rough;
mod search;
mod serve;
mod sj;
mod sketch;
mod sync;
mod text;
mod timetable;
mod trafikverket;
mod usable;
mod zone;

#[cfg(test)]
mod e2e_tests;
#[cfg(test)]
mod testkit;

use std::io::IsTerminal;
use std::net::SocketAddr;

use anyhow::Result;
use clap::{Parser, Subcommand};
use tracing_subscriber::EnvFilter;

/// Finds every public transport connection within limits, including those
/// journey planners hide, and plots them in the browser.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Route planner in the browser: a form for every option, results as the plot.
    Serve {
        /// Address to listen on.
        #[arg(long, default_value = "127.0.0.1:8080")]
        addr: SocketAddr,
        /// Searches run at the same time; more wait their turn (they load
        /// Transitous and the DB quota).
        #[arg(long, default_value_t = 1, value_parser = parallel)]
        parallel: usize,
        /// Services and contact used by every search; not settable from the page.
        #[command(flatten)]
        endpoints: search::Endpoints,
    },
}

/// `--parallel`: at most what a semaphore holds; tokio panics above.
fn parallel(s: &str) -> Result<usize, String> {
    let n: usize = s.parse().map_err(|e| format!("{e}"))?;
    let max = tokio::sync::Semaphore::MAX_PERMITS;
    if n <= max { Ok(n) } else { Err(format!("{n} is not in 0..={max}")) }
}

#[tokio::main]
async fn main() -> Result<()> {
    let Cli { command: Command::Serve { addr, parallel, endpoints } } = Cli::parse();
    // Operator logs on stderr (the journal under systemd), filtered by RUST_LOG.
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .with_writer(std::io::stderr)
        .with_ansi(std::io::stderr().is_terminal())
        .init();
    serve::serve(addr, parallel, endpoints).await
}

#[cfg(test)]
#[path = "main_tests.rs"]
mod tests;
