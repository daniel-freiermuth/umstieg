# Changelog

What changed and why, newest first. How things work now is in
[ARCHITECTURE.md](ARCHITECTURE.md); this file keeps what they replaced and
what that cost. Numbers are as measured at the time.

## Unreleased: the form remembers the stations searched with

January 2027.

### Before

- Every new search meant typing both stations again, at least three letters
  each, and waiting for Transitous's suggestions, also between the same few.

### Now

- Entering a station field offers the twelve stations last searched with,
  without the one in the other field: after a search the same two are first.
- Typing filters them from the first letter, at once; Transitous's suggestions
  follow below.
- They are kept in the browser (`localStorage`), not on the server.

## Unreleased: links outlive Transitous's stop ids

January 2027.

### Before

- A link's stations were refused ("no longer knows the station") once
  Transitous had changed their ids. An id names the feed Transitous has in
  front, which changes: Mannheim Hbf was `de-DELFI_de:08222:2417_G` in
  October and is `at-Railway-Current-Reference-Data-2026_de:08222:2417:4:2`.

### Now

- They are found by their German station number, or by their number in the
  same feed of another year. Any other changed id is refused as before.

## Unreleased: trains from Hamburg to Denmark run through again

December 2026.

### Before

- A train on both OpenBoards' and Rejseplanen's boards was one train only if
  both gave its run the very same planned start. Since the timetable of
  13 December 2026 they differ on every train starting in Germany or
  Praha for København: by 1 to 8 minutes, or by where it starts (RJ 382,
  cancelled up to Dresden on 4 January). Each was two trains, and where the
  Danish boards covered its hours, its German part got no Danish stop: Bad Dürkheim → Göteborg C, 4 January 2027 from
  05:53, arrived 23:20 at the earliest instead of 21:20 with RJ 384.

### Now

- They are one train by number, day and route: two sources' runs of one
  number starting within 12 hours, each passing a station the other's board
  has it at. Southbound trains, where both agree, stay as they were.

## Unreleased: DB's stations are known without Timetables

December 2026.

### Before

- Every DB station was looked up by name on the Timetables API, which takes
  no new subscriptions since November 2026 and goes around mid-2027. Without
  it no station got its EVA number, so German stations had no OpenBoards
  boards either.
- A bare name could be another place's: Munich's "Laim" got Laimach
  Regionalmuseum in Austria, "Wabern Bahnhof" (Hesse) Wabern bei Bern.
  "Donnersbergerbrücke", "Kassel Bahnhof Wilhelmshöhe" and "Neustadt, Böbig"
  got no DB station.

### Now

- A list of DB InfraGO's 5,661 train stations (its OpenStation dataset, CC0)
  is built in and asked first: by the EVA number or DHID in the stop's id,
  else by name, whether spelled as DB's boards or as planners do ("Berlin
  Hbf", "Berlin Hauptbahnhof"). Of 207 stops with a DHID whose names
  Timetables had been asked for, 135 get the same station, 66 get one where
  Timetables had none, 4 wrong ones are put right and 2 have none either way.
- Stations on trains' routes the list lacks (Basel Bad Bf, Kolding st,
  Salzburg Hbf) are known by the EVA number OpenBoards' answers give with
  them. Of the 203 stations on long-distance departures' routes in the
  recorded answers, the list has 120, the answers' numbers give 77 more, and 6
  Hungarian ones are left to Timetables. Without a Timetables subscription,
  Danish stations on DB trains' routes so get Rejseplanen's boards, and those
  on Rejseplanen's trains' routes keep them: Timetables refusing the
  credentials is said once and no longer keeps a station from another
  source's board.
- Timetables is asked only for other stations the list lacks (planners' stops
  abroad), and for foreign stations' boards.

## Unreleased: book a connection on bahn.de

December 2026.

### Before

- A connection the page found had to be searched again in DB Navigator or
  on bahn.de to buy tickets, and DB's search often didn't offer it (a later
  train after a change, a longer change), nor did it show a price.

### Now

- A selected connection links to bahn.de, which shows that very
  connection, priced and ready to book, as long as DB sells all its trains
  and knows its stations. Probed 21 Dec 2026: ECE 151 Frankfurt → Mannheim
  with ICE 513 on to München, a pair DB's search doesn't offer, came up at
  €89.99 (Super Sparpreis).
- Prices are not shown in umstieg itself: bahn.de answers only browsers,
  and blocks one after a few quick requests.

## Unreleased: board sources identify their own stations

December 2026.

### Before

- The timetable knew each board service by name: `Station` carried DB's
  EVA number and name, Trafikverket's signature and one "board name";
  which stations Rejseplanen boards was decided in `timetable.rs`, and DB
  was asked for every station name on any board's trains' routes, so
  Danish stations between boards were found only where DB knew them (under
  DB's names: "Roskilde st", "Valby(Koebenhavn)") and got DB's board,
  which lists only DB's trains there.

### Now

- DB and Rejseplanen are board sources behind one interface: each says
  which planner stops and route names are its stations, and whose board a
  station gets (Rejseplanen's for Danish stations, DB's otherwise). A
  station keeps every source's id and name for it.
- A name on a board's train's route is that source's to look up (DB's
  route names DB's stations, Rejseplanen's Rejseplanen's, by that very
  name); the others then join by what it found (DB's 86 EVA number makes a
  station Rejseplanen's). A name the route's source doesn't know is asked
  of the others at MOTIS's stop of that name (Rejseplanen's routes name
  Schleswig as DB does). Rejseplanen's board is taken only where DB's number
  or the stop's id shows the station Danish. Danish stations along
  Rejseplanen's routes are now found and get Rejseplanen's board: Flensburg
  → Kolding St. finds Kliplev St. and Rødekro St. too. A name no source
  finds a board for warns with what its route's source said.

## Unreleased: the chance that every change works

December 2026.

### Before

- The list compared connections by departure, arrival, changes and the
  worst buffer only: two connections alike in those, one with two tight
  changes and one with a tight and a long one, tied, and either could be
  the one listed.

### Now

- Each connection's chance that every change works ("≈ 64 %" on its card
  and in its text) is a fifth criterion of the list, the picks' lists and
  the fallbacks, from one fixed spread of delays (README, *The list*). The
  worst buffer stays a criterion and a chip.
- The time needed to change trains (the panel's setting) is what the
  chance counts from; changing it finds the lists again with it.
- A train counts as starting at the change station only where its source
  says so (a station board, Transitous' trip origin, a restart after a
  short turn); else it passes through.
- On the recorded plots (made before they said where trains start: every
  train passes through) the list holds 64 connections instead of 58
  (Worms Hbf → Heidelberg Hbf), 35 instead of 32 (Mannheim Hbf → Würzburg
  Hbf), 30 instead of 28 (Hamburg-Altona → Harburg); it takes 8–33 ms in
  Node, was 6–28 ms. On live searches (15 Dec 2026, for 16 Dec) it costs
  more: Frankfurt (Main) Süd → Hamburg Hbf 110 → 199 connections, 0.6 →
  1.7 s; Göteborg C → Freiburg-Littenweiler 18 → 28, 0.9 → 1.0 s.

## Unreleased: the time needed to change trains is the panel's

December 2026.

### Before

- Min transfer was a search field (`min_transfer`, CLI `--min-transfer`):
  it only flagged shorter changes with ⚠, and changing it searched again.

### Now

- "Time to change trains" in the panel (5 minutes unless set, kept in the
  browser for every plot) flags shorter changes; changing it needs no new
  search. The search's Min transfer is gone; old links carrying
  `min_transfer` still open, the value ignored.

## Unreleased: the plot draws the best connections and their first fallbacks

December 2026.

### Before

- The plot drew everything the search found: every connection within the
  limits and the fallbacks of every change those can make. Crowded plots
  zoomed and panned slowly. On Mannheim Hbf → Würzburg Hbf (6 Dec 2026,
  1178 train stretches, 2921 SVG elements; headless Chromium, 1400 × 900,
  14 Dec 2026, traced over 10 wheel steps), a wheel step cost 6.4 ms paint
  and 25 ms raster, and drawing anew 26 ms script, 12 ms style and 10 ms
  layout.

### Now

- `Show` in the header chooses what is drawn: by default the best
  connections (listed, through the picks, selected) and the first fallback
  of each of their changes; the best only, with 2, 3 or all fallbacks per
  change, or everything as before. The selection's fallbacks are always
  drawn. The setting goes into the link (`show=…`).
- On the same plot the default draws 382 stretches (1240 SVG elements): a
  wheel step costs 3.0 ms paint and 13.7 ms raster, drawing anew 9 ms
  script, 4 ms style and 4 ms layout. On Worms Hbf → Heidelberg Hbf it
  draws 215 stretches on 17 rows, where everything is 744 on 51.
- Rows, the zoom's bounds, hover and highlight keep to what is drawn. The
  list and the picks' searches still run over everything, so a pick may
  find (and then draw) a connection not drawn before. The page finds the
  fallbacks drawn itself in the background, all of a list's at once (0.1–
  0.35 s on the recorded plots).

## Unreleased: change stops can be boarded with keys too

December 2026.

### Before

- With DB or Trafikverket keys, a tram or train whose planner ride ended at
  a stop lost its departure there when the copy from Transitous, passing
  through, was merged in: nobody could board it at that stop. In six
  searches on 14 Dec 2026, every RNV 5 at Heidelberg Hbf (9 runs), RNV 4A
  at Mannheim Hbf, S5/S6 at LU-Oggersheim, S1/S2 at Neustadt-Böbig and
  ICE 1081 at Hannover Hbf.

### Now

- Where both copies agree on the time there, the stop keeps both halves,
  with keys as without. Where they disagree it stays as before.

## Unreleased: picks and selection in the link

The link named only the search and the restrictions switch: shared or
opened again, the page showed the full list, without the picks that had
narrowed it or the connection selected. Now the picks, the selection and
the height metric are in it, by station and train names and times (not by the plot's
indices, as a search run again may number them differently); what the
plot no longer has is left out. Such links are long: three picks and a
three-step connection add 743 characters (Worms Hbf → Heidelberg Hbf).

## Unreleased: dead ends aren't drawn

December 2026.

### Before

- Everything on a connection within the limits or on a change's fallback
  was drawn, also what only led out from a station and back to it. On
  Göteborg C → Hamburg Hbf (8 Dec 2026), 103 of 475 pieces were Västtågen
  and SJ Regional runs from Göteborg C out to Alingsås, Älvängen or
  Vänersborg and back, and the waits there.

### Now

- What hangs off a single station of the network and holds neither origin
  nor destination isn't drawn: no connection gains anything going there and
  back. German searches lose 0–2 % of their pieces (none on the recorded
  plots), Göteborg C → Hamburg Hbf 22 %.

## Unreleased: zooming and panning move the drawing

December 2026.

### Before

- Every wheel step, every pointer move of a drag and of a pinch drew the
  whole plot anew. On Göteborg Centralstation → Bad Dürkheim (21 Dec 2026,
  451 rides, ~12 300 SVG elements; headless Chromium) a wheel step cost
  52–65 ms script, 24–28 ms style and 9–10 ms layout; with the pointer
  resting on a line, its hover highlight was drawn anew each step too.

### Now

- While the wheel turns, a drag pans or a pinch goes on, the drawing is
  moved (scaled and shifted to the new domain, lines keeping their widths,
  the time axis written anew; station names and change labels hidden while
  scaled) and drawn anew once: 150 ms after the wheel's last step, when the
  drag or pinch ends, or at once on "Reset zoom" or a double-click. A step
  costs 0.4–1.1 ms script, 0.3–1.1 ms style, 11–18 ms layout.
- No hover while moving; a mouse's hover and tooltip end as the move
  starts and come back when the mouse moves after it.

## Unreleased: the best connections as cards

The panel listed each connection as two lines of text (header, then route
with `‖14m‖` buffers), the missed ones under an "Only if a train waits"
heading, a selection as the same text a ride per line. Now each is a card
(times, duration, change and worst-buffer chips, a bar of its trains
coloured by type of service on its own time scale, the trains' plot colours
under it, the changes' buffers, the change stations), the missed ones below
a divider, a selection a timeline with each change's fallbacks under it (a
time in another zone than the arrival's with its zone, as on the card);
hovering a train on a card emphasises it in the plot. The fallbacks were
lines of text ("09:35 CET Öresundståg 1045 → 10:13 CET Koebenhavn H ‖0m⚠‖
… arrive 22:47 CET (+30m)"), hard to compare at a glance; now each is a
small bar on one time for all of its change's, with its arrival, its delay
(green, amber, red from an hour) and its change stations, its text a click
away; collapsed behind their change, which says how many there are and the
first to land, so a long timeline stays short. The texts stay for screen
readers.

## Unreleased: boarding and alighting restrictions

December 2026.

### Before

- No feed's boarding rules were read. The only rule came from the times: a
  call without a departure was set down only. A call without an arrival fell
  back to its departure, so every train could be left anywhere it stopped:
  an ICE leaving Hamburg southwards could be "taken" from Hamburg Hbf to
  Hamburg-Harburg, where it doesn't let passengers off.

### Now

- Per call, whether passengers may board and alight: Transitous'
  `pickupType`/`dropoffType`, EFA's `callType`, DB's hidden events
  (`hi="1"`), Trafikverket's announced events (a departure only: boarding
  only). 0.8 % of the calls between a train's ends are restricted (800 of
  96 882 in two searches' Transitous answers, 21 Dec 2026), mostly
  long-distance trains around Hamburg and Snälltåget.
- A source that says nothing (SJ; Trafikverket where it announces both
  events; a planner's ride for the halves it doesn't ride) leaves the rule
  to a merged copy: Trafikverket's 3943 keeps Transitous' no-boarding at
  Hässleholm. Where both know, the base's stands (no recorded pair
  disagrees). Entur's NT from Stockholm may not be taken from Hamburg Hbf to
  Berlin; its NT from Malmö C, a train of its own, may.
- The time box is built on connections keeping to the restrictions (E, L,
  and the fallbacks' E' from the change), and so are the `fastest-real`
  heights (Hamburg-Harburg's from RE 14508, not ICE 686); the network is
  drawn without them, so the page's switch ("Respect boarding/alighting
  restrictions" under the side panel's title, on by default,
  `restrictions=off` in the link) flips the list, picks, fallbacks and hover
  highlight without the server searching again: the page's worker finds them
  anew, each request as the switch said. A search where no connection keeps
  to them finds none. A train that may not be left at the destination is
  ridden past it to come back on another (ICE 683 from Hamburg Hbf past
  Harburg to Lüneburg, ME 82130 back), as the heights ride it.
- DB's live changes that hide an event ("hi") hide it after merging too.

## Unreleased: the time box replaces the departure window

### Before

- A search was bounded by a departure window (`window`, 120 minutes from
  `at`), a travel time limit (the fastest connection leaving in the window
  plus `extra_hours`) and `max_changes` (15). Both time limits depended on
  which connections leave in the window: a late, fast connection just past
  its end was not in it, and widening the window to take it in shrank the
  travel time limit, which could then drop slower connections it had held.
  A loop leaving early inside the window and coming back was a loophole the
  "never back to the origin" rule closed.
- Fallbacks had limits of their own: leaving within 2 h after the missed
  train, at most an hour above the fastest from there. A good fallback
  leaving later, or one landing within the tolerance but slower than an
  hour above the fastest, was left out.
- `forward_only` left a train only where the best-case remaining travel time
  (`reach.rs::lower_bounds`, sent to the page as `lower_bound`) was less than
  where it was boarded: a speed-up for the old enumeration; with the passes
  it only hid connections.

### Now

- A search gives a time and one tolerance X (`extra_hours`, new meaning).
  Leaving after A, E is the earliest arrival leaving at A or later and the
  box is [A, E + X]; with the new `arrive_by`, L is the latest departure
  arriving by B and the box is [L − X, B]. A connection counts iff it
  leaves in the box and arrives everywhere by its end. E and L depend only
  on the time given, so the box is stable, and a loop leaving early is
  beaten by leaving later directly. E and L come in two steps, as the
  fastest did: missing no change, and only if nothing does, with missed
  ones.
- No limit on changes: the passes and McRAPTOR run their rounds until
  nothing new; changes stay one of the page's four criteria.
- Fallbacks are the main search's box again, from the change: leaving
  after the missed train, arriving by X after E', the earliest arrival from
  there (with every change made; only if none, with missed ones; never
  catching the missed train), on the server (`reach::from_each`) and the
  page alike; in arrive mode too, as who missed a train leaves after it.
  With X = 75 minutes, RJ 388 from Hamburg at 14:02, two hours after the
  missed train, is a fallback (`fallback_tests.rs`). With none, the panel
  says "no other connection from there", not "nothing within 2h00".
- The rough routes cover the departures the planner's first answer says can
  be in the box, with an hour's margin (`rough::departures`, MOTIS's
  `arriveBy` for arrive mode). Leaving after a time, that answer is also
  the first hour's slice and is not asked again.
- The plot data's limits are the box (`start`, `end`), the tolerance
  (`extra`, for the fallbacks), `missed_by` and `min_transfer`; the subtitle names the time, E or L and X. The form's
  time field is "Time".

### Removed, and why

- `window`, `max_changes` and the old meaning of `extra_hours`: the box
  replaces all three with one knob.
- The fallbacks' 2 h window and hour above the fastest (`fallback::WINDOW`,
  `EXTRA`, the page's alike): the box from the change replaces them.
- `forward_only`, `reach.rs::lower_bounds`, `Network::lower_bound`, the
  page's `lowerBound` and the `bound` of McRAPTOR's riders: a speed-up for
  the old enumeration; with the passes it only hid connections.
- Tests of only those options. "Never back to the origin" stays: with
  missed changes it is more than pruning (ARCHITECTURE.md section 2).

### What it costs

- With no departure window, a large tolerance covers many departures:
  more rough-route requests, a bigger timetable. Not measured on real
  searches yet. Hours without departures are not asked: the next slice
  starts at the first departure an answer shows, so leaving Elmstein for
  Neustadt (Weinstr) after Saturday 23:00, with the next bus on Sunday
  09:36, costs 3 Transitous requests for the pair, not 13 (one an hour,
  until hunter's review of #148). EFA is still asked every hour.
- Fallbacks have no window either: with a large tolerance the server draws,
  and the page searches, more of them. Not measured.
- The rough routes' departures are an estimate; a box ending more than the
  margin after it may miss connections at its far end.

## Unreleased: the server finds the network, the page the best connections

Pull requests #137, #140, #142, #143, #144, #145 (December 2026).

### Before

- The server enumerated every connection within the limits depth-first
  (`src/enumerate.rs`), under path rules (no station twice; no pointless
  detours) and an effort cap of 20 million states (`--max-nodes`). What it
  drew was "everything on a connection the search reached before the cap":
  on Göteborg C → Hamburg Hbf the cap cut it off at 9 of 15 changes, so the
  drawing depended on where the cap cut, not only on the limits. Dropping a
  path rule (`--keep-detours`) made the search branch more, so it was cut
  off earlier and drew *less*.
- The fastest connection, which sets the travel time limit, came from an
  earliest-arrival search and was corrected by a second search obeying the
  path rules (`fastest_listed`) where they disagreed.
- The server also picked the best connections (Pareto on departure,
  arrival, changes, worst buffer), grouped them, sent each one's route and
  per-change fallbacks (`/job/{id}/chains`), and computed every change's
  fallbacks by a small enumeration of its own: 29–40 s on Göteborg →
  Hamburg, on top of 10–13 s for the enumeration.
- The page searched through picks depth-first under the same path rules, with
  a step limit: some picks returned nothing after 1.4 s.
- Once the server's fallbacks went, the page found a selection's fallbacks
  with that depth-first search (`best.ts::everyConnection`, path rules,
  400 000 steps) and showed the first three by landing, then changes, then
  buffer. They were mostly variants of the best one: a train or two later
  or with a little less time to change, which a traveller who just missed a
  train easily misses too, while the next good train or the latest one that
  still works was often below the cut.
- There was a command-line search with a text report besides `serve`.
- The enumeration was both the specification of what is drawn and its only
  implementation: there was nothing to check it against.

### Now

- **The server finds the network** (`src/reach.rs`): every ride, wait and
  walk some connection within the limits uses, decided per step by
  round-based passes from the origin and back from the destination. No list,
  no cap, no path rules. 17 ms on Göteborg → Hamburg, 42 ms with fallbacks.
- **The page finds the best connections** over that network by McRAPTOR
  (`web/raptor.ts`): the list on load, the list after each pick, and a
  selection's fallbacks.
- **Fallbacks are the best from the change** by the same four criteria as
  the list (departure kept: leaving later is better) and a fifth, being back
  on the plan (from when on the fallback goes as the plan does to the
  destination, where the plan has the traveller at the plan's time: a walk
  of the plan counts only if reached by the time the plan sets off on it;
  earlier better, never worst), all counted to the
  destination, all of them, as the list: those making every change first,
  then those missing one under "Only if a train waits"; each the earliest
  back on the plan first, then the earliest arrival: the worst-case
  alternatives, the next good train, the latest that still works, and one
  back on the plan early next to one landing earlier on its own. Before,
  a fallback back on the plan was ranked by its changes and buffer until
  then and landed with the plan; a first fix made the search end it there
  too (review of #146), replaced by the fifth criterion before merging.
  Fallbacks have no change limit any more (it was three): the criteria
  prefer fewer changes, and the limit, counted to the destination, counted
  the plan's own trains after a rejoin too, so a rejoin vanished before a
  plan with several changes still to come (on the server the way there
  wasn't drawn, so the page couldn't find it). Leaving within 2 h and at
  most an hour above the fastest from there still hold.
  Fallbacks first made every change (none missed), so the plan's own
  missed changes needed an exception; now they may miss changes by up to
  the search's missed-by like the list, marked as the list marks them (✗),
  server-drawn and page-found alike, and listed after those that work. The
  hour above the fastest still counts from the fastest with every change
  made (with missed ones only if there is none), so this only adds
  fallbacks. No fallback catches the missed train, nor does that fastest:
  boarded further on, it is one only having overtaken it.
  Measured on 90 changes of three real
  searches, the earliest landing was the same as before for all, the sets
  held 1–7 fallbacks per change, and all fallbacks of a list took 0.16–1.4 s
  instead of 0.5–3.6 s. After a change with a walk the fallbacks from where
  the train arrived and from where the next one leaves are each the best
  from there, not compared across: a later departure from the second place
  may be out of reach for who is still at the first.
- Both are compared with a brute force trying every path on random
  timetables.
- Gone: the CLI, `--max-nodes`, "complete up to N changes", `--keep-detours`
  and the detour rule, no station twice, `fastest_listed`, the groups, the
  server's list and its details endpoint, the server's per-change fallbacks,
  the connection count in the subtitle, and the page's depth-first search
  (`best.ts` is `model.ts`, its types only).
- The web toolchain is Vite (bundling `web/dist`) and Vitest (tests,
  coverage, Stryker's runner) instead of Bun; npm and Node stay.
- `web/dist` is no longer committed: building needs Node (`just build`
  installs the web dependencies with `npm ci` unless they are newer than
  the lock file, bundles the pages, then builds the binary; `build.rs`
  stops a build without them), CI bundles before every Rust job, and the
  check that the committed bundles match a fresh build is gone. The
  bundles are minified, with source maps beside them, not embedded: the
  plot page's script 90 KB → 46 KB (gzip 28 → 17 KB), the form's 22 → 11
  KB, the progress page's 23 → 12 KB.
- Svelte 5 joins the web toolchain (components in `web/*.svelte`,
  svelte-check, ESLint and Prettier for them, component tests in jsdom),
  and `npm run dev` serves the pages from a running umstieg with the
  scripts live. The plot page's ⓘ card is the first component; the Svelte
  runtime takes the plot page's script from 46 to 95 KB (gzip 17 → 35 KB).
- The page's searches (the list, the picks' lists, a selection's
  fallbacks) run in a Web Worker bundled into the page's script: before,
  the page froze while they ran (0.3 s for three picks on Göteborg →
  Freiburg-Littenweiler). The panel says "Finding connections…" meanwhile;
  only the latest request's answer is shown. The plot page's script
  95 → 101 KB (gzip 35 → 37 KB).
- The plot page's shell is Svelte: the panel moved from the right to the
  left of the plot, with a divider to drag (default 30/70; to an edge, or
  with its ‹ › buttons, either side takes the whole width; the split is
  remembered). On narrow screens the plot no longer sits above a page that
  scrolls to the list: the panel is a sheet below the plot, dragged or
  tapped to its title, half or the whole height. On touch the first tap on
  a line shows its tooltip and highlight, the second picks it. The picks
  now sit under the panel's title. The panel, tooltip and ⓘ card are
  components; the plot is drawn as before. The plot page's script 101 →
  118 KB (gzip 37 → 42 KB).
- When the station names don't fit at 12 px apart, only the important
  stations get one (origin and destination; where the selected or
  previewed connection boards, changes and alights, and the picks; its
  other stops as far as they fit; then by the list found on load: changes,
  calls, drawn lines); the others get a tick whose row shows its name when
  hovered or tapped (greyed where the picks' highlight leaves the row
  grey). Before, every row got a name, gap and font shrinking
  to fit them all, so on long trips and phones they piled up unreadably
  (112 rows of Göteborg C → Freiburg-Littenweiler in 269 px on a phone:
  2.4 px per name).

### What turned up on the way

- **Missed changes added up.** A change may be missed by up to `missed_by`
  (a train may wait). Counted from each arrival, chains of missed changes went
  back in time: one S1 to the one before it, station by station, 5 minutes
  each, 20 behind in the end. On Göteborg → Hamburg such chains were most of
  the 220 000 "connections" the old subtitle counted (213 000 with a missed
  change), and 18 of the page's 29 listed ones. Now a train may leave at most
  `missed_by` before the latest time the connection has reached, in both
  searches.
- **The fastest through a cancelled stop.** The real fastest connection may
  ride through a stop its train skips today and come back there; the path
  rules rejected it and set the time limit from a slower one.
- **Bugs the brute-force tests missed**, each found in review or by
  comparing real searches, each now with a test of its own: a picked stay on
  a missed change's wait found nothing; missed changes added up; hovering a
  walk named no connection; waits at stops filled in from Transitous after
  the search weren't drawn (completion now runs between two passes); and my
  fix for the first made picks take 3–34 s, correct but pruning almost
  nothing (now 0.2–0.75 s). The random timetables were too small, or the bug
  lay outside the function they test.
- **Hovering with picks** ran McRAPTOR per hovered line to preview the click
  (155 ms per hover). It now counts the listed connections passing the line,
  as without picks (45 ms).

### What didn't get simpler

- **The code where the searches are is about as long as before**: `reach.rs`
  1 209 lines replaces `enumerate.rs` 1 180. Most of the 6 500 lines removed
  are the CLI, the server's list and its texts.
- **The new searches have rules of their own**, fewer and more local than the
  detour rule, but some subtle and several found through bugs: missed
  changes counted from the latest time reached; in McRAPTOR, picked stays and
  walks per station, walks before the first train per departure ("cues");
  on the server, walk chains along the shortest way only, staying on a
  train is no change, a ride ends at the destination. McRAPTOR also kept
  connections from coming back to their first boarding station; review of
  #144 found the server didn't, and the page dropped the rule (rare loops,
  almost always beaten).
- **Pruning is hard to check by mutation testing.** Weakening a pruning rule
  only makes the search slower, never wrong, so many mutants are excluded as
  "pruning only" (Stryker disable comments: 36 before, 47 after). A pruning
  rule that is too strict shows up as slowness, as the 3–34 s did.
