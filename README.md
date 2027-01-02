# <img src="web/logo.svg" alt="" width="40" align="center"> umstieg

Finds every public transport connection within limits — including the ones
journey planners hide —, draws all of them, and lists the best, in the
browser.

Planners return only the Pareto set (departure, arrival, changes) and drop
everything else, e.g. a trip that leaves earlier for the same final train and
so has 40 minutes to change instead of 4. Their open data can also be wrong:
DELFI, the source behind Transitous and gtfs.de, routes ICE 378 via Frankfurt
Hbf, while DB runs it via Frankfurt Süd. `umstieg` builds its own small
timetable from the operators' station boards, finds everything any
connection within the limits uses, and lists the connections no other beats
on departure, arrival, changes, worst buffer at a change (up to 90
minutes; more counts as enough) *and* the chance that every change works.

The result is a time–distance diagram of the whole network: time runs
across, the goal is at the bottom, every train is a line in its own colour
falling towards it, waits are flat, walks dotted. Later trains of the same
route run parallel, faster ones are steeper and overtake. Click a line to
see the best connections through it.

## Quick start

```sh
just build                                        # npm ci, the pages, then cargo build --release
target/release/umstieg serve                      # http://127.0.0.1:8080/
target/release/umstieg serve --addr 127.0.0.1:8765 --parallel 1 --contact you@example.org
```

Building needs Rust (pinned in `rust-toolchain.toml`), Node with npm, and
[just](https://just.systems). `just build` installs the pages' dependencies
as `web/package-lock.json` pins them (`npm ci` in `web/`, skipped while
`web/node_modules` is newer than the lock file), bundles the pages' scripts
into `web/dist/` (not committed), then runs `cargo build --release --locked`.
The binary embeds the bundles, so it is all a server needs: to deploy, build
it where Node is and copy `target/release/umstieg` over. Without the bundles,
`cargo build` stops with "web/dist is missing: run `just web`".

`--parallel` is how many searches run at once (default 1); more wait their
turn, as each loads Transitous and the DB quota. `--contact` (or
`UMSTIEG_CONTACT`) goes into the User-Agent, as Transitous's
[usage policy](https://transitous.org/api/) asks.

Keys are optional; each adds a source (see [Data sources](#data-sources)):

```sh
# ~/.config/umstieg/keys.env (or $XDG_CONFIG_HOME/umstieg/keys.env), or the environment
DB_CLIENT_ID=…        # DB OpenBoards API (and Timetables, if subscribed), free plans
DB_API_KEY=…
TRAFIKVERKET_KEY=…    # Trafikverket open API (Sweden), free
```

Without any, searches use Transitous and the VRN's EFA, and SJ for searches
through Sweden.

There is no login; put the server behind an authenticating proxy before
exposing it. Logs go to stderr (the journal under systemd), filtered by
`RUST_LOG`: at `info` (the default) startup, each search asked, done (with
its duration) or failed (with the error), its warnings, and the requests it
sent per service plus time spent waiting for the DB quota;
`RUST_LOG=umstieg=debug` adds every request to Transitous, EFA and DB (URL,
status, attempt, duration) and cache hits; `RUST_LOG=debug` also every
request to the server itself.

## Using the page

### The form

Stations are chosen from Transitous's suggestions as one types, each with its
municipality (a bus stop "Markaryd" lies in Ödeshögs kommun, 200 km from
Markaryd station): a field shows "✓ found" once its text names one exactly,
and the search can't start before every station is chosen. The chosen stop
goes with the search, so it runs from exactly that stop. A departure time
("Leave at or after") stands above the origin; "Arrive by a time instead"
below the destination moves it there as an arrival time ("Arrive at or
before"), and back. The time zone is the browser's, filled in next to the
time (changeable): the search and its plot are in the user's time, whatever
zone the server runs in.

The form has every search option ([below](#options)), generated from them,
so new ones appear by themselves; rarely needed ones are under Options →
Advanced. The services (`--api`, `--efa`, `--contact`, …) are set when the
server starts and can't be changed from the page.

### The search's link and progress

Submitting opens the search's own link (`/search?from=…&to=…&at=…`). While
it runs, it shows what the search is doing (requests sent so far, DB's
per-minute limit being waited for) and, blurred behind it, what it has seen:
every train an answer names, each station circled while it is asked about,
time across and the distance left along the line from start to goal down.
Once the timetable is built it glides onto the plot's heights.

The link is a permalink: opened again, it shows the same plot while the
server keeps it (the last 20 searches), and runs the search again after that.
A link with a relative time (no `at`: now; `at=HH:MM`: today) leads on to the
link with that date and time, so opened tomorrow it runs tomorrow's search
instead of showing today's. "Search again without cached answers", under
Options → Advanced, ignores a kept result and the planners' answers from the
last 10 minutes. "← Change search" returns to the form with the same
settings.

### The plot

x is time, y a fixed height per station with the goal at the bottom (a
Marey chart generalised to a network). Each stretch is drawn once: riding
in one colour per train (follow a train across all connections), waiting
as a thin horizontal line (merged per station; red where a change is shorter
than the time needed to change trains, or missed), walking dotted.

What is drawn is chosen in the page (`Show`): by default the best
connections (those listed, those found through picks, the selection) and
the first fallback of each of their changes, as the selection's list them;
or the best connections only, with 2 or 3 or all fallbacks per change, or
everything the search found: everything on some connection within the
limits, listed or not, and on the fallbacks of every change those can make.
The selection's fallbacks are drawn at every setting. Less drawn zooms and
pans faster: on Worms Hbf → Heidelberg Hbf the default draws 215 train
stretches on 17 station rows, everything 744 on 51. Rows, the zoom's
bounds, hovering and the highlight keep to what is drawn; the list and the
picks' searches don't, so a pick can find a connection not drawn, which is
drawn from then on. The page finds the fallbacks drawn itself, in the
background, as it does the list.

The subtitle gives the time asked for, the earliest arrival (or, arriving by
a time, the latest departure) and the tolerance: together the time box every
connection drawn and listed keeps to (below). The ⓘ explains the plot and
says what the search did: the timetable built, the rough routes' change
stations, the requests sent, and where the data comes from.

The mouse wheel zooms around the pointer (`Shift`: time only, `Alt`: height
only), dragging pans, two fingers on a touch screen zoom (spread sideways:
time, up and down: height), double-click or "Reset zoom" shows everything
drawn again. While zooming or panning, the drawing is only moved (station names
hidden while the heights scale, nothing hovered); it is drawn anew, names
placed again, once the wheel has been still for 150 ms or the drag ends.

On a wide screen (from 900 px) the panel with the list stands left of the
plot, at 30 % of the width. Drag the divider between them to resize (or
focus it and use the arrow keys); dragged to an edge, that side closes, and
the divider's ‹ › buttons widen the plot or the panel to the whole width
and back. The browser remembers the split. On a narrow screen (a phone)
the plot fills the width and the panel is a sheet below it: drag its handle
up or down, or tap it, for the title only, half or the whole height.

On a touch screen, where nothing hovers, the first tap on a line or station
name shows what hovering would (the highlight and the tooltip), a second
tap on it picks it, and a tap on the background hides them again (with
nothing shown, it clears the picks). A tap on a connection in the list
selects it.

The station height is chosen in the page (`Height`). Stations without a
height in a metric (no coordinates for the distance ones, goal unreachable)
are left out of it:

| Metric | Height | Equidistant lines |
|---|---|---|
| `remaining-time` (default) | fastest possible remaining ride time, ignoring waits: fastest ride per stretch (planned or live, whichever is shorter) from any train at any time, every stretch counted both ways | no ride or walk rises or falls more than it lasts (at most 45°, exactly 45° down on the fastest train), so a detour climbs gently instead of jumping where the timetable lacks the trains back; no single connection explains a height |
| `fastest-real` | duration of the fastest real journey from there, waits included, at any departure in the timetable, boarding and leaving trains only where passengers may | each height is a connection one can look up; riding can run flat or rise where connections are poor |
| `hyperbolic` | (d_goal − d_start + D) / 2 | hyperbolas, start and goal as foci |
| `axis` | distance left along the start–goal axis (from d_start² − d_goal²) | straight lines perpendicular to the axis |
| `ratio` | d_goal / (d_start + d_goal) | Apollonius circles |

With geographic metrics, riding sideways to the axis looks flat and moving
away from the goal goes up (e.g. København → Malmö on the way to Göteborg).

### The list

The panel lists the best connections as cards, feasible ones first, each by
departure; hovering a card previews the connection in the plot, hovering one
of its trains emphasises that train too, clicking selects it. A card shows
departure → arrival, the duration, the number of changes ("direct" without
one), the worst buffer ("min 14m"; amber with ⚠ below the time needed to
change trains, red "missed 2m ✗" for a change the times, planned or live,
miss by that much) and the chance that every change works ("≈ 83 %").
Under that, a bar of the journey from departure to arrival: each train a
block coloured by its type of service (long-distance, regional, S-Bahn and
U-Bahn, tram and bus; from the train's name) and labelled with its name or
category if that fits, its own colour from the plot as a line under it;
each change a thin line with its buffer under it, the tightest coloured like
the worst buffer; walks dotted. Hovering a block names the train and its
times. Last, the change stations ("via …"). Screen readers get each
connection as text:

```
09:21 CET → 12:41 CET  3h20  1×  min 14m  ≈ 83 %
09:21 CET ICE 1067 → 11:03 CET Stuttgart Hbf ‖14m‖ 11:17 CET ICE 593 → 12:41 CET Augsburg Hbf
```

The chance comes from how late trains typically run, one fixed spread for
all of them: arriving, 3 % up to 5 minutes early, 40 % up to 3 minutes
late, 20 % 3–6, 10 % 6–10, 6 % each 10–20, 20–35, 35–60 and 60–100, 3 %
later; leaving the stop a train starts at, 50 % on time, 30 % up to a
minute late, 15 % 1–5, 5 % 5–10. A train counts as starting at the change
station only where its source says so (a station board of DB,
Trafikverket or Rejseplanen, or Transitous' trip origin); else it passes through and leaves as late as it arrives there (never
early), plus that. A change works
if the arriving train is no later, relative to the next one, than the time
to spare: from the arrival plus the time needed to change trains (or the
end of a walk taking longer) to the next departure. The changes count as
independent. Two tight changes are so less likely than one; and a tight
change onto a train passing through is likelier than onto one starting
there. The time needed to change trains (5 minutes unless set) is set in
the panel ("Time to change trains"), kept in the browser for every plot;
changing it finds the list, the picks' connections and the fallbacks again
with it, no new search of the server's.

Missed by lists connections with missed changes too, since a train may still
wait or delays shift. They come after all feasible ones, below a thin divider
("Only if a train waits" for screen readers), and their fallbacks show what
still works. Of connections alike in departure, arrival, changes, worst
buffer and chance (the same trains, changing at another station) the list shows one; a
pick of the other finds that. A selected connection keeps its card and adds
a timeline: each train with its departure and station, its name and where it
goes, its arrival and station; between two trains the change with its buffer
and, behind it, its fallbacks, those missing a change last under "Only if a
train waits". They are collapsed at first: the change says how many there
are and when the first of them lands ("17m change · 7 fallbacks · best 20:25
+48m"), and clicking it opens or closes them, kept while the connection
stays selected. Each fallback is a thin bar of its trains on one time for all
of that change's (one leaving later starts further right), faded from where
it is back on the plan, with its arrival and how much later than planned
(green on time, amber under an hour, red from an hour), with a change the
chance that its changes work ("≈ 69 %"), and its change
stations under it; clicking it shows its route as text, hovering it
emphasises it in the plot. A time in another zone than the arrival's (a
night train across a clock change) carries its zone, as the card's
departure does.

Some trains may not be boarded or left at some stops: an ICE leaving Hamburg
southwards takes no passengers from Hamburg Hbf to Hamburg-Harburg, and
Snälltåget's night train from Stockholm sets down only from København syd on.
The switch "Respect boarding/alighting restrictions" under the side panel's
title (on by default) keeps the list, picks, fallbacks and hover highlight to
them; off, trains are boarded and left wherever they stop. Flipping it
searches nothing on the server again (the plot holds the trains either way;
the page's worker finds the list and fallbacks anew) and puts it in the
link: `restrictions=off` turns it off on opening.

### Picks

Clicking a line (a train between two stops, a wait at a moment, a walk) or a
station name picks it: picks are shown under the panel's title, marked
with an orange band, and clicking a pick (or its line again) removes it. The
list then shows the best connections passing every pick, also ones beaten
overall (marked so): picking ICE 593 Ulm → Augsburg lists the 09:21 via
Stuttgart, adding ICE 374 Freiburg → Offenburg the 08:55 via Mannheim, which
the 09:21 beats. If one connection is left it is selected. `Esc` or clicking
the background clears picks and selection.

The picks, the selected connection, the height metric (unless the plot's
own) and what is drawn (unless the default) go into the link (`pick=…` once
per pick, `select=…`, `metric=…`, `show=…`), so a link shared or opened
again shows them again, as far as
its plot still has them. They are named by stations, trains and
times, not by positions in the plot: once the server no longer keeps the
search and runs it again, a train gone since is left out, of the page and
the link. Of two stations of one name, the link
says which. The server's search ignores them, as it ignores
`restrictions=off`.

The page finds these connections itself, over the drawn network, which holds
every connection within the limits; how, and by which rules, is in
[ARCHITECTURE.md](ARCHITECTURE.md). It searches in the background: the
plot, the picks and their highlight show at once, and while the list (on
load, after a pick) or a selected connection's fallbacks are being found the
panel says "Finding connections…" (or "Finding the fallbacks…"), with a
light running under its title. Picking on meanwhile is fine: only the
latest picks' list is shown. Should a search fail, the panel says so where
its answer would be; picking again, or selecting the connection again,
runs it again.

### Hovering

Hovering only previews; it never searches. It highlights what is reachable
through the point under the mouse and counts the listed connections there
("2 of the listed connections · click for the best through it"). On a flat
line at a station (waiting, or in a train standing there; one target per
continuous stay) that is every connection arriving by then, up to the
station, and every one leaving from then on, from the station, later
departures included. On a ride it is the train itself, what could lead onto
it and what it leads to. Reachability runs over everything plotted, so
changes no listed connection makes count too (ICE 774 to Kassel, then
ICE 772). Hovering a station name shows every connection touching the
station and what is reachable through it at any time.

With picks, the highlight is what is reachable through every pick, and
hovering shows it together with the hovered line. What the picks' highlight
leaves grey can be neither hovered nor picked; station names it doesn't
touch fade and are blocked alike. On a pick, hovering shows what removing it
leaves.

Where not every station's name fits at a readable size (a long trip, a
phone), only the most important get one: origin and destination, where the
selected or previewed connection boards, changes and alights, the picks'
stations, then that connection's other stops as far as they fit, then
where most of the connections listed on load change trains, where most of
them call, where most drawn lines meet. A taller plot, zooming in on the
height or another Height metric names more. A row without a name keeps its
line and band and gets a tick at the axis: hovering by the tick (in the
narrow band between the names and the axis) shows its name over its
neighbours' and does what hovering a name does, clicking picks it. Rows at
the same height share the band around their common tick, one after another.
A named row reacts in that band too, so a row picked by its tick is unpicked
by clicking there again. On a touch screen the first tap shows, the second
(on the row's band at the axis, the tick or the name it shows) picks. A row
the picks' highlight leaves grey still shows its name, greyed, but nothing
else, as a grey name does.

### A selected connection and its fallbacks

Selecting a connection fades the others to 30 %, labels its changes and
shows, for every change, its fallbacks if the next train is missed: the
connections from there leaving after the missed train and arriving by
Extra hours after the earliest arrival from there (the search's box, from
the change), with any number of changes (fewer
is better, as in the list), missing changes by up to the missed-by as the
list's (marked ✗ as there), that no other beats on departure, arrival,
changes, worst buffer and chance, as the list's, and on being back on the plan (from
when on they go as the plan does), so the next good train, the latest one
that still works and the one back on the plan soonest are among them. All of
them are shown, as the list: those making every change first, then those
missing one under "Only if a train waits"; each the earliest back on the
plan first, then the earliest arrival, written up to where they catch a
train of the plan again ("back on plan"), e.g.

```
If the change at Hamburg Hbf is missed:
• 12:42 CEST S1 (41618) → 12:54 CEST Altona ‖14m‖ 13:08 CEST RJ 384 (back on plan) · arrive 22:05 CEST (+0m)
• 12:52 CEST S1 (41620) → 13:04 CEST Altona ‖4m⚠‖ 13:08 CEST RJ 384 (back on plan) · arrive 22:05 CEST (+0m)
```

The earlier S1 leaves more time at Altona, the later one leaves later:
neither beats the other. After a change with a walk, fallbacks leave both
where the train arrived and where the next one leaves, each the best from
there.

They are drawn dashed in train colours, their waits as orange dots; hovering
a fallback stretch names it and every fallback using it.

Under its card, "Prices and tickets on bahn.de ↗" opens that very
connection on bahn.de, priced and ready to book, even one DB's own search
doesn't offer (another train after a change, a longer change). The link
is for the trains DB sells: trams, buses and FlixTrain before the first and
after the last of them are left out, and it then says so ("Prices and
tickets from Mannheim Hbf on bahn.de ↗"); between them, they leave no link. Abroad
too: DB sells through to Denmark and Sweden with DSB's ICs and regional
trains, Öresundståg and SJ's Snabbtåg, and into Switzerland with ICs and REs, and into Austria with Railjets, ICs,
Nightjets and IRs. Where it isn't known how bahn.de names
a train, or which number a station between has, the link is "Search for
tickets on bahn.de ↗" instead, a search from the connection's start to its
end. DB may list a train abroad without selling it, mostly more than a few
months ahead. Walks before the first train and after the last are
left out. bahn.de finds the trains by their planned times, so a late train
doesn't matter. Below the link stands who the prices are for, one adult at first:
click it to set up to five travellers, their ages and discount cards
(BahnCards and some Austrian, Swiss and Dutch ones, up to four each), 1st class or a
Deutschland-Ticket; the browser remembers them.

### Times

Every time is in the Time zone field's zone (the form fills in the
browser's) and names its zone (`06:39 CEST`), the departure included.
Without one, the server's: from
`TZ` or `/etc/localtime`, named by `/etc/timezone` where `/etc/localtime` is
a copy rather than a link and has that zone's rules, or from
`/etc/timezone` alone. Zone rules come from the system's tzdb
(`/usr/share/zoneinfo`), so a tzdata update applies without a rebuild.

## The time box

A search gives a time and a tolerance (Extra hours, X). Leaving after a
time A, it finds E, the earliest arrival at the destination leaving at A or
later (with any number of changes; only if nothing makes every change, one
missing a change by up to Missed by), and keeps to the box from A to E + X:
a connection counts iff it leaves at A or later and arrives everywhere on
the way by E + X. With Arrive by, the time is the latest arrival B: L is the
latest departure still arriving by B, and the box runs from L − X to B.

The box depends only on the time given, not on which connection is
fastest: a late fast connection never shrinks the box it is in, and a
connection leaving hours after A counts as long as it arrives in time. There
is no limit on changes: the box bounds the time, and the page lists only the
connections no other beats on departure, arrival, changes, worst buffer and chance.

## Options

The search options are the form's fields. The table names them as the form
does, and as the search's link does (`…&extra_hours=2&arrive_by=on`); error
messages use the form's names.

| Field (link parameter) | Default | What it does |
|---|---|---|
| Leave at or after, Arrive at or before (`at`) | now | earliest departure, or with `arrive_by` the latest arrival: `HH:MM` (today) or `YYYY-MM-DD HH:MM` |
| "Arrive by a time instead" (`arrive_by`) | off | arrive by the time instead of leaving after it: the time stands below the destination |
| Extra hours (`extra_hours`) | 3 | arrive at most this much later than the earliest possible arrival (arriving by a time: leave at most this much earlier than the latest possible departure) |
| Missed by (`missed_by`) | 5 | also list changes missed by up to this many minutes; 0: only feasible ones |
| Planned (`planned`) | off | planned times only; DB's latest schedule (cancellations, diversions, extra trains) still applies |
| Time zone (`time_zone`) | the browser's | zone of the time given and of every time shown |
| Hubs (`hubs`) | 6 | change stations of the planner's answers used to widen the rough search (Advanced) |
| All stops (`all_stops`) | off | DB boards for every stop of the rough routes' trains, not only where they are boarded or left: more change points, about three times the DB requests (Advanced) |

Missed by goes up to a week in minutes, Extra hours up to a week in hours.

The server's own options: `--addr`, `--parallel`, `--contact`, and the
services: `--api` (MOTIS, default Transitous), `--efa` (default the VRN's;
empty: none), `--sj` (empty: none), `--rejseplanen` (empty: none), `--db-api`
(DB API Marketplace: OpenBoards and Timetables under it), `--trafikverket-api`.

## Data sources

**[Transitous](https://transitous.org)** ([sources](https://transitous.org/sources/)),
a volunteer-run MOTIS instance, gives the rough routes, station suggestions,
and trains abroad and off DB's boards. Its first answer (leaving after the
time, or with `arriveBy` arriving by it) estimates the box, and the rough
routes cover the departures that can be in it, with an hour's margin: the
exact box comes from the timetable built later, and one reaching further
than that may miss a little at its far end. The planner drops departures
that a later one arrives as early as, so those departures are asked for in
one-hour slices, skipping hours an answer shows to be empty (a night
without service costs one request, not one an hour). Transitous gets two
requests at a time: slices are asked in pairs, a slice together with the
hour after it, which is the next slice where trains run every hour (a gap
costs that one request for nothing); failed requests are retried on HTTP
429 and transport errors.
Answers are cached in `~/.cache/umstieg/motis/` for 10 minutes, so repeating
or tweaking a search costs little.

**EFA** (by default the VRN's, `--efa URL`, `--efa ''` disables) is asked
for local legs between German stops: Transitous can miss local services (on
Saturday 24 October 2026 it had no trams at Bad Dürkheim, while the VRN knew
RNV 4 at 05:13). It is asked origin → hub, hub → destination and origin →
destination, hourly across those departures, wherever both ends have a
German stop
id (DHID, from Transitous's DELFI ids). Cached in `~/.cache/umstieg/efa/` for
10 minutes. DB's own planners (bahn.de, DB Navigator) block automated
access.

**DB** ([DB API Marketplace](https://developers.deutschebahn.com), free
plans; subscribe your application to OpenBoards; DB takes no new
subscriptions to Timetables since November 2026, one you have is used;
`DB_CLIENT_ID`, `DB_API_KEY`) gives hourly station boards with live data.
German stations' boards come from OpenBoards: planned and live in one answer,
months ahead, at most 10 requests a second. A board is the station's
interchange area's: München Hbf's holds the trains of "München Hbf Gl.27-36"
and "München Hbf (tief)" too. If OpenBoards refuses the credentials, German
stations get no DB boards and the search warns once: Timetables' boards lack
those trains, so they are no stand-in. Foreign stations' boards
(Kolding, Salzburg), which OpenBoards refuses, come from Timetables, which
knows boards only a day ahead and which DB switches off around mid-2027;
requests to it stay under 60 per minute. A station's EVA number, which boards
are asked by, comes from a list built in (`src/db_stations.tsv`, from DB
InfraGO's [OpenStation](https://github.com/dbinfrago/openstation-docs), CC0;
`just db-stations` renews it, without a key), by the DHID in the planner's
stop id, else by name. A station on a train's route that the list lacks
(abroad, or another operator's) is known by the number OpenBoards' answer
gives with it; any other the list lacks (a planner's stop abroad, or a route
station whose number doesn't start with 8, as Hungary's and Czechia's) is
looked up on Timetables, and warns where that fails. If Timetables refuses the
credentials, the search warns once and looks up no more there; a Danish
station still gets Rejseplanen's board.
Timetables' planned boards and station lookups are cached in
`~/.cache/umstieg/`; live data is fetched on every search. DB boards cover
German stations (and a few abroad).
The numbers of stations abroad that links to bahn.de need come from
[Trainline's station list](https://github.com/trainline-eu/stations)
(`src/foreign_stations.tsv`, under the
[ODbL](https://opendatacommons.org/licenses/odbl/); `just foreign-stations`
renews it), by position and name.
A German board lists every train: a planner's train of a class it lists that
hour but not that train doesn't call there. Abroad it lists DB's own trains
only (Kolding st: RJ and ECE, not DSB's ICs), so there it rules out none.

**Trafikverket**'s [open API](https://www.trafiklab.se/api/trafiklab-apis/trafikverket/)
(CC0; free key from [data.trafikverket.se](https://data.trafikverket.se),
`TRAFIKVERKET_KEY`) has every Swedish train with planned, forecast and actual
times, and a train's whole run in one request; four requests at a time, no
quota. Its station list is cached in `~/.cache/umstieg/trafikverket/` for a
week; with a key, it is also what tells whether a search passes through
Sweden. It announces trains about two weeks ahead; at a station whose board
reaches past that, Transitous's departures stand in, and the ⓘ says so.

**SJ**'s connection search, the one sj.se uses, is asked when a search
passes through Sweden: from the origin, or where the rough routes enter
Sweden, to the destination, or where they leave it; cached for 10 minutes,
`--sj ''` disables it. It covers every Swedish operator, trains and
long-distance buses, and combinations no other planner offers (SJ Regional
319 to Emmaboda for the Krösatåg to Karlskrona). It is not an open API but
sj.se's own, with sj.se's key: when it fails or refuses, the search goes on
without it, with a warning.

**Rejseplanen**, Denmark's journey planner, gives Danish stations' boards
(Kolding St., Padborg St., København H; a station other feeds name, as DELFI
names Kolding st, is looked up by name near it): every Danish operator's
trains, IC, IC Lyn, regional and international (not the S-tog), with live
times, each from its whole run, so they join their German part from
OpenBoards by number, day and route: the two often differ by minutes on
when a train leaves Hamburg or Praha. DB's Timetables board there lists only
DB's own trains. Trains running on into Sweden (Øresundstog, Snälltåget) are
left to Trafikverket and Transitous, as before. It is not an open API but the
backend of rejseplan.dk, with its web app's client id (Rejseplanen's API 2.0
needs a key): requests go four at a time, a refusal is asked again twice,
answers are cached in `~/.cache/umstieg/rejseplanen/` for 10 minutes, and
when it fails the search goes on without it, with a warning.
`--rejseplanen ''` disables it. Its timetable reaches about two to three
months ahead.

**Limits.** Connections through stations outside the corridor are not
found: it follows the rough routes, which vary with live data, so a change
point like Schleswig is only covered if a rough route uses it or with
All stops. Minimum transfer times per station are not available from
these APIs. Outside Germany, Sweden and Denmark, times come from Transitous.

## How it works

[ARCHITECTURE.md](ARCHITECTURE.md) describes the design in full: the rules,
how the network and the best connections are computed, why that is exact,
how it is checked, the known gaps and performance. In short, the work is
split in two, each defined without reference to how it is computed:

- **The server finds the network:** every ride, wait and walk that *some*
  connection in the time box uses (leaving after the time given, arriving
  by the box's end; missed by, walks), plus the stretches of every change's
  fallbacks. It lists no connections and compares none. Exact and
  complete, with no effort cap:
  round-based passes from the origin and back from the destination decide
  each step (`src/reach.rs`).
- **The page finds the best connections over that network:** those no other
  beats on departure, arrival, changes, worst buffer and chance, meeting every pick,
  by McRAPTOR (`web/raptor.ts`): the list when the plot opens, again on each
  click, and a selected connection's fallbacks.

A search goes through these steps:

1. **Rough routes** (Transitous, EFA, SJ): the planners' answers, plus
   origin → hub and hub → destination halves for the stations where those
   answers change trains (Hubs). They pick the corridor.
2. **Timetable**: hourly station boards (DB's; Rejseplanen's for Danish
   stations) for every station where a rough route boards or leaves a train
   (All stops: every stop of those trains), plus stations where
   long-distance trains call before the next corridor station, by the names
   their routes give them: the source whose route names a station says
   which station it is, then the others by what it found; a name it doesn't
   know is asked of the others at MOTIS's stop of that name (Rejseplanen's
   routes name Schleswig as DB does). DB finds Frankfurt Süd; Rejseplanen
   finds Vojens St. on IC 5765 from Kolding, by that very name. Trains are
   joined across boards by
   number and the start of their run, which both DB APIs name alike, live
   changes applied. Live times that contradict each other
   are put right: a stop without live data gets the last known delay, and a
   delay shrinks by at most a quarter of a stretch's planned time (DB has no
   forecasts abroad, so IC 5762 left Padborg 34 minutes late and was "on
   time" in Kolding, 55 minutes later). Transitous's trains are merged in by
   number or identical times; DB wins where it has data, Transitous fills the
   rest (abroad, buses). Copies merge only across sources (each of
   Transitous's feeds; EFA per the data it has a line from, as it carries
   Karlsruhe's S-lines from DB's data and from KVV's, Kassel's RegioTram
   from DB's and RMV's): a source lists a train once, so two of its trips at
   identical times are coupled portions and stay separate trains (Entur's
   Snälltåget IC to Malmö C, NT to Berlin and NT from Malmö C). Their
   shared stretch is drawn twice, and going on from one portion to the
   other is a change.

   In Sweden, Trafikverket's boards are fetched for the corridor's stations
   (matched by position, < 600 m), then the runs of every train on them.
   Near the line between origin and destination, junctions where those runs
   come from three or more directions (such as Alvesta; up to 12) and
   termini (nearest the destination first; up to 6) get their boards and
   runs too: Karlskrona, where the Öresundståg from Karlshamn ends, brings
   the Krösatåg from Emmaboda. Göteborg → Karlshamn then has SJ Regional 319
   via Alvesta or Emmaboda, which no planner answer shows. Trafikverket's
   runs count like DB's: their times win, Transitous's copies are merged into
   them, German stops are left to DB.

   Stations from different feeds are one by a board source's id (DB's EVA
   number, Trafikverket's signature, Rejseplanen's number), name or distance
   (< 300 m from any of its platforms, so Heidelberg Hbf's coach stop out
   front joins it); names compare without words for "station" ("Landskrona
   St.", "Landskrona station") and with "Central" as "C". Each board source
   says which of the planners' stops are its stations: DB's EVA number is
   the one the stop id carries, else that of its DHID (Munich's "Laim" is
   DB's München-Laim), else DB's station of the same name ("Padborg
   st" for Transitous's "Padborg St."), not a bus stop of the place
   ("Padborg St. (togbus)", whose board has no trains), for stops in Germany
   or of no time zone; Rejseplanen's is the number in a Danish stop's id, or
   its station of the same name near it. A station's board is the first
   source's that has it: Rejseplanen's for stations DB's number or the stop's
   id shows Danish (its own numbers don't: its Flensburg St. is DB's
   Flensburg), else DB's. A station goes by the
   name of the first train stop seen there, by its board source's where
   that name doesn't say the place ("Hauptbahnhof"), and in Sweden by
   Trafikverket's ("Malmö C"). Nearby stations kept apart get a 5-minute
   walk between them.

   Where DB has no data (past days, abroad, no key), copies of a train from
   Transitous and EFA become one by number; EFA's
   times win, and the other copy only adds stops where both agree on the
   stops around them (Transitous had ICE 273 22 minutes late at Mannheim).
   Trams and buses join by their line ("RNV 4"; Transitous numbers each RNV
   run, EFA none) where they keep the same minute at every shared stop.
   Copies are merged only where nothing of either is lost and they are of
   one run (they share two stations or more in one order and don't part).
3. **What the connections use**: the server's passes find the network
   (`src/reach.rs`, `src/fallback.rs`).
4. **Stops of trains only DB boards know**: such a train has times only where
   boards were fetched and looks like a slow nonstop train (FLX 1236
   Frankfurt Süd → Hamburg Hbf via Fulda, Erfurt and Berlin). For up to 20
   such trains the connections ride, widest gaps first, Transitous's copy
   fills in the stops between (two requests each, cached for 10 minutes),
   where both agree on the times. Step 3 then runs again on the completed
   timetable, the one the page searches: changes at the stops filled in
   count like any other.
5. **The plot**: the network, the limits and the station heights go to the
   page, which finds the connections itself.

## Development

Before changing the search, read [ARCHITECTURE.md](ARCHITECTURE.md): the
rules the server and the page share, why the passes are exact, what the
property tests check and where they fall short. [CHANGELOG.md](CHANGELOG.md)
keeps what earlier designs did and why they were replaced.

`just check` runs what must pass: `cargo fmt --check`, clippy with every lint
as an error, tests, rustdoc, and the web checks below. The lint set lives in
`Cargo.toml`: clippy's `pedantic`, `nursery` and `cargo` groups plus
restriction lints against `unwrap`/`expect`/`panic`, stray `print`s and
`allow`s without a reason. Deliberate exceptions use
`#[expect(…, reason = "…")]`, so they fail once they no longer apply.

The code doesn't panic: `unwrap`/`expect`/`panic!`/`unreachable!`, indexing,
slicing and arithmetic that can overflow or divide by zero are lint errors
outside tests, with no exceptions. Bad feed data skips the item or fails the
search with an error, internal bounds saturate (`src/checked.rs`), and form
limits are range-checked.

The pages' scripts are TypeScript in `web/` (`plot.ts`, `form.ts`,
`progress.ts` and the modules they share; templates next to them), with
the plot page below its header as [Svelte 5](https://svelte.dev) components
(`web/*.svelte`, runes mode: the layout in `Shell.svelte` and `layout.ts`,
the panel, tooltip and ⓘ card; their state in `web/ui.svelte.ts`, written
by `plot.ts`, which still draws the SVG itself), bundled by Vite
(`web/vite.config.ts`, `web/build.ts`: one build per page, so each is a
single self-contained, minified ES module, the components' styles injected
by it) into `web/dist/`, which the binary
embeds. `web/dist/` is not committed: `just web` builds it (after `just
web-deps`: `npm ci` unless `web/node_modules` is newer than the lock file),
`just build` builds it and then the release binary, and
`build.rs` stops a Rust build without it. Source maps lie next to the
bundles (`plot.js.map`, …), not referenced by them and not embedded: load
one into the browser's developer tools to read a minified stack trace.
`just check` builds the bundles first, then also type-checks the scripts
and components (`svelte-check`: `strict` plus `noUncheckedIndexedAccess`,
`exactOptionalPropertyTypes` & co.; with TypeScript 7, installed as
`@typescript/native`, while typescript-eslint and Stryker use the
TypeScript 6 installed as `typescript`, by `web/tsconfig.ts6.json` and, for
the tests, `web/tsconfig.test.ts6.json`), lints both with typescript-eslint's
`strictTypeChecked` and `stylisticTypeChecked` and eslint-plugin-svelte's
recommended rules, checks Prettier formatting (`prettier-plugin-svelte`)
and that no bundle contains `</script`. No `any`, no type assertions, and
`unknown` only where `decode.ts` checks `JSON.parse`'s output: all server
data is decoded field by field.

`cd web && npm run dev` starts Vite's dev server (http://localhost:5173/)
in front of a running `umstieg serve` (`UMSTIEG=http://127.0.0.1:8080`, the
default). The pages are templates umstieg fills in with their data, so the
dev server asks umstieg for every page (`/`, `/search`) and swaps the
bundle inlined into it (`<script type="module" data-entry="plot">`) for the
live entry module (`/plot.ts`), adding Vite's client: editing a script
reloads the page, editing a component updates it in place. What the pages
fetch (`/stops`, `/job/…/status`) passes through. A search's plot thus
comes from umstieg as is, data included; the templates (`web/*.html`) and
`web/theme.css` are embedded in the binary, so changes to them show after
rebuilding and restarting umstieg.

Tests: `cargo nextest run` (or `cargo test`) for the Rust code, `cd web && npx
vitest run` (Vitest) for the page logic; both are part of `just check`. Unit tests sit next
to each module (`src/<module>_tests.rs`, `web/<module>.test.ts`), with
timetables written as small tables (`src/testkit.rs`) and trimmed real
answers of the APIs in `testdata/`; property tests compare the reachability
passes and McRAPTOR against brute force on random timetables. Components
are tested rendered into jsdom with
[Testing Library](https://testing-library.com/docs/svelte-testing-library/intro)
(`web/InfoCard.test.ts`; such a test file starts with
`// @vitest-environment jsdom`, the others run in Node).
`src/e2e_tests.rs` runs whole searches and the server's web front end
against local stand-ins for Transitous, EFA and the DB API — no test touches
the network or the user's caches. `just coverage` reports line coverage.

CI (`.github/workflows/ci.yml`) runs the same `just` recipes on every push to
`main` and every pull request, one job each: rustfmt, clippy, tests, rustdoc,
web (TypeScript, ESLint, Prettier, Vitest, the bundles) and coverage (summary
on the run page, lcov as artifact); each job compiling Rust bundles the pages
first. The Rust toolchain is pinned in `rust-toolchain.toml`, Vite, Svelte
and Vitest in `web/package-lock.json`.

Pull requests also pass a mutation gate (`.github/workflows/mutants.yml`),
informed by the diff: a mutant — a small change like `<` → `<=` — in a line
the PR changes that no test notices fails the PR; untouched code doesn't
count. Rust: `just mutants-diff` (cargo-mutants; `just mutants` runs all,
about an hour); a mutant that makes a test hang (a timeout) fails too, and
equivalent mutants are excluded with their reason in `.cargo/mutants.toml`.
Web: `just web-mutants-diff` (Stryker on the helper modules, not the DOM
scripts; `just web-mutants` runs all of them); equivalent mutants carry a
`// Stryker disable next-line` comment saying why. Stryker mutates in place
(restoring afterwards), since `data.test.ts` reads `../testdata`.
