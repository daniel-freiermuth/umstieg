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
  (`web/raptor.ts`): those no other beats on departure, arrival, changes and
  worst buffer at a change (a buffer above 90 minutes counts as 90: more is
  enough). This is the list when the plot opens, again on each click of a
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
    Want --> Fill["complete::lookup + timetable::add_stops<br/>stops filled in from Transitous"]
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

- *Leaving after A* (the default): E is the earliest arrival at the
  destination of the connections leaving the origin at A or later, with any
  number of changes. The box is [A, E + X].
- *Arriving by B* (`arrive_by`): L is the latest departure from the origin
  of the connections arriving at the destination by B. The box is [L − X, B].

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
`the_earliest_arrival_may_pass_a_station_twice`). The page gets the box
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
  (`ride_end`: the call after it is the end). Nothing leaves the
  destination.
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

First the box (section 2): a backward pass with `Latest::Arrival` gives,
per first train (`Graph::firsts`: leaving the origin at A or later, or any
time up to B), the earliest arrival at the destination; E is the earliest
of those (`Tails::earliest`), L the latest departure with one by B
(`Tails::latest_departure`), with `missed_by` 0 first and only if that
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
  (`Latest::Any`), or at the destination (`Latest::Arrival`, for E and L).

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
with every departure there. `reach::from_each(…, extra)` then runs one
multi-source pass, applying the main search again from each source: E',
the earliest arrival from there leaving then or later (any number of
changes, walking first too, none missed), and the box [after, E' + X] with
the same tolerance X as the main search, none missed. A first train from a
station counts in the boxes of the sources there leaving no later than
it, up to the latest of their ends (the deadline is the only thing that
differs between them, and the fit test is monotone in it, so the union is
exact). The earliest arrival is in its own box, so it is drawn too.
Fallbacks may come back to where they started (no origin rule).
Fallbacks of fallbacks are not drawn: the sources come from the main
connections' pieces only (`search.rs::drawn`). In arrive mode the
fallbacks are the same, leaving after the missed train: who missed a
train leaves after it.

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
answer with may be cut at the far end too. With no answer, only A is asked
(arriving by B: the departures X + 1 h before B).

### Stop completion (`src/complete.rs`, `search.rs::searched`)

A train known only from DB boards has calls only where boards were fetched
and looks like a slow nonstop train (FLX 1236 Frankfurt Süd → Hamburg via
Berlin). The search runs in this order:

1. First pass on the timetable as built (`reach::connections`).
2. `complete::wanted`: of the trains the first pass's rides use, those not
   from Transitous whose known calls are at least 20 minutes apart, widest
   gap first, at most `MAX_TRAINS` = 20.
3. `complete::lookup` finds Transitous's copy among the departures at the
   train's first known call (same time ± 2 min, the number in its name or
   trip id), two requests per train; `timetable::add_stops` adds its stops
   where both agree.
4. Second pass on the completed timetable, then the fallbacks. Changes at
   the stops filled in count like any other (commit 18e2525: ICE 1572 and
   RE98 at Gießen, Marburg, Wabern).

The budget can crowd trains out: with more than 20 gapped trains, those
with the smaller gaps stay as they are, and changes at their missing stops
are neither drawn nor listed. Only trains the first pass rides are
considered: a train only a fallback rides, or one the second pass reaches
through a stop filled in, is not completed. There is no warning for either.

### What goes into the plot data (`src/plot.rs::render`)

- `pieces`: rides (points per call, `skips` for cancelled calls, `setdowns`
  for calls without departure, `span`: the run's first and last call in its
  train), waits and walks, each once. Times are whole unix minutes.
- `network`: the indexes of the pieces on the network (connections and
  fallbacks alike; the page can't tell them apart and needn't).
- `limits`: origin, destination, the box as `start` and `end` (unix
  minutes; a start within a minute rounded up, an end down, so the page
  never counts what the server didn't), `extra` (X, minutes, for the
  page's fallbacks), `missed_by`, `min_transfer`.
- `metrics`: station heights per metric; `names`, `trips`, `stations`.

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
- `rides`: trains so far;
- `slack`: worst buffer so far (`null` before a change);
- `met`: the needs met so far, a bit each;
- `cues`: before the first train, which picked walks and stays the walks
  meet for which departure;
- `step`, `prev`: how it got here, to rebuild the connection.

Round 0 is the origin and every walk chain from it. Each round scans every
run once: labels from the last round board at its calls (the first train
leaving, less the walks, at the box's start or later; missed-by and buffer
as in section 2), riders are dropped at a call without arrival, at the
origin, past the box's end or where the arrival is before boarding, and each
call that isn't passed gives a new label.
Walks follow (`walkOn`), chains included. Labels at the destination go to
`arrived` and go no further.

**Dominance** (`dominates(a, b)`): `a` leaves no earlier, has no later
`now`, no more rides, no smaller capped buffer, meets every need `b` meets,
and has the same `cues`. On arrival:

- before the first train, only the same `arr` (walk length) will do: a
  longer walk leaves earlier, maybe before the box's start where the
  shorter leaves in it;
- where a picked stay or walk still to come starts or is stood, or is
  walked to from here, only the same arrival will do: a walk starts when the
  train is left, and a missed change's wait reaches back from the arrival.
  `timedAt` holds this per station, as a mask of those needs; once `b` has
  met them, an earlier arrival does again;
- elsewhere the earlier arrival does all the later one does.

Without the per-station mask, requiring the same arrival everywhere kept
nearly every label: with SJ 481, ICE 203 and a stay at Klostergården picked
on Göteborg → Freiburg-Littenweiler, each search took 3–34 s instead of
0.2–0.75 s (commit 8eae3de).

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
those whose key (departure, arrival, changes, capped buffer) no other beats.
Results are sorted latest departure first, then earliest arrival; the panel
shows feasible ones first, each group by departure (`plot.ts::inListOrder`),
at most 200 (`MAX_LISTED`).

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

`picks.ts::narrow` collects the needs; `plot.ts::withBest` runs
`bestConnections` with them on each click and keeps the result per set of
needs. Connections found through picks are added to the list's model
(`chainOf`), marked when beaten overall. If one connection is left it is
selected (`pinAfter`).

### The list on load and on click

On load the page runs `bestConnections` with no needs (`plot.ts`, `listed`).
On a click the picks narrow it as above; `Esc` or a click on the background
clears picks and selection.

### Selection: route and fallbacks (`web/fallback.ts`)

A selected connection shows its route (`connections.ts::route`) and, per
change (`fallback.ts::transfers`), its fallbacks (`Fallbacks.forChange`):
what to do if the next train is missed. They come from `bestConnections`,
the list's McRAPTOR, run from where the train arrived, from one minute after
the missed departure or the arrival, whichever is later, and, after a walk,
also from where the missed train leaves, from one minute after it or when
the traveller is there. Each place gets the main search again from there:
E', the earliest arrival from there (a first `bestConnections` with no end,
none missed, walking first allowed), then the best connections leaving then
or later and arriving by E' + X, X the main search's tolerance (`extra`),
none missed; also when the main search arrives by a time, as who missed a
train leaves after it. So each place gives
the connections no other from there beats on departure, arrival, changes
and worst buffer, as the list: the next good train and the latest that
still works, not only variants of the best one, which a traveller who just
missed a train easily misses too.

The two places are two travellers, so one's fallbacks never beat the
other's: a later departure from the second place may be out of reach from
the first. BUS 5 calls at W at 09:04, a 3-minute walk from Zentrum where
the tram arrived, and at Hbf at 09:06, 8 minutes from Zentrum: who stands at
Hbf takes it there, who is still at Zentrum at 09:01 only makes it at W,
though leaving Hbf at 09:06 is "later" (`fallback.test.ts` "two travellers,
neither beats the other"). The two lists are joined as before: from the
second place only what boards a train right there (a walk first would read
as one from the first place) and doesn't ride or walk back for one listed
from the first (`ridesBack`); each train boarded where it calls first, a
copy walked to dropped where it is also boarded at that call without the
walk (`once`).

Boarding right there is part of that search, not a filter on its result:
`bestConnections(…, { rideFirst: true })` starts round 0 with the origin
only, no walks from it, so the best of those boarding there are found
among themselves. Filtered afterwards, one beaten only by a walk first is
lost with it, though the walk first is never shown: walking Hbf → W for
BUS 5 (09:02 → 10:00) beat RB 6 from Hbf (09:02 → 10:05), and the change
had no fallback (`fallback.test.ts` "a train boarded right there stays when
only a walk from there beats it"). The box still ends at the earliest
arrival from there with walks first, as the server's (`src/fallback.rs::sources`).
`ridesBack`, applied after the search, has no such flaw: a connection it
drops comes back to where the train arrived and goes on as one listed from
there, so that one leaves no earlier, lands at the same time, with no more
changes and no smaller buffer (its changes are the dropped one's last ones);
whatever the dropped one beats, the listed one, shown, beats too.

All are shown, by when they land (the plan's arrival once back on a train
of the plan, "back on plan"), then changes and buffer until then, then the
text; the same line once. Measured on 90 changes of three real searches,
the earliest landing was the same as with the old first three, with 1–7
fallbacks per change (section 7).

### Hover (`web/reach.ts`)

Hovering never searches. `reach.ts::network` builds, once per set of listed
connections, the network's smallest units (stop-to-stop stretches of rides,
stays per station, walks) and which of the connections found so far pass
each. `reach(src)` is the transitive closure from the hovered point:
earliest arrival forward, latest departure backward, over every ride and
walk of the network, so changes no listed connection makes count too (ICE
774 to Kassel, then ICE 772). It knows no limits: any change with a buffer
of zero or more counts.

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
  fallbacks' multi-source pass, each source in its own box;
  `fastest_journeys_match_brute_force` for the plot's `fastest-real` heights.
- McRAPTOR: `raptor.test.ts` "bestConnections on random networks" builds
  every connection in a random box (any number of trains, at most 10 steps)
  on 2000 random networks with random picks, keeps those passing the picks
  that no other beats, and compares the set of keys; each connection
  returned must be valid by the rules (`looseValid`), meet the picks, and
  report its own key. The fallbacks are McRAPTOR's results per place; how
  they are joined is tested by hand (`fallback.test.ts`).

**Limits of the property tests.** The random timetables are small: on the
server 3–5 stations, 2–14 trains of 2–5 stops, up to 4 footpaths
(`testkit.rs::spec`); on the page 7 stations, 6–15 trains of 2–5 stops, up
to 3 or 7 walks (`raptor.test.ts::randomNet`). Bugs found in review that they
didn't catch, each now covered by a test of its own:

- a picked stay on a missed change's wait, which needs the later arrival
  (commit 3d44c27; `raptor.test.ts` "a stay picked on a missed change's
  wait");
- missed changes adding up through short loops, in the page (3d44c27) and
  on the server (86cbe9b);
- hovering a walk named none of the listed connections walking it (aa68625);
- waits at stops filled in by completion were missing (7bbea34, 18e2525);
- dominance too strict: correct, but 3–34 s per search with three picks
  (8eae3de). Equal results, so no property test can see it;
- changing onto a train that arrives at the same time as the one left: the
  property test finds it only on some seeds (b61ed0d).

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

- **Fallbacks are best per place, not overall.** After a change with a
  walk, the fallbacks from where the train arrived and from where the next
  train leaves are each the best from there, joined; one may beat another
  across the two by the numbers and still be kept (section 4). Two rules
  join them (`once`, `ridesBack`); they compare paths, not keys, and decide
  hand-written tests only.
- **McRAPTOR rides past the destination.** The server ends a ride where the
  train first stops at the destination; `raptor.ts` keeps riders aboard past
  it. Over the network this only matters where pieces past the destination
  are drawn for other connections. Not checked whether the page can list a
  connection the server's rules exclude this way.
- **Completion budget.** At most 20 DB-only trains get their stops, widest
  gaps first, and only those the first pass rides (section 3).
- **One connection per key.** Ties on all four criteria mostly list one;
  the other needs a pick to show.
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
- **The rough routes' departures are an estimate.** They come from the
  planner's earliest arrival (or latest departure) and shortest trip, with
  an hour's margin (section 3). Where the exact box ends more than that
  after the estimate, connections leaving at its far end may be missing from
  the timetable; there is no warning. Not measured how often.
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
  fallbacks 29–40 s (commit 95f1d02).
- **McRAPTOR per click:** milliseconds on most searches (RE7 11261 Elmshorn
  → Hamburg Dammtor picked on Göteborg → Hamburg: 13 ms, commit bcd0055);
  hundreds of milliseconds on big searches with picks: three picks on
  Göteborg → Freiburg-Littenweiler 0.3 s, was 1.5 s.
- **Hover:** at most 45 ms with one pick on Göteborg → Freiburg-Littenweiler,
  was 155 ms when hovering ran a search (commit 34a8c3b).
- **Fallbacks:** all fallbacks of every connection of a list, on three real
  searches (90 changes): 0.16–1.4 s by McRAPTOR, 0.5–3.6 s by the
  depth-first search before (commit bfda39b).

## 8. Every rule and where it came from

Each rule the searches apply, so that each can be challenged. *Origin*
says whether it follows from a principle (section 1), was decided in
discussion, was chosen by whoever implemented it, or was added to fix a bug,
with the commit that brought it in (hashes of this history). *Side*: S
server (`src/reach.rs`), P page (`web/raptor.ts`).

| Rule | Side | Why | Origin | Test |
|---|---|---|---|---|
| The time box: leave at the start or later, arrive everywhere by the end; leaving after A it is [A, E + X], arriving by B it is [L − X, B]; no limit on changes | S, P | one tolerance on a box that depends only on the time given: a late fast connection can't shrink the box it is in, and a loop leaving early is beaten by leaving later directly; replaces the departure window, "fastest + extra hours" and max changes | decided in discussion (this change) | `a_late_fast_connection_sets_the_box_and_is_in_it`, `a_connection_leaving_long_after_…`, `arriving_by_a_time_…`, `any_number_of_changes_counts`; `raptor.test.ts` "a late fast connection is listed …", "a loop out and back … is beaten by leaving later straight there"; the property tests |
| E and L in two steps: with every change made; only if none, with missed ones | S | a missed change shouldn't set the box unless nothing else works | kept from the fastest of the enumeration (`fastest_with`); `95f1d02` | `missed_connections_count_when_they_are_all_there_is`, `arriving_by_a_time_the_latest_departure_misses_a_change_only_if_nothing_else_gets_there`, the property test |
| The rough routes cover the departures the planner's estimate of the box allows, with an hour's margin | S | the box is exact only over the timetable, which the rough routes pick before it is known | implementer's choice (this change) | `rough_tests.rs` "leaving_after…", "arriving_by…"; e2e `transitous_is_asked_for_the_departures_the_box_can_hold_in_slices`, `arriving_by_a_time_transitous_is_asked_what_arrives_by_then` |
| A change may be missed by up to `missed_by`, counted from the **latest time reached** | S, P | counted from each arrival, missed changes added up: chains going back in time (one S1 to the one before it, station by station) were most of the old 220 000 connections | bug found in review of #142: page `3d44c27`, server `86cbe9b`, buffers `1a6f5c5` | `raptor.test.ts` "missed changes don't add up"; `missed_changes_dont_add_up_…` |
| Buffers count from the latest time reached | P (header) | a loop out and back made the same missed change look less missed | bug found in review: `1a6f5c5` | `raptor.test.ts`, its reference test |
| No "no station twice", no detour rule | S, P | principle 4: the criteria already beat what these rules removed, except where a pick needs it; the rules hid best connections (walking to the train's next stop) and depended on a capped search | decided in discussion (McRAPTOR `bcd0055`, server `95f1d02`) | the property tests compare with brute forces without these rules |
| A cancelled stop is ridden through, not boarded or left, and is no visit | S, P | the train runs through it; "visited" only mattered for "no station twice" | decided in discussion; `95f1d02` | `the_earliest_arrival_may_come_back_to_a_stop_it_passed_cancelled` (failed before `95f1d02`) |
| Never back to the origin | S, P | with the window, riding out and back made a connection leave within it though it really started later; with the box the direct one beats such a loop, so without missed changes it only prunes the list, but with them it would catch a train that left before the box's start, and a train out and back plus a walk would be a walk-only connection | principle (closed a window loophole); `bcd0055`, `95f1d02`; kept with the box after the page's property test found the counterexample | `raptor.test.ts` "walking back to the origin is cut", "with no change missed, never back to the origin only prunes", "never back to the origin: a change missed there doesn't catch a train that left before the box's start" |
| Back to where the first train is boarded is allowed | S, P | the page forbade it (the window loophole after a walk from the origin), the server didn't; such loops are rare and almost always beaten, and the rule cost a label field and a dominance condition | page rule from `bcd0055`, removed after review of #144 (decided in discussion) | `raptor.test.ts` "walking back to where the first train was boarded … is allowed, as on the server" |
| Walks may follow walks | S, P | a walk of several footpaths is still a walk; the old "one footpath" limit had no reason | decided in discussion; server `95f1d02`, page `7c15f6a` | `walks_may_follow_walks_the_shortest_way`; `raptor.test.ts` walk tests (`91e1da1`) |
| …along the shortest way only | S | any chain would also draw walking back and forth at every minute the limits allow | implementer's choice, `95f1d02`; the page follows any chain but only over the walks drawn, so both use the same | `walks_may_follow_walks_the_shortest_way` |
| Staying on a train is no change | S, P | otherwise leaving and boarding the same train at a stop draws a wait at every stop | implementer's choice, `95f1d02`; page: runs joined (`bcd0055`) | `staying_on_a_train_is_no_change_…`; `raptor.test.ts` "riding through where they meet is staying on" |
| Boarding the same train again further on is allowed | S, P | e.g. walk ahead to its next stop, leaving later; not beaten, so listed | follows from principle 4 | property tests |
| A ride ends where the train first stops at the destination | S only | riding past and coming back after a missed change set the fastest "earlier" | implementer's choice, `95f1d02`, before the latest-time-reached rule reached the server; may be redundant since (not checked); the page rides on (section 6) | property test (brute force has the same rule) |
| Fallbacks: the main search again from the change, leaving after the missed train, none missed, the same tolerance from the earliest arrival from there; in arrive mode too | S, P | what to do when a change is missed is the same question as the search, from there; one knob instead of the old 2 h window, 3 changes and 1 h above the fastest | decided in discussion (this change; replaced the old fallbacks' constants) | `fallbacks_leave_after_the_missed_train_and_arrive_within_the_tolerance_of_the_earliest_from_there`, `from_each_…`; `fallback.test.ts` "no window: one leaving hours after …", "at most the tolerance later than the earliest arrival from there" |
| Fallbacks are the best from the change by the four criteria (McRAPTOR), all shown, by landing | P | the old first three by landing were mostly variants of the best one, which who just missed a train easily misses too; the best give the next good train and the latest that still works | decided in discussion, `a7aa5cc` (tests, four failed before), `bfda39b` | `fallback.test.ts` "every one no other beats …" |
| After a walk, fallbacks from both places, neither beating the other's; joined by `once` and `ridesBack` | P | two travellers: a later departure from where the next train leaves may be out of reach from where the train arrived (BUS 5 at W 09:04, at Hbf 09:06) | decided in discussion, `bfda39b`; the join rules kept from the old fallbacks | `fallback.test.ts` "two travellers, neither beats the other", "riding or walking back …", "boarded where it calls first" |
| From where the next train leaves, the search itself boards a train right there (`rideFirst`), not a filter on its result | P | filtered afterwards, a train beaten only by a walk first from there was lost with it (RB 6 beaten by walk + BUS 5), and the change had no fallback | bug found in review of PR #146 | `fallback.test.ts` "a train boarded right there stays …"; `raptor.test.ts` random networks (brute force restricted to a train first) |
| Fallbacks may come back to their change station | S only | one pass from all change stations at once can't keep a rule per source; it only draws more | implementer's choice, `95f1d02`; the page's don't (McRAPTOR's never back to the origin) | `from_each_…` |
| Stop completion between two passes | S | waits at stops filled in later weren't drawn (Wabern, Gießen, Marburg) | bug found comparing real searches: `18e2525` | `changes_at_stops_filled_in_after_the_search_count` (`7bbea34`) |
| At most 20 trains completed, widest gaps first | S | two Transitous requests each; Transitous is volunteer-run | kept from before (`complete::MAX_TRAINS`); risk of crowding out (section 6) | `complete_tests.rs` |
| An earlier arrival beats a later one, except where a picked stay or walk still to come starts or is stood, or is walked to from there | P | a missed change's wait reaches back from the arrival: there a later arrival can meet a pick an earlier can't; elsewhere it can't | bug: picked stays on missed waits found nothing (`3d44c27`, then same arrival everywhere); that pruned nothing, 3–34 s per search (`8eae3de`, per station) | `raptor.test.ts` "a stay picked on a missed change's wait", "a stay picked where a walk leads" |
| Before the first train, walks are compared only at the same length, with their "cues" | P | the departure isn't fixed yet: a longer walk leaves earlier, and which picked walk or stay it meets depends on the departure | implementer's choice with walk chains, `7c15f6a` | `raptor.test.ts` walk tests; mutation tests `e60894f` |
| Worst buffer capped at 90 minutes | P | more is enough: a 3-hour wait isn't better than a 90-minute one | kept from before (`ENOUGH_BUFFER`) | `raptor.test.ts` reference |
| One connection per key (ties collapse) | P | the bags keep one of equal labels; a pick finds the other | decided in discussion at #142 | `raptor.test.ts` result tests |
| Hover counts the listed connections passing a line, those a click just found too; no search on hover | P | one behaviour with and without picks; a search per hover was most of its cost | decided in discussion, `34a8c3b`; counting the click's finds at once: bug found in review of #145 (the handlers kept the model drawn before the click until the next zoom) | browser check (no DOM tests) |
| The hover highlight follows any change with a buffer ≥ 0, no limits, no missed changes | P | inherited from before McRAPTOR (`web/reach.ts`) | not decided anew; differs from the searches (section 6) | `reach.test.ts` |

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
  as invisible to the result: the 3–34 s per search with picks (`8eae3de`)
  was correct. Only timing it on real searches shows it.
- **The network can hold more than any listed connection uses.** Where the
  server's rules are looser than the page's (rides past the destination,
  fallbacks returning to their station) and the
  fallback sources pair every arrival with every departure, some pieces are
  drawn that no search in the page will use. They are drawn faintly as part
  of the network and never listed.
- **The box can be wide.** With no departure window, a search with a large
  tolerance covers every departure that can arrive in time: more rough-route
  requests (an hour each across the departures the estimate allows), a
  bigger timetable and network. One knob bounds it; what it costs on real
  searches is not measured yet (section 7).
- **Completeness of the timetable is bounded elsewhere.** The passes are
  complete over the timetable they get, but the timetable is the corridor
  the rough routes found, with at most 20 trains completed. A connection
  outside it is not found, however exact the passes are.
