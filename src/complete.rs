//! Stops of trains known only from boards, from the planners, after the search.
//!
//! A board gives a train's times only at the station it belongs to, so a train
//! no planner's answer rode (FLX 1236: Frankfurt Süd → Hamburg via Berlin) has
//! calls only where boards were fetched and looks like a slow nonstop train.
//! For the trains the connections ride, a planner's copy of the whole run
//! (`plan::Planners::whole_run`; Transitous's, for one) fills in the stops in
//! between; the connections are then found again on the completed timetable.

use jiff::SignedDuration;

use crate::timetable::{Timetable, TripIdx};
use crate::usable::RideRun;

/// Trains looked up per search: two requests each where Transitous looks
/// them up, which is volunteer-run.
pub const MAX_TRAINS: usize = 20;
/// Known calls this far apart hide stops worth asking for.
const GAP: SignedDuration = SignedDuration::from_mins(20);

/// Trains of `rides` known only from boards (not `from_planner`), with
/// known calls at least `GAP` apart: the widest gaps first, at most
/// `MAX_TRAINS`.
pub fn wanted(tt: &Timetable, rides: &[RideRun]) -> Vec<TripIdx> {
    let mut trips: Vec<TripIdx> = rides.iter().map(|r| r.trip).collect();
    trips.sort_unstable();
    trips.dedup();
    let mut gapped: Vec<(SignedDuration, TripIdx)> = trips
        .into_iter()
        .filter_map(|i| {
            let trip = tt.trip(i).ok()?;
            if trip.from_planner {
                return None;
            }
            let calls = &trip.calls;
            let times: Vec<_> = calls.iter().filter_map(|c| c.arrival.or(c.departure).map(|t| t.planned)).collect();
            let gap = times.windows(2).filter_map(|w| Some(w.get(1)?.duration_since(*w.first()?))).max()?;
            (gap >= GAP).then_some((gap, i))
        })
        .collect();
    gapped.sort_unstable_by(|a, b| b.cmp(a));
    gapped.into_iter().take(MAX_TRAINS).map(|(_, i)| i).collect()
}

#[cfg(test)]
#[path = "complete_tests.rs"]
mod tests;
