use super::{Pieces, RideRun, Usable, Wait, Walk};
use crate::testkit::at;
use crate::timetable::{CallIdx, FootpathIdx, StationIdx, TripIdx};

/// The pieces of riding `trip` from call `board` to call `alight`.
fn ride(pieces: &mut Pieces, trip: TripIdx, board: usize, alight: usize) {
    pieces.stretches.extend((board..alight).map(|k| (trip, CallIdx(k))));
    pieces.through.extend((board.saturating_add(1)..alight).map(|k| (trip, CallIdx(k))));
}

// Origin: feature — usable rides join into runs, 366e417 (PR #144); data invented
#[test]
fn rides_join_into_runs_where_ridden_through() {
    let (ice, re) = (TripIdx(0), TripIdx(1));
    let mut pieces = Pieces::default();
    // ICE A–B–C ridden through B, and from C to D, where nobody rides through C.
    ride(&mut pieces, ice, 0, 2);
    ride(&mut pieces, ice, 0, 1);
    ride(&mut pieces, ice, 2, 3);
    ride(&mut pieces, re, 0, 1);
    let mut more = Pieces::default();
    // Joined from elsewhere: the same and RE's next stretch, ridden through call 1.
    ride(&mut more, re, 0, 2);
    pieces.extend(more);
    assert_eq!(
        pieces.usable().rides,
        [
            RideRun { trip: ice, from: CallIdx(0), to: CallIdx(2) },
            RideRun { trip: ice, from: CallIdx(2), to: CallIdx(3) },
            RideRun { trip: re, from: CallIdx(0), to: CallIdx(2) },
        ]
    );
}

// Origin: feature — waits merge per station, walks come once, 366e417 (PR #144); data invented
#[test]
fn waits_merge_per_station_and_walks_come_once() {
    let (b, c) = (StationIdx(1), StationIdx(2));
    let wait = |station, from, to| Wait { station, from: at(from), to: at(to) };
    let walk = Walk { footpath: FootpathIdx(0), start: at("08:20") };
    let pieces = Pieces {
        // A missed change runs back from the arrival; waits touching or
        // overlapping merge, others at the same station don't.
        waits: vec![
            wait(c, "09:00", "09:02"),
            wait(b, "08:40", "08:50"),
            wait(c, "09:02", "09:10"),
            wait(c, "09:05", "09:30"),
            wait(c, "09:40", "09:45"),
        ],
        walks: vec![walk, walk],
        ..Pieces::default()
    };
    assert_eq!(
        pieces.usable(),
        Usable {
            rides: Vec::new(),
            waits: vec![wait(b, "08:40", "08:50"), wait(c, "09:00", "09:30"), wait(c, "09:40", "09:45")],
            walks: vec![walk],
        }
    );
}
