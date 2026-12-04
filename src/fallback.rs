//! What to do when a change is missed: connections from the change station
//! after the missed departure, for every change a connection on the drawn
//! network can make, so the page can find each connection's fallbacks.

use std::collections::{BTreeSet, HashMap};

use anyhow::Result;
use jiff::{SignedDuration, Timestamp};

use crate::checked;
use crate::reach::{self, Network, Spread};
use crate::timetable::{CallIdx, FootpathIdx, PerStation, StationIdx, Timetable, TripIdx};
use crate::usable::{Pieces, Usable};

/// How long after a missed train fallbacks may leave, and how they're bounded.
pub const WINDOW: SignedDuration = SignedDuration::from_hours(2);
const EXTRA: SignedDuration = SignedDuration::from_hours(1);

/// What the fallbacks of every change a connection on `network` can make
/// use: from the change station, connections leaving within `WINDOW` after
/// the missed train, once there, with any number of changes (the page
/// prefers fewer; a limit would count the plan's own trains after a rejoin
/// too, and leave out the way there), missed by up to the search's
/// `missed_by` as the list's, and at most `EXTRA` above the fastest
/// connection from there (with every change made; only if none, with missed
/// ones; never catching the missed train), and that fastest too: the page
/// bounds the fallbacks it finds by it.
pub fn drawn(net: &Network<'_>, network: &Usable, missed_by: SignedDuration) -> Result<Pieces> {
    let sources = sources(net.tt, network, missed_by)?;
    reach::from_each(net, &sources, &Spread { window: WINDOW, extra: EXTRA, rides: usize::MAX, missed_by })
}

/// Where and from when fallbacks leave, and the train missed, for every
/// change a connection on `network` can make (a train's arrival, maybe a
/// walk, then any later train there, or one missed by up to `missed_by`):
/// from a minute after the missed train, once there.
fn sources(
    tt: &Timetable,
    network: &Usable,
    missed_by: SignedDuration,
) -> Result<Vec<(StationIdx, Timestamp, TripIdx)>> {
    // The network's footpaths, each once, as the passes walk them: one or more in a row, the shortest way.
    let footpaths: BTreeSet<FootpathIdx> = network.walks.iter().map(|w| w.footpath).collect();
    let mut out: PerStation<Vec<(FootpathIdx, StationIdx, SignedDuration)>> = tt.per_station(Vec::new());
    for i in footpaths {
        let fp = tt.footpath(i)?;
        if fp.duration >= SignedDuration::ZERO {
            out.get_mut(fp.from)?.push((i, fp.to, fp.duration));
        }
    }
    // Per station where trains leave: where trains arrived, and when.
    let mut ready: HashMap<StationIdx, Vec<Arrived>> = HashMap::new();
    for run in &network.rides {
        for k in run.from.0.saturating_add(1)..=run.to.0 {
            let call = tt.call(run.trip, CallIdx(k))?;
            let Some(arrival) = call.arrival_time() else { continue };
            // Every station reachable on foot, the arrival's own at zero.
            for (to, d) in reach::shortest_walks(&out, call.station)? {
                let there = checked::later(arrival, d, "walk after a train")?;
                ready.entry(to).or_default().push((call.station, arrival, there));
            }
        }
    }
    let mut sources = BTreeSet::new();
    for run in &network.rides {
        for k in run.from.0..run.to.0 {
            let call = tt.call(run.trip, CallIdx(k))?;
            let Some(departure) = call.departure_time() else { continue };
            let after = checked::later(departure, SignedDuration::from_mins(1), "departure after a missed train")?;
            for &(station, arrival, at) in ready.get(&call.station).into_iter().flatten() {
                if checked::earlier_or_min(at, missed_by) <= departure {
                    // As the page lists a change's: from when one is ready for the next train.
                    sources.insert((station, after.max(at), run.trip));
                    // And from the arrival on (the same unless missed).
                    sources.insert((station, after.max(arrival), run.trip));
                    // After a walk, also from where the next train
                    // leaves (without a walk, the first again). All of them, also what
                    // walks first: the fastest of those bounds what is listed from there.
                    sources.insert((call.station, after.max(at), run.trip));
                }
            }
        }
    }
    Ok(sources.into_iter().collect())
}

/// Where a train arrived, when, and when one is ready there for the next train.
type Arrived = (StationIdx, Timestamp, Timestamp);

#[cfg(test)]
#[path = "fallback_tests.rs"]
mod tests;
