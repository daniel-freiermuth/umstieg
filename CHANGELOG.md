# Changelog

What changed and why, newest first. How things work now is in
[ARCHITECTURE.md](ARCHITECTURE.md); this file keeps what they replaced and
what that cost. Numbers are as measured at the time.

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
