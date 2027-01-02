# How umstieg finds connections

This document describes what umstieg computes and why it is right: the
split between server and page and the principles behind it, the rules both
follow, how each part is computed, how that is checked, what is known not to
agree yet, where the time goes, every rule with where it came from, and what
the design costs. Usage and the data sources (rough routes, the timetable, DB,
Trafikverket, Transitous, EFA, SJ) are in the [README](README.md); what
earlier designs did is in the [changelog](CHANGELOG.md).

Code is cited as `file` or `file::function`. "Not checked" marks what the
code suggests but no test or measurement confirms.

## 1. Overview: two halves, each defined without the other

A search (`src/search.rs::run`) builds a small timetable of the corridor and
then splits the work in two:

- **The server finds the network** (`src/reach.rs`): every ride, wait and
  walk that *some* connection in the time box (section 2) uses, plus the stretches of
  every change's fallbacks (what to do when a change is missed). It lists no
  connections and compares none. A step is either on such a connection or
  not; the passes decide that exactly, with no effort cap.
- **The page finds the best connections over that network**
  (`web/raptor.ts`): those no other beats on departure, arrival, changes,
  worst buffer at a change (a buffer above 90 minutes counts as 90: more is
  enough) and the chance that every change works (`web/odds.ts`). This is
  the list when the plot opens, again on each click of a
  line or station (a *pick*: the connections must pass it), and a selected
  connection's fallbacks (`web/fallback.ts`).

Why the split: Frankfurt Süd → Hamburg Hbf over one hour has 396 000
connections (`src/usable.rs`); listing them one by one is slow and sending
them large. The network of what they use is drawn once (0.2 MB there), the
passes that find it take milliseconds, and the page's search over it takes
milliseconds to a few hundred milliseconds (section 7). The page can answer
a pick without asking the server, because every connection through the pick
is already on the network.

**The principles** the design keeps to; every rule below should be
justifiable by one of them (section 8 lists each rule with its reason):

1. **Results are defined, not computed.** What is drawn and what is listed
   each have a definition that doesn't mention how they are found ("every
   step some connection within the limits uses"; "the connections no other
   beats on the four criteria, meeting the picks"). The code may compute
   them any way that gives exactly that.
2. **No result depends on effort.** No cap, no step limit, no time limit
   decides what is drawn or listed. Where something is cut off anyway, that
   is a known gap (section 6).
3. **The server and the page share one set of rules.** The network is
   exactly what the page's searches can use: nothing they need is missing,
   nothing is drawn that none of them could use. Where this isn't so yet,
   section 6 says so.
4. **Rules are about the connection, not the path.** The limits and the four
   criteria decide; rules about a whole path (no station twice, no detours)
   are not used, because the criteria already rule out what such a rule
   would, except where a pick needs it. The few remaining rules close
   specific loopholes (section 8).
5. **Every exactness claim has a brute force.** Both searches are compared
   with a search trying every path on random timetables (section 5).

```mermaid
flowchart TD
    Req["Search request<br/>(form → /search?from=…&to=…&at=…)"] --> Rough["Rough routes<br/>Transitous, EFA, SJ (src/rough.rs)"]
    Rough --> TT["Timetable<br/>DB, Trafikverket boards and runs, merged (src/timetable.rs)"]
    TT --> P1["First pass: reach::connections<br/>network on the boards-only timetable"]
    P1 --> Want["complete::wanted<br/>DB-only trains ridden, widest gaps first, ≤ 20"]
    Want --> Fill["Planners::whole_run + timetable::add_stops<br/>stops filled in from a planner (Transitous)"]
    Fill --> P2["Second pass: reach::connections<br/>on the completed timetable"]
    P2 --> FB["fallback::drawn<br/>reach::from_each from every change station"]
    P2 --> Data
    FB --> Data["Plot data (src/plot.rs::render)<br/>pieces, network, limits, heights"]
    Data --> Page["Page (web/plot.ts)"]
    Page --> List["List: raptor.ts::bestConnections, no needs"]
    Page --> Picks["Picks: bestConnections with needs, on click"]
    Page --> Hover["Hover: reach.ts::network reach, no search"]
    Page --> Sel["Selection: route + fallback.ts::Fallbacks.forChange"]
```

## 2. Definitions and rules

Both halves follow the rules below. Where they differ, section 6 says so.

**Connection.** Leaves the origin in the time box (below), takes one or
more trains, and arrives at the destination. Between trains it waits at a
station or walks. It may start with a walk to a nearby stop (Göteborg Central
to the bus terminal next door); it then leaves when the walk starts, the
first train's departure less the walk (`reach.rs::Graph::firsts`,
`raptor.ts`, round 0). A walk alone, or a walk from the origin straight to
the destination, is no connection.

**Ride, wait, walk.** A *ride* is one train from where it is boarded to where
it is left. A *wait* is time at a station between arriving (by train or on
foot) and the next departure. A *walk* is a way on foot between two stations.
In the plot these are the pieces (`src/usable.rs::Usable`): rides as runs of
a train, waits merged per station, each walk once.

**Change.** Leaving one train and boarding another, maybe with a walk
between. Staying on a train where it could be left is no change: no wait is
drawn for it, and it doesn't count (`reach.rs::Graph::wait`,
test `staying_on_a_train_is_no_change_even_where_a_train_past_the_destination_arrives`).
A connection may board the same train again further on, after leaving it:
walk ahead to its next stop, or ride ahead on another train and catch it
there, where that leaves later and so is not beaten.

**Buffer.** At a change, the time between being ready for the next train and
its departure. Negative for a missed change. A connection's *worst buffer* is
its smallest; the page compares it capped at 90 minutes
(`model.ts::ENOUGH_BUFFER`). The page counts a buffer from the latest time
reached (below), not from the last arrival (`raptor.ts`, boarding:
`slack = boarded - l.now`).

**Chance.** How likely every change of a connection works (`web/odds.ts`),
from one fixed spread of delays for all trains, given by the user (15 Dec
2026): how late a train arrives (3 % up to 5 minutes early, 40 % up to 3
late, 20 % 3–6, 10 % 6–10, 6 % each 10–20, 20–35, 35–60, 60–100, 3 %
later: as good as never), and how late it leaves the stop it starts at
(50 % on time, 30 % up to a minute late, 15 % 1–5, 5 % 5–10). The next
train leaves that late if it starts at the change station, as its source
says (`timetable::Call::starts`): DB Timetables lists no arrival there,
OpenBoards names it the origin, Trafikverket announces nothing before it,
Rejseplanen's run begins there, a Transitous leg is boarded at its trip's
`tripFrom`, at its time (also where that copy of the train goes into EFA's,
unless another copy or a board has it come from elsewhere), or a train
turned short starts again there (where a board's
gap ends, or past the last board of one cancelled at all of them); sent as
a ride piece's `starts`. Else, and for every train only EFA knows, it passes
through: as late as it arrives there, never early, plus that. A change works if the arriving
train's delay less the next train's is no more than the *time to spare*:
the next departure less when one is ready, the arrival plus the time
needed to change trains (`Limits.minTransfer`, the panel's setting), or the
end of a walk taking longer, or the latest time reached if later still
(`odds.ts::readyAfterRide`). The changes count as independent: the
chance is the product, kept as a sum of whole units of −ln (millionths,
`riskOf`) so that the search compares it exactly. The delays are worked
out on a 6-second grid (`STEP`) once per page and worker.

**Missed change.** A change the times (planned or live) miss by up to
`missed_by` (default 5 minutes, 0 = off) counts too: a train may still
wait, delays may shift. The page lists such connections after the feasible
ones, under "Only if a train waits". The rule: **a train is caught at most
`missed_by` before the latest time the connection has reached**, not before
its last arrival. Why: missed changes would otherwise add up. Changing from
one S1 to the one before it, station by station, each change missed by 5
minutes, ends up 20 minutes behind, and a loop out and back could come back
"earlier" to catch a train long gone. `raptor.test.ts` "missed changes don't
add up" has the small case: train 1 reaches station 1 at 20; shuttles out
and back each miss by 4 and come back "at 16"; train 4 at 12 would be 8
behind the arrival and is not caught. Server: `Head::now`,
`reach.rs::fits` (`tail.boards >= head.now - missed_by`), test
`missed_changes_dont_add_up_a_train_is_caught_at_most_missed_by_before_the_latest_time_reached`.

**The time box** (`reach.rs::connections`, from the search options `at`,
`arrive_by`, `extra_hours`, `missed_by`; the form's fields and the link's
parameters, see the README). The search gives a time and a tolerance X
(`extra_hours`):

- *Leaving after A* (the default): E is the earliest time a connection
  leaving the origin at A or later, with any number of changes, has arrived
  everywhere on the way: its arrival at the destination unless it misses a
  change (below). The box is [A, E + X].
- *Arriving by B* (`arrive_by`): L is the latest departure from the origin
  of the connections that have arrived everywhere on the way by B. The box
  is [L − X, B].

A connection counts iff it leaves the origin at the box's start or later
(both ends included: test `the_box_includes_both_ends`) and arrives
everywhere on the way, not only at the destination, by its end
(`Latest::Any`; `raptor.ts` filters each call's arrival and each walk's end
by `limits.end`; test
`arrivals_are_at_most_the_tolerance_after_the_earliest_arrival`). There is
no limit on changes: the box bounds the time, and the page's criteria
compare changes (test `any_number_of_changes_counts`).

E and L are found in two steps (`pivot_with`): first over connections
making every change (`missed_by` 0); only if there is none, over those
missing one by up to `missed_by` (tests
`missed_connections_count_when_they_are_all_there_is`,
`arriving_by_a_time_the_latest_departure_misses_a_change_only_if_nothing_else_gets_there`).
They may pass a station twice (test
`the_earliest_arrival_may_pass_a_station_twice`). E and L count every
arrival, as the box does, because a connection missing a change rides a
train that left before it got there: that train may reach the destination
before the connection reached the change, even before it left the origin.
Built on the destination's arrival alone, the box could leave out the
connection it was built on, or end before it starts (test
`the_box_is_built_on_when_a_connection_has_arrived_everywhere_also_missing_a_change`,
from a property test seed). The page gets the box
itself, as `limits.start` and `limits.end` (section 3), not how it was
found.

**Why a box and not a departure window.** The window bounded the departure
(`at` to `at` + `window`) and the travel time by the fastest connection
leaving in it plus `extra_hours`. Both ends depended on which connections
leave in the window: a late fast connection just past the window's end was
not in it, and moving the window to include it shrank the travel time limit
so that it could exclude slower ones it had held; the limit depended on the
connection that was fastest, so the set of connections was unstable. E
depends only on A, so the box is stable: a later, faster connection is in
the box exactly when it arrives by E + X (test
`a_late_fast_connection_sets_the_box_and_is_in_it`), and one leaving long
after A counts as long as it arrives in time (test
`a_connection_leaving_long_after_the_time_given_counts_if_it_arrives_in_the_box`).
With no upper wall on the departure, a loop that leaves early and comes
back is beaten on the page's criteria by leaving later directly, which is
in the box too: the loophole the window created (leave inside it, come
back, go on) is gone (`raptor.test.ts` "a loop out and back to where the
first train is boarded is beaten by leaving later straight there"). One
knob, X, replaces the window, "fastest + extra hours", and the changes
limit.
Arriving by B is the mirror (test
`arriving_by_a_time_the_box_runs_from_the_latest_departure_less_the_tolerance`).

**Cancelled and set-down-only calls.** A cancelled call is ridden through
but never boarded or left (`Boarding`, `Graph::new`); passing it is no visit
to the station. A call without a departure time (set-down only) can be left
but not boarded. Boarding also needs a departure at a call that isn't the
train's last, nor at the destination. A call the train reaches before it
leaves the boarding stop (merged data that disagrees) or one without any
time ends the ride (`reach.rs::ride_end`). The page gets the same
information as `skips` and `setdowns` per ride piece (`src/plot.rs::Piece`).

**Boarding and alighting restrictions.** Some calls may not be used to board
or to leave the train: per call, `timetable::Access` says whether passengers
may board and alight, or that its source says nothing (`None`: passengers
may, unless a merged copy says otherwise; riding through is always allowed).
They come from Transitous' `pickupType`/`dropoffType` (`NOT_ALLOWED`), EFA's
`callType` (`NOBOARDING`, `NOALIGHTING`), DB's hidden events (`hi="1"`) and
Trafikverket's announced events; SJ gives none. Measured on two searches'
Transitous answers (21 Dec 2026): 800 of 96 882 calls between a train's ends
(0.8 %, 310 trips), mostly long-distance trains: ICEs southwards may not be
left at Hamburg Hbf, Dammtor and Harburg, northwards not boarded there;
RE7/RE70 at Dammtor; Snälltåget. DB shows no restriction by leaving out an
arrival: no board lists a later call of a run with a departure only.
Trafikverket does: it announces the events passengers use, so a call with
a departure only may not be left (3943 Stockholm C → Malmö C departs
Södertälje syd only, 10 Dec 2026; Transitous: boarding only), one with an
arrival only not boarded. Where it announces both it says nothing (3943
departs Hässleholm, where Transitous has it alighting only). A ride from a
planner says only the rules of the halves it rides: none for its first
call's arrival nor its last call's departure (GTFS marks a trip's first
stop no-alighting, as Entur's NT from Malmö C at Malmö C).

Where copies merge (`timetable::merge`), a rule the base doesn't know is
the copy's: Trafikverket's run of 3943 takes Transitous' no-boarding at
Hässleholm; a planner's ride starting where the copy passes takes the
copy's rule for the arrival the copy gives it. Where both know, the base's
stands: no recorded copies from two sources disagree. Entur's Snälltåget
portions are separate trains (coupled portions of one source, see the merge
rows in section 8): the NT from Stockholm (fae5d39f; Malmö C neither boarded
nor left, Hamburg Hbf alighting only) may not be taken from Hamburg Hbf to
Berlin, the NT from Malmö C (e14b9d82; boarded at Malmö C, København syd and
Hamburg Hbf) may.

The server keeps to the restrictions where it builds a box: E and L of the
search (`connections`), E' of each fallback source (`from_each`), both in
`Graph::backward` with `restricted` (`ride_backward` boards and leaves
trains only where passengers may), and the `fastest-real` heights. It
**draws** without them: the network holds every stretch in the box, usable
with the restrictions or without. The page keeps to them while its switch
(in the side panel, `Panel.svelte`) says so (on by default;
`restrictions=off` in the link, which the server's job key ignores), in the
list, the picks' searches, the fallbacks (and the E' their box is built on)
and the hover highlight. Each request to the page's worker carries the
switch as it was when asked (`Ask.restricted`); a flip asks for the list
(kept per setting), the picks' list and the selection's fallbacks again, and
rebuilds the hover model (`plot.ts::restrict`). The box is the same
either way, built on connections keeping to them: E with them is no earlier
than without, so the box holds what the page finds with the switch off,
and the network holds it. If no connection keeps to the restrictions, there
is none (the switch can't help: nothing is drawn). Harburg → Hamburg Hbf
leaving after 10:44 (24 Oct 2026): ICE 686 would arrive first, 10:57, but
may not be boarded at Harburg; the box is built on ME 82116's 11:05 and
holds ICE 686 too.

**Walks.** Footpaths come from MOTIS's walk legs, plus a 5-minute walk
between nearby stations kept apart (platforms within 300 m;
`timetable.rs::footpaths`). A walk may chain several footpaths, the
shortest way only (`reach.rs::Walks`, test
`walks_may_follow_walks_the_shortest_way`). Nothing walks on from the
destination, and no walk ends at the origin. Between trains there is one
walk (one chain), never two separated by a wait. The plot draws every
footpath on some shortest walk (`Walks::between`).

**Not a rule: no station twice, no detours.** A connection may pass a
station twice (a stop its train doesn't make is no visit), take a detour
(ICE 774 to Kassel, then ICE 772, which also left the origin) or ride away
from the destination (S-Bahn Mannheim → Heidelberg for an ECE that skips
Mannheim). Why that is safe: a loop or detour that only costs time is beaten
on the four criteria by the connection without it, so the page never lists
it unless a pick needs it. Why it is intended: the old path rules hid
connections that are best on the four criteria, e.g. walking to the same
train's next stop or riding ahead to catch it further on, where that leaves
later; and the detour rule needed a train's earlier stops, which the page
only knows where the network has them. The earliest arrival through a
cancelled stop and back there for a change sets the box's end
(`search_tests.rs::the_earliest_arrival_may_come_back_to_a_stop_it_passed_cancelled`:
IC 4, the earliest arrival never passing a station twice, is over an hour
later and isn't drawn).

**Dead ends are not drawn** (`dead_ends.rs`). The network the search and
the fallbacks found is taken as a graph of stations and split at its cut
stations; what hangs off one station and holds neither origin nor
destination goes. Every connection into such a part comes back out through
that station, so waiting there instead beats it on all four criteria, in
the same box; a missed change in it is a missed change there, later. The
rule needs no time and runs once on the finished network, so the passes
and McRAPTOR keep no path rules. Where the train in may not be left at
that station, or the train out not boarded there (cancelled, or a
restriction, which the page may or may not respect), waiting there is no
way and the part stays. A train running on into a dead end is drawn up to
its station; one running out into it and back through that station is
ridden through and stays whole. What is left only towards the origin but
entered from the way on is no dead end: a fallback may go back to start
again (Snälltåget 30 from Mölndal to Gamlestaden and Trollhättan, then back
to Göteborg C, on Göteborg C → Bad Dürkheim, 21 Dec 2026); telling a
pointless way back from a useful one needs the times. It
is no "no station twice" rule: a loop through stations on the way (Köln
Hbf → Messe/Deutz and back) stays, since telling those is a search over
paths McRAPTOR can't do (measured on 8 Dec 2026 searches: up to a quarter
of the pieces, against 0–22 % the dead ends take).

**The rules that remain:**

- Never back to the origin: no train is ridden to it, no walk ends there
  (`ride_end`, `Walks::new`, the `alight` table; in the page, `raptor.ts`).
  With the departure window, riding out and back made a connection leave
  within the window though it really started later. With the box, the
  connection leaving later directly is in the box too and beats the loop,
  so without missed changes the rule only prunes the list: `raptor.test.ts`
  "with no change missed, never back to the origin only prunes" compares
  the best keys with and without it on random networks. With missed
  changes it does more and is kept: out and back to the origin can catch a
  train that left the origin before the box's start, missed by up to
  `missed_by` from the latest time reached ("never back to the origin: a
  change missed there doesn't catch a train that left before the box's
  start"), and "out by train, back, then walk to the destination" would be
  a walk-only connection in disguise. On the server it also keeps such
  loops out of the drawing. After a walk from the origin, coming back to
  where the first train is boarded is allowed on both sides: such loops
  are rare and almost always beaten (decided in review of #144).
- On the server, a ride ends where the train first stops at the destination
  and may be left there (`ride_end`: the call after it is the end). A stop
  at the destination that may not be left (ICE 683 southwards at
  Hamburg-Harburg) doesn't end it: the train is ridden past, to come back
  on another (ME 82130 from Lüneburg), as the heights' `fastest_journeys`
  rides it. The cost: such trains are kept on past the destination in every
  pass, also without the restrictions (where they could be left there), and
  a ride on and back can be drawn. Nothing leaves the destination. The
  origin's mirror (a train that may not be boarded at the origin, ridden
  through it from a stop before) stays cut: never back to the origin holds
  for riding through it too, in the page as on the server.
- Staying on a train is no change.
- Boarding the same train again further on is allowed (above).

## 3. Server: the network (`src/reach.rs`)

### What a pass computes

The timetable becomes a graph (`Graph::new`):

- a *boarding* per call a train can be boarded at, with `end`, the first
  call it can't be ridden to (`ride_end`);
- a *node* per place and time a connection stands ready to go on: where a
  train is left (station, arrival), or where a walk after a train leads
  (`walked: true`). Walks lead on only from nodes reached by train, so walks
  never follow walks except as one chain.

First the box (section 2): a backward pass with `Latest::Any` gives, per
first train (`Graph::firsts`: leaving the origin at A or later, or any
time up to B), the earliest time its connections have arrived everywhere
on the way; E is
the earliest of those (`Tails::earliest`), L the latest departure with one
by B (`Tails::latest_departure`), with `missed_by` 0 first and only if that
finds none with `missed_by`. Then two passes run over the graph in rounds,
as RAPTOR's rounds (round *k* boards the *k*-th train), until a round finds
nothing new: with no limit on changes, the rounds end because each place
keeps a Pareto set over finitely many times (below).

- **Forward** from the first trains in the box (`Graph::forward`) keeps,
  per boarding and per node, the *ways there* (`Head`): `deadline`, by when
  it must arrive anywhere (the box's end); `now`, the latest time it has
  reached. A round rides the fresh boardings on (`ride_forward`), walks on
  from where they are left (`walk_forward`) and boards the next trains
  (`board_forward`). A train leaving before `now` (missed by at most
  `missed_by`) is caught as if then: its ways keep their `now`.
- **Backward** from the destination (`Graph::backward`) keeps the *ways on*
  (`Tail`): `boards`, the earliest departure of the trains still to take
  (at most the place's time: later ones are caught whatever the latest time
  reached there); `latest`, the latest time it arrives anywhere
  (`Latest::Any`), or at the destination (`Latest::Arrival`, for the
  earliest arrival the fallbacks' boxes are built on).

**The fit test** (`reach.rs::fits`): a way there fits a way on iff

    tail.boards ≥ head.now − missed_by
    tail.latest ≤ head.deadline

A step lies on a connection in the box iff a way there and a way on
from it fit (`Graph::draw`):

- a train from a boarding is drawn up to the furthest call where some way
  there, ridden to it, fits some way on from the node there;
- a walk on after a train is drawn if the ways there (by the walk's end)
  fit the ways on at its end;
- a wait at a node runs from the node's time to the first and to the last
  train some connection takes from there (`Graph::wait`); a missed change's
  wait runs back from the arrival to the departure. A train that arrives
  and is left at the node counts only for connections arriving there on
  another one: staying on is no change (`Graph::left_at`);
- a walk from the origin to the first train is drawn, with a zero-length
  wait at the boarding.

### Dominance, and why the decision is exact

Each boarding and node keeps only the ways no other is at least as good as
in every respect (`offer`). `Head::beats`: no earlier deadline, no later
`now`. `Tail::beats`: no earlier `boards`, no later `latest`. The fit test
is monotone in each field: if a
way fits, any way at least as good in every field fits too. So dropping a
beaten way never changes whether *some* pair fits, and the drawing is exact:
the same as checking every connection one by one (section 5). A *Pareto
set* is such a set of ways none of which is beaten by another.

### Why the sets stay small

The latest time reached is never more than `missed_by` after a place's time:
every train caught leaves at most that much before it and arrives after it
leaves. So a way on whose first train leaves at the node's time or later
fits any way there in that respect, and of those only the earliest `latest`
matters (`board_backward` merges them into one `Tail` with `boards` = the
node's time). Only ways on catching a train within `missed_by` before the
node's time are kept apart. The same holds forward (`board_forward`: the
heads ready by a departure become one head with the best deadline). In
practice a place holds a handful of ways.

### Fallbacks (`src/fallback.rs`)

For every change some connection on the network can make, the plot also
draws the stretches of that change's fallbacks, so the page can find any
connection's fallbacks itself. `fallback::sources` lists, per train
arrival on the network (and every station a walk chain leads to from it, by
the shortest way, as the passes walk) and per departure at that station or
where the walk leads, caught or missed by at most `missed_by`:

- the change station, from one minute after the missed departure or from
  when the traveller is ready, whichever is later;
- the same from the arrival on;
- where the missed train leaves, after a walk.

This is a superset of the changes connections make: it pairs every arrival
with every departure there, each source with the train its change missed.
`reach::from_each` then runs one multi-source
pass with `Spread { extra, missed_by }`, the main search's box again from
each source: E', the earliest arrival from there leaving then or later
(with every change made; only if there is none, with missed ones, as
`connections` builds its box: a missed one never makes the box tighter, so
allowing them only adds fallbacks), and the box [after, E' + X], X the
search's tolerance (`extra`): connections leaving then or later, with any
number of changes, missed by up to the search's `missed_by` (as the
list's), arriving everywhere by E' + X. No window: a fallback leaving hours
after the missed train is drawn when it lands by then (RJ 388 in
`fallback_tests.rs`
`fallbacks_leave_after_the_missed_train_and_arrive_within_the_tolerance_of_the_earliest_from_there`).
E' never catches the missed train, as the page's search
(below): the backward pass for it lets that train be caught only as a
change made, as if it left `missed_by` earlier (a train is caught at most
`missed_by` before a place's time). Where the plan boards it or before is
then never reached: every source leaves after it. With every change made
nothing catches it anyway, so only E' with missed ones takes a
pass per missed train, and only for sources with nothing made. No change
limit: rides counted to the destination include the
plan's own after a fallback is back on it, so a limit of three changes
(four rides, as until review of PR #146, hunter round 848) left out the
way to a rejoin before a plan with several changes still to come, and the
page, which searches only the network, couldn't find it
(`fallback_tests.rs`
`the_way_to_a_rejoin_is_drawn_however_many_trains_the_plan_has_after_it`).
The page prefers fewer changes anyway (a criterion). A departure counts in
the box of every source at that station leaving then or before, by the
latest end of those (`from_each_holds_a_departure_in_the_boxes_of_the_sources_before_it`).
Fallbacks may come back to where
they started (no origin rule), and the drawn ones may catch the missed
train (the page's don't: the server draws a superset). Fallbacks of fallbacks are not drawn: the
sources come from the main connections' pieces only (`search.rs::drawn`).
In arrive mode too fallbacks leave after the missed train, as who missed a
train does, and are bounded from the earliest arrival from there.

### The departures the rough routes cover (`src/rough.rs::departures`)

The box is exact only over the timetable, which is built from the rough
routes, which must already know which departures to cover. The planner's
first answer about the time (`Motis::plan`, or `plan_arriving` with
`arriveBy=true`) estimates it: leaving after A, from A until E_est + X + 1 h
less the shortest trip among the answers (a connection leaving later can't
arrive by the box's end); arriving by B, from L_est − X − 1 h until B less
the shortest trip. The hour (`MARGIN`) covers an exact box that ends later
(or starts earlier) than the estimate: the planner's earliest arrival can be
infeasible in DB's live data, so the exact E is later. A box reaching
further than that may miss a little at its far end (section 6). The shortest
trip is the planner's, not a true lower bound: a faster connection it didn't
answer with may be cut at the far end too. With no answer, the departures
are those X + 1 h after A (arriving by B: before B), so the EFA's journeys,
which the planner may lack, still count. Leaving after A, that
first answer is the hour from A, the rough routes' first slice
(`Departures::first_slice`): it is passed on, not asked again, even with
`--fresh` or no cache. Arriving by B, it answers another question
(`arriveBy`) and the slices are all asked.

These departures are asked for in one-hour slices (`rough.rs::sliced`):
the planner drops a departure that a later one arrives as early as, and
each slice keeps its own best. A slice starts an hour after the one before
it, or at the first departure that one's answers show if that is later
(`next_slice`): MOTIS pads an hour without departures with later ones, so
the hours before that first departure are empty. Leaving Elmstein, Schule
for Neustadt (Weinstr) Hbf after Saturday 23:00 (the next bus Sunday
09:36), the departures run to Sunday 11:36 and cost 3 requests instead of
13 (`hours_without_departures_are_not_asked`). A departure in the skipped
hours that MOTIS dropped for a later one arriving as early would be
dropped from an hourly slice there too, assuming MOTIS compares
departures across all the time it searched (not checked). Since the next
slice is known only from an answer, slices are asked in pairs, a slice
together with the hour after it, which is the next slice where service is
dense; where the answer shows a gap, that request was spent for nothing
(one per gap) and its answer is dropped, so the slices and answers are
those asked one after another
(`the_hour_after_a_slice_is_asked_alongside_it`). The main pair
thus keeps MOTIS's two concurrent requests busy before hubs are picked;
the hubs' pairs run side by side. EFA is still asked every hour: it answers
journeys whose first train leaves before the time asked (RNV 4 at 04:13
for 05:00), so its first departure doesn't show that the hours before it
are empty.

### Stop completion (`src/complete.rs`, `search.rs::searched`)

A train known only from DB boards has calls only where boards were fetched
and looks like a slow nonstop train (FLX 1236 Frankfurt Süd → Hamburg via
Berlin). The search runs in this order:

1. First pass on the timetable as built (`reach::connections`).
2. `complete::wanted`: of the trains the first pass's rides use, those no
   planner knows the stops of (`Trip::from_planner`) whose known calls are
   at least 20 minutes apart, widest gap first, at most `MAX_TRAINS` = 20.
3. `Planners::whole_run` asks the planners that can look a run up, by
   precedence, until one knows the train. Only Transitous can so far
   (`Motis::whole_run`): it finds its copy among the departures at the
   train's first known call (same time ± 2 min, the number in its name or
   trip id), two requests per train; `timetable::add_stops` adds its stops
   where both agree.
4. Second pass on the completed timetable, then the fallbacks. Changes at
   the stops filled in count like any other (commit 30421c0: ICE 1572 and
   RE98 at Gießen, Marburg, Wabern).

The budget can crowd trains out: with more than 20 gapped trains, those
with the smaller gaps stay as they are, and changes at their missing stops
are neither drawn nor listed. Only trains the first pass rides are
considered: a train only a fallback rides, or one the second pass reaches
through a stop filled in, is not completed. There is no warning for either.

### What goes into the plot data (`src/plot.rs::render`)

- `pieces`: rides (points per call, `skips` for cancelled calls, `setdowns`
  for calls without departure, `no_board` and `no_alight` for calls
  passengers may not board or leave the train at, `span`: the run's first
  and last call in its
  train, `starts`: a board says the train starts at the first), waits and
  walks, each once. Times are whole unix minutes.
- `network`: the indexes of the pieces on the network (connections and
  fallbacks alike; the page can't tell them apart and needn't).
- `limits`: origin, destination, the box as `start` and `end` (unix
  minutes; a start within a minute rounded up, an end down, so the page
  never counts what the server didn't), `missed_by`. The time needed to
  change trains is the page's own setting. The
  page's fallbacks keep limits of their own (section 4).
- `metrics`: station heights per metric; `names`, `trips`, `stations`.
- `bahn` (`src/bahn.rs`): DB's EVA number per station, and per drawn
  train DB sells its name as bahn.de writes it (a long-distance train by
  category and number, "ICE           513"; an S-Bahn by its line, "S3";
  any other regional train by its number; one running only abroad by the
  names seen there, "R            1114" for an Öresundståg, an RE "R" in
  Denmark but "RE" in Switzerland, or null) with its calls' planned times,
  and a call's own EVA number where its DB board names another stop of the
  station (`Call::stop`: OpenBoards lists München Hbf's S-Bahn at München
  Hbf (tief), 8098263; bahn.de finds the S3 only by that).
  `web/booking.ts::bahnLink` makes the selected connection bahn.de's
  "reconstruction context" from them (per train: `T$A=1@L=<EVA>@$…$<planned
  departure>$<planned arrival>$<name>$$1$$$$$$`; between two trains at
  different stops a walk `W$…` from the arrival for the walk's minutes, 0
  for a change within a station: without it bahn.de finds nothing) and passes it as `gh` to
  bahn.de's search with `cbs=true`, which then shows that connection alone,
  priced. Probed 21 Dec 2026: a context joining ECE 151 with ICE 513 at
  Mannheim, which DB's search doesn't pair, was priced; stations by EVA
  number alone work, a context without train names doesn't. Abroad (1 Jan
  2027) ICE 76 + RJ 384 + Öresundståg 1130 to Göteborg, a change DB didn't
  offer, was priced too. Stations abroad that no board gave DB's number get
  it by name and position (`src/foreign_stations.rs`), only here: as an `Ident` it
  would decide whose board a station gets. A
  regional train across the border is a German one, named by its number, if
  any feed gives it a German operator. Transitous's planner answers with one
  feed's copy of a train, often the neighbour's (RB93 Forst → Cottbus as
  Koleje Dolnośląskie's D14), and DB's boards don't say who runs a train, so
  for those crossing the border `search.rs::who_runs` asks for the
  departures at their German stations, which list all copies: one request per
  station, at most 5 (`bahn::undecided`). Without a train's name or a
  change's number, the link is a plain search between the ends. bahn.de's bot
  protection blocks a browser after a few quick requests, so the server
  can't fetch prices itself; the user's browser opens the link.

The page decodes this in `web/data.ts::load` (minutes to ms).

## 4. Page: the best connections (`web/raptor.ts`)

### McRAPTOR

`bestConnections(pieces, network, limits, needs)` is McRAPTOR, multi-criteria
RAPTOR: round *k* boards the *k*-th train, rounds run until one finds
nothing new (no limit on changes), and each station keeps a *bag* of
*labels*, the partial connections no other beats. Runs of one train that
the network splits at a stop are joined there first (`joinedRuns`): riding
through is staying on.

A **label** (`Label`) holds:

- `dep`: when the connection leaves the origin;
- `arr`: when it is here, ready to go on (before the first train: the walks'
  length so far, as the departure isn't fixed yet);
- `now`: the latest time reached;
- `ready`: from when the next change's time to spare counts (the latest
  time reached, or later: an arrival plus the time needed to change trains);
- `rides`: trains so far;
- `slack`: worst buffer so far (`null` before a change);
- `risk`: the changes' chance so far, in units of −ln (less is likelier);
- `met`: the needs met so far, a bit each;
- `cues`: before the first train, which picked walks and stays the walks
  meet for which departure;
- `step`, `prev`: how it got here, to rebuild the connection;
- `back`: with a plan (fallbacks only), on it since a meeting (below), or
  `null`.

Round 0 is the origin and every walk chain from it. Each round scans every
run once: labels from the last round board at its calls (the first train
leaving, less the walks, at the box's start or later; missed-by and buffer
as in section 2), riders are
dropped at a call without arrival, at the origin, past the box's end
or where the arrival is before boarding, and each
call that isn't passed gives a new label.
Walks follow (`walkOn`), chains included. Labels at the destination go to
`arrived` and go no further.

**Dominance** (`dominates(a, b)`): `a` leaves no earlier, has no later
`now` and `ready`, no more rides, no smaller capped buffer, no more risk,
meets every need `b` meets, and has the same `cues`. On arrival:

- before the first train, only the same `arr` (walk length) will do: the
  times are open until the first train fixes them;
- where a picked stay or walk still to come starts or is stood, or is
  walked to from here, only the same arrival will do: a walk starts when the
  train is left, and a missed change's wait reaches back from the arrival.
  `timedAt` holds this per station, as a mask of those needs; once `b` has
  met them, an earlier arrival does again;
- elsewhere the earlier arrival does all the later one does.

Without the per-station mask, requiring the same arrival everywhere kept
nearly every label: with SJ 481, ICE 203 and a stay at Klostergården picked
on Göteborg → Freiburg-Littenweiler, each search took 3–34 s instead of
0.2–0.75 s (commit 091fc77).

`now` is part of dominance because a label further behind can still catch a
train the other can't (test
`of_two_ways_to_a_place_with_the_same_trains_the_one_that_reached_an_earlier_time_catches_more`
for the server's `Head::beats`, the same reasoning).

**Cues.** Before the first train the times are open: a walk from the origin
starts when the connection leaves, which the first train fixes. A walk
reaching a picked walk or a stay records, per departure, which needs it
would meet (`cued`); boarding the first train then adds those for its
departure. The same `Cues` instance means the same cues, so dominance
compares them by identity.

**Final filter.** Of the labels at the destination meeting every need,
those whose key (departure, arrival, changes, capped buffer, risk; with a
plan, since when back on it, below) no other beats.
Results are sorted latest departure first, then earliest arrival; the panel
shows feasible ones first, each group by departure (`plot.ts::inListOrder`),
at most 200 (`MAX_LISTED`).

**Back on plan** (`Start.plan`, fallbacks only). Searched with the plan
whose train was missed, being back on it is a fifth criterion: back on plan
at *t*, from *t* on the connection goes as the plan does to the
destination, the same trains and walks through the same stations; *t* is
the later of the two arrivals where they meet for good (the connection's
and the plan traveller's). Earlier is better; never back is worst. Boarding
a train of the plan ahead of the plan, they meet where the plan boards it
(both arrive there, the connection on the train); after the plan boarded
it, where the connection boards it (the plan traveller arriving on it); a
train of the plan left elsewhere than the plan leaves it is no meeting.
Back on plan means being where the plan has the traveller at the plan's
time: taking a walk of the plan, they meet where it starts only if the
connection is there by the time the plan traveller sets off on it (back
since then); one there later walks on as any connection, and meets the
plan at its next train if it catches it. Before (review of PR #146, hunter
round 851), any connection walking the plan's final walk was back, however
late: one landing 45 minutes after another with as many changes, leaving
earlier, was kept by the fifth criterion, listed first and not marked
(`fallback.test.ts` "back on plan by the plan's final walk only if at its
start when the plan sets off on it"; `raptor.test.ts` "back on plan by a
walk of the plan only if …", "… by walks before the first train …"). A
label carries `back`: the plan step it stands before (`at`), the two
arrivals (`arr`, `plan`; before the first train `arr` counts from the
departure, as the label's, and whether it reached a walk of the plan in
time is told when the first train fixes the departure) and the plan step
where they met (`from`); the connection's steps from there on are the
plan's (`Connection.back.step`: its line is written up to that train or
walk, marked "(back on plan)", and drawn up to it). Taking the plan's next
step keeps it; a step the plan takes from here starts a new meeting; any
other step drops it. A rider carries, per call where the plan leaves one
of the train's rides, the meeting it would be there (`Aboard.backs`). At
the destination, a label at the plan's end is back since `max(arr, plan)`.
In dominance `a` must be back where `b` is, no later (before the first
train: each arrival no later); `b` not back asks nothing of `a`: where `a`
is back since, it met the plan no later than the plan stands here and than
`a` is here itself, so whatever follows `b` can only get back later, and
leaving the plan both meet it again alike (arriving no later, `a` reaches
a walk of the plan in time wherever `b` does). A plan visiting a station
twice could walk the same footpath twice; the search meets it at the first
(the brute force's plans visit no station twice).

With a plan the change limit counts as without one, to the destination,
the plan's trains after the meeting too; fallbacks set none (below).
Changes are missed by at most `missedBy` everywhere, the plan's too: the
plan was found under the same `missedBy` (fallbacks miss changes as the
list does), so its own changes need no exception. Before (review of PR
#146, hunter rounds 837 and 848), fallbacks had a limit of three changes:
counted to the destination, a rejoin vanished when the plan had more than
three changes after it; held only up to the rejoin (the plan's rest riding
past the limit, `held`), the page found it but the server, counting to the
destination, didn't draw the way there. Since the criteria prefer fewer
changes, the limit went (`fallback.test.ts` "back on plan, the plan's
trains after the rejoin count toward no change limit", "… the plan's own
missed change after the rejoin is taken as planned"; the random networks'
brute force has plans with up to five changes and the search's
`missedBy`). The plan's calls on a train are told apart by station and
time, as a train may come back to a station or take no time between two
(`raptor.test.ts` "back on plan: the plan's calls are told apart by
station and time").

**Ties.** Connections with the same key usually come as one: the bags drop a
label beaten by or equal to one kept, unless the two are equal in every
field (`same`). Two can survive where their labels differ in what dominance
compares but the key doesn't (`now`). README's example: the same
trains changing at another station list once; picking the other station
finds that one.

### Picks

A click on a line or station toggles a pick (`picks.ts::toggle`); each pick
carries a *need* the listed connections must meet (`model.ts::Need`) and a
highlight (below). How McRAPTOR meets each need:

| Need | Picked | Met when |
|---|---|---|
| `station` | a station name | the connection calls there, walks from or to it (`atStation`); passing a cancelled call doesn't count |
| `stay` | a moment on a wait or a standing train | it stands at that station over that moment: in a train standing there, or between arriving and the next departure (for a missed change, between departure and arrival); not at the origin before the first train |
| `ride` | a stop-to-stop stretch of a train | it rides that train from that stop at that time to that stop at that time |
| `walk` | a walk | it walks that footpath starting then |

`picks.ts::narrow` collects the needs; `plot.ts::withBest` asks for
`bestConnections` with them on each click and keeps the result per set of
needs. Connections found through picks are added to the list's model
(`chainOf`), marked when beaten overall. If one connection is left it is
selected (`pinAfter`).

### The list on load and on click

On load the page asks for `bestConnections` with no needs (`plot.ts`,
`listed`). On a click the picks narrow it as above; `Esc` or a click on the
background clears picks and selection.

The link holds the picks, the selection and the metric
(`web/permalink.ts`): one `pick` per pick in their order, a JSON array of
its kind, station, time (UTC, to the millisecond on a wait), then train
and where and when it is left (a stretch differs between metrics where a
stop has no height in one), or walk's end (a station's row has no time); a station is its name, or
where another station shares it, [name, n], which of them (1 for the first
in the plot's order), in picks and selection alike; `select`
the selected connection's trains and walks, each with where and when it
starts and ends; `metric` the heights' id unless the plot's own. A station
without a height in a metric has no row there and no stops on its lines,
and switching the metric keeps such picks (`atHeights`), so on load each
pick is looked up at the link's metric, then at the others in turn, and
all are shown at the link's. Named by names and times, not by the plot data's
indices, which a search run again (the server keeps the last 20) may
number differently. `plot.ts` rewrites the link (`replaceState`, as the
switch does) whenever the picks, the selection or the metric change
(`pin`, `choose`, the metric's select).
On load each pick is looked up among the drawn lines by its station and
time and kept if its key is the same (`linkedPick`); the selection waits
(`linked`) for the list it belongs to, the picks' (`withBest`) or without
picks the best overall (`askList`), and is selected if listed there. What
isn't found is dropped, and the link with it. The server's job key
ignores `pick`, `select` and `metric` (`serve.rs::PAGE_ONLY`).

### The worker (`web/search.worker.ts`)

The searches run in a Web Worker, so the page stays responsive however
long they take (hundreds of milliseconds for picks on big searches, up to
a second or more for a selection's fallbacks, section 7): the list on
load, the best through the picks, and a selection's fallbacks
(`search.ts::Searches`, which calls
`bestConnections` and `Fallbacks.forChange` as the page did). `plot.ts`
sends the worker the network once (the pieces as the search reads them,
the limits, names and zone), then requests, each with the panel's settings
as they were when asked (the switch, the time needed to change trains;
lists and fallbacks are kept per setting); answers are plain data
(`Connection`s, `Alternative`s), which `plot.ts` turns into drawn pieces
and texts (`chainOf`, `addPiece`) as before. A new time needed to change
trains also counts the connections found already anew (`setTransfer`: their
chances, flags and texts). Requests go in lanes
(`lanes.ts`): "list", "picks", "detail", "fill" (the fallbacks drawn, see
*What is drawn*). Per lane only the latest request
counts: the worker skips one replaced before it started (`Desk`: one
request per task, so requests arriving meanwhile replace waiting ones), and
the page drops an answer to a replaced request, or to a lane it dropped
(`Lanes`: `Esc`, picks whose list is known already). A burst of picks thus
runs at most the search under way and the last one, and a slow answer
never overwrites a newer state. While a lane the panel shows waits, its
title says "Finding connections…" (the selection: "Finding the
fallbacks…") with a light running under it (`Panel.svelte`, `busy`); the
highlight and the picks show at once, as they don't need the search. A
search that throws is answered with why (`Desk` catches it, and runs the
requests waiting as before), which closes its lane as an answer does: the
panel says "The search failed: …" where the answer would show (the list's
title, or the selection's fallbacks), without the light; the picks' failed
list is empty, so a selection kept while their search ran goes, as it would
for an empty list (`pinAfter`). Asking again (picking, selecting the
connection again) runs it again; an answer then replaces the failure. Only
the worker failing outside a search (it could not start) comes as its
`error` event, failing every request awaited
(`Lanes.failAll`) and, for the rest of the visit, every request asked later,
at once (in a microtask, so the asker sees it pending first) without posting
it; a script that fails to load gets a plain `Event`, which carries no
message, so the reason given is that the search worker could not start. The
worker is
part of the page's one script: Vite bundles it into a string started from
a Blob URL (`?worker&inline`), as the server embeds one script per page.

### Selection: route and fallbacks (`web/fallback.ts`)

A selected connection shows its route (`connections.ts::route`) and, per
change (`fallback.ts::transfers`), its fallbacks (`Fallbacks.forChange`):
what to do if the next train is missed. They come from `bestConnections`,
the list's McRAPTOR, run from where the train arrived, from one minute after
the missed departure or the arrival, whichever is later, and, after a walk,
also from where the missed train leaves, from one minute after it or when
the traveller is there. Limits: the main search's box again, from there:
E', the earliest arrival from there (a first `bestConnections` with no end;
with every change made, only if there is none with missed ones, as the
server and the list: a missed change has a negative buffer and beats no
working one, so allowing them only adds fallbacks), then the connections
leaving then or later and arriving by E' + X, X the main search's tolerance
(`extra`, sent in the plot data's limits): no window, any number of
changes (the criteria prefer fewer; the server's network has them all,
`src/fallback.rs`), changes missed by up to the search's `missedBy` as the
list's (shown as the list shows them, ✗); also when the main search
arrives by a time, as who missed a train leaves after it. With none, the
panel says "no other connection from there". So each place gives
the connections no other from there beats on departure, arrival, changes,
worst buffer and chance, as the list, and on when they are back on the plan
(`bestConnections(…, { plan })`, above), all counted to the destination:
the next good train and the latest that still works, not only variants of
the best one, which a traveller who just missed a train easily misses too,
and one back on the plan early next to one landing earlier on its own. In
"back on plan on the first train" (`fallback.test.ts`; plan RE 1, RE 2 B→C
missed, T C→X, R 4 X→D), staying on T from B lands first (10:40, never
back: the plan leaves T at X); leaving T at X for R 4 is back since T
reaches C (09:39, the plan traveller there at 09:30); S to X for R 4 since
the plan traveller reaches X (10:00); S to X, then T on to D (10:40, a
5-minute change) is beaten by staying on T.

This replaced, in the same PR, a first fix that ended a fallback once back
on the plan (`rejoin`), arriving as the plan does, its changes and buffer
counted until then, as the ranking (`standing`) counted them: the plan's
later changes had made S 4 to C, then the plan's ICE 3, lose to X 1–3 in
the search (review of PR #146). Now both count to the destination and S 4
stays by being back on the plan (`fallback.test.ts` "back on plan, a route
as fast with as many changes doesn't hide it").

A fallback never catches the missed train (`Start.missed`), a rule of the
search, so with a walk before the change or not: never boarded where the
plan boards it or at a stop before (a departure of that train no later
than the plan's), nor further on as a missed change (there after it left,
within `missedBy`). That is catching the train the change missed, not a
fallback. Boarded further on by its departure there, having overtaken it
on a faster train, it is one (back on the plan). Without a walk, never
coming back to the origin already kept it out where the plan boards it;
after a change with a walk the missed train leaves from elsewhere, and a
tram there, missing it by up to `missedBy`, was offered as the fallback
for missing it; and S 9 reaching C three minutes after the missed ICE 1
left there was offered as boarding it, under "Only if a train waits"
(`fallback.test.ts` "the missed train is no fallback where the plan boards
it", "… overtaken and boarded further on is a fallback", "the missed train
caught further on after it left there is no fallback"; the random
networks' brute force misses one of its plan's trains after the first).
E', which the box is built on, follows the same rule, as the server's
(`reach::from_each`), so the server draws what the page lists: where only
missed changes work, a fastest catching the missed train (STR 9 back to
Hbf for ICE 1, landing 10:00), never listed, cut X–Y (11:20) and left the
change with nothing (`fallback.test.ts` "the box is built on the earliest
never catching the missed train", `fallback_tests.rs`
`the_box_is_built_on_the_earliest_never_catching_the_missed_train`).

The two places are two travellers, so one's fallbacks never beat the
other's: a later departure from the second place may be out of reach from
the first. BUS 5 calls at W at 09:04, a 3-minute walk from Zentrum where
the tram arrived, and at Hbf at 09:06, 8 minutes from Zentrum: who stands at
Hbf takes it there, who is still at Zentrum at 09:01 only makes it at W,
though leaving Hbf at 09:06 is "later" (`fallback.test.ts` "two travellers,
neither beats the other"). The two lists are joined as before: from the
second place only what boards a train right there (a walk first would read
as one from the first place) and is never at the first place (`isAt`);
each train boarded where it calls first, a copy walked to dropped where it
is also boarded at that call without the walk (`once`).

Boarding right there is part of that search, not a filter on its result:
`bestConnections(…, { rideFirst: true })` starts round 0 with the origin
only, no walks from it, so the best of those boarding there are found
among themselves. Filtered afterwards, one beaten only by a walk first is
lost with it, though the walk first is never shown: walking Hbf → W for
BUS 5 (09:02 → 10:00) beat RB 6 from Hbf (09:02 → 10:05), and the change
had no fallback (`fallback.test.ts` "a train boarded right there stays when
only a walk from there beats it"). E' stays the earliest from there with
walks first, as the server's (`src/fallback.rs::sources`).
`isAt`, applied after the search, has no such flaw. A fallback from where
the next train leaves is dropped where it is at the station where the
train arrived, where a traveller could choose: where a train of it can be
boarded there (boarded there, ridden through or left there) or a walk of
it leaves from there (after getting off or walking there), its first train
too. There, its rest from there was a candidate of the search from there,
which lists one no worse on the five criteria, and that one beats the
whole fallback: it leaves later, lands the same, with no more changes and
no smaller buffer. So comparing with what is listed there decides
nothing; being there does. Two differences to such a comparison are
accepted: a detour via that station whose rest lands past the box from
there (whose end is no later than the box's from where the next train
leaves) is dropped too; and a train calling where the next train leaves,
then where the train arrived, is listed boarded where the train arrived,
leaving later without the walk: RE 6 Hbf 09:02 → Zentrum 09:06 → Ziel is
"09:06 RE 6" (`fallback.test.ts` "a train calling at both stations is
boarded where it calls first"; in the other order, Zentrum 09:20 → Hbf
09:25, `once` keeps the boarding at Zentrum). STR 9 Hbf 09:16 riding
through Zentrum 09:20 to W and Ziel is dropped; listed is itself walked to
from Zentrum to W 09:40 ("a train riding through the arrival is beaten by
itself walked to further on"). Elsewhere nothing is dropped: the two
places are two travellers. BUS 5 Hbf 09:01 → X, IC 7 X 09:07 → Ziel 10:30
was dropped for RE 3 Zentrum 09:08 → Ziel 10:30, which leaves later than
IC 7 and lands with it, though who is at Hbf at 09:01 is at Zentrum at
09:09 at the earliest ("a fallback from Hbf is not beaten by one from
Zentrum where it is elsewhere"). Nor where a train only passes that
station (cancelled there) or only sets down there: nobody there boards
it. RB 8 Hbf → S, then STR 9 passing Zentrum to Ziel 10:40 stays next to
BUS 1 Zentrum 09:25 → Ziel 10:40 ("a train only passing Zentrum doesn't
go on from there"). RE 6 Hbf 09:02 → Zentrum 09:06 (set-down only) → Ziel
10:00 stays next to BUS 1 Zentrum 09:10 → Ziel 10:30: a comparison of
RE 6 going on from Zentrum with what is listed there kept it only by the
arrival, though RE 6 from Zentrum was never a candidate there; getting
off there and walking on is being there ("a train only setting down at
Zentrum is not there, getting off there is").

All are shown, as the list: first those making every change, then those
missing one, under "Only if a train waits" (in the panel and the hover; a
fallback depending on a train waiting was once ranked above ones that work,
review of PR #146, hunter round 848). In each part the earliest back on the
plan first (never back last), then by arrival, then changes, then the
bigger buffer (both to the destination), then the text; one back on the
plan is written and drawn up to the plan's train it is back on ("(back on
plan)"), and from there rides as the plan does, so no line comes twice
(`once` drops copies). Measured on 90 changes of three real searches
(before the fifth criterion and the change limit's removal), the earliest
landing was the same as with the old first three, with 1–7 fallbacks per
change (section 7).

### Hover (`web/reach.ts`)

Hovering never searches. `reach.ts::network` builds, once per set of listed
connections, the network's smallest units (stop-to-stop stretches of rides,
stays per station, walks) and which of the connections found so far pass
each. `reach(src)` is the transitive closure from the hovered point:
earliest arrival forward, latest departure backward, over every ride and
walk of the network, so changes no listed connection makes count too (ICE
774 to Kassel, then ICE 772). It knows no limits: any change with a buffer
of zero or more counts. Trains are boarded and left only where the switch's
restrictions allow, but a moment at a station is also being on a train
standing there then (also where the network splits it into two runs at that
stop: from the first's arrival to the second's departure, runs meeting by
their `span` as the page's search joins them), and a station is also being
on any train calling there (`Source.through`): on board one rides on and
rode there whatever the train allows there, as the page's search counts a
picked moment or station met by riding through it, so list and highlight
agree.

With picks, the highlight is what is reachable through every pick: per
piece, the intersection of their reach (`intersectReach`, via
`picks.ts::narrow`). Hovering a line adds it to that intersection
(`plot.ts::narrowedOf`, cached), and the tooltip counts the connections in
the current list passing it ("2 of the listed connections · click for the
best through it"; `whoAt`, `ridingOf`). What the picks' highlight leaves
grey can be neither hovered nor picked (`live`, `liveStation`). When a
click finds new connections the model is rebuilt (`applyPicks` →
`buildModel`) and the plot redrawn (`choose` → `render`), as the hover
handlers use the model drawn: connections listed only through picks count
on hover too, right after the click rather than after the next zoom.

### What is drawn (`web/show.ts`)

The header's `Show` (in the link as `show=…`, the default left out)
chooses how much of the network the plot draws: the connections drawn
(`plot.ts::shownChains`: the list, the picks' list, the selection) with up
to 0, 1 (the default), 2 or 3 of the fallbacks of each of their changes, in
the panel's order, or all of them, or everything (the network as the
server sends it, as before the setting). The selection's fallbacks are
drawn at every setting. While there is no list (its search failed, the
worker didn't start, or it found none) the whole network is drawn, as without the setting, so there
is still something to hover and pick (`drawsAll`). `piecesShown` gives the pieces of the page's own
connections and fallbacks drawn; `reach.ts::network` takes them as `shown`
and keeps, of the network's rides, only the stretches they ride (with the
network's own boarding and alighting rules), their waits and walks in
place of the network's (each once), so the hover targets, stays and reach
are of what is drawn: the highlight never runs over lines not drawn. The
rows are the stations those pieces pass (`rowsShown`), of which those of
the section "Rows" below get one, the zoom's bounds
their extent (`plot.ts::fit`: fitted when the setting or the metric
changes, else widened as more is found, so the view stays). The model is
built again whenever what it is built on changes (`shownKey`, checked in
`refresh`). The searches still run over the whole network: the list and
the picks' list are what they are at every setting, and a pick's
connections not drawn yet are drawn once found. The fallbacks drawn are
asked of the worker in one request for every connection drawn whose
fallbacks aren't known (lane "fill", `plot.ts::fill`), kept as a
selection's are (`D.details`), so selecting one of them shows its
fallbacks at once; a failed request says so in the panel and is asked
again when the set of connections without fallbacks changes. All of Worms
Hbf → Heidelberg Hbf's 58 connections' fallbacks take 0.35 s (Node,
14 Dec 2026; Altona → Harburg 0.11 s, Mannheim → Würzburg 0.19 s).

The link's picks are looked up in the whole network (`buildModel(true)`),
as a link may name a line another setting drew; their highlight is then
found again over what is drawn.

### The page's shell (`web/Shell.svelte`)

Below the header the page is a Svelte component tree; the plot itself is
not. `Shell.svelte` lays out the panel (`Panel.svelte`: picks, title, the
list or the selection with its route and fallbacks), the plot's element
with the tooltip (`Tooltip.svelte`) and the ⓘ card (`InfoCard.svelte`) on
it. The SVG is drawn into that element by `plot.ts` as before, imperatively:
one `<div id="plot">` in every layout, so the drawing code keeps its
reference, and a `ResizeObserver` redraws it once per frame whenever the
window, the divider or the sheet changes its size. A plot with no room
(its side closed) is not drawn until it has some again. The panel doesn't
wait for it: `refresh` highlights the drawing only if there is one
(`highlight`), and writes the tooltip and the panel either way, so a page
loaded with the split stored at the panel's edge lists, selects and finds
fallbacks with nothing drawn, and the plot draws all of it once opened.

The components hold no search state. `plot.ts` writes what they show into
Svelte state in `ui.svelte.ts` (`panel`, `tip`, `legend`), as plain texts
and flags (`Panel`, `Tip`, `Legend`), and they call back through
`PanelActions` (unpick, preview, select, back, the hovered train or
fallback of the selection), which change `plot.ts`'s
variables and call `refresh` as the old DOM handlers did. `refresh` ends
with `flushSync`, so the tooltip has its new size before `moveTip` places
it.

The list's cards and the selection's timeline come from `web/cards.ts`
(pure, unit-tested, mutated by Stryker): `cardOf` gives a card's times,
chips, change stations and bar (each step's start and width as shares of
the connection's own departure to arrival; a missed train's block starts
where the last one ended, its change a zero-width wait), `timelineOf` the
selection's legs and changes, each time with its zone where it isn't the
arrival's, the card's rule for its departure (a night train across a clock
change: "02:45 CEST" → "02:29", not a ride backwards). A change's buffer is
`connections.ts::changesOf`, which `route` writes too. `ConnectionCard.svelte`
draws a card; the bar's width in px (the panel's, measured once by
`Panel.svelte`) decides which label fits a block (`fit`, by characters) and
which changes' minutes show (`waitLabels`: the tightest change's first, none
overlapping). The type of
service (`serviceOf`) is read from the train's name, since the page's data
carries no product class: S-Bahn and U-Bahn by "S"/"U" and a digit, trams
and buses by parts of their names (Bus, RNV, XEV, Straßenbahn, Stadtbahn,
Verkehrsgesellschaft, Verkehrsbetriebe), long-distance by category: all of
the server's (`src/timetable.rs`, `LONG_DISTANCE`: ICE, IC, EC, ECE, EN,
NJ, RJ, RJX, TGV, FLX, ICD), so a train the server counts as long-distance
isn't drawn as regional, and those seen in real answers besides (ICL,
EuroNight, FlixTrain, SJ, EFA's "Dänische Staatsbahnen"), the rest
regional. Each has a real name testing it; others no answer has shown yet
(Snälltåget, …) are left out until one does. A line known only by its
number ("M85") reads as regional.

Under each change of the timeline, `fallbackRowsOf` makes its fallbacks
rows (`FallbackBar.svelte`): the same bar as a card's (`barOf`), thin,
on one time for all the change's fallbacks, the missed ones' too, from the
earliest departure to the latest arrival, so one leaving later starts
further right and one landing later ends further right. Each is drawn to
its arrival; from where it is back on the plan (`Connection.back`, kept
with the fallback: the worker's `Alternative` carries the connection) its
pieces are the plan's and drawn faded, the change onto the plan's train
still its own. On the right its arrival and the delay against the plan's:
"+0" green (one landing before the plan too), amber below an hour, red from
an hour on (`VERY_LATE`, a choice: the cards' chips grade buffers, not
delays), "back on plan" under it; under the bar its change stations ("via …"), or its
trains up to the plan's when back on it, or its train without a change.
Its route as text is the row's tooltip and accessible name and shows under
it once the row (a button, `aria-expanded`) is clicked. Hovering a row
with a mouse emphasises that fallback's pieces in the plot as hovering a
train does (`selectedFallback`, by its place among the change's fallbacks
in `Detail`), cleared with the selection or the switch.

The fallbacks are collapsed behind their change (`Panel.svelte`): once
found, the change's line is a button (`aria-expanded`, `aria-controls`)
saying what is behind it, "17m change · 7 fallbacks · best 20:25 +48m":
how many (`ChangeFallbacks.count`, the missed ones too) and, of those
making every change, the first to land (`best`, the first of equals) with
its delay in its row's colour; "only if a train waits" if all miss a
change; "no other connection from there", not a button, if there are none.
While they are being found, or the search failed, the status above the
timeline says so as before. Which changes are open is kept per selected
connection (a `$derived` on the selection's index: the fallbacks found
anew after a flip of the switch keep it; another connection starts with all
closed). The rows exist only while open. The plot draws every fallback of
the selection either way, as before: it shows the whole picture, and the
panel only chooses how much text to show.

The layout's rules are in `layout.ts` (tested in `layout.test.ts`): from a
900 px wide shell on (`WIDE`; 270 px of panel at the default 30 %), the
panel stands left of the plot with a divider between them. Dragged to
within 8 % of an edge, the side beyond it closes; elsewhere neither side
gets under 15 %; arrow keys move it by 5 % (`Home`/`End`: to the edges);
the ‹ › buttons widen either side to the whole width or bring back the
last split between the edges. The split is kept in `localStorage`
(`umstieg.split`, "panel last"); anything stored that doesn't read as one
gives the default. Narrower, the plot is on top and the panel a sheet
below it, its handle dragged (snapping to the nearest of title only, half
or the whole height) or tapped (one height up, from the top back to the
title).

A finger hovers nowhere, so on touch (`pointerType`) the hover handlers
stay quiet and a click does what hovering does: the first tap on a line,
station name or fallback shows its highlight and tooltip, a second tap on
the same line or station picks it (`plot.ts::clicked`). What a tap shows
ends with what it leads to (`plot.ts::endTap`): a pick or unpick (on the
plot or in the panel), a selection or "back" in the panel; a tap on the
background ends only it, and a tap on the
background with nothing shown clears the picks. The panel's rows preview on
mouse or pen hover only; a tap selects.

### Zoom and pan (`web/plot.ts::follow`)

The wheel zooms around the pointer, a drag pans, two fingers pinch; each
computes the new visible domain (`geometry.ts`: `zoom`, `pan`, `pinch`),
which stays the only truth about what is in view. Drawing the plot anew for
it (`render`) takes about 100 ms of script, style and layout on a long trip
(Göteborg Centralstation → Bad Dürkheim, 21 Dec 2026: 451 rides, ~12 300
SVG elements), so it no longer happens on every wheel step or pointer move.
While the wheel turns, a drag pans or a pinch goes on (`moving`), the
drawing is moved instead, once per frame (`follow`): `reframe` gives the
scale and shift taking what was drawn for `view.dom` to the domain now; the
plot area's layers (bands, lines, highlights, fallbacks, hit lines) get it
as a `transform`, their shared clip the inverse, so the clip stays put; the
rows' dashed lines get its height part. Lines keep their widths
(`vector-effect: non-scaling-stroke` in `plot.html`). Text isn't scaled:
the change labels follow a pan and are hidden while scaled, the station
names follow a pan of the heights and are hidden while the heights scale;
the time axis is written anew for the domain now (a dozen ticks). The plot
is drawn anew, names placed again, once the wheel has been still for 150 ms
(`SETTLE_MS`), the drag or pinch ends, or "Reset zoom" or a double-click
shows everything (at once). Rows and bands outside what was drawn appear
then.

Hover rests while moving: no hit test, no highlight drawn. A mouse's hover
ends as the move starts (the line under the pointer won't be after it), its
tooltip with it, until the mouse moves again after the plot is drawn anew;
a tap's highlight stays, moved with the plot. The highlights drawn while
moving (`view.x`, `view.y`) are drawn for `view.dom`, as the layer they are
in, and a click while moving is taken back to it (`byDistance`).

### Rows (`web/labels.ts::rowStations`, `withRoom`)

The plot data lists every station a drawn piece starts or ends at
(`src/plot.rs::network_pieces`). The network holds every connection in the
box, so that includes getting off at any stop to take the next train of the
same line: nearly every stop had a stay (merged per station, two hours long
at each S-Bahn stop between Hamburg-Altona and Harburg) and so a row, 51 on
the Worms → Heidelberg plot, where the best connections board, change and
alight at 5. The page gives a row only to:

1. origin, destination and the picks' stations;
2. where the connections the panel shows board, change and alight, and both
   ends of their walks: the selection and all its fallbacks, else the
   picks' list once found (failed or empty, the best ones, which stay
   drawn), else the best ones (after a flip of the switch
   the other setting's until the new one is found), each with as many
   fallbacks per change as `Show` draws, none at "everything"
   (`plot.ts::shownConnections`). Worms → Heidelberg: 9 rows with the
   best and with one fallback per change, 12 with two or three, 14 with
   all, 9 at "everything";
3. along their rides, where two such stations lie more than `rowGap` apart
   (from leaving one to reaching the next), a stop between: the one most of
   their rides stop at, of those the nearest the middle; again until none
   are. `rowGap` is a quarter of the fastest listed connection's duration,
   at least 15 minutes (Worms → Heidelberg: 38 min, 15 min, 9 rows;
   Mannheim → Würzburg: 2h16, 34 min, 17 rows instead of 126), so a short
   trip keeps its stops close and a long one only its main stations.

Zoomed in on the heights `z` times, other stations get rows as room allows:
`ROW_ROOM`·z/(z−1) px each (none at the full span, towards 24 px), the
weightiest first (as names: changes, calls, stretches). A station without a
row is found by zooming in on it; picked, it keeps its row. Stays at
stations without a row are neither drawn nor hovered, in the highlights
(a hovered line's reach, the picks') neither (review of PR #175: they came
back there as bars where no row is). Those at the shown stations are drawn
in view or not, since a pan or zoom moves the drawing before it is drawn
anew (review of PR #175); the rides through
them still bend at their heights, and the network and searches are
unchanged. Of the stations the drawn pieces pass (`rowsShown`) only these
get rows. Without a list (not found yet, failed, none found) the whole
network is drawn and every station has a row, at every `Show` setting. The plot is
drawn anew when what decides the rows changes (`refresh` compares
`rowsShownKey`), not on hovers or previews.

### Station names (`web/labels.ts`)

The names on the left axis are 11 px, `LABEL_GAP` (12 px) apart, pushed
apart where rows are close (`geometry.ts::spreadLabels`) and joined to
their row by a leader in its band's colour. Before, every row in view got
one, the gap and the font shrinking to fit them all, so on long trips and
phones they piled up unreadably. Now `chooseLabels` names as many as fit
12 px apart over the plot's height (⌊height / 12⌋ + 1), in this order:

1. origin and destination;
2. where what is looked at goes: where the selected and the previewed
   connection board, change and alight; the picks (a picked station; a
   picked ride's, walk's or stay's stations). Always, displacing the
   others, even if they alone don't fit (then closer than 12 px,
   `labelGap`);
3. the selected and previewed connections' calls in between (`passed`),
   as far as they fit, by `weigh` as below: where few fit, the route's
   known stations, where the list changes and calls, wherever they are,
   rather than only its first calls from the top. Not always: on a
   390 × 844 phone the 06:39 from Göteborg C to Freiburg-Littenweiler calls
   at 31 stations where 23 names fit, and naming all of them squeezed them
   to 9 px;
4. the rest by `weigh`: how many of the list found on load (`listed`, not
   the picks' lists, so the order stays put while exploring) change trains
   there (where a step ends and the next starts: both ends of a walk
   between trains), then how many call there, then how many drawn
   stretches (a train's between two stops, a walk) touch it; equal weights
   top to bottom.

Only rows in view count: a taller plot, zooming in on the height or another
metric names more. `render` draws the rows; `placeNames` places the names
from `highlight`, again whenever the selection, the preview or the picks
change (not on every mouse move, and without redrawing the plot).

A row without a name keeps its line and band and gets a tick in its colour at
the axis. Every row, named or not, has an invisible hover area in the band at
the axis where the leaders and ticks are (`ROW_BAND`, 26 px; the names end
30 px before the axis). It stays out of the names' column: across the whole
margin, the areas lay under names pushed away from their rows, so the pointer
beside a name hovered whichever unnamed row ran there and wrote its name over
the one looked at (found on the Göteborg → Freiburg-Littenweiler plot, 6 Dec
2026). A named row has one too: picking an unnamed row names it, and without
an area a second click (or tap) where the first was fell on the bare margin
and cleared all the picks instead of unpicking it. Zooming in on the height
names more rows. The areas split the band between neighbouring heights in
proportion to the rows at each, at most 6 px per row on each side (12 px
tall where there is room), and the rows at one height split their span in
order: none lies over another, so the pointer on a tick hovers that row (one
of those at its height), and none is 0 px tall. Rows at one height are
common (the default metric counts whole minutes: 7 rows at one height and
six threes on the Worms → Heidelberg plot); halfway to their neighbours, the
middle ones got 0 px and could not be reached at all, however far zoomed in.
Split by order, those 7 get 0.47 px each at 400 × 100, 2.9 px at 1400 × 400.
The first and last heights in view have no neighbour on one side: there they
reach at most the svg's edge (the top and bottom margins, 14 and 28 px). At
6 px per row they ran off it, where no pointer reaches: zoomed in on the
height at 1400 × 400, the 7 rows at the last height reached 42 px below their
tick, and a last row's area lay half or wholly below the svg (review, 6 Dec
2026).
Of the name layer only the names and these areas take the pointer: the ticks
and the names' leaders, drawn over the areas (a leader's diagonal crosses the
rows between its name and its row), leave it to them (`pointer-events:
none`). An area behaves as a station name (`hoverable`): the tooltip, the
highlight of what is reachable through the station, the faded rest, a pick
on click, blocked outside the picks' highlight (`liveStation`), and the
touch rule (first tap shows, second picks). While an unnamed row's station
is the hover target (hovered or tapped), `peekAt` writes its name at its row
on the page's background, over its neighbours' names. Hovered by the mouse
nothing of it catches the pointer, which would end the row's hover. Shown by
a tap (`tappedRow`, set in `clicked`), a transparent box (`.band`) over the
row's band at the axis at the name's height, tick included, and the name's
background (`.back`) take the second tap as the row's (`.tap`): on a crowded
plot the row's own area is a pixel or two (51 rows in 58 px on the Worms
plot while every station had a row, 112 in 269 px on a phone), and the 16 px name the finger sees, or the tick it
tapped first, would let the tap fall on a neighbour's, showing that row
instead of picking. Not the rest of the margin: a box across it lay over the
neighbours' names, and a tap on one still showing left of the shown name
picked the tapped row instead of showing that station. The box follows the
tap, not the last press: any move of a mouse, pen or trackpad (a touch
laptop, an iPad's trackpad) clears `tappedRow`, as do the tap's end
(`endTap`) and a tap on the background, so the mouse never meets a box over
the neighbours' areas. A blocked unnamed row hovered or tapped (`peeked`)
shows its name there too, greyed as a blocked name is, without tooltip,
highlight, pick or pointer: else, with picks, most rows on a phone would
have no name to learn. A tap on a blocked name already shown (or its area)
does nothing, as before: setting `peeked` there showed nothing and made the
next tap on the background end only that, keeping the picks. Its greyness
comes from the picks, so it goes when they change (`choose`, `clearPicks`:
in the panel, on Escape), not only with another hover or tap. A tapped one,
like a tap's tooltip, also ends with a selection or "back" in the panel
(`endTap`), and a tap on the background ends it without clearing the picks.

Names placed anew under the mouse (a click on a name or row changes the
picks, so they are) leave without their `pointerleave`, which alone ends a
name's hover: `placeNames` ends it as it removes them (`onNames`), before
`highlight` draws, so no tooltip or hover highlight stays when the mouse
then leaves over bare margin, which nothing listens on.

## 5. Guarantees and how they are checked

**Exact:**

- The network: `reach_tests.rs::the_passes_draw_what_every_connection_uses`
  compares the box (E or L, start, end) and the passes' drawing with
  `Brute`, a plain depth-first search over every connection the rules allow
  (no dominance, no rounds), 1500 random timetables per run, random limits
  (leaving after or arriving by a time 0–150 min after 08:00, tolerance
  0–90 min, missed by 0–10 min). With no limit on changes, `Brute` cuts a
  path where it boards the same call with the same latest time reached a
  third time: what follows repeats what followed before, and the loop
  between is drawn from the path repeating it once, so no piece is lost
  and the search ends.
  `from_each_draws_what_every_connection_uses` does the same for the
  fallbacks' multi-source pass;
  `fastest_journeys_match_brute_force` for the plot's `fastest-real` heights.
- McRAPTOR: `raptor.test.ts` "bestConnections on random networks" builds
  every connection in a random box (any number of trains, at most 10 steps)
  on 2000 random networks with random picks, keeps those passing the picks
  that no other beats, and compares the set of keys; each connection
  returned must be valid by the rules (`looseValid`), meet the picks, and
  report its own key. The same with a random plan to get back on (a
  connection from a random station through no station twice), its fifth key by
  the definition (`backOf`: the same steps counted back from the
  destination, and a ride of the plan's train boarded elsewhere).
  The fallbacks are McRAPTOR's results per place; how they are joined is
  tested by hand (`fallback.test.ts`).

**Limits of the property tests.** The random timetables are small: on the
server 3–5 stations, 2–14 trains of 2–5 stops, up to 4 footpaths
(`testkit.rs::spec`); on the page 7 stations, 6–15 trains of 2–5 stops, up
to 3 or 7 walks (`raptor.test.ts::randomNet`). Bugs found in review that they
didn't catch, each now covered by a test of its own:

- a picked stay on a missed change's wait, which needs the later arrival
  (commit 091fc77; `raptor.test.ts` "a stay picked on a missed change's
  wait");
- missed changes adding up through short loops, in the page (091fc77) and
  on the server (29123e9);
- hovering a walk named none of the listed connections walking it (4d9e0c0);
- waits at stops filled in by completion were missing (30421c0);
- dominance too strict: correct, but 3–34 s per search with three picks
  (091fc77). Equal results, so no property test can see it;
- changing onto a train that arrives at the same time as the one left: the
  property test finds it only on some seeds (30421c0).

**Mutation gates.** CI (`.github/workflows/mutants.yml`) runs cargo-mutants
and Stryker on the lines a pull request changes; a surviving mutant fails
it. Equivalent mutants are excluded with their reason: in
`.cargo/mutants.toml` for Rust, as `// Stryker disable` comments in
`web/*.ts`. Many say *pruning only*: the mutant weakens dominance (keeps a
beaten way or label), so the result is the same, only slower; for McRAPTOR
the final filter drops what the weaker pruning keeps, though ties may come
as more of them. `Head::beats`/`Tail::beats` returning `false` is such a
mutant. Mutants that only hang (a loop of walks taking no time, rounds that
never end) are timeouts, which the Rust gate counts as failures.

**End-to-end.** `src/e2e_tests.rs` runs whole searches against local
stand-ins for Transitous, EFA and the DB API (`live_search_draws_every_train_ridden_with_its_delays`,
`trains_only_db_boards_know_get_their_stops_from_transitous`,
`detours_are_drawn`, `the_fallbacks_of_missed_changes_are_drawn`, …) and the
web front end through `umstieg serve`'s HTTP routes. No test runs the page's
scripts in a browser; `web/*.test.ts` test the modules without the DOM.

## 6. Known gaps and open questions

- **The chance is a model, not a forecast.** One spread of delays for every
  train (it fits long-distance trains; regional ones are on time more
  often), the same for planned and live times (with a live time known, the
  spread counts on top of it), and the changes taken as independent (one
  late train may break two changes, or the next train may wait for it). It
  ranks connections; its percentages claim more than the model holds.
- **EFA's trains count as passing through.** EFA gives legs, not where a
  train starts: one starting at the change station there gets the arriving
  train's delay too, a chance too high.
- **A walk in place of the time to change.** After a walk longer than the
  time needed to change trains, the time to spare counts from its end:
  walking out and back can make a change likelier than arriving later and
  changing (`raptor.test.ts` "a stay picked where a walk leads" had to move
  a train to keep its point).
- **Fallbacks are best per place, not overall.** After a change with a
  walk, the fallbacks from where the train arrived and from where the next
  train leaves are each the best from there, joined; one may beat another
  across the two by the numbers and still be kept (section 4). Two rules
  join them (`once`, comparing paths, and `isAt`, dropping one from where
  the next train leaves where it is at the station where the train
  arrived); hand-written tests decide them only.
- **McRAPTOR rides past the destination.** The server ends a ride where the
  train first stops at the destination; `raptor.ts` keeps riders aboard past
  it. Over the network this only matters where pieces past the destination
  are drawn for other connections. Not checked whether the page can list a
  connection the server's rules exclude this way.
- **Completion budget.** At most 20 DB-only trains get their stops, widest
  gaps first, and only those the first pass rides (section 3).
- **Ties are not always all listed.** The final filter keeps every
  connection no other beats, equals included, and a label equal to a kept
  one in everything is spared on the way (`same`). But one equal in the
  four criteria and no better in what the search tracks besides (the time
  reached, the picks met) can be dropped at a station before the
  destination; a pick finds it then, and it isn't marked beaten overall.
- **Hover ignores missed changes.** `reach.ts` boards a train only if one
  can be at its station by its departure, so a pick's highlight doesn't
  follow missed changes, though McRAPTOR lists connections making them.
  Not checked in the browser whether this greys out lines a listed
  connection with a missed change passes.
- **Buffers count alike everywhere.** The header's worst buffer, the route
  line's buffers (`connections.ts::route`) and the drawn waits all count
  from the latest time reached; before review of #142 the route line and
  the waits counted from each arrival, so after a loop the header could show
  a miss no change showed. Fixed, listed here as it was a known gap.
- **Minutes and seconds.** The server compares exact timestamps; the plot
  data and the page work in whole minutes (`plot.rs::point`; the box's
  start rounded up, its end down). Not checked where timetables carry
  seconds.
- **Planner trains are known only as far as some itinerary rode them.**
  A planner's trip has the stops of the rides that use it, nothing past
  them: Entur's NT from Malmö C (to Berlin) is in the answers of Göteborg C →
  Bad Dürkheim only up to Hamburg Hbf. Past that only another trip knows
  the train, another source's copy or a coupled portion of the same
  source; the portion is a train of its own (section 8), so going on there
  is a change, not staying on.
- **The rough routes' departures are an estimate.** They come from the
  planner's earliest arrival (or latest departure) and shortest trip, with
  an hour's margin (section 3). Where the exact box ends more than that
  after the estimate, connections leaving at its far end may be missing from
  the timetable; there is no warning. Not measured how often. What they
  cost: the departures run until E + X + 1 h less the shortest trip, each
  hour of them about one Transitous request for the origin–destination pair
  and two per hub; hours without departures (a night without service) are
  skipped, EFA's hourly requests for German pairs are not.
- **No limit on changes in the rounds.** Both passes and McRAPTOR run until
  nothing new; the box bounds the time, so they end, but how many rounds a
  big search takes, and what that costs against the old 15-change limit,
  is not measured (section 7).
- **Denser random timetables** would catch more: the review's bugs above
  all needed hand-written cases.

**Next steps**, in this order:

1. Measure the box on the real searches of section 7: rounds, time, the
   network's size and the requests against the old two-hour window.
2. Denser random timetables in both property tests, with missed changes,
   walk chains and picks on waits, so that they find what review found.
3. The remaining differences above: rides past the destination, the first
   boarding station, missed changes in the hover highlight.

What this design replaced, and what that cost, is in
[CHANGELOG.md](CHANGELOG.md).

## 7. Performance

Measured on 1–2 December 2026, with the departure window (the time box
came after; not measured yet).

- **Requests dominate.** A search waits mostly for Transitous, EFA, SJ, DB
  (60 requests per minute) and Trafikverket; see the README's data section.
- **The passes:** Göteborg C → Hamburg Hbf 18:04–20:04 (677 trains): 17 ms,
  42 ms with fallbacks. The enumeration they replaced took 10–13 s, and its
  fallbacks 29–40 s (commit 30421c0).
- **McRAPTOR per click:** milliseconds on most searches (RE7 11261 Elmshorn
  → Hamburg Dammtor picked on Göteborg → Hamburg: 13 ms, commit 091fc77);
  hundreds of milliseconds on big searches with picks: three picks on
  Göteborg → Freiburg-Littenweiler 0.3 s, was 1.5 s.
- **Hover:** at most 45 ms with one pick on Göteborg → Freiburg-Littenweiler,
  was 155 ms when hovering ran a search (commit 5490702).
- **Zoom:** a wheel step on Göteborg Centralstation → Bad Dürkheim (21 Dec
  2026, 451 rides, ~12 300 SVG elements; headless Chromium, 1400 × 900,
  6 Dec 2026; CDP `Performance.getMetrics` per step, wheel event to two
  frames, mean of 10 steps) costs 0.4–1.1 ms script, 0.3–1.1 ms style and
  11–18 ms layout (without `non-scaling-stroke` 1.4 ms), was 52–65 ms
  script, 24–28 ms style and 9–10 ms layout when every step drew the plot
  anew (the higher figures with the pointer resting on a line). The one
  drawing once the wheel is still: 47–75 ms script, 24–40 ms style,
  11–18 ms layout.
- **Fallbacks:** all fallbacks of every connection of a list, on three real
  searches (90 changes): 0.16–1.4 s by McRAPTOR, 0.5–3.6 s by the
  depth-first search before (commit "feat(web,serve): fallbacks are the
  best connections from the change, by McRAPTOR").
- **The chance as a criterion** (15 Dec 2026, Node, mean of 5 runs, the
  list keeping to the restrictions). On the recorded plots, made before
  plots said where trains start (every train passes through): Worms Hbf →
  Heidelberg Hbf 58 → 64 connections, 12.6 → 14.0 ms; Mannheim Hbf →
  Würzburg Hbf 32 → 35, 27.9 → 32.7 ms; Hamburg-Altona → Harburg 28 → 30,
  5.9 → 7.6 ms; with the switch off 49 → 49. Live searches cost more (for
  16 Dec, starts from the boards: 334 of Frankfurt's 1098 ride stretches):
  Frankfurt (Main) Süd → Hamburg Hbf 110 → 199 connections, 0.6 → 1.7 s;
  Göteborg C → Freiburg-Littenweiler 18 → 28, 0.9 → 1.0 s. Rounding each
  change's −ln chance to ~5 % steps instead of millionths (measured before
  the boards said where trains start) kept 153 of 176 on Frankfurt, no
  faster.

## 8. Every rule and where it came from

Each rule the searches apply, so that each can be challenged. *Origin*
says whether it follows from a principle (section 1), was decided in
discussion, was chosen by whoever implemented it, or was added to fix a bug,
with the commit that brought it in (hashes of this history). *Side*: S
server (`src/reach.rs`), P page (`web/raptor.ts`).

| Rule | Side | Why | Origin | Test |
|---|---|---|---|---|
| The time box: leave at the start or later, arrive everywhere by the end; leaving after A it is [A, E + X], arriving by B it is [L − X, B]; no limit on changes | S, P | one tolerance on a box that depends only on the time given: a late fast connection can't shrink the box it is in, and a loop leaving early is beaten by leaving later directly; replaces the departure window, "fastest + extra hours" and max changes | decided in discussion; commit "feat(reach,search,web): connections are bounded by a time box" | `a_late_fast_connection_sets_the_box_and_is_in_it`, `a_connection_leaving_long_after_…`, `arriving_by_a_time_…`, `any_number_of_changes_counts`; `raptor.test.ts` "a late fast connection is listed …", "a loop out and back … is beaten by leaving later straight there"; the property tests |
| E and L in two steps: with every change made; only if none, with missed ones | S | a missed change shouldn't set the box unless nothing else works | kept from the fastest of the enumeration (`fastest_with`); `30421c0` | `missed_connections_count_when_they_are_all_there_is`, `arriving_by_a_time_the_latest_departure_misses_a_change_only_if_nothing_else_gets_there`, the property test |
| E and L count every arrival on the way, not only the destination's | S | the box counts every arrival; a connection missing a change can reach the destination before it leaves, and the box built on that ended before it started and held nothing | bug: a property test seed; same commit | `the_box_is_built_on_when_a_connection_has_arrived_everywhere_also_missing_a_change` |
| The rough routes cover the departures the planner's estimate of the box allows, with an hour's margin | S | the box is exact only over the timetable, which the rough routes pick before it is known | implementer's choice; same commit | `rough_tests.rs` "leaving_after…", "arriving_by…"; e2e `transitous_is_asked_for_the_departures_the_box_can_hold_in_slices`, `arriving_by_a_time_transitous_is_asked_what_arrives_by_then` |
| A slice after an hour without departures starts at the first departure its answer shows | S | the box's span has no cap: a night without service cost one Transitous request an hour for the main pair and each hub | bug found in review of the time box (PR #148); commit "feat(rough): hours without departures aren't asked" | `hours_without_departures_are_not_asked` (recorded: Elmstein → Neustadt, Saturday night) |
| A change may be missed by up to `missed_by`, counted from the **latest time reached** | S, P | counted from each arrival, missed changes added up: chains going back in time (one S1 to the one before it, station by station) were most of the old 220 000 connections | bug found in review of #142: page and buffers `091fc77`, server `29123e9` | `raptor.test.ts` "missed changes don't add up"; `missed_changes_dont_add_up_…` |
| Buffers count from the latest time reached | P (header) | a loop out and back made the same missed change look less missed | bug found in review: `091fc77` | `raptor.test.ts`, its reference test |
| No "no station twice", no detour rule | S, P | principle 4: the criteria already beat what these rules removed, except where a pick needs it; the rules hid best connections (walking to the train's next stop) and depended on a capped search | decided in discussion (McRAPTOR `091fc77`, server `30421c0`) | the property tests compare with brute forces without these rules |
| A cancelled stop is ridden through, not boarded or left, and is no visit | S, P | the train runs through it; "visited" only mattered for "no station twice" | decided in discussion; `30421c0` | `the_earliest_arrival_may_come_back_to_a_stop_it_passed_cancelled` (failed before `30421c0`) |
| Never back to the origin | S, P | with the window, riding out and back made a connection leave within it though it really started later; with the box the direct one beats such a loop, so without missed changes it only prunes the list, but with them it would catch a train that left before the box's start, and a train out and back plus a walk would be a walk-only connection | principle (closed a window loophole); `091fc77`, `30421c0`; kept with the box after the page's property test found the counterexample | `raptor.test.ts` "walking back to the origin is cut", "with no change missed, never back to the origin only prunes", "never back to the origin: a change missed there doesn't catch a train that left before the box's start" |
| Back to where the first train is boarded is allowed | S, P | the page forbade it (the window loophole after a walk from the origin), the server didn't; such loops are rare and almost always beaten, and the rule cost a label field and a dominance condition | page rule from `091fc77`, removed after review of #144 (decided in discussion; `4c64e88`) | `raptor.test.ts` "a loop out and back to where the first train is boarded is beaten by leaving later straight there" (kept with a pick on the loop) |
| Walks may follow walks | S, P | a walk of several footpaths is still a walk; the old "one footpath" limit had no reason | decided in discussion; server `30421c0`, page `4c64e88` | `walks_may_follow_walks_the_shortest_way`; `raptor.test.ts` walk tests |
| …along the shortest way only | S | any chain would also draw walking back and forth at every minute the limits allow | implementer's choice, `30421c0`; the page follows any chain but only over the walks drawn, so both use the same | `walks_may_follow_walks_the_shortest_way` |
| Staying on a train is no change | S, P | otherwise leaving and boarding the same train at a stop draws a wait at every stop | implementer's choice, `30421c0`; page: runs joined (`091fc77`) | `staying_on_a_train_is_no_change_…`; `raptor.test.ts` "riding through where they meet is staying on" |
| Boarding the same train again further on is allowed | S, P | e.g. walk ahead to its next stop, leaving later; not beaten, so listed | follows from principle 4 | property tests |
| A ride ends where the train first stops at the destination | S only | riding past and coming back after a missed change set the fastest "earlier" | implementer's choice, `30421c0`, before the latest-time-reached rule reached the server; may be redundant since (not checked); the page rides on (section 6) | property test (brute force has the same rule) |
| Fallbacks: the main search's box again from the change: leave after the missed train, arrive by X after the earliest arrival from there (E'); any number of changes; in arrive mode too | S, P | what to do when a change is missed is the same question as the search, from there: one knob instead of the old 2 h window and 1 h above the fastest; the criteria prefer fewer changes, and a change limit counted the plan's own trains after a rejoin, so the server didn't draw the way to it (review of PR #146) | the change limit (3) removed, decided with the user, commit "feat(web,serve): fallbacks are the best connections from the change, by McRAPTOR"; the box replacing window and hour decided in discussion, commit "feat(reach,search,web): connections are bounded by a time box" | `fallback_tests.rs` `fallbacks_leave_after_the_missed_train_and_arrive_within_the_tolerance_of_the_earliest_from_there` (RJ 388, X = 75 min), `the_way_to_a_rejoin_is_drawn_…`; `from_each_…`, `from_each_draws_what_every_connection_uses`; `fallback.test.ts` "no window: one leaving hours after …", "at most the tolerance later than the earliest arrival from there", "any number of changes …" |
| Fallbacks may miss changes by up to the search's `missed_by`, as the list, shown as it shows them (✗); their box is built on E' in two steps (every change made; only if none, missed ones) | S, P | a fallback the list would show is worth showing; a missed change has a negative buffer and beats no working fallback, and the two-step E' keeps the box from getting tighter, so this only adds fallbacks | decided with the user, replacing "none missed"; commit "feat(web,serve): fallbacks are the best connections from the change, by McRAPTOR" | `fallback.test.ts` "a connection from the change station landing earlier only with a missed change …", "only missed changes go on …", "a fallback missing a change is listed …"; `from_each_draws_missed_changes_and_builds_the_box_on_the_earliest_made`, `from_each_draws_what_every_connection_uses` |
| Fallbacks are the best from the change by the list's criteria (McRAPTOR), all shown | P | the old first three by landing were mostly variants of the best one, which who just missed a train easily misses too; the best give the next good train and the latest that still works | decided in discussion; same commit (tests, four failed before) | `fallback.test.ts` "every one no other beats …" |
| After a walk, fallbacks from both places, neither beating the other's; joined by `once` and `isAt` | P | two travellers: a later departure from where the next train leaves may be out of reach from where the train arrived (BUS 5 at W 09:04, at Hbf 09:06) | decided in discussion, same commit; the join rules kept from the old fallbacks; `isAt` drops one from where the next train leaves only where it is at the station where the train arrived (not where its train only passes or sets down), since a review found one dropped for a train it can't reach: there its rest was a candidate, and what is listed there beats it; it replaced comparing the rest with what is listed there by the criteria, which under the box decided nothing beyond being there and kept one at a set-down-only stop only by the arrival | `fallback.test.ts` "two travellers, neither beats the other", "riding or walking back …", "riding back to go on as a connection the best from Zentrum beat …", "… not beaten by one from Zentrum where it is elsewhere", "riding through Zentrum …", "a train only passing Zentrum …", "a train only setting down at Zentrum …", "boarded where it calls first" |
| From where the next train leaves, the search itself boards a train right there (`rideFirst`), not a filter on its result | P | filtered afterwards, a train beaten only by a walk first from there was lost with it (RB 6 beaten by walk + BUS 5), and the change had no fallback | bug found in review of the same commit | `fallback.test.ts` "a train boarded right there stays …"; `raptor.test.ts` random networks (brute force restricted to a train first) |
| Fallbacks: being back on the plan is a fifth criterion (earlier better, never worst); changes and buffer count to the destination | P | a fallback back on the plan early is worth listing next to one landing earlier on its own; ending one at its rejoin let it lose to routes the ranking put behind it, and riding on with the plan hid none | decided with the user, replacing a first fix (end at the rejoin) of a bug found in review; same commit | `fallback.test.ts` "back on plan on the first train …", "back on plan, a route as fast …", "back on plan, the plan's trains after the rejoin …"; `raptor.test.ts` "back on plan: …", random networks (brute force with a plan, `backOf`) |
| Fallbacks: a walk of the plan is back on plan only if the connection is at its start by the time the plan traveller sets off on it; the line is marked "(back on plan)" at that walk | P | back on plan is being where the plan has the traveller at the plan's time; counted at any time, one reaching the plan's final walk 30 minutes late was kept by the fifth criterion over one beating it on all four, listed first and unmarked | decided with the user; bug found in review of the same commit | `fallback.test.ts` "back on plan by the plan's final walk only if …"; `connections.test.ts` "route of a fallback: …"; `raptor.test.ts` "back on plan by a walk of the plan only if …", "… by walks before the first train …", random networks (`backOf`) |
| Fallbacks shown as the list: those making every change first, then those missing one under "Only if a train waits"; each part the earliest back on the plan first, then arrival, changes, bigger buffer | P | who just missed a train should get first what surely works; ranked in among them, one depending on a train waiting came first | decided with the user; bug found in review of the same commit | `fallback.test.ts` "making every change first …", "a change with no time to spare is made …" |
| Fallbacks never catch the missed train: never boarded where the plan boards it or at a stop before, nor further on as a missed change; further on by its departure there (having overtaken it) it is one. E', which their box is built on, follows the same rule | P; S for E' | that is catching the train the change missed, not a fallback (a tram back to where it left after a walk; a train reaching a later stop of it after it left there); a fastest catching it, never listed, cut real fallbacks down to "nothing within 2 h" (then the bound was an hour above the fastest) | bugs found in review of the same commit | `fallback.test.ts` "the missed train is no fallback where …", "… overtaken and boarded further on …", "the missed train caught further on …", "the box is built on the earliest never catching …"; `fallback_tests.rs` `the_box_is_built_on_the_earliest_never_catching_the_missed_train`; `raptor.test.ts` random networks (brute force with a missed train); `from_each_draws_what_every_connection_uses` (brute force with a missed train) |
| Fallbacks may come back to their change station | S only | one pass from all change stations at once can't keep a rule per source; it only draws more | implementer's choice, `30421c0`; the page's don't (McRAPTOR's never back to the origin) | `from_each_…` |
| Stop completion between two passes | S | waits at stops filled in later weren't drawn (Wabern, Gießen, Marburg) | bug found comparing real searches: `30421c0` | `changes_at_stops_filled_in_after_the_search_count` |
| At most 20 trains completed, widest gaps first | S | two Transitous requests each; Transitous is volunteer-run | kept from before (`complete::MAX_TRAINS`); risk of crowding out (section 6) | `complete_tests.rs` |
| An earlier arrival beats a later one, except where a picked stay or walk still to come starts or is stood, or is walked to from there | P | a missed change's wait reaches back from the arrival: there a later arrival can meet a pick an earlier can't; elsewhere it can't | bug: picked stays on missed waits found nothing (first fixed by asking the same arrival everywhere; that pruned nothing, 3–34 s per search, then per station), all in `091fc77` | `raptor.test.ts` "a stay picked on a missed change's wait", "a stay picked where a walk leads" |
| Before the first train, walks are compared only at the same length, with their "cues" | P | the departure isn't fixed yet: a longer walk leaves earlier, and which picked walk or stay it meets depends on the departure | implementer's choice with walk chains, `4c64e88` | `raptor.test.ts` walk tests; mutation tests (same commit) |
| Worst buffer capped at 90 minutes | P | more is enough: a 3-hour wait isn't better than a 90-minute one | kept from before (`ENOUGH_BUFFER`) | `raptor.test.ts` reference |
| The chance that every change works is a criterion; the worst buffer stays one | P | two tight changes are worse than one, which the worst buffer can't tell; the worst buffer is what travellers look at, and a long wait on a likely change is not the same as several fair ones | the user's idea and decisions, 15 Dec 2026 (p25, median or average buffer rejected: they break McRAPTOR's pruning and let one long wait make up for a tight change) | `raptor.test.ts` "of connections alike but for their changes …", random networks (brute force with `connectionOdds`); `odds.test.ts` |
| The delays: one fixed spread for arriving, one for leaving a train's first stop; a train passing through leaves as late as it arrives (never early) plus leaving's delay; a train starts at a station only where its source says so (a board, Transitous' `tripFrom`, a restart after a short turn) | P | a first model to rank by; a train passing through brings its delay with it; the server's trains are partial (planners' legs, the boards fetched), so their first known call is mostly not where they start | the user's numbers and choices, 15 Dec 2026; boards: review of PR #174 (hunter: 30 of 65 changes on the Worms list were classed as starting, ICE 211 at Bensheim among them) | `odds.test.ts`; `db_tests.rs` plan board, `openboards_tests.rs` ICE 7 / ICE 1291, `rejseplanen_tests.rs` Lokaltog 960R, `timetable_tests.rs` Trafikverket 3943, the short-turn tests, RNV X and RNV 7 from Transitous (hunter's later rounds) |
| The time needed to change trains is the panel's setting (5 minutes), kept in localStorage, no search value; after a walk longer than it, the time to spare counts from the walk's end | P | one traveller's pace, for every plot; changing it finds the page's lists again without a new search; a walk is the change's own time | the user's decision, 15 Dec 2026 (it was the search's Min transfer, which only flagged short changes) | `raptor.test.ts` "the time needed to change trains …"; `odds.test.ts`; `plot.test.ts` "the time needed to change trains: …"; `Panel.test.ts` |
| Ties are kept where the search can tell (the final filter keeps equals; a label equal in everything is spared), not where a label only equal in the four criteria is dropped on the way | P | a tie is as good as the one listed; keeping every tie at every station would keep labels no criterion asks for | decided in discussion at #142; the page dropped one of every tie that walked to its first train until the first-boarding-station field went (`4c64e88`) | `raptor.test.ts` "a tie of a listed connection, found through a pick, is beaten by no listed connection; a worse one is" |
| Hover counts the listed connections passing a line, those a click just found too; no search on hover | P | one behaviour with and without picks; a search per hover was most of its cost | decided in discussion, `5490702`; counting the click's finds at once: bug found in review of #145 (the handlers kept the model drawn before the click until the next zoom) | browser check (no DOM tests) |
| Zooming and panning move the drawing; it is drawn anew once the wheel has been still for 150 ms, the drag or pinch ends, or everything is shown again; no hover meanwhile, a mouse's hover ends as the move starts | P | drawing the plot anew per wheel step cost ~100 ms on long trips; the hover's highlight drawn anew each step ~16 ms more | the user's request of 6 Dec 2026 (design discussed and approved); this commit | `plot.test.ts` "while the wheel turns, the drawing is moved, not drawn anew; …", "a drag moves the drawing …", "the wheel ends the mouse's hover …"; `geometry.test.ts` `reframe` |
| The hover highlight follows any change with a buffer ≥ 0, no limits, no missed changes | P | inherited from before McRAPTOR (`web/reach.ts`) | not decided anew; differs from the searches (section 6) | `reach.test.ts` |
| Of a ride's stops in a row at one station (platforms within 300 m), the call is left at the arrival of the first stop that lets passengers off and boarded up to the departure of the last that lets them on, so its arrival is never after its departure (a station only boarded before it may be left, not seen, keeps the first's times), but has no departure, nor a boarding rule, where the ride is left; it may be boarded, or left, where any of its stops lets passengers on, or off, whether the ride ends there or goes on (`leg_calls`, `join_legs`, `Call::several_stops`); there `in_step` doesn't compare the copies' minutes, only at their other stations, and it wants at least one station where both stop once | S (timetable, `leg_calls`, `join_legs`, `merge`) | a ride has no arrival where it was boarded: Transitous's RNV 7 boarded at Mannheim Universität (07:05) took Schloss's arrival (07:06) there, out of step with EFA's copy passing both. A ride left at the second has no departure there either: the first's would have the train run on from the ride's end to no stop it lists, and another answer's ride boarding the train at that minute could be put before the station (found in review); nor the first's boarding rule, which would bar boarding at the station where another answer boards at the second (found in review). Graz's night bus 710 lets no one off at Kienzlkreuz but does 240 m on at Burenstraße, where the planner's own ride ends (14 Dec 2026, found in review); a ride through kept Kienzlkreuz's rule, and kept it over the recorded ride's where its answer came first (found in review); and with Burenstraße's rule at Kienzlkreuz's minute (22:00), the bus counted as left a minute before anyone can get off, and a change to a bus leaving at 22:00 was offered (found in review). Taking Burenstraße's arrival alone, a ride through kept Kienzlkreuz's 22:00 departure, boarded before it was left at 22:01, and every reader of a call's times (delays, the plot, the page's search and highlight) needed handling for it, though Burenstraße boards at 22:01 too (maintainer, 15 Dec 2026). Copies also board or leave at different stops of one station: EFA's RNV 9 boards at Mannheim Hauptbahnhof (17:15), Transitous's passes Tattersall (17:13) and Hauptbahnhof (Mannheim Wasserturm → Oggersheim, 7 Dec 2026); compared minute by minute, the tram came out twice without DB. Copies sharing only such stations would have nothing telling a run from the next one 2 minutes behind (a ride Schloss → Paradeplatz against a run passing Universität, Schloss, Paradeplatz and Marktplatz): they stay apart, a duplicate being the lesser harm. Not seen in 12 searches within Mannheim (Universität, Schloss, Paradeplatz, Marktplatz, 7 Dec 2026, asked 6 Dec) | bugs found comparing real searches (Bad Dürkheim → Mannheim Paradeplatz, recorded 2 Dec 2026; Wasserturm → Oggersheim, recorded 5 Dec 2026); the copy passing both against one boarding at the second found in review; the departure of the last stop that lets passengers on suggested by the maintainer (15 Dec 2026) | `trams_from_efa_and_transitous_are_one_trip_each` (recorded), `a_tram_boarded_at_the_second_stop_of_a_station_is_one_trip` (recorded), `a_tram_boarded_at_the_second_stop_of_a_station_its_copy_passes_is_one_trip` (invented: EFA's copy passing both stops where Transitous's boards at the second was not seen in 33 searches), `without_db_or_trafikverket_runs_sharing_only_stations_of_several_stops_stay_apart` (invented guard), `answers_boarding_at_either_of_two_stops_close_enough_to_be_one_station_give_one_call` (recorded planner answers: Mannheim's RNV 7 past Schloss and Universität, Karlsruhe's S11 boarded at Hauptbahnhof (Vorplatz) and Poststraße), `a_leg_left_at_two_stops_close_enough_to_be_one_station_gives_no_departure_there` (invented: no recorded trip has one answer left at such a pair and another boarding it elsewhere at the minute it leaves the pair), `a_leg_left_at_two_stops_close_enough_to_be_one_station_says_nothing_of_boarding_there` (invented: no recorded leg ends at such a pair with no pickup at the first stop, nor passes one with pickup rules differing; a ride W → Z past Marktplatz (no pickup) and Rathaus), `a_leg_left_at_the_second_of_two_stops_of_one_station_may_be_left_there` (recorded: Graz's bus 710 to Burenstraße; invented: a ride through to Hitzendorf, as no recorded answer rides through), `a_bus_left_at_the_second_of_two_stops_of_one_station_is_left_at_its_minute` (recorded: the same 710 ride; invented: the ride through, a ride boarded at Kienzlkreuz and a bus 999 leaving Burenstraße at 22:00 or 22:01, none recorded) |
| Copies merge only across sources; within a source, trip ids at identical times are coupled portions (separate trains). Sources, as each planner names its legs' runs (`Leg::run`): each Transitous feed (in the trip id), EFA per the data it has a line from (`efa:ddb`, `efa:kvv`, `efa:rmv`, … in its ids; its ids of one run, dated by the day boarded, are one) | S (timetable, `merge`; `motis::identify`, `efa::identify`) | a source lists each train once, so another of its trips is another train: Entur lists the Snälltåget Stockholm–Berlin as three trips (IC to Malmö C, NT to Berlin, NT from Malmö C), at the same times as far as they run together; merged by those times, the IC to Malmö C ran on to Hamburg and Berlin. EFA is not one source: it carries lines from several sources' data, Karlsruhe's S5 from DB's and KVV's (two run codes for one train), Kassel's RegioTram from DB's and RMV's, Chemnitz's C11 from DB's and VMS's. The cost: coupled stretches are drawn twice, and a ride known only as far as Hamburg can't stay on past it: going on is a change between portions | bug found in review of #147 (Göteborg C → Bad Dürkheim, 21 Dec 2026, past Trafikverket's horizon); decided in discussion. EFA split by its data when the S5 from Karlsruhe Durlacher Tor (EFA, 3 Dec 2026) stayed two trains | `coupled_portions_of_one_feed_stay_separate_trains` (recorded), `northbound_portions_and_the_day_train_they_meet_stay_three_trains` (recorded), `efa_s_line_from_kvv_and_db_data_is_one_trip` (recorded) |
| Without DB or Trafikverket, a copy met by number (or, a tram's or bus's, by line) goes into a planner's trip only whole (`absorbs`), and unless both copies are trains, only keeping the same minute at every stop both list (`in_step`) | S (timetable, `merge`) | a tram's or bus's number may be its line's, and the line's next run or a short-turning extra follows a minute or two behind; a train's number names its run. A tram-train a tram in one feed and a train in the other was never seen: the feeds give tram-trains a train's class in both (Karlsruhe's S5 in EFA and Transitous, recorded 2 Dec 2026; Heilbronn's S4, Kassel's RegioTram and Chemnitz's C11 on both's boards, 5 Dec 2026) or a tram's in both (Saarbrücken's Saarbahn). For that unseen case the rule takes the choice that never merges two runs: a tram numbered by its line must not take a train copy of another run 2 minutes away | `29e8770` (a U-Bahn's, tram's or bus's copies from EFA and Transitous become one, the line's next run stays apart); `e8b606b` (a tram-train's runs 2 minutes apart, a tram in one feed) | `without_db_or_trafikverket_services_sharing_times_at_stations_stay_apart` ("a tram-train's runs 2 minutes apart, a tram in one feed": invented guard), `without_db_or_trafikverket_copies_of_a_train_from_two_feeds_become_one`, `trams_from_efa_and_transitous_are_one_trip_each` (recorded), `line_7s_tram_and_night_bus_stay_apart` (recorded), `s5_runs_a_minute_apart_are_one_trip_each` (recorded) |
| Where a planner's ride ends or starts at a stop its copy passes, the copy gives the stop the half the ride lacks (EFA's ride has no departure where it ends, no arrival where it starts) if both agree on its time there, or, where they share no half there (one ride ends where the next copy's starts), if the copy agrees with the base at the stops on either side (`anchored`); with DB or Trafikverket too, also on a board train where the stop is a planner's, never on a board's or Trafikverket's own call, and of coupled portions only to one the copy is of | S (timetable, `merge`) | without the departure the train can't be boarded there: in six searches with keys (14 Dec 2026) every RNV 5 at Heidelberg Hbf, RNV 4A at Mannheim Hbf, S5/S6 at LU-Oggersheim, S1/S2 at Neustadt-Böbig and ICE 1081 at Hannover Hbf. Before, only without DB or Trafikverket (where `absorbs` checks they agree). Copies disagreeing there keep the ride's half missing, and with keys still merge, the copy's stops past it dropped as unanchored: not seen in those searches nor in any recording, so nothing says which copy is right. A ride ending where the next copy's ride starts (one has only the arrival, the other only the departure) has no time to compare there; taken unchecked, a copy 22 minutes early left before it arrived (review of PR #172), so the stops beside must agree. Not seen either. Coupled portions arrive together where they part, so they agree there, but each leaves at its own time: one took the other's departure (review of PR #172) | hunter finding 6451 (the keyed case PR #24 left); commit "fix(timetable): with DB or Trafikverket too, a copy passing where a planner's ride ends or starts gives that stop the half the ride lacks" | `trams_from_efa_and_transitous_are_one_trip_each` (recorded: RNV X at Oggersheim Comeniusstr., RNV 9 at Ludwigshafen Südwest-Stadion), `a_board_trains_stop_where_a_planners_ride_ends_takes_the_departure_of_a_copy_passing_it` (recorded: S1 38128 and S2 38236 at Neustadt-Böbig), `a_board_trains_stop_where_a_planners_ride_ends_takes_no_departure_from_a_copy_disagreeing_there` (that recording with Transitous's S1 made 10 minutes late at Böbig: invented, kills the mutant without `agree`), `a_board_trains_stop_where_one_copys_ride_ends_and_the_nexts_starts_takes_both_halves_if_the_copy_agrees_beside_it` (invented: no recording or live search had it; on time and 22 minutes early), `coupled_portions_parting_where_a_planners_ride_ends_each_take_their_own_departure` (invented: no recording has such portions), `without_db_or_trafikverket_copies_merge_without_losing_a_stop_or_half_of_one` |
| Trains are boarded and left only where passengers may (Transitous' pickup/drop-off types, EFA's `callType`, DB's hidden events), in the page by default | P (switch in the side panel, on by default; `restrictions=off` in the link, read on load, rewritten on a flip) | ICEs southwards may not be left at Hamburg-Harburg (they serve Hamburg only for boarding); offered, such a ride can't be taken. Off, the page shows what the trains would allow | decided with the user; commit "feat: respect boarding and alighting restrictions" | `raptor.test.ts` "boarding and alighting restrictions"; `fallback.test.ts` "follow the switch …"; `reach.test.ts` "trains are boarded and left only where passengers may …"; `fields.test.ts` "the restrictions switch in the link"; `search.test.ts` "each request keeps to the restrictions or not, as it says"; `Panel.test.ts` "the switch shows …"; `plot.test.ts` "the switch follows the link: …" (Hamburg-Altona → Harburg, 6 Dec 2026: 28 connections, 49 with the switch off) |
| The box (E, L, the fallbacks' E') and the `fastest-real` heights keep to the restrictions; the network ignores them | S | the box is built on what the default page lists; the network holds every stretch in it either way, so the switch needs no new search. A box or height from a train that may not be boarded there (Hamburg-Harburg's from ICE 686) is built on a journey nobody can take | decided with the user; heights: review of PR #157; box: rebase onto the time box; same commit | `the_box_boards_trains_only_where_passengers_may_the_network_anywhere`, `the_box_leaves_trains_only_where_passengers_may`, `fastest_journeys_board_and_leave_trains_only_where_passengers_may` |
| A ride ends at a stop at the destination only where the train may be left there; one that may not be left is ridden past, to come back | S (`ride_end`) | with the cut at every destination stop, a train not to be left there was a dead end: ICE 619 / 683 southwards from Hamburg Hbf to Harburg and back from beyond gave no connection while the heights (`fastest_journeys`, no cut) found one. The cost: such trains ride on past the destination in every pass, also without the restrictions | review of PR #157 (comment 4816383870); same commit | `a_train_not_to_be_left_at_the_destination_is_ridden_past_it_and_back` (ICE 683 to Lüneburg, ME 82130 back to Harburg, IRIS 6 Dec 2026; the other trains left out) |
| DB: a change's hidden event ("hi") stays hidden when merged into the plan, as a cancellation does | S (`board::Event::merge`) | dropped, an event the change adds or hides was open, and as the base it overrode a copy's no | review of PR #157 (round 942); same commit | `a_changes_hidden_event_stays_hidden_when_merged` (ICE 1022 at Hamburg Hbf, 6 Dec 2026; the event only in the change constructed) |
| Where copies merge, a boarding rule the base doesn't know is the copy's; where both know, the base's stands | S | Trafikverket says nothing where it announces both events, SJ nothing at all, a planner's ride nothing for the halves it doesn't ride: taking the base's silence for "allowed" wiped Transitous' Snälltåget rules within Trafikverket's horizon. No recorded copies from two sources disagree where both know | review findings 4810173481 and 4810173486 on PR #157; same commit | `trafikverket_runs_keep_their_announced_events_and_take_a_copys_other_rules`, `a_ride_says_only_the_rules_of_the_halves_it_rides` |
| Trafikverket: a call with a departure only may not be left, one with an arrival only not boarded | S | it announces only the events passengers use (3943 at Södertälje syd: departure only; Transitous: boarding only) | review finding 4810173481 on PR #157, checked on Trafikverket's and Transitous' answers for 10 Dec 2026; same commit | `trafikverket_runs_keep_their_announced_events_and_take_a_copys_other_rules` |
| Two board sources' runs of one number are one train if they start within 12 hours and each passes a station the other's board has it at (`shared_runs`), whatever start each gives, paired one to one: same ids first, then the nearest in time | S (timetable) | the start alone (`Visit::trip`) split every Hamburg/Praha → København train: DB's and Rejseplanen's differ by 1 to 8 minutes, for RJ 382 of 4 Jan 2027 (cancelled to Dresden) by 2 h 22 min; the number alone would join a Danish IC with an ICE | bug reported 31 Dec 2026 (Bad Dürkheim → Göteborg C without RJ 384), checked on both APIs for 4, 6 and 9 Jan 2027; same commit | `a_train_whose_start_the_sources_differ_on_runs_across_the_border` (recorded), `runs_of_one_number_are_one_by_day_and_route`, `runs_of_several_sources_are_paired_one_to_one`, `stations_between_two_sources_boards_are_asked_until_the_train_arrives` |
| Coupled DB runs joined into one train (`join_coupled`): a call is boarded or left where either run lets passengers (yes over no, either over unsaid), whichever run's trip id sorts first | S | coupled runs are one train sold as several products: NJ 403 hides its events at Frankfurt(Main)Hbf, IC 60403 coupled to it doesn't, and DB sells the IC there; the run kept first decided (73 groups in the cached IRIS boards differ in `hi`) | review of PR #157 (comment 4810604138), checked on the IRIS boards of 24/25 Oct 2026; same commit | `coupled_db_runs_are_boarded_and_left_where_either_lets_passengers` (NJ 403 + IC 60403, NJ 402 + IC 60402: both orders) |
| A fallback from where the next train leaves is "at" the arrival station only where its train may be boarded there: not where it only passes or only sets down, nor, while the switch is on, where passengers may not board | P | none boards it there, so no candidate from there stands in for it; dropped, it was lost (RE 6 from Hbf, 30 minutes before BUS 1) | review 6202543007 of PR #157 (hunter's probe); same commit | `fallback.test.ts` "after a change with a walk, a train passengers may not board at Zentrum is not there while the switch is on" |
| The hover highlight follows the switch's restrictions, a picked train stretch's after a flip too (`reachedOver` picks it again on the new network's own stretch: its train leaving its start's station at its time, from the pick's need; else the stretch of its train under way then, from at or before it, where that start has no height) | P | the highlight shows what a click can find; matched by its start time only, a stretch taking no time (squeezed live times) was picked again as the train's next one; each of train, station and time tells it from another stretch: another train leaving there then (ME 81619 and ICE 686 at Harburg 10:46), its train's other call there (bus 316's loop at Oskarström), its next stretch after one taking no time; under way from its start's time on, a stretch from a stop before, in no time, still holds it | same commit; picks after a flip: review of PR #157 (comments 4810938273, 4811270168), mutants left by Stryker on its first fix | `reach.test.ts` "trains are boarded and left only where passengers may …"; `picks.test.ts` "a picked train stretch reaches over the network as the switch now says, both ways", "… as its own train's, where another leaves its start then", "… from its own call, where its train calls at that station twice", "a picked stretch taking no time is picked again as itself, …", "a picked stretch whose start loses its height, right after a hop taking no time, …" |
| A picked moment or station is met on board a train standing (calling) there, whatever it allows there, also where the network splits the train into two runs at that stop (meeting by `span`, both ends at that station): the highlight reaches the train onward and backward from there, getting on and off elsewhere as the switch says | P | the page's search counts riding through a picked station, or standing in a train at a picked moment, as being there, and joins a train's runs where they meet; the highlight left out the train beyond a stop it may not be boarded or left at, so a listed connection lay outside it and could not be picked (NT from Stockholm at Malmö C, ICE 205 standing at Hamburg Hbf); at first only where one run stood there, not where the network splits it (src/usable.rs splits where no drawn connection rides through) | decided by the lead; review of PR #157 (comments 4811270172, 4814050714); same commit | `reach.test.ts` "riding through Malmö C counts as being there …", "standing in it at Malmö C counts where the network splits it into two runs there", "where the runs' shared stop has no height, …", "standing in the ICE at Hamburg Hbf …"; the random plots carry restrictions between rides' ends and split rides into two runs at a stop: "a connection at a station reaches itself …, also on board …" and the brute force with station picks and moments at split stops |
| The side panel follows the switch: flipping it with a connection selected shows that connection's fallbacks found anew | P | a flip asks the worker again for the list (kept per setting), the picks' list and the selection's fallbacks (`plot.ts::restrict`; each request carries the switch), and the panel is rewritten when the lists themselves change (`renderPanel`'s key holds them, not only their lengths); before, a flip that left the list as it was kept the old fallbacks, one of them a train passengers may not board | review of PR #157 (comment 4810759307); same commit | `plot.test.ts` "a connection selected, flipping the switch shows its fallbacks found anew, both ways" (Hamburg-Altona → Harburg, 6 Dec 2026: missing the RE3 at Hamburg Hbf, ICE 683 is a fallback only with the switch off; fails without clearing the fallbacks on a flip or with the fallbacks' request ignoring the switch) |

## 9. Trade-offs: what the design costs

Stated as claims, with their evidence, so they can be checked again later.

- **The search code didn't get smaller.** `src/reach.rs` (1 209 lines)
  replaced `src/enumerate.rs` (1 180); the 6 500 lines the change removed
  were mostly the CLI, the server's list and its texts. What got simpler
  are the definitions (principles 1–2), not the amount of code.
- **Fallbacks list more, and from two places.** Every best fallback is
  shown, 1–7 per change on three real searches, where three were before;
  after a walk they are best per place, joined by two path rules (section
  6). The page has one search: the depth-first one with path rules and a
  step limit that fallbacks used went, so no fallback depends on effort
  (principle 2) any more.
- **The rules didn't disappear, they moved.** Section 8 has about twenty;
  the old design's path rules are gone, but six of the new ones came from
  bugs, and some are subtle (the latest time reached; the per-station
  arrival rule for picks; cues). They are more local than the detour rule
  was: each can be stated for one step.
- **The brute forces caught none of the bugs review found** (section 5): the
  random timetables were too small, or the bug lay outside the function
  tested (the order of stop completion is in `search.rs`). A brute force
  checks exactly what it is given; it is no proof for timetables unlike the
  random ones.
- **Pruning is hard to verify.** Weakening a pruning rule only makes a
  search slower, so mutation testing can't tell it from the original: such
  mutants are excluded as "pruning only" (in `web/*.ts` 47 Stryker disable
  comments in December 2026, 36 before). A pruning rule too strict is just
  as invisible to the result: the 3–34 s per search with picks (`091fc77`)
  was correct. Only timing it on real searches shows it.
- **A fifth criterion for fallbacks keeps more of them.** Being back on
  the plan earlier keeps connections the four criteria would drop (staying
  on the plan's train past where the plan leaves it no longer beats getting
  back on it), and the search carries a meeting per label, so the bags hold
  more labels. A plan visiting a station twice could be met at the wrong
  one of two identical footpaths; real plans don't go round so.
- **The network can hold more than any listed connection uses.** Where the
  server's rules are looser than the page's (rides past the destination,
  fallbacks returning to their station) and the
  fallback sources pair every arrival with every departure, some pieces are
  drawn, when the plot draws everything (`Show`), that no search in the
  page will use. They are drawn faintly as part of the network and never
  listed.
- **The box can be wide.** With no departure window, a search with a large
  tolerance covers every departure that can arrive in time: more rough-route
  requests (an hour each across the departures the estimate allows, hours
  without departures skipped), a bigger timetable and network. One knob
  bounds it; what it costs on real searches is not measured yet (section 7).
- **Completeness of the timetable is bounded elsewhere.** The passes are
  complete over the timetable they get, but the timetable is the corridor
  the rough routes found, with at most 20 trains completed. A connection
  outside it is not found, however exact the passes are.
