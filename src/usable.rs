//! What the connections within the limits use, together: every ride, wait
//! and walk once, however many connections share it. The plot draws this
//! network; the page finds the best connections over it itself, so the page
//! stays small however many connections there are (396 000 from Frankfurt
//! Süd to Hamburg in an hour).

use std::collections::{BTreeSet, HashSet};

use jiff::Timestamp;

use crate::timetable::{CallIdx, FootpathIdx, StationIdx, TripIdx};

/// A train run ridden through on some connection: calls `from..=to`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RideRun {
    pub trip: TripIdx,
    pub from: CallIdx,
    pub to: CallIdx,
}

/// Waiting at a station on some connection, merged per station.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Wait {
    pub station: StationIdx,
    pub from: Timestamp,
    pub to: Timestamp,
}

/// A walk taken on some connection, starting then.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Walk {
    pub footpath: FootpathIdx,
    pub start: Timestamp,
}

/// Everything on some connection.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Usable {
    pub rides: Vec<RideRun>,
    pub waits: Vec<Wait>,
    pub walks: Vec<Walk>,
}

impl Usable {
    /// Taken apart again, to join with more pieces: each run's stretches,
    /// ridden through between them.
    pub fn pieces(self) -> Pieces {
        let mut out = Pieces { waits: self.waits, walks: self.walks, ..Pieces::default() };
        for run in self.rides {
            out.stretches.extend((run.from.0..run.to.0).map(|k| (run.trip, CallIdx(k))));
            out.through.extend((run.from.0.saturating_add(1)..run.to.0).map(|k| (run.trip, CallIdx(k))));
        }
        out
    }
}

/// What connections use, piece by piece, before it is joined up.
#[derive(Debug, Default, Clone)]
pub struct Pieces {
    /// (trip, call k): the train ridden from call k to call k + 1.
    pub stretches: BTreeSet<(TripIdx, CallIdx)>,
    /// (trip, call k): the train ridden through call k, not left there.
    pub through: HashSet<(TripIdx, CallIdx)>,
    /// Each change's wait, from the arrival to the departure (the other way
    /// round where a change is missed by a little).
    pub waits: Vec<Wait>,
    pub walks: Vec<Walk>,
}

impl Pieces {
    pub fn extend(&mut self, other: Self) {
        self.stretches.extend(other.stretches);
        self.through.extend(other.through);
        self.waits.extend(other.waits);
        self.walks.extend(other.walks);
    }

    /// Joined up: rides as runs of a train (split where nothing rides through
    /// a stop), waits merged per station, each walk once.
    pub fn usable(mut self) -> Usable {
        let mut out = Usable::default();
        let mut run: Option<RideRun> = None;
        for (trip, k) in self.stretches {
            let to = CallIdx(k.0.saturating_add(1));
            run = match run {
                Some(r) if r.trip == trip && r.to == k && self.through.contains(&(trip, k)) => {
                    Some(RideRun { to, ..r })
                }
                r => {
                    out.rides.extend(r);
                    Some(RideRun { trip, from: k, to })
                }
            };
        }
        out.rides.extend(run);
        self.waits.sort_unstable();
        for wait in self.waits {
            let starts = wait.from;
            match out.waits.last_mut() {
                Some(w) if w.station == wait.station && starts <= w.to => w.to = w.to.max(wait.to),
                _ => out.waits.push(wait),
            }
        }
        self.walks.sort_unstable();
        self.walks.dedup();
        out.walks = self.walks;
        out
    }
}

#[cfg(test)]
#[path = "usable_tests.rs"]
mod tests;
