//! What the connections within the limits use, found without listing them.
//!
//! A ride, wait or walk is drawn iff some connection within the limits uses
//! it. Round-based passes over the timetable (as RAPTOR's rounds) find that:
//! forward from the origin, per train boarded and per place a connection
//! stands ready to go on, how it can have got there ([`Head`]: trains taken,
//! by when it must arrive, the latest time it has reached); backward from the
//! destination, how it can go on from there ([`Tail`]: trains still to take,
//! the earliest of them, the latest arrival on the way). A step lies on a
//! connection within the limits iff a way there and a way on from it fit
//! together. Each place keeps only the ways no other is at least as good as
//! in every respect: whatever fits a worse way fits that one too, so the
//! decision is exact.
//!
//! No path rules: a connection may pass a station twice (a stop where the
//! train doesn't stop is no station visited), take a detour, ride away and
//! back. It never comes back to the origin, arrives where a train first
//! stops at the destination (nothing leaves it), and catches a train at most
//! `missed_by` before the latest time it has reached: missed changes don't
//! add up. A walk may take several footpaths in a row, the shortest way only.
//! Staying on the train where it could be left is no change (no wait drawn).
//!
//! Why few ways per place suffice: the latest time reached is never more
//! than `missed_by` after a place's time (every train caught leaves at most
//! that much before it, and arrives after it leaves), so a way on whose
//! first train leaves at the place's time or later fits any way there in
//! that respect, and only the earliest of those arrivals matters.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashMap};

use anyhow::{Context, Result};
use jiff::{SignedDuration, Timestamp};

use crate::checked;
use crate::timetable::{Call, CallIdx, FootpathIdx, PerStation, PerTrip, StationIdx, Time, Timetable, TripIdx};
use crate::usable::{Pieces, Wait, Walk};

pub struct Limits {
    /// Where connections start; they never come back to it.
    pub origin: StationIdx,
    pub depart_from: Timestamp,
    pub depart_until: Timestamp,
    /// Changes allowed per connection.
    pub max_changes: usize,
    /// Allowed travel time beyond the fastest connection.
    pub extra_time: SignedDuration,
    /// Changes the times (planned or live) miss by up to this much count
    /// too: a train may still wait, delays may still shift.
    pub missed_by: SignedDuration,
    /// Only rides that reduce the best-case remaining travel time. Off by
    /// default: riding away can pay off (S-Bahn to Heidelberg for an ECE
    /// that skips Mannheim).
    pub forward_only: bool,
}

/// Keeps the smaller of `slot` and `v` in `slot`; whether `v` was smaller.
fn improve<T: Ord + Copy>(slot: &mut Option<T>, v: T) -> bool {
    let better = slot.is_none_or(|e| v < e);
    if better {
        *slot = Some(v);
    }
    better
}

/// Lower bound on the remaining travel time from each station, ignoring waits:
/// fastest planned ride per segment over the whole timetable, summed along the
/// best path. Planned, because live times of delayed trains are often
/// squeezed to zero (ICE 1091 Ludwigshafen 05:15 → Mannheim 05:15 at +10/+6).
/// Cancelled stops are skipped (ICE 857 "Wuppertal 09:41 → Hagen 09:41"); a
/// stop with only one time is passed at that time.
fn lower_bounds(tt: &Timetable) -> Result<PerStation<Option<SignedDuration>>> {
    let mut reverse: PerStation<Vec<(StationIdx, SignedDuration)>> = tt.per_station(Vec::new());
    for trip in &tt.trips {
        let mut previous: Option<(StationIdx, Time)> = None;
        for call in trip.calls.iter().filter(|c| !c.cancelled) {
            if let (Some((from, departure)), Some(arrival)) = (previous, call.arrival.or(call.departure)) {
                let edge = (from, arrival.planned.duration_since(departure.planned).max(SignedDuration::ZERO));
                reverse.get_mut(call.station)?.push(edge);
            }
            previous = call.departure.or(call.arrival).map(|d| (call.station, d));
        }
    }
    for fp in &tt.footpaths {
        reverse.get_mut(fp.to)?.push((fp.from, fp.duration));
    }
    // Saturating: a bound beyond the longest duration there is prunes all the same.
    shortest_paths(&reverse, tt.destination, SignedDuration::ZERO, SignedDuration::saturating_add)
}

/// Dijkstra from `source` over `edges` (station → (neighbour, weight)): the
/// least sum of weights to reach each station, `None` where unreachable.
/// `add` should saturate rather than overflow.
pub fn shortest_paths<W: Ord + Copy>(
    edges: &PerStation<Vec<(StationIdx, W)>>,
    source: StationIdx,
    zero: W,
    add: impl Fn(W, W) -> W,
) -> Result<PerStation<Option<W>>> {
    let mut best: PerStation<Option<W>> = edges.map(|_| None);
    let mut heap = BinaryHeap::new();
    *best.get_mut(source)? = Some(zero);
    heap.push(Reverse((zero, source)));
    while let Some(Reverse((d, s))) = heap.pop() {
        if best.get(s)?.is_some_and(|b| d > b) {
            continue;
        }
        for &(next, w) in edges.get(s)? {
            let nd = add(d, w);
            if improve(best.get_mut(next)?, nd) {
                heap.push(Reverse((nd, next)));
            }
        }
    }
    Ok(best)
}

/// Runs `pass` once, then again while it reports a change if `repeat`.
fn settle(repeat: bool, mut pass: impl FnMut() -> Result<bool>) -> Result<()> {
    while pass()? && repeat {}
    Ok(())
}

/// Duration of the fastest real journey from each station to the destination,
/// waits and walks included, over all departures in the timetable (profile
/// connection scan). Any change time is allowed.
pub fn fastest_journeys(tt: &Timetable) -> Result<PerStation<Option<SignedDuration>>> {
    struct Ride {
        from: StationIdx,
        to: StationIdx,
        departure: Timestamp,
        arrival: Timestamp,
        trip: TripIdx,
        /// Positions of `from` and `to` in the trip.
        seq: (usize, usize),
        /// Whether the train can be boarded at `from`, not just passed.
        boardable: bool,
    }
    let mut rides = Vec::new();
    for (trip, t) in tt.trips.iter().enumerate() {
        let trip = TripIdx(trip);
        let mut previous: Option<(StationIdx, Timestamp, bool, usize)> = None;
        for (seq, call) in t.calls.iter().enumerate().filter(|(_, c)| !c.cancelled) {
            if let (Some((from, departure, boardable, from_seq)), Some(arrival)) = (previous, call.arrival_time()) {
                rides.push(Ride { from, to: call.station, departure, arrival, trip, seq: (from_seq, seq), boardable });
            }
            // A stop without a departure time is passed, not boarded at.
            previous = match (call.departure_time(), call.arrival_time()) {
                (Some(d), _) => Some((call.station, d, true, seq)),
                (None, Some(a)) => Some((call.station, a, false, seq)),
                (None, None) => None,
            };
        }
    }
    // Latest first; a trip's later ride before its earlier one at equal times.
    rides.sort_by_key(|r| Reverse((r.departure, r.arrival, r.seq)));
    // Walks of one or more footpaths in a row, the shortest way, as connections walk (`Walks`).
    let mut out: PerStation<Vec<(FootpathIdx, StationIdx, SignedDuration)>> = tt.per_station(Vec::new());
    for (i, fp) in tt.footpaths.iter().enumerate() {
        if fp.duration >= SignedDuration::ZERO {
            out.get_mut(fp.from)?.push((FootpathIdx(i), fp.to, fp.duration));
        }
    }
    let walks: Vec<HashMap<StationIdx, SignedDuration>> =
        (0..tt.stations.len()).map(|s| shortest_walks(&out, StationIdx(s))).collect::<Result<_>>()?;
    let walks_from = |s: StationIdx| walks.get(s.0).with_context(|| format!("no station {}", s.0));

    // Per station, (departure, arrival at goal) with both falling: the earliest
    // arrival departing at or after t is the last entry departing at or after t.
    let mut profiles: PerStation<Vec<(Timestamp, Timestamp)>> = tt.per_station(Vec::new());
    let reach = |profiles: &PerStation<Vec<(Timestamp, Timestamp)>>, station: StationIdx, t: Timestamp| {
        let p = profiles.get(station)?;
        Ok::<_, anyhow::Error>(p.partition_point(|&(d, _)| d >= t).checked_sub(1).and_then(|k| p.get(k)).map(|e| e.1))
    };
    // Per trip and stop: earliest arrival at the goal when on the train leaving there.
    let mut staying: PerTrip<Vec<Option<Timestamp>>> = tt.trips.iter().map(|t| vec![None; t.calls.len()]).collect();
    let mut best: PerStation<Option<SignedDuration>> = tt.per_station(None);
    *best.get_mut(tt.destination)? = Some(SignedDuration::ZERO);
    // Whether the ride improved anything.
    let mut scan = |r: &Ride| {
        let no_call = |seq: usize| format!("trip {} has no call {seq}", r.trip.0);
        let stops = staying.get_mut(r.trip)?;
        let mut goal = *stops.get(r.seq.1).with_context(|| no_call(r.seq.1))?;
        let mut consider = |t: Option<Timestamp>| {
            if let Some(t) = t {
                goal = Some(goal.map_or(t, |g: Timestamp| g.min(t)));
            }
        };
        if r.to == tt.destination {
            consider(Some(r.arrival));
        }
        consider(reach(&profiles, r.to, r.arrival)?);
        for (&next, &walk) in walks_from(r.to)? {
            if next == r.to {
                continue;
            }
            // A walk ending after the latest time there is reaches nothing.
            let Some(walked) = r.arrival.checked_add(walk).ok() else { continue };
            if next == tt.destination {
                consider(Some(walked));
            }
            consider(reach(&profiles, next, walked)?);
        }
        let Some(goal) = goal else { return Ok(false) };
        let changed = improve(stops.get_mut(r.seq.0).with_context(|| no_call(r.seq.0))?, goal);
        if !r.boardable {
            return Ok(changed);
        }
        let p = profiles.get_mut(r.from)?;
        match p.last_mut() {
            Some(last) if last.1 <= goal => return Ok(changed),
            Some(last) if last.0 == r.departure => last.1 = goal,
            _ => p.push((r.departure, goal)),
        }
        let duration = goal.duration_since(r.departure);
        improve(best.get_mut(r.from)?, duration);
        Ok::<_, anyhow::Error>(true)
    };
    for same_time in rides.chunk_by(|a, b| a.departure == b.departure) {
        // Rides taking no time (squeezed live times) can lead onto each other
        // in any order: repeat until settled.
        let instant = same_time.iter().any(|r| r.arrival == r.departure);
        settle(instant, || {
            let mut changed = false;
            for r in same_time {
                changed |= scan(r)?;
            }
            Ok(changed)
        })?;
    }
    // Walking to a station and leaving from there by train (a walk of one or more footpaths).
    let by_train = best.clone();
    for (s, from_s) in walks.iter().enumerate() {
        for (&to, &walk) in from_s {
            // Saturating: a duration beyond the longest there is is never the fastest.
            if let Some(after) = by_train.get(to)?.map(|b| b.saturating_add(walk)) {
                improve(best.get_mut(StationIdx(s))?, after);
            }
        }
    }
    Ok(best)
}

/// What every search on a timetable shares.
pub struct Network<'a> {
    pub tt: &'a Timetable,
    /// Best-case remaining travel time from each station (`--forward-only`).
    pub lower_bound: PerStation<Option<SignedDuration>>,
}

impl<'a> Network<'a> {
    /// Fails if the timetable refers to a station it doesn't have.
    pub fn new(tt: &'a Timetable) -> Result<Self> {
        tt.station(tt.origin)?;
        Ok(Self { tt, lower_bound: lower_bounds(tt)? })
    }
}

/// What a search found.
pub struct Found {
    /// Travel time of the fastest connection leaving in the window: the
    /// limit is based on it. If only connections missing a change (within
    /// `missed_by`) exist, the fastest of those.
    pub fastest: SignedDuration,
    /// What every connection within the limits uses.
    pub pieces: Pieces,
}

/// What the connections within `limits` use, and the fastest of them;
/// `None` if there is none.
pub fn connections(net: &Network<'_>, limits: &Limits) -> Result<Option<Found>> {
    let graph = Graph::new(net, Some(limits.origin))?;
    let rides = limits.max_changes.saturating_add(1);
    let firsts = graph.firsts(limits.origin, limits.depart_from, limits.depart_until)?;
    let fastest_with = |missed_by| {
        let tails = graph.backward(&Rules { missed_by, rides, forward_only: false }, Latest::Arrival, None)?;
        tails.fastest(firsts.iter().copied())
    };
    // Connections just missed count too, also when nothing else works.
    let fastest = match fastest_with(SignedDuration::ZERO)? {
        None if limits.missed_by > SignedDuration::ZERO => fastest_with(limits.missed_by)?,
        fastest => fastest,
    };
    let Some(fastest) = fastest else { return Ok(None) };
    // Saturating: a limit beyond the longest duration there is limits nothing.
    let max_duration = fastest.saturating_add(limits.extra_time);
    let starts = firsts
        .iter()
        .map(|&(boarding, leaves)| {
            let now = graph.boarding(boarding)?.departure;
            let head = Head { rides: 0, deadline: checked::later_or_max(leaves, max_duration), now };
            Ok(Start { boarding, from: limits.origin, leaves, head })
        })
        .collect::<Result<Vec<_>>>()?;
    let rules = Rules { missed_by: limits.missed_by, rides, forward_only: limits.forward_only };
    let mut pieces = Pieces::default();
    graph.draw(&rules, &starts, &mut pieces)?;
    Ok(Some(Found { fastest, pieces }))
}

/// How connections from several stations at once are bounded: each from
/// where it starts, leaving within `window` of the time given there, with at
/// most `rides` trains, changes missed by at most `missed_by`, and at most
/// `extra` above the fastest from there. That fastest is with every change
/// made; only if there is none, with missed ones (as `connections`): a
/// missed one never makes the limit tighter. Either never catches the train
/// the change there missed, as the page's search doesn't: a fastest the page
/// never lists would bound what it does. It is within the limit, so drawn
/// too: what is bounded by it holds it.
pub struct Spread {
    pub window: SignedDuration,
    pub extra: SignedDuration,
    pub rides: usize,
    pub missed_by: SignedDuration,
}

/// A source as [`from_each`] bounds it: when it may leave, the train its
/// change missed, and the fastest from it.
struct Bound {
    window: (Timestamp, Timestamp),
    missed: TripIdx,
    fastest: Option<SignedDuration>,
}

/// Per train missed, the sources with no change made from them, each with
/// its station's first trains.
type Lacking<'a> = BTreeMap<TripIdx, Vec<(&'a [(usize, Timestamp)], &'a mut Bound)>>;

/// The first trains of `firsts` leaving within `window`.
fn within(firsts: &[(usize, Timestamp)], window: (Timestamp, Timestamp)) -> impl Iterator<Item = (usize, Timestamp)> {
    firsts.iter().copied().filter(move |(_, leaves)| (window.0..=window.1).contains(leaves))
}

/// What the connections from each of `sources` (a station, from when they
/// may leave it, after the train the change there missed left) use, bounded
/// as `spread` says. They may come back to where they started, and catch the
/// missed train: only the fastest leaves it out, the page's search the rest.
/// The missed train is never caught, as `missed` in the page's search
/// (web/raptor.ts): boarded further on only by its departure there, having
/// overtaken it. Never so where the plan boards it or at a stop before: the
/// source leaves after it.
pub fn from_each(net: &Network<'_>, sources: &[(StationIdx, Timestamp, TripIdx)], spread: &Spread) -> Result<Pieces> {
    let graph = Graph::new(net, None)?;
    let mut by_station: BTreeMap<StationIdx, Vec<Bound>> = BTreeMap::new();
    for &(station, after, missed) in sources {
        let window = (after, checked::later_or_max(after, spread.window));
        by_station.entry(station).or_default().push(Bound { window, missed, fastest: None });
    }
    // Per station: the first trains leaving within any of its sources' windows.
    let mut stations = Vec::new();
    for (station, bounds) in by_station {
        let (Some(from), Some(until)) =
            (bounds.iter().map(|b| b.window.0).min(), bounds.iter().map(|b| b.window.1).max())
        else {
            continue;
        };
        stations.push((station, graph.firsts(station, from, until)?, bounds));
    }
    let rules = |missed_by| Rules { missed_by, rides: spread.rides, forward_only: false };
    // Per source: the fastest with every change made (never catching the missed train: every
    // source leaves after it); only if none, with missed ones, never catching it either.
    let made = graph.backward(&rules(SignedDuration::ZERO), Latest::Arrival, None)?;
    let mut lacking: Lacking<'_> = BTreeMap::new();
    for (_, firsts, bounds) in &mut stations {
        for b in bounds {
            b.fastest = made.fastest(within(firsts, b.window))?;
            if b.fastest.is_none() {
                lacking.entry(b.missed).or_default().push((firsts, b));
            }
        }
    }
    if spread.missed_by > SignedDuration::ZERO {
        for (missed, bounds) in lacking {
            let tails = graph.backward(&rules(spread.missed_by), Latest::Arrival, Some(missed))?;
            for (firsts, b) in bounds {
                b.fastest = tails.fastest(within(firsts, b.window))?;
            }
        }
    }
    // The first trains, each with the most above the fastest any source leaving then allows.
    let mut starts = Vec::new();
    for (station, firsts, bounds) in &stations {
        for &(boarding, leaves) in firsts {
            let Some(limit) =
                bounds.iter().filter(|b| (b.window.0..=b.window.1).contains(&leaves)).filter_map(|b| b.fastest).max()
            else {
                continue;
            };
            let now = graph.boarding(boarding)?.departure;
            starts.push(Start {
                boarding,
                from: *station,
                leaves,
                head: Head {
                    rides: 0,
                    deadline: checked::later_or_max(leaves, limit.saturating_add(spread.extra)),
                    now,
                },
            });
        }
    }
    let mut pieces = Pieces::default();
    graph.draw(&rules(spread.missed_by), &starts, &mut pieces)?;
    Ok(pieces)
}

/// What the passes keep to besides the deadlines.
struct Rules {
    missed_by: SignedDuration,
    /// Trains per connection at most.
    rides: usize,
    forward_only: bool,
}

/// How a connection got to a train or a place: the trains it has taken, by
/// when it must arrive anywhere, and the latest time it has reached (a train
/// leaving more than `missed_by` before that is gone).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Head {
    rides: usize,
    deadline: Timestamp,
    now: Timestamp,
}

impl Head {
    /// No worse than `other` in anything.
    fn beats(&self, other: &Self) -> bool {
        self.rides <= other.rides && self.deadline >= other.deadline && self.now <= other.now
    }
}

/// How a connection goes on from a train boarded or a place: the trains it
/// still takes, the earliest of their departures (at most the place's time:
/// later ones are caught whatever the latest time reached there), and the
/// latest time it arrives anywhere, or at the destination (see [`Latest`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Tail {
    rides: usize,
    boards: Timestamp,
    latest: Timestamp,
}

impl Tail {
    /// No worse than `other` in anything.
    fn beats(&self, other: &Self) -> bool {
        self.rides <= other.rides && self.boards >= other.boards && self.latest <= other.latest
    }
}

/// What a tail's `latest` is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Latest {
    /// The arrival at the destination: for the fastest connection.
    Arrival,
    /// The latest arrival anywhere, also where a train is only passed: every
    /// arrival must come by the deadline.
    Any,
}

/// Adds `new` to the ways kept in `set` unless one of them is as good;
/// drops those it is as good as. Whether it was added.
fn offer<T: Copy>(set: &mut Vec<T>, new: T, beats: impl Fn(&T, &T) -> bool) -> bool {
    if set.iter().any(|old| beats(old, &new)) {
        return false;
    }
    set.retain(|old| !beats(&new, old));
    set.push(new);
    true
}

/// Entry `i` of a table kept per boarding or node.
fn slot<T>(table: &mut [Vec<T>], i: usize) -> Result<&mut Vec<T>> {
    table.get_mut(i).with_context(|| format!("no entry {i}"))
}

/// Whether a way there fits a way on: trains, catching the next train in
/// time, arriving by the deadline.
fn fits(rules: &Rules, head: &Head, tail: &Tail) -> bool {
    head.rides.saturating_add(tail.rides) <= rules.rides
        && tail.boards >= checked::earlier_or_min(head.now, rules.missed_by)
        && tail.latest <= head.deadline
}

/// A place and time a connection stands ready to go on: where it left a
/// train, or where a walk after one led. From there it walks on only if it
/// came by train: a walk is the shortest way on foot, however many footpaths.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Node {
    station: StationIdx,
    time: Timestamp,
    walked: bool,
}

/// Where a train can be boarded: not at a cancelled call, nor where it only
/// sets down, nor at the destination, nor at its last call.
#[derive(Debug)]
struct Boarding {
    trip: TripIdx,
    call: CallIdx,
    station: StationIdx,
    departure: Timestamp,
    /// The first call the train isn't ridden to from here: one without
    /// times, one it reaches before it leaves here (merged data that
    /// disagrees), the origin when it is never come back to, the one after
    /// a stop at the destination (nothing leaves it), or the end.
    end: usize,
}

/// A first train of a connection, boarded where it starts or where a walk
/// from there led.
struct Start {
    boarding: usize,
    /// Where the connection starts.
    from: StationIdx,
    /// When it leaves there: the train's departure, less the walk.
    leaves: Timestamp,
    head: Head,
}

/// Walks: one or more footpaths in a row, the shortest way only. Nothing
/// leaves the destination; with an origin never come back to, no walk ends
/// there either.
struct Walks {
    /// Per station: the footpaths leaving it, with where they lead and how long they take.
    out: PerStation<Vec<(FootpathIdx, StationIdx, SignedDuration)>>,
    /// Per station: the shortest walk from there to each station it reaches (itself at zero).
    from: PerStation<HashMap<StationIdx, SignedDuration>>,
}

impl Walks {
    fn new(tt: &Timetable, origin: Option<StationIdx>) -> Result<Self> {
        let mut out: PerStation<Vec<(FootpathIdx, StationIdx, SignedDuration)>> = tt.per_station(Vec::new());
        for (i, fp) in tt.footpaths.iter().enumerate() {
            // A walk ends after it starts.
            if fp.from != tt.destination && Some(fp.to) != origin && fp.duration >= SignedDuration::ZERO {
                out.get_mut(fp.from)?.push((FootpathIdx(i), fp.to, fp.duration));
            }
        }
        let from = (0..tt.stations.len()).map(|s| shortest_walks(&out, StationIdx(s))).collect::<Result<_>>()?;
        Ok(Self { out, from })
    }

    /// The footpaths on the shortest walks from `a` to `b`, each with how long after leaving `a` it starts.
    fn between(&self, a: StationIdx, b: StationIdx) -> Result<Vec<(FootpathIdx, SignedDuration)>> {
        let from_a = self.from.get(a)?;
        let Some(&total) = from_a.get(&b) else { return Ok(Vec::new()) };
        let mut on = Vec::new();
        for (&u, &to_u) in from_a {
            for &(fp, v, d) in self.out.get(u)? {
                if self.from.get(v)?.get(&b).is_some_and(|&rest| to_u.saturating_add(d).saturating_add(rest) == total) {
                    on.push((fp, to_u));
                }
            }
        }
        Ok(on)
    }
}

/// Dijkstra over the footpaths `out` from `source`.
pub fn shortest_walks(
    out: &PerStation<Vec<(FootpathIdx, StationIdx, SignedDuration)>>,
    source: StationIdx,
) -> Result<HashMap<StationIdx, SignedDuration>> {
    let mut best = HashMap::from([(source, SignedDuration::ZERO)]);
    let mut heap = BinaryHeap::from([Reverse((SignedDuration::ZERO, source))]);
    while let Some(Reverse((d, s))) = heap.pop() {
        if best.get(&s).is_some_and(|&b| d > b) {
            continue;
        }
        for &(_, to, w) in out.get(s)? {
            // Saturating: a walk beyond the longest duration there is ends after any deadline.
            let nd = d.saturating_add(w);
            if best.get(&to).is_none_or(|&b| nd < b) {
                best.insert(to, nd);
                heap.push(Reverse((nd, to)));
            }
        }
    }
    Ok(best)
}

/// Where a train boarded at call `board` (leaving at `departure`) can't be
/// ridden to any more: see [`Boarding::end`].
fn ride_end(tt: &Timetable, calls: &[Call], board: usize, departure: Timestamp, origin: Option<StationIdx>) -> usize {
    calls
        .iter()
        .enumerate()
        .skip(board.saturating_add(1))
        .find_map(|(j, k)| {
            if k.arrival_time().is_none_or(|a| a < departure) || Some(k.station) == origin {
                Some(j)
            } else if k.station == tt.destination && !k.cancelled {
                Some(j.saturating_add(1))
            } else {
                None
            }
        })
        .unwrap_or(calls.len())
}

/// The timetable as the passes go over it.
struct Graph<'n> {
    tt: &'n Timetable,
    lower_bound: &'n PerStation<Option<SignedDuration>>,
    nodes: Vec<Node>,
    /// Per station, its nodes by time.
    nodes_at: PerStation<Vec<usize>>,
    /// Per trip and call, the node where a train left there stands, if it
    /// can be left there: a stop with a time, not cancelled, not the origin
    /// when that is never come back to.
    alight: PerTrip<Vec<Option<usize>>>,
    /// Per node, the trains left there and at which call.
    alights_of: Vec<Vec<(TripIdx, CallIdx)>>,
    boardings: Vec<Boarding>,
    /// Per trip and call, its boarding, if the train can be boarded there.
    board: PerTrip<Vec<Option<usize>>>,
    /// Per station, its boardings by departure.
    boardings_at: PerStation<Vec<usize>>,
    walks: Walks,
    /// Per node reached by train, the nodes walks on from there lead to, and how long they take.
    walks_on: Vec<Vec<(usize, SignedDuration)>>,
    /// Per node reached on foot, where those walks came from.
    walked_from: Vec<Vec<(usize, SignedDuration)>>,
}

/// Ways there, per boarding and per node.
struct Heads {
    boards: Vec<Vec<Head>>,
    nodes: Vec<Vec<Head>>,
}

/// Ways on, per boarding and per node.
struct Tails {
    boards: Vec<Vec<Tail>>,
    nodes: Vec<Vec<Tail>>,
}

impl Tails {
    /// The fastest of the connections starting with one of `firsts` (a
    /// boarding, and when the connection leaves for it).
    fn fastest(&self, firsts: impl IntoIterator<Item = (usize, Timestamp)>) -> Result<Option<SignedDuration>> {
        let mut best = None;
        for (b, leaves) in firsts {
            for t in self.boards.get(b).context("no such boarding")? {
                improve(&mut best, t.latest.duration_since(leaves));
            }
        }
        Ok(best)
    }
}

impl<'n> Graph<'n> {
    /// The graph for connections never coming back to `origin`, if given.
    fn new(net: &'n Network<'n>, origin: Option<StationIdx>) -> Result<Self> {
        let tt = net.tt;
        let mut nodes: Vec<Node> = Vec::new();
        let mut index: HashMap<Node, usize> = HashMap::new();
        let mut intern = |node: Node, nodes: &mut Vec<Node>| {
            *index.entry(node).or_insert_with(|| {
                nodes.push(node);
                nodes.len().saturating_sub(1)
            })
        };
        let (mut alight, mut board, mut boardings) = (Vec::new(), Vec::new(), Vec::new());
        for (t, trip) in tt.trips.iter().enumerate() {
            let calls = &trip.calls;
            let (mut lefts, mut boards) = (Vec::with_capacity(calls.len()), Vec::with_capacity(calls.len()));
            for (c, call) in calls.iter().enumerate() {
                lefts.push(match call.arrival_time() {
                    Some(time) if c > 0 && !call.cancelled && Some(call.station) != origin => {
                        Some(intern(Node { station: call.station, time, walked: false }, &mut nodes))
                    }
                    _ => None,
                });
                let last = c.saturating_add(1) >= calls.len();
                boards.push(match call.departure_time() {
                    Some(departure) if !last && !call.cancelled && call.station != tt.destination => {
                        let end = ride_end(tt, calls, c, departure, origin);
                        let station = call.station;
                        boardings.push(Boarding { trip: TripIdx(t), call: CallIdx(c), station, departure, end });
                        Some(boardings.len().saturating_sub(1))
                    }
                    _ => None,
                });
            }
            alight.push(lefts);
            board.push(boards);
        }
        let mut alights_of = vec![Vec::new(); nodes.len()];
        for (t, lefts) in alight.iter().enumerate() {
            for (c, node) in lefts.iter().enumerate() {
                if let &Some(node) = node {
                    slot(&mut alights_of, node)?.push((TripIdx(t), CallIdx(c)));
                }
            }
        }
        let walks = Walks::new(tt, origin)?;
        let by_train = nodes.len();
        let mut walks_on = vec![Vec::new(); by_train];
        for (r, on) in walks_on.iter_mut().enumerate() {
            let node = *nodes.get(r).context("no such node")?;
            if node.station == tt.destination {
                continue;
            }
            for (&to, &d) in walks.from.get(node.station)? {
                if to != node.station {
                    let time = checked::later_or_max(node.time, d);
                    on.push((intern(Node { station: to, time, walked: true }, &mut nodes), d));
                }
            }
        }
        let mut walked_from = vec![Vec::new(); nodes.len()];
        for (r, on) in walks_on.iter().enumerate() {
            for &(w, d) in on {
                slot(&mut walked_from, w)?.push((r, d));
            }
        }
        walks_on.resize(nodes.len(), Vec::new());
        let mut nodes_at: PerStation<Vec<usize>> = tt.per_station(Vec::new());
        for (i, node) in nodes.iter().enumerate() {
            nodes_at.get_mut(node.station)?.push(i);
        }
        for list in nodes_at.iter_mut() {
            list.sort_by_key(|&i| nodes.get(i).map(|n| n.time));
        }
        let mut boardings_at: PerStation<Vec<usize>> = tt.per_station(Vec::new());
        for (i, b) in boardings.iter().enumerate() {
            boardings_at.get_mut(b.station)?.push(i);
        }
        for list in boardings_at.iter_mut() {
            list.sort_by_key(|&i| boardings.get(i).map(|b| b.departure));
        }
        Ok(Self {
            tt,
            lower_bound: &net.lower_bound,
            nodes,
            nodes_at,
            alight: alight.into_iter().collect(),
            alights_of,
            boardings,
            board: board.into_iter().collect(),
            boardings_at,
            walks,
            walks_on,
            walked_from,
        })
    }

    /// The boardings at `station` departing at `from` or later, by departure.
    fn departures_from(&self, station: StationIdx, from: Timestamp) -> Result<&[usize]> {
        let all = self.boardings_at.get(station)?;
        let first = all.partition_point(|&b| self.boardings.get(b).is_some_and(|b| b.departure < from));
        Ok(all.get(first..).unwrap_or_default())
    }

    fn node(&self, i: usize) -> Result<&Node> {
        self.nodes.get(i).with_context(|| format!("no node {i}"))
    }

    fn boarding(&self, i: usize) -> Result<&Boarding> {
        self.boardings.get(i).with_context(|| format!("no boarding {i}"))
    }

    /// Whether, with `--forward-only`, a train boarded at `from` may be left at `to`.
    fn onward(&self, rules: &Rules, from: StationIdx, to: StationIdx) -> Result<bool> {
        Ok(!rules.forward_only || self.lower_bound.get(to)? < self.lower_bound.get(from)?)
    }

    /// The first trains from `from` leaving it within `depart_from..=depart_until`
    /// (a walk first leaves it a walk before the train), and when they leave.
    fn firsts(
        &self,
        from: StationIdx,
        depart_from: Timestamp,
        depart_until: Timestamp,
    ) -> Result<Vec<(usize, Timestamp)>> {
        let mut out = Vec::new();
        for (&to, &walk) in self.walks.from.get(from)? {
            // A walk straight to the destination is no connection.
            if to == self.tt.destination {
                continue;
            }
            for &b in self.boardings_at.get(to)? {
                let leaves = checked::earlier_or_min(self.boarding(b)?.departure, walk);
                if (depart_from..=depart_until).contains(&leaves) {
                    out.push((b, leaves));
                }
            }
        }
        Ok(out)
    }

    /// What the connections beginning with `starts` use, within `rules` and
    /// their deadlines, added to `pieces`.
    fn draw(&self, rules: &Rules, starts: &[Start], pieces: &mut Pieces) -> Result<()> {
        let tails = self.backward(rules, Latest::Any, None)?;
        let heads = self.forward(rules, starts)?;
        let fit = |heads: &[Head], tails: &[Tail]| heads.iter().any(|h| tails.iter().any(|t| fits(rules, h, t)));
        // Each train from where it is boarded as far as a connection rides it.
        for (b, hs) in heads.boards.iter().enumerate() {
            if hs.is_empty() {
                continue;
            }
            let boarding = self.boarding(b)?;
            let calls = &self.tt.trip(boarding.trip)?.calls;
            let alight = self.alight.get(boarding.trip)?;
            let mut aboard = hs.clone();
            let mut furthest = None;
            for (j, call) in calls.iter().enumerate().take(boarding.end).skip(boarding.call.0.saturating_add(1)) {
                let Some(arrival) = call.arrival_time() else { break };
                aboard.retain(|h| arrival <= h.deadline);
                if aboard.is_empty() {
                    break;
                }
                let Some(&Some(node)) = alight.get(j) else { continue };
                if !self.onward(rules, boarding.station, call.station)? {
                    continue;
                }
                let left: Vec<Head> = aboard
                    .iter()
                    .map(|h| Head { rides: h.rides.saturating_add(1), deadline: h.deadline, now: h.now.max(arrival) })
                    .collect();
                if fit(&left, tails.nodes.get(node).context("no such node")?) {
                    furthest = Some(j);
                }
            }
            if let Some(a) = furthest {
                for k in boarding.call.0..a {
                    pieces.stretches.insert((boarding.trip, CallIdx(k)));
                }
                for k in boarding.call.0.saturating_add(1)..a {
                    pieces.through.insert((boarding.trip, CallIdx(k)));
                }
            }
        }
        for (n, hs) in heads.nodes.iter().enumerate() {
            let ts = tails.nodes.get(n).context("no such node")?;
            if hs.is_empty() || ts.is_empty() {
                continue;
            }
            let node = self.node(n)?;
            // Walks on after a train.
            for &(w, d) in self.walks_on.get(n).context("no such node")? {
                let at = checked::later_or_max(node.time, d);
                // The latest time reached needn't move up to the walk's end:
                // every way on from there catches its train at most
                // `missed_by` before that anyway.
                let walked: Vec<Head> = hs.iter().filter(|h| at <= h.deadline).copied().collect();
                if fit(&walked, tails.nodes.get(w).context("no such node")?) {
                    let to = self.node(w)?.station;
                    for (footpath, after) in self.walks.between(node.station, to)? {
                        pieces.walks.push(Walk { footpath, start: checked::later_or_max(node.time, after) });
                    }
                }
            }
            if let Some(wait) = self.wait(rules, &heads, &tails, n)? {
                pieces.waits.push(wait);
            }
        }
        // The walks from where a connection starts to its first train, where it waits no time.
        for start in starts {
            let boarding = self.boarding(start.boarding)?;
            if boarding.station == start.from
                || !fit(&[start.head], tails.boards.get(start.boarding).context("no such boarding")?)
            {
                continue;
            }
            let at = boarding.departure;
            pieces.waits.push(Wait { station: boarding.station, from: at, to: at });
            for (footpath, after) in self.walks.between(start.from, boarding.station)? {
                pieces.walks.push(Walk { footpath, start: checked::later_or_max(start.leaves, after) });
            }
        }
        Ok(())
    }

    /// The wait at node `n` for the next train, from the node's time to the
    /// first and to the last train a connection takes from there. Staying
    /// on a train left there is no change: that train counts only for
    /// connections arriving there on another.
    fn wait(&self, rules: &Rules, heads: &Heads, tails: &Tails, n: usize) -> Result<Option<Wait>> {
        let (node, hs) = (self.node(n)?, heads.nodes.get(n).context("no such node")?);
        let last = hs.iter().map(|h| h.deadline).max().unwrap_or(Timestamp::MIN);
        let departures = self.departures_from(node.station, checked::earlier_or_min(node.time, rules.missed_by))?;
        let departures = departures
            .get(..departures.partition_point(|&b| self.boardings.get(b).is_some_and(|b| b.departure <= last)))
            .unwrap_or_default();
        let fit = |heads: &[Head], tails: &[Tail]| heads.iter().any(|h| tails.iter().any(|t| fits(rules, h, t)));
        let taken = |b: usize| -> Result<bool> {
            let boarding = self.boarding(b)?;
            let ts = tails.boards.get(b).context("no such boarding")?;
            if self.alight.get(boarding.trip)?.get(boarding.call.0) != Some(&Some(n)) {
                return Ok(fit(hs, ts));
            }
            for &(trip, call) in self.alights_of.get(n).context("no such node")? {
                if (trip, call) != (boarding.trip, boarding.call) && fit(&self.left_at(rules, heads, trip, call)?, ts) {
                    return Ok(true);
                }
            }
            Ok(false)
        };
        let mut first = None;
        for &b in departures {
            if taken(b)? {
                first = Some(b);
                break;
            }
        }
        let Some(first) = first else { return Ok(None) };
        let mut latest = first;
        for &b in departures.iter().rev() {
            if b == first || taken(b)? {
                latest = b;
                break;
            }
        }
        Ok(Some(Wait {
            station: node.station,
            from: node.time.min(self.boarding(first)?.departure),
            to: node.time.max(self.boarding(latest)?.departure),
        }))
    }

    /// The ways there by `trip`, left at `call`.
    fn left_at(&self, rules: &Rules, heads: &Heads, trip: TripIdx, call: CallIdx) -> Result<Vec<Head>> {
        let calls = &self.tt.trip(trip)?.calls;
        let left = calls.get(call.0).with_context(|| format!("trip {} has no call {}", trip.0, call.0))?;
        let Some(arrival) = left.arrival_time() else { return Ok(Vec::new()) };
        let mut ways = Vec::new();
        for &b in self.board.get(trip)?.iter().take(call.0).flatten() {
            let boarding = self.boarding(b)?;
            if call.0 >= boarding.end || !self.onward(rules, boarding.station, left.station)? {
                continue;
            }
            // Every arrival on the way comes by the deadline.
            let on_the_way = calls.iter().take(call.0.saturating_add(1)).skip(boarding.call.0.saturating_add(1));
            let latest = on_the_way.filter_map(Call::arrival_time).max().unwrap_or(arrival);
            for h in heads.boards.get(b).context("no such boarding")?.iter().filter(|h| latest <= h.deadline) {
                ways.push(Head { rides: h.rides.saturating_add(1), deadline: h.deadline, now: h.now.max(arrival) });
            }
        }
        Ok(ways)
    }

    /// Forward from `starts`: every way there within the deadlines.
    fn forward(&self, rules: &Rules, starts: &[Start]) -> Result<Heads> {
        let mut heads =
            Heads { boards: vec![Vec::new(); self.boardings.len()], nodes: vec![Vec::new(); self.nodes.len()] };
        let mut fresh = Vec::new();
        for s in starts {
            if offer(slot(&mut heads.boards, s.boarding)?, s.head, Head::beats) {
                fresh.push((s.boarding, s.head));
            }
        }
        let mut taken = 0_usize;
        while !fresh.is_empty() && taken < rules.rides {
            let mut reached = self.ride_forward(rules, &fresh, &mut heads.nodes)?;
            self.walk_forward(&mut reached, &mut heads.nodes)?;
            taken = taken.saturating_add(1);
            fresh = if taken < rules.rides {
                self.board_forward(rules, taken, &reached, &mut heads.boards)?
            } else {
                Vec::new()
            };
        }
        Ok(heads)
    }

    /// The trains boarded with `fresh` ways there, ridden on: the ways to
    /// where they are left that are new.
    fn ride_forward(
        &self,
        rules: &Rules,
        fresh: &[(usize, Head)],
        nodes: &mut [Vec<Head>],
    ) -> Result<Vec<(usize, Head)>> {
        let mut aboard: Vec<(&Boarding, Head)> =
            fresh.iter().map(|&(b, h)| Ok((self.boarding(b)?, h))).collect::<Result<_>>()?;
        aboard.sort_by_key(|(b, _)| (b.trip, b.call));
        let mut reached = Vec::new();
        for trip in aboard.chunk_by(|a, b| a.0.trip == b.0.trip) {
            let Some(&(first, _)) = trip.first() else { continue };
            let calls = &self.tt.trip(first.trip)?.calls;
            let alight = self.alight.get(first.trip)?;
            let mut on: Vec<(&Boarding, Head)> = Vec::new();
            let mut boarding = trip.iter().peekable();
            for (j, call) in calls.iter().enumerate().skip(first.call.0) {
                let arrival = call.arrival_time();
                on.retain(|(b, h)| j < b.end && arrival.is_some_and(|a| a <= h.deadline));
                if let (Some(arrival), Some(&Some(node))) = (arrival, alight.get(j)) {
                    for &(b, h) in &on {
                        if self.onward(rules, b.station, call.station)? {
                            let h = Head {
                                rides: h.rides.saturating_add(1),
                                deadline: h.deadline,
                                now: h.now.max(arrival),
                            };
                            if offer(slot(nodes, node)?, h, Head::beats) {
                                reached.push((node, h));
                            }
                        }
                    }
                }
                while let Some(&&(b, h)) = boarding.peek()
                    && b.call.0 == j
                {
                    on.push((b, h));
                    boarding.next();
                }
                if on.is_empty() && boarding.peek().is_none() {
                    break;
                }
            }
        }
        Ok(reached)
    }

    /// Adds to `reached` the new ways to where walks on from there lead.
    fn walk_forward(&self, reached: &mut Vec<(usize, Head)>, nodes: &mut [Vec<Head>]) -> Result<()> {
        let mut walked = Vec::new();
        for &(r, h) in reached.iter() {
            let time = self.node(r)?.time;
            for &(w, d) in self.walks_on.get(r).context("no such node")? {
                let at = checked::later_or_max(time, d);
                if at > h.deadline {
                    continue;
                }
                let h = Head { now: h.now.max(at), ..h };
                if offer(slot(nodes, w)?, h, Head::beats) {
                    walked.push((w, h));
                }
            }
        }
        reached.extend(walked);
        Ok(())
    }

    /// The trains caught with the `reached` ways there (each `rides` trains
    /// in): the ways to them that are new. A train leaving before the latest
    /// time reached is caught as if then.
    fn board_forward(
        &self,
        rules: &Rules,
        rides: usize,
        reached: &[(usize, Head)],
        boards: &mut [Vec<Head>],
    ) -> Result<Vec<(usize, Head)>> {
        let mut at: Vec<(StationIdx, Head)> = Vec::new();
        for &(n, h) in reached {
            let station = self.node(n)?.station;
            // Nothing leaves the destination.
            if station != self.tt.destination {
                at.push((station, h));
            }
        }
        at.sort_by_key(|&(s, h)| (s, h.now));
        let mut fresh = Vec::new();
        for here in at.chunk_by(|a, b| a.0 == b.0) {
            let (Some(&(station, first)), Some(latest)) = (here.first(), here.iter().map(|(_, h)| h.deadline).max())
            else {
                continue;
            };
            // Per head, the latest deadline of it and those before it.
            let best: Vec<Timestamp> = here
                .iter()
                .scan(Timestamp::MIN, |d, (_, h)| {
                    *d = (*d).max(h.deadline);
                    Some(*d)
                })
                .collect();
            for &b in self.departures_from(station, checked::earlier_or_min(first.now, rules.missed_by))? {
                let departure = self.boarding(b)?.departure;
                if departure > latest {
                    break;
                }
                let ready = here.partition_point(|(_, h)| h.now <= departure);
                let mut caught = Vec::new();
                if let Some(&deadline) = ready.checked_sub(1).and_then(|k| best.get(k)) {
                    caught.push(Head { rides, deadline, now: departure });
                }
                let missed = here.get(ready..).unwrap_or_default();
                caught.extend(
                    missed
                        .iter()
                        .take_while(|(_, h)| checked::earlier_or_min(h.now, rules.missed_by) <= departure)
                        .map(|&(_, h)| h),
                );
                for h in caught {
                    if departure <= h.deadline && offer(slot(boards, b)?, h, Head::beats) {
                        fresh.push((b, h));
                    }
                }
            }
        }
        Ok(fresh)
    }

    /// Backward from the destination: every way on, never catching `missed`.
    fn backward(&self, rules: &Rules, latest: Latest, missed: Option<TripIdx>) -> Result<Tails> {
        let mut tails =
            Tails { boards: vec![Vec::new(); self.boardings.len()], nodes: vec![Vec::new(); self.nodes.len()] };
        let mut fresh = Vec::new();
        for &n in self.nodes_at.get(self.tt.destination)? {
            let time = self.node(n)?.time;
            let tail = Tail { rides: 0, boards: time, latest: time };
            if offer(slot(&mut tails.nodes, n)?, tail, Tail::beats) {
                fresh.push((n, tail));
            }
        }
        let mut rides = 0_usize;
        while !fresh.is_empty() {
            self.walk_backward(latest, &mut fresh, &mut tails.nodes)?;
            if rides >= rules.rides {
                break;
            }
            rides = rides.saturating_add(1);
            let boarded = self.ride_backward(rules, latest, missed, &fresh, &mut tails.boards)?;
            fresh = self.board_backward(rules, rides, &boarded, &mut tails.nodes)?;
        }
        Ok(tails)
    }

    /// Adds to `fresh` the new ways on from where trains are left by walking
    /// to where `fresh` ways on start.
    fn walk_backward(&self, latest: Latest, fresh: &mut Vec<(usize, Tail)>, nodes: &mut [Vec<Tail>]) -> Result<()> {
        let mut walked = Vec::new();
        for &(w, t) in fresh.iter() {
            let arrival = self.node(w)?.time;
            for &(r, _) in self.walked_from.get(w).context("no such node")? {
                let time = self.node(r)?.time;
                let latest = match latest {
                    Latest::Arrival => t.latest,
                    Latest::Any => t.latest.max(arrival),
                };
                let t = Tail { rides: t.rides, boards: t.boards.min(time), latest };
                if offer(slot(nodes, r)?, t, Tail::beats) {
                    walked.push((r, t));
                }
            }
        }
        fresh.extend(walked);
        Ok(())
    }

    /// The trains leading to where `fresh` ways on start, from where they
    /// are boarded: the ways on from there that are new. The `missed` train
    /// only as a change made: as if it left `missed_by` earlier, so that a
    /// train caught at most `missed_by` before a place's time is caught by
    /// its departure.
    fn ride_backward(
        &self,
        rules: &Rules,
        latest: Latest,
        missed: Option<TripIdx>,
        fresh: &[(usize, Tail)],
        boards: &mut [Vec<Tail>],
    ) -> Result<Vec<(usize, Tail)>> {
        let mut left: Vec<(TripIdx, CallIdx, Tail)> = Vec::new();
        for &(n, t) in fresh {
            for &(trip, call) in self.alights_of.get(n).into_iter().flatten() {
                left.push((trip, call, t));
            }
        }
        left.sort_by_key(|&(trip, call, _)| (trip, call));
        let mut boarded = Vec::new();
        for trip in left.chunk_by(|a, b| a.0 == b.0) {
            let (Some(&(t, _, _)), Some(&(_, last, _))) = (trip.first(), trip.last()) else { continue };
            let calls = &self.tt.trip(t)?.calls;
            for &b in self.board.get(t)?.iter().take(last.0).flatten() {
                let boarding = self.boarding(b)?;
                let departure = if missed == Some(t) {
                    checked::earlier_or_min(boarding.departure, rules.missed_by)
                } else {
                    boarding.departure
                };
                let mut furthest = Timestamp::MIN;
                let mut k = trip.partition_point(|&(_, c, _)| c <= boarding.call);
                for (j, call) in calls.iter().enumerate().take(boarding.end).skip(boarding.call.0.saturating_add(1)) {
                    let Some(arrival) = call.arrival_time() else { break };
                    furthest = furthest.max(arrival);
                    let onward = self.onward(rules, boarding.station, call.station)?;
                    while let Some(&(_, c, tail)) = trip.get(k)
                        && c.0 == j
                    {
                        k = k.saturating_add(1);
                        if !onward {
                            continue;
                        }
                        let latest = match latest {
                            Latest::Arrival => tail.latest,
                            Latest::Any => tail.latest.max(furthest),
                        };
                        let rides = tail.rides.saturating_add(1);
                        let tail = Tail { rides, boards: tail.boards.min(departure), latest };
                        if offer(slot(boards, b)?, tail, Tail::beats) {
                            boarded.push((b, tail));
                        }
                    }
                    if k >= trip.len() {
                        break;
                    }
                }
            }
        }
        Ok(boarded)
    }

    /// The places from which the trains with `boarded` ways on (each with
    /// `rides` trains) are caught: the ways on from there that are new. A
    /// train leaving up to `missed_by` before a place's time is caught only
    /// by a connection there no later; a later one by any.
    fn board_backward(
        &self,
        rules: &Rules,
        rides: usize,
        boarded: &[(usize, Tail)],
        nodes: &mut [Vec<Tail>],
    ) -> Result<Vec<(usize, Tail)>> {
        let mut at: Vec<(StationIdx, Tail)> =
            boarded.iter().map(|&(b, t)| Ok((self.boarding(b)?.station, t))).collect::<Result<_>>()?;
        at.sort_by_key(|&(s, t)| (s, t.boards));
        let mut fresh = Vec::new();
        for here in at.chunk_by(|a, b| a.0 == b.0) {
            let (Some(&(station, _)), Some(&(_, last))) = (here.first(), here.last()) else { continue };
            // Per tail, the earliest latest arrival of it and those after it.
            let mut best: Vec<Timestamp> = here
                .iter()
                .rev()
                .scan(Timestamp::MAX, |l, (_, t)| {
                    *l = (*l).min(t.latest);
                    Some(*l)
                })
                .collect();
            best.reverse();
            for &n in self.nodes_at.get(station)? {
                let time = self.node(n)?.time;
                let catchable = checked::earlier_or_min(time, rules.missed_by);
                if catchable > last.boards {
                    break;
                }
                let on = here.partition_point(|(_, t)| t.boards < time);
                let mut ways = Vec::new();
                if let Some(&latest) = best.get(on) {
                    ways.push(Tail { rides, boards: time, latest });
                }
                let missed = here.get(..on).unwrap_or_default();
                ways.extend(missed.iter().rev().take_while(|(_, t)| t.boards >= catchable).map(|&(_, t)| t));
                for t in ways {
                    if offer(slot(nodes, n)?, t, Tail::beats) {
                        fresh.push((n, t));
                    }
                }
            }
        }
        Ok(fresh)
    }
}

#[cfg(test)]
#[path = "reach_tests.rs"]
mod tests;
