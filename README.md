# <img src="web/logo.svg" alt="" width="40" align="center"> umstieg

Finds every public transport connection within limits — including the ones
journey planners hide —, lists the best of them and draws all of them, in the
browser.

Planners return only the Pareto set (departure, arrival, changes) and drop
everything else, e.g. a trip that waits longer at a change for the same final
train. Open timetables can also be wrong: DELFI, the source behind Transitous
and gtfs.de, routes ICE 378 via Frankfurt Hbf, while DB runs it via Frankfurt
Süd. `umstieg` builds its own small timetable, finds everything any connection
within the limits uses and draws it; the page lists the connections no other
one beats on departure, arrival, changes *and* worst buffer at a change (up to
90 minutes: more counts as enough) — so leaving earlier for the same train with
40 minutes to change instead of 4 stays.

```sh
umstieg serve                     # http://127.0.0.1:8080/
umstieg serve --addr 127.0.0.1:8765 --parallel 1 --contact you@example.org
```

The search options (`--window`, `--missed-by`, …) are the fields of the
search form; the error messages name them so. A listed connection reads, e.g.
Mannheim Hbf → København H:

```
06:39 CEST → 17:42 CEST  11h03  2×  min 42m
06:39 CEST (+1) ICE 378 → 07:15 CEST (+2) Frankfurt (Main) Südbahnhof ‖49m‖ 08:04 CEST (+12) ICE 2558 + ICE 76 → 11:51 CEST Hamburg Hbf ‖42m‖ 12:33 CEST (+5) RJ 384 → 17:42 CEST (+4) København H
```

`‖42m‖` is the buffer at a change, `⚠` marks buffers below `--min-transfer`,
`(+5)` live delays. `‖missed 2m✗‖` is a change the times (planned or live) miss by
that much: `--missed-by` (default 5 min, 0 = off) lists those too, since a train
may still wait or delays shift; they come after all feasible ones, under "Only
if a train waits", and their fallbacks show what still works.

Times are in `--time-zone` (the form fills in the browser's; without one, the
server's, from `TZ` or `/etc/localtime`, named by `/etc/timezone` where it is a
copy rather than a link and that name's rules are the copy's, or from
`/etc/timezone` where there is no `/etc/localtime`), both `--at` as given and
every time shown, and each shown time names its zone (`06:39 CEST`). Zone
rules come from the system's tzdb (`/usr/share/zoneinfo`), so a tzdata update
applies without a rebuild.

A selected connection shows, for every change, up to three fallbacks if the
next train is missed: connections leaving within 2 h with at most 3 changes,
cut where they catch a train of the plan again ("back on plan"), e.g.

```
If the change at Hamburg Hbf is missed:
• 12:42 CEST S1 (41618) → 12:54 CEST Altona ‖14m‖ 13:08 CEST RJ 384 (back on plan) · arrive 22:05 CEST (+0m)
• 12:52 CEST S1 (41620) → 13:04 CEST Altona ‖4m⚠‖ 13:08 CEST RJ 384 (back on plan) · arrive 22:05 CEST (+0m)
```

### Plot

The result is an interactive time–distance diagram
(a Marey chart generalised to a network): x is time, y a fixed height per
station with the goal at the bottom. Drawn is everything on some connection
within the limits, listed or not, and on the fallbacks of every change those
can make (what to do when a change is missed: later trains, other routes),
each stretch once: riding in one colour per
train (follow a train across all connections), waiting as a thin horizontal
line (merged per station; a change red below `--min-transfer`), walking dotted.
The page carries this network once, so it stays small however many
connections there are (Frankfurt Süd → Hamburg, an hour: 396 000, 0.2 MB). Later departures of the same route
run parallel, faster trains are steeper and overtake slower ones.

Hovering only previews: it highlights what is reachable through the point under
the mouse and names the listed connections there. On a flat line at a station
(waiting, or in a train standing there; one target per continuous stay, nothing
stacks) that is every connection arriving by then, up to the station, and every
one leaving from then on, from the station, later departures included. On a
ride it is the train itself, what could lead onto it (arriving at an earlier
stop by its departure there) and what it leads to (leaving a later stop from
its arrival there on).
Reachability is transitive over everything plotted, so changes no listed
connection makes count too (ICE 774 to Kassel, then ICE 772). Station names on
the axis work the same way: hovering shows every connection touching the
station and what is reachable through it at any time.

The side panel lists the best connections by departure; hovering one previews
it, clicking selects it. Clicking a line or station name picks it: picks are
shown at the top of the side panel, and clicking a pick (or its line again)
removes it. The list then narrows to the best connections passing every pick,
also ones beaten overall (marked so): picking
ICE 593 Ulm → Augsburg lists the 09:21 via Stuttgart, adding ICE 374 Freiburg →
Offenburg the 08:55 via Mannheim, which the 09:21 beats. The page finds them
itself, over the drawn network, by McRAPTOR (`web/raptor.ts`, round k boards
the k-th train): the best by departure, arrival, changes and worst buffer
within the window, travel time, changes and changes missed by a little. No
path rules beyond those: the criteria rule out loops and detours, except a
connection coming back to its start (the origin, or where its first train is
boarded), which would leave within the window though it really starts later.
And missed changes don't add up: a train is caught at most `--missed-by`
before the latest time the connection has reached, not its last arrival, and
a change's buffer counts from there too (else changing from one S1 to the one
before it, station by station, missed each change by 5 minutes and ended up 20
behind). The server's passes keep to the same rule.
So it also lists walking to the same train's next stop, or riding ahead to
catch it further on, where that leaves later. Of connections alike in all four
criteria (the same trains, changing at another station) it lists one; a pick
of the other finds that. If one is left it is selected. Without picks the
page lists the best of all, found the same way when it opens. A connection's
fallbacks are found in the page too, when it is selected (`web/fallback.ts`,
the server's rules), over the network, which holds every fallback's
stretches. The
highlight is what is reachable through every pick; it and the other listed
connections fade to 30 % once one is selected or previewed. Picks stay marked
with an orange band. With picks, hovering shows the highlight through the
picks and the hovered line together, and counts the listed connections passing
it as without picks ("2 of the listed connections"), the others faded; the
click finds the best connections through it. On a pick, hovering shows what
removing it leaves. What the picks' highlight leaves grey can be
neither hovered nor picked; station names it doesn't touch fade and are blocked alike.
`Esc` or clicking the background clears picks and selection. The selection gets its changes
labelled and its fallbacks drawn dashed in train colours, starting with a
dotted wait from the missed departure; hovering a fallback stretch names it and
every fallback using it.

The mouse wheel zooms around the pointer (`Shift`: time only, `Alt`: height
only), dragging pans, two fingers on a touch screen zoom (spread sideways: time,
up and down: height), double-click or "Reset zoom" shows everything again. On a
phone the plot sits above the lists.
Station labels and time ticks follow the zoom.

The station height is chosen in the page (`Height`); `remaining-time` is
shown first. Stations without a height in a metric (no coordinates for the
distance ones, goal unreachable) are left out of it:

| Metric | Height | Equidistant lines |
|---|---|---|
| `remaining-time` (default) | fastest possible remaining ride time, ignoring waits: fastest ride per stretch (planned or live, whichever is shorter) from any train at any time, every stretch counted both ways | network-based; no ride or walk rises or falls more than it lasts (at most 45°, exactly 45° down on the fastest train), so a detour climbs gently instead of jumping where the timetable lacks the trains back; no single connection explains a height |
| `fastest-real` | duration of the fastest real journey from there, waits included, at any departure in the timetable | each height is a connection one can look up; riding can run flat or rise where connections are poor |
| `hyperbolic` | (d_goal − d_start + D) / 2 | hyperbolas, start and goal as foci |
| `axis` | distance left along the start–goal axis (from d_start² − d_goal²) | straight lines perpendicular to the axis |
| `ratio` | d_goal / (d_start + d_goal) | Apollonius circles |

With geographic metrics, riding sideways to the axis looks flat and moving away
from the goal goes up (e.g. København → Malmö on the way to Göteborg).

### Searching

The search form has every search option (generated from them, so new ones
appear by themselves), but not the services and contact (`--api`, `--efa`,
`--contact`), which `umstieg serve` takes and uses for every search; the page
can't change them. Stations are chosen from Transitous's suggestions as one
types, each with its municipality (a bus stop "Markaryd" lies in Ödeshögs
kommun, 200 km from Markaryd station): a field shows "✓ found" once its text
names one exactly, and the search can't start before every station is chosen
(vias become removable chips). The chosen stop's id goes with the search, so it
runs from exactly that stop, not from the best match for the name. The time
zone is the browser's, filled in next to the time (changeable): the search and
its plot are in the user's time, whatever zone the server runs in.
Submitting opens the search's own link (`/search?from=…&to=…&at=…`), which
shows its progress, updated at least every few seconds (requests sent so far,
DB's per-minute limit being waited for), then the plot, whose "← Change search" link returns to the form with the same
settings. Behind the progress, blurred, the page draws what the search has
seen so far, time across and the distance left along the line from start to
goal down (the plot's `axis` heights): every train an answer names (Transitous
and EFA routes, DB and Trafikverket boards and runs) as it comes in, each
station circled while it is asked about, its asked hours staying tinted. Once
the timetable is built, it replaces those trains and glides onto the plot's
`remaining-time` heights; trains whose stops are then asked of Transitous
light up. A poll's news is drawn one by one over the second until the next,
so nearly every request moves something. The link is a permalink: opened again, it shows the same search's
plot while the server keeps it, and runs the search again after that (with the
same results, schedules unchanged; a failed search always runs again). A link
whose time is relative (no `at`: now; `at=HH:MM`: today) leads on to the link
with that date and time, so opened tomorrow it runs tomorrow's search instead
of showing today's. "Search again without cached answers", under Options →
Advanced, runs the search anew even while the server keeps it, asking
Transitous, EFA and SJ again instead of reusing their answers from the last 10
minutes, and then shows the usual link; while
the link's search still runs, it shows that one instead of starting another. The plot
page carries the drawing; the page finds the connections in it (a night
search can have 190 000). The plot's ⓘ also says
what the search did (the timetable built, the rough routes' change stations,
the requests sent) and where the data comes from. Searches
beyond `--parallel` wait their turn: each loads
Transitous and the DB quota. The last 20 results stay available. There is no
login; put it behind an authenticating proxy before exposing it.

Logs go to stderr (the journal under systemd), filtered by `RUST_LOG`. The
server logs at `info` by default: startup, each search asked, done (with its
duration) or failed (with the error), its warnings, and the requests it sent
per service plus time spent waiting for the DB quota. `RUST_LOG=umstieg=debug`
adds every request to Transitous, EFA and DB (URL, status, attempt, duration)
and cache hits; `RUST_LOG=debug` also every request to the server itself.

## How it works

The work is split in two, each defined without reference to how it is
computed:

- **The server finds the network:** every ride, wait and walk that *some*
  connection within the limits uses (window, travel time, changes, missed by,
  walks; below), plus the stretches of every change's fallbacks. It lists no
  connections and compares none. Exact and complete, with no effort cap:
  round-based passes from the origin and back from the destination decide
  each step (step 3; `src/reach.rs`).
- **The page finds the best connections over that network:** those no other
  beats on departure, arrival, changes and worst buffer (Pareto), meeting
  every pick, by McRAPTOR (`web/raptor.ts`): the list when the plot opens,
  again on each click of a line or station, and a selected connection's
  fallbacks.

Both follow the same rules: the limits, missed changes counted from the
latest time reached, walks of several footpaths in a row, never back to the
origin, and no other path rules (no "no station twice", no detour rule). So
the network is exactly what the page's search can use. Both are checked
against a brute force trying every path on random timetables.

Not yet alike: the page's fallback search (`web/fallback.ts`, over
`web/best.ts`) still keeps "no station twice", and the page's McRAPTOR rides
on past the destination where the server's passes end the ride.

1. **Rough routes** (MOTIS/Transitous): the planner's answers, plus
   origin → hub and hub → destination halves for the stations where those
   answers change trains. They pick the corridor.
2. **Timetable** (DB Timetables API): hourly boards for every station where a
   rough route boards or leaves a train (`--all-stops`: every stop of those
   trains, about three times the requests), plus stations where DB long-distance
   trains call before the next corridor station (this finds Frankfurt Süd).
   Trains are joined across boards by DB's run id, live changes applied.
   Live times that contradict each other are put right: a stop without live
   data gets the last known delay, and a delay shrinks by at most a quarter of
   a stretch's planned time (DB has no forecasts abroad, so IC 5762 left
   Padborg 34 minutes late and was "on time" in Kolding, 55 minutes later).
   `--planned` ignores delays (planned times only); DB's latest schedule —
   cancellations, diversions, extra trains — still applies.
   MOTIS trains are merged in by number or identical times; DB wins where it
   has data, MOTIS fills the rest (abroad, buses). Without DB (past days,
   abroad), copies of a train from Transitous and EFA become one by number;
   EFA's times win, and the other copy only adds stops where both agree on the
   stops around them (Transitous had ICE 273 22 minutes late at Mannheim).
   Stations from different feeds are unified by EVA number, Trafikverket
   signature, name or distance (< 300 m from any of its platforms, so
   Heidelberg Hbf's coach stop out front joins it; a stop joining by distance
   doesn't extend that reach); names compare without words for "station"
   ("Landskrona St.", "Landskrona station") and with "Central" as "C". DB's
   EVA number is the one the stop id carries, else DB's station of the same
   name ("Padborg st" for Transitous's "Padborg St."), not a bus stop of the
   place ("Padborg St. (togbus)", whose board has no trains). A station goes
   by the name of the first train stop seen there, not a bus stop's, and in
   Sweden by Trafikverket's ("Malmö C").

   In Sweden, [Trafikverket](https://api.trafikinfo.trafikverket.se) has
   every train with planned, forecast and actual times, and a train's whole
   run in one request. Its boards are fetched for the corridor's Swedish
   stations (matched by position, < 600 m), then the runs of every train on
   them. Near the line between origin and destination, stations where those
   long-distance and regional runs come from three or more directions
   (junctions such as Alvesta; up to 12) and where they start or end (termini,
   nearest the destination first; up to 6) get their boards and their trains'
   runs too: Karlskrona, where the Öresundståg from Karlshamn ends, brings the
   Krösatåg from Emmaboda. Göteborg → Karlshamn then has SJ Regional 319 via
   Alvesta or Emmaboda, which no planner answer shows. Trafikverket's runs count like DB's: their
   times win, Transitous's copies are merged into them, German stops are left
   to DB. Trafikverket announces trains about two weeks ahead; past that, the
   same two rounds use Transitous's departures with their following stops
   (`stoptimes` with `fetchStops`, one request per station) and the report
   says so.
3. **What the connections use**: every ride, wait and walk some connection
   within these limits uses, found without listing the connections:
   - departure inside `--window`, travel time ≤ fastest + `--extra-hours`
     (the fastest leaving in the window with at most `--max-changes` changes;
     only if none makes every change, the fastest missing one by up to
     `--missed-by`); a connection may start with a walk to a nearby stop
     (Göteborg Central to the bus terminal next door) and then leaves when the
     walk starts,
   - at most `--max-changes` changes, any transfer time (short ones flagged;
     missed by up to `--missed-by` counted too, from the latest time the
     connection has reached, so that missed changes don't add up),
   - a walk (to the first train, between trains, into the destination) may
     take several footpaths in a row, the shortest way,
   - no other path rules: a connection may pass a station twice (a stop its
     train doesn't make is no station visited), take a detour (ICE 774 to
     Kassel, then ICE 772, which also left the origin) or ride away from the
     destination (S-Bahn Mannheim → Heidelberg for an ECE that skips Mannheim
     can be worth it). It never comes back to the origin, and arrives where
     a train first stops at the destination. `--forward-only` requires every
     train to reduce the best-case remaining travel time (fewer results).

   Round-based passes over the timetable (as RAPTOR's rounds, `src/reach.rs`)
   find that exactly. Forward from the origin: per train boarded and per
   place a connection stands ready to go on (a train's arrival, where a walk
   after it leads), how it can have got there: trains taken, by when it must
   arrive (its departure plus the travel time limit), the latest time it has
   reached. Backward from the destination: how it can go on from there:
   trains still to take, the earliest of them, the latest arrival on the way.
   A step is drawn iff a way there and a way on fit together (changes, a
   train not missed by more than allowed, arriving by the deadline). Each
   place keeps only the ways no other is at least as good as in every
   respect, so that decision is exact; the property tests check it against
   every connection found one by one.

   The plot draws what they use, and what the fallbacks of every change on
   it use: from the change station, leaving within two hours after the
   missed train, at most three changes, none missed, at most an hour above
   the fastest from there (with any number of changes, and that fastest
   too), found by the same passes from every change station at once. The
   page finds the best connections over that network (above).

4. **Stops of trains only DB boards know**: such a train (no Transitous
   answer rode it) has times only where boards were fetched, and looks like a
   slow nonstop train: FLX 1236 Frankfurt Süd → Hamburg Hbf via Fulda, Erfurt
   and Berlin. For up to 20 such trains the connections ride (found by the
   passes first), widest gaps first, Transitous' departures at a known stop
   and then the trip fill in the stops between (two requests each, cached for
   10 minutes), only where both agree on the times. Step 3 then runs again on
   the completed timetable, the one the page searches: changes at the stops
   filled in count like any other.

Without DB credentials or a Trafikverket key, that part of step 2 is skipped;
without both, the timetable consists of the MOTIS trains only, copies from
several feeds matched by train number alone (shared times at stations also
fit a split train's halves, a trunk's lines and a line's runs passing).
An EFA train named by its category ("ICE 273") counts as numbered by it here,
and so does a FlixTrain copy whose trip id carries its number; with DB or
Trafikverket these copies join by shared times, as other trains without a
number do. Copies are merged only where nothing of either is lost and they
are of one run (they share two stations or more in one order and don't part):
EFA's rides end or start at hubs the other copy passes, so the copy fills in
the half of the call there that EFA's ride lacks, and where they disagree at
such a stop both copies stay.

## Data

MOTIS data comes from [Transitous](https://transitous.org)
([sources](https://transitous.org/sources/)), a volunteer-run instance. The
planner drops departures that a later one arrives as early as, so departure
windows are asked for in one-hour slices; a search makes roughly 50–100
requests, two in parallel, retrying on HTTP 429 and transport errors. Answers
are cached in `~/.cache/umstieg/motis/` for 10 minutes, so repeating or
tweaking a search costs nothing.
Set `UMSTIEG_CONTACT` for the User-Agent, as the
[usage policy](https://transitous.org/api/) requires. `--api` points at another
MOTIS instance.

Local legs between German stops are also asked from an EFA journey planner,
by default the VRN's (`--efa URL`, `--efa ''` disables). Transitous can miss
local services: on Saturday 24 October 2026 it had no trams at Bad Dürkheim,
while the VRN knew RNV 4 at 05:13. EFA is asked origin → hub, hub →
destination and origin → destination, hourly across the window, wherever both
ends have a German stop id (DHID, from Transitous's DELFI ids). Answers are
cached in `~/.cache/umstieg/efa/` for 10 minutes. DB's own journey planners
(bahn.de, DB Navigator) block automated access.

DB data comes from the [Timetables API](https://developers.deutschebahn.com)
(free plan; subscribe your application to it). Credentials come from
`DB_CLIENT_ID`/`DB_API_KEY` or `~/.config/umstieg/keys.env` (`KEY=value`
lines; all keys go in this one file).
Requests stay under 60 per minute. Planned boards and station lookups are cached
in `~/.cache/umstieg/`; live changes are fetched on every run. `--no-db` skips
DB.

When a search passes through Sweden (its origin or destination, or a rough
route's stop, has a Swedish id), SJ's connection search, the one sj.se uses,
is asked too: from the origin, or where the rough routes enter Sweden, to the
destination, or where they leave it. Two requests per day searched, cached
for 10 minutes; `--sj ''` disables it. Its connections cover every Swedish
operator, trains and long-distance buses, and combinations no other planner
offers (SJ Regional 319 to Emmaboda for the Krösatåg to Karlskrona); they
are rough routes like Transitous's, so their stations get Trafikverket's
boards. It is not an open API but sj.se's own, with sj.se's key: when it
fails or refuses, the search goes on without it, with a warning.

Swedish data comes from Trafikverket's
[open API](https://www.trafiklab.se/api/trafiklab-apis/trafikverket/) (CC0;
free key from [data.trafikverket.se](https://data.trafikverket.se)). The key
comes from `TRAFIKVERKET_KEY` or `~/.config/umstieg/keys.env`. There
is no quota; a search through Sweden makes 20–40 requests, four at a time.
The station list is cached in `~/.cache/umstieg/trafikverket/` for a week —
with a key, it is also what tells whether a search passes through Sweden.
`--no-trafikverket` skips it.

## Limits

- Connections through stations outside the corridor are not found. The
  corridor follows MOTIS's rough routes, which vary with live data; a change
  point like Schleswig is only covered if a rough route uses it or with
  `--all-stops`.
- Minimum transfer times per station are not available from these APIs; one
  global `--min-transfer` is used for flagging.
- DB boards cover German stations (and a few abroad), Trafikverket Swedish
  ones; elsewhere times come from Transitous.

## Development

`just check` runs what must pass: `cargo fmt --check`, clippy with every lint
as an error, tests and rustdoc. The lint set lives in `Cargo.toml`: clippy's
`pedantic`, `nursery` and `cargo` groups plus restriction lints against
`unwrap`/`expect`/`panic`, stray `print`s and `allow`s without a reason.
Deliberate exceptions use `#[expect(…, reason = "…")]`, so they fail once they
no longer apply.

The code doesn't panic: `unwrap`/`expect`/`panic!`/`unreachable!`, indexing,
slicing and arithmetic that can overflow or divide by zero are lint errors
outside tests, with no exceptions. Bad feed data skips the item or fails the
search with an error, internal bounds saturate (`src/checked.rs`), and
form limits are range-checked (`--window` up to a week, …).

The pages' scripts are TypeScript in `web/` (`plot.ts`, `form.ts`,
`progress.ts`, sharing `decode.ts` and `dom.ts`; templates next to them),
bundled by Bun into `web/dist/`, which is committed and embedded by the binary —
building umstieg needs neither Node nor Bun. After changing them: `cd web &&
npm install` once, then `just web`. `just check` also type-checks them
(`strict` plus `noUncheckedIndexedAccess`, `exactOptionalPropertyTypes` & co.),
lints with typescript-eslint's `strictTypeChecked` and `stylisticTypeChecked`,
checks Prettier formatting and that `web/dist` matches a fresh bundle. No
`any`, no type assertions, and `unknown` only where `decode.ts` checks
`JSON.parse`'s output: all server data is decoded field by field.

Tests: `cargo nextest run` (or `cargo test`) for the Rust code, `cd web && bun
test` for the page logic; both are part of `just check`. Unit tests sit next to
each module (`src/<module>_tests.rs`), with timetables written as small tables
(`src/testkit.rs`) and trimmed real answers of the APIs in `testdata/`; property
tests compare the search, profile scan and reachability against brute force on
random timetables. `src/e2e_tests.rs` runs whole searches and the web front end
against local stand-ins for Transitous, EFA and the DB API — no test touches the
network or the user's caches. `just coverage` reports line coverage.

CI (`.github/workflows/ci.yml`) runs the same `just` recipes on every push to
`main` and every pull request, one job each: rustfmt, clippy, tests, rustdoc,
web (TypeScript, ESLint, Prettier, `bun test`, `web/dist` up to date) and
coverage (summary on the run page, lcov as artifact). The Rust toolchain is
pinned in `rust-toolchain.toml`, Bun in the workflow.

Pull requests also pass a mutation gate (`.github/workflows/mutants.yml`),
informed by the diff: a mutant — a small change like `<` → `<=` — in a line the
PR changes that no test notices fails the PR; untouched code doesn't count.
Rust: `just mutants-diff` (cargo-mutants; `just mutants` runs all, about an
hour); a mutant that makes a test hang (a timeout) fails too, and equivalent
mutants, hanging ones included, are excluded with their reason in
`.cargo/mutants.toml`. Web: `just
web-mutants-diff` (Stryker on the helper modules, not the DOM scripts; `just
web-mutants` runs all of them); equivalent mutants carry a `// Stryker disable
next-line` comment saying why. Stryker mutates in place (restoring
afterwards), since `data.test.ts` reads `../testdata`. Currently no mutant
survives anywhere, so full runs pass too.
