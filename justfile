# Everything CI runs (.github/workflows/ci.yml runs these recipes one per job):
# the web bundles first (the binary embeds them), then formatting, all lints
# as errors, tests, docs, and the web pages.
check: web fmt-check clippy test doc web-check

fmt-check:
    cargo fmt --check

clippy:
    cargo clippy --all-targets --locked -- -D warnings

test:
    cargo nextest run --locked

doc:
    RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --document-private-items --locked

# Type-check, lint, format-check and test the TypeScript; no bundle (what the
# binary embeds) may close the <script> it is inlined into. Run `just web` first.
web-check:
    #!/usr/bin/env bash
    set -euo pipefail
    cd web
    npm run --silent check
    npx vitest run
    if grep -qi '</script' dist/*.js; then echo "a script contains </script"; exit 1; fi

# The web dependencies (`web-deps`), then web/*.ts bundled into web/dist,
# minified, with source maps beside them (not committed: building umstieg
# needs Node, see `build`).
web: web-deps
    cd web && npm run --silent build

# The web dependencies as web/package-lock.json pins them: `npm ci` in web/,
# unless web/node_modules is newer than the lock file (npm ci writes
# node_modules/.package-lock.json when done).
web-deps:
    #!/usr/bin/env bash
    set -euo pipefail
    cd web
    if [ ! node_modules/.package-lock.json -nt package-lock.json ]; then npm ci; fi

# The web bundles, then the release binary (target/release/umstieg), which embeds them.
build: web
    cargo build --release --locked

# Line coverage of the Rust code (HTML in target/llvm-cov/html) and of the web modules.
coverage: web
    cargo llvm-cov nextest --locked --html
    cargo llvm-cov report --summary-only
    cd web && npx vitest run --coverage

# Mutation testing: only exit 0 passes; a missed mutant (2), a timeout (3) or a
# failed baseline (4) fails. All Rust mutants (about an hour):
mutants:
    cargo mutants --no-shuffle

# Only the Rust mutants in lines changed since `base` (what CI gates PRs on).
mutants-diff base="origin/main":
    mkdir -p target && git diff "{{base}}..." > target/mutants.diff
    cargo mutants --no-shuffle --in-diff target/mutants.diff

# All mutants of the web helper modules (the DOM scripts aren't mutated).
web-mutants:
    cd web && npx stryker run

# Only the web helper mutants in lines changed since `base` (what CI gates PRs on).
web-mutants-diff base="origin/main":
    #!/usr/bin/env bash
    set -euo pipefail
    cd web
    read -ra helpers <<< "$(node -p "require('./stryker.config.json').mutate.join(' ')")"
    # Changed line ranges of the helpers, as Stryker's `file.ts:first-last`.
    ranges=$(git diff -U0 --no-color "{{base}}..." -- "${helpers[@]}" | awk '
        /^\+\+\+ / { file = substr($2, 7); next }  # "b/web/reach.ts" -> "reach.ts"
        /^@@ / {
            split(substr($3, 2), a, ",")
            n = (a[2] == "") ? 1 : a[2]
            if (n > 0) { printf "%s%s:%d-%d", sep, file, a[1], a[1] + n - 1; sep = "," }
        }')
    if [ -z "$ranges" ]; then echo "no web helper lines changed"; exit 0; fi
    echo "mutating $ranges"
    npx stryker run --mutate "$ranges"

# Renew src/db_stations.tsv, DB InfraGO's train stations (EVA number, name,
# DHID), by number: from its OpenStation dataset (CC0, daily, no key; a 310 MB
# XML file, compressed on the way), https://github.com/dbinfrago/openstation-docs.
db-stations:
    #!/usr/bin/env python3
    import os, re, subprocess
    import xml.etree.ElementTree as ET

    N = "{http://www.netex.org.uk/netex}"
    TABLE = "src/db_stations.tsv"
    url = "https://bahnhof.de/daten/netex"
    curl = subprocess.Popen(["curl", "-fsSL", "--compressed", url], stdout=subprocess.PIPE)
    rows = []
    for _, place in ET.iterparse(curl.stdout):
        if place.tag != N + "StopPlace":
            continue
        # Inline text of Name goes on 2027-04-01, its Text elements stay.
        name = next(t.text for t in place.iterfind(f"{N}Name/{N}Text") if t.get("lang") == "de")
        # The station's DHID is its parent's: its own is DB InfraGO's part of it.
        parent = place.find(N + "ParentSiteRef").get("ref")
        dhid = re.match(r"dhid:(de:\d{5}:\d+)", parent)
        for pair in place.iterfind(f"{N}keyList/{N}KeyValue"):
            if pair.findtext(N + "Key") == "EVA":
                rows.append((pair.findtext(N + "Value"), name, dhid[1] if dhid else ""))
        place.clear()
    if curl.wait() != 0:
        raise SystemExit("download failed")
    with open(TABLE + ".new", "w", encoding="utf-8") as table:
        table.writelines("\t".join(row) + "\n" for row in sorted(rows))
    os.replace(TABLE + ".new", TABLE)

fmt:
    cargo fmt
    cd web && npx prettier --write .
