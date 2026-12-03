//! What to do when a change is missed: connections from the change station
//! after the missed departure, for every change a connection on the drawn
//! network can make, so the page can find each connection's fallbacks.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

use anyhow::Result;
use jiff::{SignedDuration, Timestamp};

use crate::checked;
use crate::enumerate::{self, Chain, Limits, Network};
use crate::timetable::{CallIdx, StationIdx};
use crate::usable::Usable;

/// How long after a missed train fallbacks may leave, and how they're bounded.
pub const WINDOW: SignedDuration = SignedDuration::from_hours(2);
const EXTRA: SignedDuration = SignedDuration::from_hours(1);
const CHANGES: usize = 3;
const NODES: usize = 500_000;

/// Fallback connections per (station, earliest departure), computed once.
pub struct Fallbacks<'n> {
    net: &'n Network<'n>,
    min_transfer: SignedDuration,
    /// The candidates, and the fastest connection bounding them where they may lack it.
    cache: HashMap<(StationIdx, Timestamp), (Vec<Chain>, Option<Chain>)>,
}

impl<'n> Fallbacks<'n> {
    pub fn new(net: &'n Network<'n>, min_transfer: SignedDuration) -> Self {
        Self { net, min_transfer, cache: HashMap::new() }
    }

    /// What leaves `station` after the `missed` train, once there at `ready`,
    /// and the fastest connection from there with any number of changes,
    /// where they may lack it: it bounds them.
    fn searched(
        &mut self,
        station: StationIdx,
        missed: Timestamp,
        ready: Timestamp,
    ) -> Result<&(Vec<Chain>, Option<Chain>)> {
        let (net, min_transfer) = (self.net, self.min_transfer);
        let after = checked::later(missed, SignedDuration::from_mins(1), "departure after a missed train")?.max(ready);
        match self.cache.entry((station, after)) {
            Entry::Occupied(found) => Ok(found.into_mut()),
            Entry::Vacant(slot) => {
                let limits = Limits {
                    origin: station,
                    depart_from: after,
                    // Saturating: a window reaching past the latest time there is ends there.
                    depart_until: checked::later_or_max(after, WINDOW),
                    max_changes: CHANGES,
                    extra_time: EXTRA,
                    min_transfer,
                    // What to do once the change is missed: only what still works.
                    missed_by: SignedDuration::ZERO,
                    keep_detours: false,
                    forward_only: false,
                    max_nodes: NODES,
                };
                let found = enumerate::enumerate(net, &limits)?;
                Ok(slot.insert((found.chains, found.fastest_beyond)))
            }
        }
    }

    /// Every fallback of every change a connection on `network` can make (a
    /// train's arrival, maybe a walk, then any later train there, or one
    /// missed by up to `missed_by`), and the fastest connection bounding them
    /// where they may lack it: with their stretches the page finds the
    /// fallbacks of connections it finds itself.
    pub fn for_network(&mut self, network: &Usable, missed_by: SignedDuration) -> Result<Vec<Chain>> {
        let tt = self.net.tt;
        // Per station where trains leave: where trains arrived, and when.
        let mut ready: HashMap<StationIdx, Vec<Arrived>> = HashMap::new();
        for run in &network.rides {
            for k in run.from.0.saturating_add(1)..=run.to.0 {
                let call = tt.call(run.trip, CallIdx(k))?;
                let Some(arrival) = call.arrival_time() else { continue };
                ready.entry(call.station).or_default().push((call.station, arrival, arrival));
                for walk in &network.walks {
                    let fp = tt.footpath(walk.footpath)?;
                    if fp.from == call.station {
                        let there = checked::later(arrival, fp.duration, "walk after a train")?;
                        ready.entry(fp.to).or_default().push((call.station, arrival, there));
                    }
                }
            }
        }
        let mut changes = HashSet::new();
        for run in &network.rides {
            for k in run.from.0..run.to.0 {
                let call = tt.call(run.trip, CallIdx(k))?;
                let Some(departure) = call.departure_time() else { continue };
                for &(station, arrival, at) in ready.get(&call.station).into_iter().flatten() {
                    if checked::earlier_or_min(at, missed_by) <= departure {
                        // As the page lists a change's: from when one is ready for the next train.
                        changes.insert((station, departure, at));
                        // And from the arrival on (the same unless missed).
                        changes.insert((station, departure, arrival));
                        // After a walk, also from where the next train
                        // leaves (without a walk, the first again). All of them, also what
                        // walks first: the fastest of those bounds what is listed from there.
                        changes.insert((call.station, departure, at));
                    }
                }
            }
        }
        let mut all = Vec::new();
        for (station, departure, at) in changes {
            let (chains, fastest_beyond) = self.searched(station, departure, at)?;
            all.extend_from_slice(chains);
            all.extend(fastest_beyond.iter().cloned());
        }
        Ok(all)
    }
}

/// Where a train arrived, when, and when one is ready there for the next train.
type Arrived = (StationIdx, Timestamp, Timestamp);

#[cfg(test)]
#[path = "fallback_tests.rs"]
mod tests;
