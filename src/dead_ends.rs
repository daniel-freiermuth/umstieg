//! Dead ends taken out of the drawing: the parts of the network that hang
//! off a single station and hold neither the origin nor the destination.
//!
//! Taken as a graph of stations (a ride's stretch from stop to stop and a
//! footpath each join two), the network splits at its cut stations into
//! biconnected blocks. The blocks from the origin's to the destination's,
//! along the tree they form with the cut stations, hold every way between
//! the two that is at no station twice. Any other block hangs off one of
//! those through a cut station A, so every connection into it comes back
//! out through A: it is at A twice, and waiting at A from the first time to
//! the second instead leaves and arrives as it does, with fewer changes and
//! more time at A to change, inside the same box. Such a dead end never
//! adds a connection worth taking; nor does a fallback through it (out of A
//! and back), and changes inside it, which the page never offers, get none
//! (`search::drawn` finds the fallbacks of the network without its dead
//! ends). Göteborg C → Hamburg Hbf (8 Dec 2026): 103 of 475 pieces, the
//! trains out to Alingsås, Älvängen or Vänersborg and back.
//!
//! The wait at A needs the train in to be left at A and the train out to
//! be boarded there. Where one may not (a stop that is cancelled, or where
//! passengers may not alight or board, which the page's switch may respect
//! or not), the dead end behind A is kept.
//!
//! A train running out into a dead end and back through A (a bus's spur, a
//! train reversing at a stub) is ridden through: no change at A, so its run
//! stays whole.
//!
//! Not a dead end: what is left only towards the origin but entered from the
//! way on (Mölndal → Liseberg → Göteborg C, or Snälltåget 30 from Mölndal on
//! to Trollhättan and back). A planned connection never comes back to the
//! origin, but a fallback may: a train broken down, back to start again.
//! Telling a useful way back from a pointless one needs the times.

use std::collections::{HashMap, HashSet, VecDeque};

use anyhow::{Context, Result};

use crate::timetable::{CallIdx, StationIdx, Timetable};
use crate::usable::{RideRun, Usable};

/// `network` without its dead ends; unchanged where the origin and the
/// destination aren't joined in it.
pub fn pruned(tt: &Timetable, network: Usable) -> Result<Usable> {
    let graph = Graph::new(tt, &network)?;
    let Some(blocks) = Blocks::new(&graph, tt.origin, tt.destination) else { return Ok(network) };
    let mut kept = blocks.between(tt.origin, tt.destination);
    if kept.is_empty() {
        return Ok(network);
    }
    // Keep what lies behind a station a train may not be left or boarded at,
    // until no such crossing is left (a block kept may have dead ends of its
    // own): each pass keeps a block more or is the last.
    for _ in 0..=blocks.stations.len() {
        let stations = blocks.stations_of(&kept);
        let mut more = Vec::new();
        for (r, run) in network.rides.iter().enumerate() {
            let stretches = graph.rides.get(r).context("no such ride")?;
            for (k, pair) in (run.from.0..).zip(stretches.windows(2)) {
                let &[before, after] = pair else { continue };
                let at = CallIdx(k.saturating_add(1));
                let call = tt.call(run.trip, at)?;
                let ok = |s: Option<usize>| graph.stretch_kept(s, call.station, &blocks, &kept, &stations);
                let (was, is) = (ok(before), ok(after));
                let left = !call.cancelled && call.access.may_alight() && call.arrival_time().is_some();
                let boarded = !call.cancelled && call.access.may_board() && call.departure_time().is_some();
                if was && !is && !left {
                    more.extend(after.and_then(|e| blocks.edge_block.get(e).copied()).map(|b| (b, call.station)));
                } else if !was && is && !boarded {
                    more.extend(before.and_then(|e| blocks.edge_block.get(e).copied()).map(|b| (b, call.station)));
                }
            }
        }
        let before = kept.len();
        for (b, at) in more {
            kept.extend(blocks.behind(b, at));
        }
        if kept.len() == before {
            break;
        }
    }
    let stations = blocks.stations_of(&kept);
    let keep = |edge: Option<usize>, station: StationIdx| graph.stretch_kept(edge, station, &blocks, &kept, &stations);
    let mut out = Usable::default();
    for (r, run) in network.rides.iter().enumerate() {
        let stretches = graph.rides.get(r).context("no such ride")?;
        let mut kept_here = Vec::with_capacity(stretches.len());
        for (k, &s) in (run.from.0..).zip(stretches) {
            kept_here.push(keep(s, tt.call(run.trip, CallIdx(k))?.station));
        }
        // A train running out into a dead end and back (a bus's spur, a
        // train reversing at a stub) is ridden through there: no change, so
        // what lies between two kept stretches of one run stays.
        let first = kept_here.iter().position(|&k| k);
        let last = kept_here.iter().rposition(|&k| k);
        if let (Some(first), Some(last)) = (first, last) {
            kept_here.iter_mut().take(last).skip(first).for_each(|k| *k = true);
        }
        let mut from: Option<usize> = None;
        for (k, &kept) in (run.from.0..).zip(&kept_here) {
            if kept {
                from.get_or_insert(k);
            } else if let Some(f) = from.take() {
                out.rides.push(RideRun { trip: run.trip, from: CallIdx(f), to: CallIdx(k) });
            }
        }
        if let Some(f) = from {
            out.rides.push(RideRun { trip: run.trip, from: CallIdx(f), to: run.to });
        }
    }
    out.waits = network.waits.into_iter().filter(|w| graph.station_kept(w.station, &stations)).collect();
    for (walk, &edge) in network.walks.into_iter().zip(&graph.walks) {
        let fp = tt.footpath(walk.footpath)?;
        if keep(edge, fp.from) {
            out.walks.push(walk);
        }
    }
    Ok(out)
}

/// The network as a graph of stations.
struct Graph {
    /// Each edge's two stations.
    edges: Vec<(StationIdx, StationIdx)>,
    /// Per station, its neighbours and the edge to each.
    adjacent: HashMap<StationIdx, Vec<(StationIdx, usize)>>,
    /// Per ride, per stretch (call k to k + 1): its edge, none where both
    /// calls are at one station.
    rides: Vec<Vec<Option<usize>>>,
    /// Per walk, its edge, none where it ends where it starts.
    walks: Vec<Option<usize>>,
}

impl Graph {
    fn new(tt: &Timetable, network: &Usable) -> Result<Self> {
        let mut graph = Self { edges: Vec::new(), adjacent: HashMap::new(), rides: Vec::new(), walks: Vec::new() };
        for run in &network.rides {
            let mut stretches = Vec::new();
            for k in run.from.0..run.to.0 {
                let a = tt.call(run.trip, CallIdx(k))?.station;
                let b = tt.call(run.trip, CallIdx(k.saturating_add(1)))?.station;
                stretches.push(graph.join(a, b));
            }
            graph.rides.push(stretches);
        }
        for walk in &network.walks {
            let fp = tt.footpath(walk.footpath)?;
            let edge = graph.join(fp.from, fp.to);
            graph.walks.push(edge);
        }
        Ok(graph)
    }

    fn join(&mut self, a: StationIdx, b: StationIdx) -> Option<usize> {
        if a == b {
            return None;
        }
        let e = self.edges.len();
        self.edges.push((a, b));
        self.adjacent.entry(a).or_default().push((b, e));
        self.adjacent.entry(b).or_default().push((a, e));
        Some(e)
    }

    /// Whether a stretch (or walk) is kept: its edge's block, or without
    /// one, its station.
    fn stretch_kept(
        &self,
        edge: Option<usize>,
        station: StationIdx,
        blocks: &Blocks,
        kept: &HashSet<usize>,
        stations: &HashSet<StationIdx>,
    ) -> bool {
        edge.map_or_else(
            || self.station_kept(station, stations),
            |e| blocks.edge_block.get(e).is_some_and(|b| kept.contains(b)),
        )
    }

    /// Whether a station is kept: in a kept block, or in no edge at all.
    fn station_kept(&self, station: StationIdx, stations: &HashSet<StationIdx>) -> bool {
        stations.contains(&station) || !self.adjacent.contains_key(&station)
    }
}

/// The graph's biconnected blocks and how they hang together.
struct Blocks {
    /// Per edge, its block.
    edge_block: Vec<usize>,
    /// Per block, its stations.
    stations: Vec<Vec<StationIdx>>,
    /// Per station, the blocks it is in (more than one: a cut station).
    of_station: HashMap<StationIdx, Vec<usize>>,
}

/// A node of the tree of blocks and cut stations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Node {
    Block(usize),
    Station(StationIdx),
}

impl Blocks {
    /// The blocks, if `origin` and `destination` are both in the graph.
    fn new(graph: &Graph, origin: StationIdx, destination: StationIdx) -> Option<Self> {
        if !graph.adjacent.contains_key(&origin) || !graph.adjacent.contains_key(&destination) {
            return None;
        }
        let mut edge_block = vec![usize::MAX; graph.edges.len()];
        let mut stations: Vec<Vec<StationIdx>> = Vec::new();
        let mut order: HashMap<StationIdx, usize> = HashMap::new();
        let mut low: HashMap<StationIdx, usize> = HashMap::new();
        let mut roots: Vec<StationIdx> = graph.adjacent.keys().copied().collect();
        roots.sort_unstable();
        // Tarjan's, without recursion: per station on the path, the edge it
        // was reached by and how far through its neighbours it has got.
        for root in roots {
            if order.contains_key(&root) {
                continue;
            }
            let mut next = order.len();
            order.insert(root, next);
            low.insert(root, next);
            next = next.saturating_add(1);
            let mut path: Vec<(StationIdx, Option<usize>, usize)> = vec![(root, None, 0)];
            let mut edges: Vec<usize> = Vec::new();
            while let Some(&mut (u, via, ref mut i)) = path.last_mut() {
                let neighbours = graph.adjacent.get(&u).map_or(&[][..], Vec::as_slice);
                if let Some(&(v, e)) = neighbours.get(*i) {
                    *i = i.saturating_add(1);
                    if Some(e) == via {
                        continue;
                    }
                    let (ou, ov) = (order.get(&u).copied().unwrap_or_default(), order.get(&v).copied());
                    match ov {
                        None => {
                            order.insert(v, next);
                            low.insert(v, next);
                            next = next.saturating_add(1);
                            edges.push(e);
                            path.push((v, Some(e), 0));
                        }
                        Some(ov) if ov < ou => {
                            edges.push(e);
                            if let Some(l) = low.get_mut(&u) {
                                *l = (*l).min(ov);
                            }
                        }
                        Some(_) => {}
                    }
                    continue;
                }
                path.pop();
                let Some(&(p, _, _)) = path.last() else { continue };
                let lu = low.get(&u).copied().unwrap_or_default();
                if let Some(l) = low.get_mut(&p) {
                    *l = (*l).min(lu);
                }
                if lu >= order.get(&p).copied().unwrap_or_default() {
                    // `p` cuts off what lies behind `u`: one block, up to the edge `u` was reached by.
                    let b = stations.len();
                    let mut members = HashSet::new();
                    while let Some(e) = edges.pop() {
                        if let Some(slot) = edge_block.get_mut(e) {
                            *slot = b;
                        }
                        if let Some(&(x, y)) = graph.edges.get(e) {
                            members.extend(<[StationIdx; 2]>::from((x, y)));
                        }
                        if Some(e) == via {
                            break;
                        }
                    }
                    let mut members: Vec<StationIdx> = members.into_iter().collect();
                    members.sort_unstable();
                    stations.push(members);
                }
            }
        }
        let mut of_station: HashMap<StationIdx, Vec<usize>> = HashMap::new();
        for (b, members) in stations.iter().enumerate() {
            for &s in members {
                of_station.entry(s).or_default().push(b);
            }
        }
        Some(Self { edge_block, stations, of_station })
    }

    fn neighbours(&self, node: Node) -> Vec<Node> {
        match node {
            Node::Block(b) => {
                self.stations.get(b).map_or_else(Vec::new, |s| s.iter().copied().map(Node::Station).collect())
            }
            Node::Station(s) => {
                self.of_station.get(&s).map_or_else(Vec::new, |b| b.iter().copied().map(Node::Block).collect())
            }
        }
    }

    /// The blocks on the way from `a` to `b` in the tree; none if they aren't joined.
    fn between(&self, a: StationIdx, b: StationIdx) -> HashSet<usize> {
        let (from, to) = (Node::Station(a), Node::Station(b));
        // The tree from `a`: each node's way back there.
        let mut came: HashMap<Node, Node> = HashMap::new();
        let mut seen = HashSet::from([from]);
        let mut queue = VecDeque::from([from]);
        while let Some(n) = queue.pop_front() {
            for m in self.neighbours(n) {
                if seen.insert(m) {
                    came.insert(m, n);
                    queue.push_back(m);
                }
            }
        }
        let mut out = HashSet::new();
        let mut n = to;
        while let Some(&p) = came.get(&n) {
            if let Node::Block(b) = n {
                out.insert(b);
            }
            n = p;
        }
        out
    }

    /// Block `b` and every block hanging off it away from station `at`.
    fn behind(&self, b: usize, at: StationIdx) -> Vec<usize> {
        let mut seen = HashSet::from([Node::Station(at), Node::Block(b)]);
        let mut queue = VecDeque::from([Node::Block(b)]);
        let mut out = vec![b];
        while let Some(n) = queue.pop_front() {
            for m in self.neighbours(n) {
                if seen.insert(m) {
                    if let Node::Block(c) = m {
                        out.push(c);
                    }
                    queue.push_back(m);
                }
            }
        }
        out
    }

    /// The stations of the `kept` blocks.
    fn stations_of(&self, kept: &HashSet<usize>) -> HashSet<StationIdx> {
        let mut out = HashSet::new();
        for &b in kept {
            out.extend(self.stations.get(b).into_iter().flatten().copied());
        }
        out
    }
}

#[cfg(test)]
#[path = "dead_ends_tests.rs"]
mod tests;
