//! The binary embeds the pages' bundles from `web/dist/` (`src/page.rs`),
//! which aren't committed: `just web` builds them (Node). Without them the
//! build stops here, saying so, instead of at an `include_str!`.

use std::fmt;
use std::path::Path;

const BUNDLES: [&str; 3] = ["web/dist/plot.js", "web/dist/form.js", "web/dist/progress.js"];

/// Shown as is by Cargo: a build script's error is printed with `Debug`.
struct Missing;

impl fmt::Debug for Missing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("web/dist is missing: run `just web`")
    }
}

fn main() -> Result<(), Missing> {
    for bundle in BUNDLES {
        println!("cargo::rerun-if-changed={bundle}");
    }
    if BUNDLES.iter().all(|b| Path::new(b).is_file()) { Ok(()) } else { Err(Missing) }
}
