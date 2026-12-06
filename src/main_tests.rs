use clap::{CommandFactory, Parser};

use super::{Cli, Command};

// Origin: feature — clap definition is consistent, aac781a (exhaustive tests commit, no PR); data invented
#[test]
fn the_command_line_definition_is_consistent() {
    // Conflicting ids, flags on positionals, defaults outside value parsers…
    Cli::command().debug_assert();
}

// Origin: feature — serve takes its endpoints, e5a0505 (PR #140); data invented
#[test]
fn serve_takes_its_endpoints() {
    let cli =
        Cli::try_parse_from(["umstieg", "serve", "--addr", "127.0.0.1:8765", "--parallel", "2", "--efa", ""]).unwrap();
    let Command::Serve { addr, parallel, endpoints } = cli.command;
    assert_eq!(addr.port(), 8765);
    assert_eq!(parallel, 2);
    assert_eq!(endpoints.efa, "", "an empty EFA URL switches EFA off");
}

// Origin: feature — command-line search removed, browser only, e5a0505 (PR #140); data invented
#[test]
fn searches_come_from_the_page_not_the_command_line() {
    assert!(Cli::try_parse_from(["umstieg", "Mannheim Hbf", "Heidelberg Hbf"]).is_err());
    assert!(Cli::try_parse_from(["umstieg", "serve", "--extra-hours", "3"]).is_err());
    assert!(Cli::try_parse_from(["umstieg"]).is_err());
}

// Origin: bug — --parallel above Semaphore::MAX_PERMITS panicked at startup, 922f28e (PR #81, Flourish finding 6752); data invented
#[test]
fn serve_rejects_more_parallel_searches_than_a_semaphore_holds() {
    // tokio's Semaphore::new panics above MAX_PERMITS; the server would crash at startup.
    let max = tokio::sync::Semaphore::MAX_PERMITS;
    let Err(error) = Cli::try_parse_from(["umstieg", "serve", "--parallel", &(max + 1).to_string()]) else {
        panic!("--parallel above {max} accepted");
    };
    assert_eq!(error.kind(), clap::error::ErrorKind::ValueValidation, "{error}");
    let Command::Serve { parallel, .. } =
        Cli::try_parse_from(["umstieg", "serve", "--parallel", &max.to_string()]).unwrap().command;
    assert_eq!(parallel, max);
}
