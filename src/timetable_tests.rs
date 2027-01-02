#![expect(clippy::arithmetic_side_effects, reason = "fixture times")]

use std::collections::{BTreeSet, HashMap, HashSet};

use jiff::{SignedDuration, Timestamp};
use proptest::prelude::*;

use super::ProductClass::{LongDistance, Regional, SBahn};
use super::{
    Access, Board, Boards, Build, Call, Footpath, Ident, PlannerTrip, ProductClass, Rough, Sighting, Station, Stations,
    Time, Trip, add_departures, board_trip, finish, footpaths, from_motis, hours, join_legs, merge, meters,
    one_board_per_stop, places, propagate_delays, run_trip, whole_seconds,
};
use crate::board::{Coverage, Event, Visit};
use crate::plan::{Itinerary, Leg, Mode, Place, PlannerId, Stop};
use crate::testkit::{Builder, at, time, tv_run, tv_stations};
use crate::timetable::StationIdx;

// ---------------------------------------------------------------- helpers

/// (station, arrival, departure) per stop.
type Stops<'a> = [(usize, &'a str, &'a str)];
/// (name, calls as (from DB, arrival, departure), actual times in order)
type DelayCase<'a> = (&'a str, &'a [(bool, &'a str, &'a str)], &'a [&'a str]);
/// (name, MOTIS class, MOTIS calls, merged)
type SameTimeCase<'a> = (&'a str, Option<ProductClass>, &'a Stops<'a>, bool);
/// (name, MOTIS class, extra stop, its time, board coverage there, kept)
type StopCase<'a> = (&'a str, Option<ProductClass>, usize, &'a str, &'a [(Timestamp, ProductClass)], bool);

fn minutes(m: i64) -> SignedDuration {
    SignedDuration::from_mins(m)
}

/// The planners' precedence in a search: EFA's copies of a train ahead of
/// Transitous's.
const PRECEDENCE: [PlannerId; 2] = [PlannerId::Efa, PlannerId::Transitous];

/// `super::build` with a search's planners' precedence.
async fn build(
    motis: &crate::motis::Motis,
    boarders: super::Boarders<'_>,
    itineraries: &[Itinerary],
    origin: &Stop,
    destination: &Stop,
    all_stops: bool,
) -> Build {
    super::build(motis, boarders, &identified(itineraries), &PRECEDENCE, origin, destination, all_stops)
        .await
        .expect("every ride is of a planner in the precedence")
}

/// DB's ident for a station: its EVA number and name.
fn db_id(eva: &str, name: Option<&str>) -> Ident {
    Ident { source: crate::db::SOURCE, id: eva.to_owned(), name: name.map(str::to_owned) }
}

/// Trafikverket's ident for a station, by signature.
fn tv_id(signature: &str) -> Ident {
    Ident { source: crate::trafikverket::SOURCE, id: signature.to_owned(), name: None }
}

/// Transitous's ident for a station, by its stop id.
fn transitous_id(id: &str) -> Ident {
    Ident { source: crate::motis::SOURCE, id: id.to_owned(), name: None }
}

/// A station known to DB under `board_name` (`None`: only MOTIS knows it).
fn station(name: &str, board_name: Option<&str>) -> Station {
    Station {
        name: name.to_owned(),
        idents: board_name.map(|b| db_id(b, Some(b))).into_iter().collect(),
        dhid_eva: None,
        position: None,
        stops: Vec::new(),
    }
}

/// Stations DB knows under their own names.
fn db_stations(names: &[&str]) -> Vec<Station> {
    names.iter().map(|&n| station(n, Some(n))).collect()
}

/// A Timetables event from a testkit time ("09:02+5"); "" is none. Shown to travellers.
fn event(s: &str) -> Option<Event> {
    let t = time(s)?;
    Some(Event {
        planned: Some(t.planned),
        changed: (t.actual != t.planned).then_some(t.actual),
        hidden: Some(false),
        ..Event::default()
    })
}

/// One DB visit; `label` is "CATEGORY NUMBER" or a bare number.
fn visit(run: &str, seq: u32, label: &str, class: Option<ProductClass>, arrival: &str, departure: &str) -> Visit {
    let (category, number) =
        label.split_once(' ').map_or_else(|| (None, label.parse().ok()), |(c, n)| (Some(c.to_owned()), n.parse().ok()));
    Visit {
        starts: false,
        trip: run.to_owned(),
        seq,
        number,
        class,
        category,
        line: None,
        arrival: event(arrival),
        departure: event(departure),
        stop: None,
    }
}

/// A DB run calling at (station, arrival, departure), in sequence.
fn run(id: &str, label: &str, class: Option<ProductClass>, stops: &[(usize, &str, &str)]) -> Vec<(usize, Visit)> {
    (1..)
        .zip(stops)
        .map(|(seq, &(station, arrival, departure))| (station, visit(id, seq, label, class, arrival, departure)))
        .collect()
}

/// Sets the stations listed after the visit (its departure's path).
fn path_after(mut visits: Vec<(usize, Visit)>, station: usize, path: &[&str]) -> Vec<(usize, Visit)> {
    for (_, v) in visits.iter_mut().filter(|(s, _)| *s == station) {
        v.departure.as_mut().expect("visit departs").planned_path = path.iter().map(|&s| s.to_owned()).collect();
    }
    visits
}

/// Boards holding `visits` at their stations, covering nothing.
fn boards(visits: impl IntoIterator<Item = (usize, Visit)>) -> Boards {
    let mut out = Boards::new();
    for (station, v) in visits {
        out.entry(StationIdx(station)).or_default().visits.push(v);
    }
    out
}

fn cover(boards: &mut Boards, station: usize, entries: &[(Timestamp, ProductClass)]) {
    boards.entry(StationIdx(station)).or_default().coverage = Coverage::of(entries);
}

fn call(station: usize, from_board: bool, arrival: &str, departure: &str) -> Call {
    Call {
        starts: None,
        station: StationIdx(station),
        arrival: time(arrival),
        departure: time(departure),
        cancelled: false,
        from_board,
        several_stops: false,
        stop: None,
        access: Access::UNKNOWN,
    }
}

/// A MOTIS train; its numbers are the label's digits.
fn motis_trip(label: &str, class: Option<ProductClass>, stops: &[(usize, &str, &str)]) -> Trip {
    let digits: String = label.chars().filter(char::is_ascii_digit).collect();
    Trip {
        label: label.to_owned(),
        numbers: digits.parse().into_iter().collect(),
        class,
        headsign: None,
        calls: stops.iter().map(|&(s, a, d)| call(s, false, a, d)).collect(),
        from_planner: true,
    }
}

/// Planners' trains by trip id, identified as their planners identify them
/// (`identify`).
fn raw(trips: Vec<(&str, Trip)>) -> HashMap<String, PlannerTrip> {
    trips.into_iter().map(|(id, trip)| (id.to_owned(), planner_trip(id, trip))).collect()
}

/// `trip` under `id`, as its planner identifies a leg of it (`identify`).
fn planner_trip(id: &str, trip: Trip) -> PlannerTrip {
    let mode = match trip.class {
        Some(LongDistance) => Mode::LongDistance,
        Some(Regional) => Mode::RegionalRail,
        Some(SBahn) => Mode::Suburban,
        None => Mode::Bus,
    };
    let mut ride = leg(mode, Some(id), vec![stop("A", "", "08:00"), stop("B", "09:00", "")], "08:00", "09:00");
    ride.display_name = Some(trip.label.clone());
    ride.trip_short_name = trip.numbers.first().map(u32::to_string);
    identify(&mut ride);
    let rank = PRECEDENCE.iter().position(|&p| Some(p) == ride.planner).expect("planner in the precedence");
    PlannerTrip { trip, rank, run: ride.run, named_number: ride.named_number }
}

/// `leg` as its planner identifies it, by its trip id: EFA's, "efa:{run}:{day}"
/// as `efa::itinerary` makes it ([`crate::efa::identify`]), Transitous's
/// otherwise ([`crate::motis::identify`]), as the Transitous client
/// identifies the answers recorded from it.
fn identify(leg: &mut Leg) {
    let efa_run = leg.trip_id.as_deref().and_then(|id| Some(id.strip_prefix("efa:")?.rsplit_once(':')?.0.to_owned()));
    match efa_run {
        Some(run) => crate::efa::identify(leg, run),
        None => crate::motis::identify(leg),
    }
}

/// `itineraries` with every leg no planner identified yet (one made here or
/// parsed from a recorded answer) identified (`identify`).
fn identified(itineraries: &[Itinerary]) -> Vec<Itinerary> {
    let mut itineraries = itineraries.to_vec();
    itineraries.iter_mut().flat_map(|i| &mut i.legs).filter(|l| l.planner.is_none()).for_each(identify);
    itineraries
}

/// (station, from DB) per call.
fn calls_of(trip: &Trip) -> Vec<(usize, bool)> {
    trip.calls.iter().map(|c| (c.station.0, c.from_board)).collect()
}

fn labels(trips: &[Trip]) -> Vec<&str> {
    trips.iter().map(|t| t.label.as_str()).collect()
}

/// (station, arrival, departure) of one call.
type CallTimes = (usize, Option<Time>, Option<Time>);

/// [`CallTimes`] per call of each trip.
fn call_times(trips: &[Trip]) -> Vec<Vec<CallTimes>> {
    trips.iter().map(|t| t.calls.iter().map(|c| (c.station.0, c.arrival, c.departure)).collect()).collect()
}

/// `p` moved `m` metres north.
fn north(p: (f64, f64), m: f64) -> (f64, f64) {
    (p.0 + m / 111_194.93, p.1)
}

fn place(name: &str, stop_id: Option<&str>, arrival: &str, departure: &str) -> Place {
    let (arrival, departure) = (time(arrival), time(departure));
    Place {
        name: name.to_owned(),
        stop_id: stop_id.map(str::to_owned),
        parent_id: None,
        tz: None,
        lat: None,
        lon: None,
        arrival: arrival.map(|t| t.actual),
        departure: departure.map(|t| t.actual),
        scheduled_arrival: arrival.map(|t| t.planned),
        scheduled_departure: departure.map(|t| t.planned),
        cancelled: false,
        pickup_type: None,
        dropoff_type: None,
    }
}

/// A stop of a ride, with a stop id.
fn stop(name: &str, arrival: &str, departure: &str) -> Place {
    place(name, Some(name), arrival, departure)
}

/// A queried end of a journey, without a position.
fn end(name: &str) -> Stop {
    Stop { id: name.to_owned(), name: name.to_owned(), position: None }
}

fn leg(mode: Mode, trip_id: Option<&str>, places: Vec<Place>, start: &str, end: &str) -> Leg {
    let mut places = places.into_iter();
    let from = places.next().expect("leg has a start");
    let mut intermediate_stops: Vec<Place> = places.collect();
    let to = intermediate_stops.pop().expect("leg has an end");
    Leg {
        trip_from: None,
        mode,
        from,
        to,
        start_time: at(start),
        end_time: at(end),
        display_name: None,
        route_short_name: None,
        route_long_name: None,
        trip_id: trip_id.map(str::to_owned),
        trip_short_name: None,
        headsign: None,
        agency_name: None,
        intermediate_stops,
        planner: None,
        run: None,
        named_number: None,
    }
}

/// A train ride from the first stop's departure to the last stop's arrival.
fn ride(trip_id: &str, places: Vec<Place>) -> Leg {
    let start = places[0].scheduled_departure.expect("ride departs");
    let end = places.last().and_then(|p| p.scheduled_arrival).expect("ride arrives");
    let mut leg = leg(Mode::RegionalRail, Some(trip_id), places, "00:00", "00:00");
    (leg.start_time, leg.end_time) = (start, end);
    leg
}

fn walk(from: Place, to: Place, start: &str, end: &str) -> Leg {
    leg(Mode::Walk, None, vec![from, to], start, end)
}

fn fixture_itinerary() -> Itinerary {
    serde_json::from_str(include_str!("../testdata/timetable/motis-itinerary.json")).expect("fixture parses")
}

/// MOTIS itineraries as `build` has them from `from_motis`, with origin and
/// destination interned first and legs joined as `build` does.
fn rough(itineraries: &[Itinerary], all_stops: bool) -> (Stations, Rough) {
    let mut stations = Stations::default();
    let origin = stations.intern(Sighting { name: "Origin", ..Sighting::default() });
    let destination = stations.intern(Sighting { name: "Destination", ..Sighting::default() });
    let itineraries = identified(itineraries);
    let mut rough =
        from_motis(&itineraries, &PRECEDENCE, &HashMap::new(), &mut stations, (origin, destination), all_stops)
            .expect("every ride is of a planner in the precedence");
    join_legs(&mut rough.trips);
    (stations, rough)
}

fn index_of(stations: &Stations, name: &str) -> StationIdx {
    StationIdx(stations.list.iter().position(|s| s.name == name).unwrap_or_else(|| panic!("no station {name}")))
}

// Origin: review — hunter's finding on `Leg::planner`: a ride of no planner, or of one not in the precedence, silently ranked after every other, so its times lost to any other copy's; data invented
#[tokio::test]
async fn a_ride_of_no_planner_in_the_precedence_fails_the_timetable() {
    let built = async |planner: Option<PlannerId>| {
        let leg = Leg { planner, ..ride("t", vec![stop("A", "", "08:00"), stop("B", "09:00", "")]) };
        let itineraries = [Itinerary { legs: vec![leg] }];
        let boarders = super::Boarders::default();
        super::build(&unused_motis(), boarders, &itineraries, &PRECEDENCE, &end("A"), &end("B"), false)
            .await
            .map(|built| built.timetable.trips.len())
            .map_err(|e| e.to_string())
    };
    assert_eq!(built(Some(PlannerId::Transitous)).await, Ok(1));
    assert_eq!(built(None).await, Err("no planner given for the ride t".to_owned()));
    let sj = "SJ not in the planners' precedence, for the ride t".to_owned();
    assert_eq!(built(Some(PlannerId::Sj)).await, Err(sj));
}

// ---------------------------------------------------------------- times

// Origin: feature — Time::new prefers planned and falls back to the other, aac781a (direct commit, no PR); data invented
#[test]
fn time_new_prefers_planned_and_falls_back_to_the_other() {
    let (p, a) = (at("08:00"), at("08:07"));
    let cases = [
        (Some(p), Some(a), Some(Time { planned: p, actual: a })),
        (Some(p), None, Some(Time { planned: p, actual: p })),
        (None, Some(a), Some(Time { planned: a, actual: a })),
        (None, None, None),
    ];
    for (planned, actual, expected) in cases {
        assert_eq!(Time::new(planned, actual), expected, "planned {planned:?}, actual {actual:?}");
    }
}

// Origin: feature — call times use live times, departure stands in for arrival, aac781a (direct commit, no PR); data invented
#[test]
fn call_times_use_actual_and_fall_back_to_departure_for_arrival() {
    // (arrival, departure) → (arrival_time, departure_time, planned)
    let cases = [
        ("09:00+3", "09:02+4", Some("09:03"), Some("09:06"), Some("09:00")),
        ("", "08:00+5", Some("08:05"), Some("08:05"), Some("08:00")),
        ("10:00-1", "", Some("09:59"), None, Some("10:00")),
        ("", "", None, None, None),
    ];
    for (arrival, departure, arrival_time, departure_time, planned) in cases {
        let c = call(0, true, arrival, departure);
        assert_eq!(c.arrival_time(), arrival_time.map(at), "arrival of ({arrival}, {departure})");
        assert_eq!(c.departure_time(), departure_time.map(at), "departure of ({arrival}, {departure})");
        assert_eq!(c.planned(), planned.map(at), "planned of ({arrival}, {departure})");
    }
}

// Origin: feature — ignoring delays keeps cancellations, aac781a (direct commit, no PR); data invented
#[test]
fn ignore_delays_restores_planned_times_but_keeps_cancellations() {
    let mut b = Builder::new();
    let ice = b.trip("ICE 1", &[("A", "", "08:00+5"), ("B", "09:00+7", "09:02-1"), ("C", "10:00+4", "")]);
    b.cancel(ice, "B");
    let mut tt = b.build("A", "C");
    tt.ignore_delays();
    let calls = &tt.trips[ice.0].calls;
    assert_eq!(calls.len(), 3);
    for c in calls {
        for t in [c.arrival, c.departure].into_iter().flatten() {
            assert_eq!(t.actual, t.planned);
        }
    }
    assert_eq!(calls.iter().map(|c| c.cancelled).collect::<Vec<_>>(), [false, true, false]);
    assert_eq!(calls[1].departure_time(), Some(at("09:02")));
}

// Origin: feature — whole_seconds rounding and clamping, aac781a (direct commit, no PR); data invented
#[test]
fn whole_seconds_rounds_half_away_and_clamps() {
    let cases = [
        (1.4, 1),
        (1.5, 2),
        (-1.5, -2),
        (299.6, 300),
        (1e20, 1_000_000_000_000),
        (f64::INFINITY, 1_000_000_000_000),
        (f64::NEG_INFINITY, -1_000_000_000_000),
        (f64::NAN, 0),
    ];
    for (input, expected) in cases {
        assert_eq!(whole_seconds(input), expected, "{input}");
    }
}

// Origin: feature — great-circle distances against known values, aac781a (direct commit, no PR); data invented
#[test]
fn meters_matches_known_great_circle_distances() {
    // (a, b, metres, tolerance)
    let cases = [
        ((50.0, 8.0), (51.0, 8.0), 111_195.0, 1.0),   // a degree of latitude
        ((0.0, 10.0), (0.0, 11.0), 111_195.0, 1.0),   // a degree of longitude at the equator
        ((60.0, 10.0), (60.0, 11.0), 55_597.0, 50.0), // half that at 60°
        ((48.8566, 2.3522), (51.5074, -0.1278), 343_560.0, 1000.0), // Paris – London
        ((49.4794, 8.4689), (49.4794, 8.4689), 0.0, 1e-6),
    ];
    for (a, b, expected, tolerance) in cases {
        for (x, y) in [(a, b), (b, a)] {
            let d = meters(x, y);
            assert!((d - expected).abs() <= tolerance, "{x:?} → {y:?}: {d} m, expected {expected}");
        }
    }
}

// ---------------------------------------------------------------- delays

// Origin: feature — delays carried forward over stops without live data, aac781a (direct commit, no PR); data invented
#[test]
fn propagate_delays_carries_the_last_known_delay_forward() {
    let cases: [DelayCase<'_>; 7] = [
        (
            "DB delay carried over MOTIS stops without live data",
            &[(true, "", "08:00+5"), (false, "09:00", "09:02"), (true, "10:00+2", "")],
            &["08:05", "09:05", "09:07", "10:02"],
        ),
        (
            "MOTIS live data replaces the carried delay",
            &[(true, "", "08:00+5"), (false, "09:00+1", "09:02"), (false, "10:00", "")],
            &["08:05", "09:01", "09:03", "10:01"],
        ),
        (
            "an early train is not assumed early further on",
            &[(true, "", "08:00-3"), (false, "09:00", "")],
            &["07:57", "09:00"],
        ),
        (
            "a delay shrinks by at most a quarter of each stretch, DB's own times included",
            &[(true, "", "08:00+30"), (true, "08:20", "08:22"), (true, "09:00", "")],
            // 20 minutes take at least 15; 38 at least 29 (whole minutes made up).
            &["08:30", "08:45", "08:45", "09:14"],
        ),
        (
            "no forecast abroad: IC 5762 leaves Padborg 34 late, 'on time' in Kolding",
            &[(true, "", "16:10+34"), (true, "17:05", "")],
            &["16:44", "17:26"],
        ),
        (
            "a dwell time may shrink to nothing: the delay is made up there",
            &[(true, "", "08:00+5"), (true, "08:30+5", "08:40"), (true, "09:00", "")],
            &["08:05", "08:35", "08:40", "09:00"],
        ),
        ("no live data anywhere: planned", &[(false, "", "08:00"), (false, "09:00", "")], &["08:00", "09:00"]),
    ];
    for (name, stops, expected) in cases {
        let mut calls: Vec<Call> = stops.iter().map(|&(db, a, d)| call(0, db, a, d)).collect();
        let planned: Vec<_> =
            calls.iter().flat_map(|c| [c.arrival, c.departure]).flatten().map(|t| t.planned).collect();
        propagate_delays(&mut calls);
        let times: Vec<_> = calls.iter().flat_map(|c| [c.arrival, c.departure]).flatten().collect();
        let expected: Vec<_> = expected.iter().map(|&t| at(t)).collect();
        assert_eq!(times.iter().map(|t| t.actual).collect::<Vec<_>>(), expected, "{name}");
        assert_eq!(times.iter().map(|t| t.planned).collect::<Vec<_>>(), planned, "{name}: planned untouched");
    }
}

// Origin: bug — panic paths removed, absurd delays must not panic, e51b80d (direct commit, no PR); data invented
#[test]
fn absurd_delays_make_later_stops_unreachable_instead_of_panicking() {
    let (min, max) = (Timestamp::MIN, Timestamp::MAX);
    let mut calls = vec![
        Call {
            starts: None,
            station: StationIdx(0),
            arrival: None,
            departure: Some(Time { planned: min, actual: max }),
            cancelled: false,
            from_board: true,
            several_stops: false,
            stop: None,
            access: Access::UNKNOWN,
        },
        call(1, false, "09:00", ""),
    ];
    propagate_delays(&mut calls);
    assert_eq!(calls[1].arrival.map(|t| t.actual), Some(max));
}

// Origin: bug — panic paths removed, board hours at the ends of time stay in range, e51b80d (direct commit, no PR); data invented
#[test]
fn board_hours_near_the_ends_of_time_stay_in_range() {
    // First the plain case: it fails fast where the open-ended ones below would loop for ages.
    assert_eq!(hours(at("08:10"), at("08:50")), [at("07:00"), at("08:00"), at("09:00")]);
    let (min, max) = (Timestamp::MIN, Timestamp::MAX);
    let none: Vec<Timestamp> = Vec::new();
    assert_eq!(hours(min, min), none, "no hour before the earliest time");
    // At the latest time there is, the hours up to it, none past it.
    let last: Timestamp = "9999-12-30T22:00:00Z".parse().unwrap();
    assert_eq!(hours(max - SignedDuration::from_mins(10), max), [last - SignedDuration::from_hours(1), last]);
    let far = hours(at("08:10"), max);
    assert_eq!((far.len(), far.first()), (10, Some(&at("07:00"))), "capped, the end saturates");
}

/// (from DB, arrival?, departure?, minutes since previous stop, dwell, arrival delay, departure delay)
type Stop7 = (bool, bool, bool, i64, i64, Option<i64>, Option<i64>);

proptest! {
    /// Live times (DB's, or MOTIS's with a delay) keep their value unless an
    /// earlier time is later; other times get the last live delay if positive;
    /// the result never goes back in time and planned times stay.
    // Origin: feature — property test: propagate_delays keeps live times, never goes back in time, against the stated rules, aac781a
    #[test]
    fn propagate_delays_rules(stops in prop::collection::vec(
        (any::<bool>(), any::<bool>(), any::<bool>(), 0..30i64, 0..5i64,
         prop::option::of(-5..40i64), prop::option::of(-5..40i64)),
        1..12,
    )) {
        let stops: Vec<Stop7> = stops;
        let mut t = at("08:00");
        let mut calls = Vec::new();
        for (from_board, has_arrival, has_departure, gap, dwell, arrival_delay, departure_delay) in stops {
            t += minutes(gap);
            let arrival = has_arrival.then(|| Time { planned: t, actual: t + minutes(arrival_delay.unwrap_or(0)) });
            t += minutes(dwell);
            let departure =
                has_departure.then(|| Time { planned: t, actual: t + minutes(departure_delay.unwrap_or(0)) });
            calls.push(Call {
                starts: None,
                station: StationIdx(0),
                arrival,
                departure,
                cancelled: false,
                from_board,
                several_stops: false,
                stop: None,
                access: Access::UNKNOWN,
            });
        }
        let before: Vec<(bool, Time)> = calls
            .iter()
            .flat_map(|c| [c.arrival, c.departure].into_iter().flatten().map(move |t| (c.from_board, t)))
            .collect();
        propagate_delays(&mut calls);
        prop_assert_eq!(before.len(), calls.iter().flat_map(|c| [c.arrival, c.departure]).flatten().count());
        // The model: per call, its first time is at least the last time at the
        // call before plus the stretch's planned time less a quarter (whole
        // minutes); no time is earlier than the one before.
        let mut delay = SignedDuration::ZERO;
        let mut previous: Option<Time> = None;
        let mut left: Option<Time> = None;
        let mut k = 0;
        for c in &calls {
            let mut first = true;
            for new in [c.arrival, c.departure].into_iter().flatten() {
                let (from_board, old) = before[k];
                k += 1;
                prop_assert_eq!(new.planned, old.planned);
                let live = from_board || old.actual != old.planned;
                let mut expected = if live { old.actual } else { old.planned + delay.max(SignedDuration::ZERO) };
                if let Some(l) = left.filter(|_| first) {
                    let planned = old.planned - l.planned;
                    let fastest = planned - minutes(planned.as_mins().div_euclid(4));
                    expected = expected.max(l.actual + fastest);
                }
                if let Some(p) = previous {
                    expected = expected.max(p.actual);
                }
                prop_assert_eq!(new.actual, expected);
                delay = new.delay();
                previous = Some(new);
                first = false;
            }
            left = previous;
        }
    }
}

// Origin: bug — stops with a single time broke bounds, aac781a (direct commit, no PR); data invented
#[test]
fn finish_drops_single_calls_and_orders_calls_by_planned_time() {
    let merged = Trip {
        label: "ICE 378".to_owned(),
        numbers: vec![378],
        class: Some(LongDistance),
        headsign: None,
        // DB calls first, MOTIS calls appended by the merge.
        calls: vec![
            call(1, true, "07:15+10", "07:17+10"),
            call(2, true, "08:21+10", ""),
            call(0, false, "", "06:39"),
            call(3, false, "07:40", "07:41"),
        ],
        from_planner: true,
    };
    let lonely = motis_trip("Bus 1", None, &[(5, "", "08:00")]);
    let trips = finish(vec![lonely, merged]);
    assert_eq!(labels(&trips), ["ICE 378"]);
    let calls = &trips[0].calls;
    assert_eq!(calls.iter().map(|c| c.station.0).collect::<Vec<_>>(), [0, 1, 3, 2]);
    // Hanau, from MOTIS, now lies between the delayed DB stops.
    assert_eq!(calls[2].arrival_time(), Some(at("07:50")));
}

// ---------------------------------------------------------------- stations

// Origin: feature — stations unify by folded name, aac781a (direct commit, no PR); data invented
#[test]
fn stations_unify_by_folded_name() {
    let cases = [
        ("København H", "Koebenhavn H", true),
        ("Frankfurt (Main) Hbf", "frankfurt main  hbf", true),
        ("Hamburg Hbf", "Hamburg-Altona", false),
    ];
    for (first, second, same) in cases {
        let mut stations = Stations::default();
        let a = stations.intern(Sighting { name: first, ..Sighting::default() });
        let b = stations.intern(Sighting { name: second, ..Sighting::default() });
        assert_eq!(a == b, same, "{first} / {second}");
        assert_eq!(stations.list[a.0].name, first, "the first name stays");
    }
}

// Origin: bug — coach stop near Malmö C named the station ('Malmö central train station FlixBus stop'), seen in a search, 1dbb6e3 (direct commit, no PR); data real
#[test]
fn a_station_named_after_a_bus_stop_takes_the_first_train_stops_name() {
    let mut stations = Stations::default();
    let malmo = (55.609, 13.000);
    let flixbus = Sighting {
        name: "Malmö central train station FlixBus stop",
        position: Some(malmo),
        bus: true,
        ..Sighting::default()
    };
    let idx = stations.intern(flixbus);
    // Another bus names nothing; the train stop does, once.
    let bus = Sighting {
        name: "Malmö C Norra Vallgatan",
        position: Some(north(malmo, 100.0)),
        bus: true,
        ..Sighting::default()
    };
    assert_eq!(stations.intern(bus), idx);
    assert_eq!(stations.list[idx.0].name, "Malmö central train station FlixBus stop");
    let train = Sighting { name: "Malmö Centralstation", position: Some(north(malmo, 50.0)), ..Sighting::default() };
    assert_eq!(stations.intern(train), idx);
    let other = Sighting { name: "Malmö Central", position: Some(malmo), ..Sighting::default() };
    assert_eq!(stations.intern(other), idx);
    assert_eq!(stations.list[idx.0].name, "Malmö Centralstation");
    assert_eq!(stations.list.len(), 1);
}

// Origin: bug — coach stop near Malmö C named the station, seen in a search, 1dbb6e3 (direct commit, no PR); data real
#[test]
fn a_coach_stop_names_a_station_only_until_a_train_stops_there() {
    let malmo = (55.609, 13.000);
    let located = |name: &str, position: (f64, f64), arrival: &str, departure: &str| {
        let mut p = stop(name, arrival, departure);
        (p.lat, p.lon) = (Some(position.0), Some(position.1));
        p
    };
    let mut coach = ride(
        "flix",
        vec![
            located("Göteborg Nils Ericson", GOTEBORG, "", "07:00"),
            located("Malmö FlixBus stop", malmo, "10:05", ""),
        ],
    );
    coach.mode = Mode::Coach;
    let train = ride(
        "oresund",
        vec![
            located("Malmö Centralstation", north(malmo, 50.0), "", "10:27"),
            located("Karlshamn", KARLSHAMN, "12:21", ""),
        ],
    );
    let (stations, _) = rough(&[Itinerary { legs: vec![coach] }, Itinerary { legs: vec![train] }], false);
    let names: Vec<&str> = stations.list.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["Origin", "Destination", "Malmö Centralstation", "Karlshamn", "Göteborg Nils Ericson"]);
}

// Origin: bug — Heidelberg Hbf's coach stop out front (290 m / 311 m from two platforms) stayed a station of its own, seen in a search, 24552e5 (PR #126); data real
#[test]
fn a_coach_stop_near_a_stations_platforms_joins_it_whichever_answer_names_it_first() {
    // Heidelberg Hbf: the coach stop out front 311 m from one platform, 290 m
    // from another; the answer with the coach comes first.
    let hbf = (49.403_57, 8.675_442);
    let located = |name: &str, position: (f64, f64), arrival: &str, departure: &str| {
        let mut p = stop(name, arrival, departure);
        (p.lat, p.lon) = (Some(position.0), Some(position.1));
        p
    };
    let mut coach = ride(
        "flix",
        vec![
            located("Heidelberg central train station", north(hbf, 440.0), "", "07:00"),
            located("Freiburg ZOB", (47.997, 7.841), "09:30", ""),
        ],
    );
    coach.mode = Mode::Coach;
    let platform = |trip: &str, position: (f64, f64)| {
        ride(
            trip,
            vec![
                located("Heidelberg, Hauptbahnhof", position, "", "08:00"),
                located("Bruchsal", (49.124, 8.590), "08:20", ""),
            ],
        )
    };
    let itineraries = [
        Itinerary { legs: vec![coach] },
        Itinerary { legs: vec![platform("re", hbf)] },
        Itinerary { legs: vec![platform("s3", north(hbf, 150.0))] },
    ];
    let (stations, _) = rough(&itineraries, false);
    let names: Vec<&str> = stations.list.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["Origin", "Destination", "Heidelberg, Hauptbahnhof", "Bruchsal", "Freiburg ZOB"]);
}

// Origin: bug — a far stop joining by name/EVA must not widen the station (follows the Heidelberg Hbf coach-stop fix), 24552e5 (PR #126); data invented
#[test]
fn a_stop_joining_far_from_the_station_does_not_widen_it() {
    // A bus stop named like the station 1 km away (or a feed placing it
    // there), with or without the EVA number `build` looks up by its name.
    let hbf = (49.479_4, 8.469_6);
    for eva in [None, Some("8000244")] {
        let mut stations = Stations::default();
        let station = stations.intern(Sighting {
            name: "Mannheim Hbf",
            idents: &[db_id("8000244", None)],
            position: Some(hbf),
            ..Sighting::default()
        });
        let named = stations.intern(Sighting {
            name: "Mannheim Hbf",
            idents: &eva.map(|e| db_id(e, None)).into_iter().collect::<Vec<_>>(),
            position: Some(north(hbf, 1000.0)),
            bus: true,
            ..Sighting::default()
        });
        assert_eq!(named, station, "{eva:?}: the name still makes it the station");
        let near_it = stations.intern(Sighting {
            name: "Tram X",
            position: Some(north(hbf, 1250.0)),
            bus: true,
            ..Sighting::default()
        });
        assert_ne!(near_it, station, "{eva:?}");
    }
}

// Origin: bug — IC 2069 from Karlsruhe arrived at "Hauptbahnhof" (a local feed's name for Stuttgart Hbf), seen in a search, 5b81e0c (direct commit, no PR); data real
#[test]
fn stations_named_without_their_place_go_by_dbs_name() {
    let mut stations = Stations::default();
    let ids: Vec<Ident> = [
        ("8000001", "Freiburg(Breisgau) Hbf"),
        ("8000096", "Stuttgart Hbf"),
        ("8000244", "Mannheim Hbf"),
        ("8000013", "Augsburg Hbf"),
    ]
    .map(|(eva, name)| db_id(eva, Some(name)))
    .into();
    let db = |name: &'static str, k: usize| Sighting { name, idents: &ids[k..=k], ..Sighting::default() };
    let origin = stations.intern(db("Hauptbahnhof", 0));
    let stuttgart = stations.intern(db("Hauptbahnhof", 1));
    let mannheim = stations.intern(db("Mannheim, Hauptbahnhof", 2));
    // A name from a source whose board it doesn't take: not one to give.
    let other = [Ident { source: "Other", id: "1".to_owned(), name: Some("Lörrach Hbf".to_owned()) }];
    let unknown = stations.intern(Sighting { name: "Bahnhof", idents: &other, ..Sighting::default() });
    let destination = stations.intern(db("Hbf", 3));
    stations.name_by(|s| s.id(crate::db::SOURCE).map(|_| (crate::db::SOURCE, false)), (origin, destination));
    let names: Vec<&str> =
        [origin, stuttgart, mannheim, unknown, destination].iter().map(|&i| stations.list[i.0].name.as_str()).collect();
    assert_eq!(names, ["Hauptbahnhof", "Stuttgart Hbf", "Mannheim, Hauptbahnhof", "Bahnhof", "Hbf"]);
    assert_eq!(stations.intern(Sighting { name: "Stuttgart Hbf", ..Sighting::default() }), stuttgart);
}

// Origin: bug — Landskrona St. (Rejseplanen, 2 km off) and Lund C / Lund Centralstation were two stations, seen in a search, 1dbb6e3 (direct commit, no PR); data real. Trafikverket identifies the stations now (`trafikverket::station`: by position, else name); here they come identified as it does.
#[test]
fn train_stations_go_by_trafikverkets_names_but_not_the_ends() {
    let tv = |sig: &str, name: &str| Ident {
        source: crate::trafikverket::SOURCE,
        id: sig.to_owned(),
        name: Some(name.to_owned()),
    };
    let (malmo, karlshamn) = ((55.609, 13.000), KARLSHAMN);
    let mut stations = Stations::default();
    let ids = [tv("Mc", "Malmö C"), tv("Kh", "Karlshamn"), tv("Lu", "Lund C"), tv("Lkö", "Landskrona")];
    let origin = stations.intern(Sighting {
        name: "Malmö Centralstation",
        idents: &ids[0..1],
        position: Some(malmo),
        ..Sighting::default()
    });
    let destination = stations.intern(Sighting {
        name: "Karlshamn St.",
        idents: &ids[1..2],
        position: Some(karlshamn),
        ..Sighting::default()
    });
    // By signature; by name though placed 2 km off (Rejseplanen's).
    let lund_idx = stations.intern(Sighting { name: "Lund Centralstation", idents: &ids[2..3], ..Sighting::default() });
    let landskrona_idx = stations.intern(Sighting {
        name: "Landskrona St.",
        idents: &ids[3..4],
        position: Some((55.867, 12.831)),
        ..Sighting::default()
    });
    let near_lund =
        stations.intern(Sighting { name: "Lund Gunnesbo", position: Some((55.72, 13.16)), ..Sighting::default() });
    let tv_name = |s: &Station| s.id(crate::trafikverket::SOURCE).map(|_| (crate::trafikverket::SOURCE, true));
    stations.name_by(tv_name, (origin, destination));
    let names: Vec<&str> = [origin, destination, lund_idx, landskrona_idx, near_lund]
        .iter()
        .map(|&i| stations.list[i.0].name.as_str())
        .collect();
    assert_eq!(names, ["Malmö Centralstation", "Karlshamn St.", "Lund C", "Landskrona", "Lund Gunnesbo"]);
    // The new name finds the station too.
    assert_eq!(stations.intern(Sighting { name: "Landskrona", ..Sighting::default() }), landskrona_idx);
    // Another source's names replace only those that don't say where the station is.
    let mut other = Stations::default();
    let lund = other.intern(Sighting { name: "Lund Centralstation", idents: &ids[2..3], ..Sighting::default() });
    other.name_by(
        |s| s.id(crate::trafikverket::SOURCE).map(|_| (crate::trafikverket::SOURCE, false)),
        (StationIdx(9), StationIdx(9)),
    );
    assert_eq!(other.list[lund.0].name, "Lund Centralstation", "Lund C says Lund too");
}

// Origin: feature — stations unify by EVA number across names, aac781a (direct commit, no PR); data invented
#[test]
fn stations_unify_by_eva_across_names() {
    let mut stations = Stations::default();
    let motis = stations.intern(Sighting {
        name: "Frankfurt (Main) Flughafen Fernbahnhof",
        idents: &[db_id("8070003", None)],
        ..Sighting::default()
    });
    let db = stations.intern(Sighting {
        name: "Frankfurt(M) Flughafen Fernbf",
        idents: &[db_id("8070003", Some("Frankfurt(M) Flughafen Fernbf"))],
        ..Sighting::default()
    });
    // DB's name is now known too, even without an EVA number.
    let again = stations.intern(Sighting { name: "Frankfurt(M) Flughafen Fernbf", ..Sighting::default() });
    assert_eq!((db, again), (motis, motis));
    assert_eq!(stations.list.len(), 1);
    // The first sighting's ident stays: one per source.
    assert_eq!(stations.list[0].idents, [db_id("8070003", None)]);
}

// Origin: review — hunter on the routes' German names: DB's "Husum" joined Copenhagen's "Husum St." by name; Husum St.'s number invented, its position rough
#[test]
fn stations_alike_by_name_are_apart_if_one_is_german_and_one_abroad() {
    let husum = [db_id("8000181", Some("Husum"))];
    let german = Sighting { name: "Husum", idents: &husum, ..Sighting::default() };
    let copenhagens = Sighting { name: "Husum St.", position: Some((55.71, 12.48)), ..Sighting::default() };
    // Within the box around Germany a position tells nothing: Flensburg St.
    let near = Sighting { name: "Husum St.", position: Some((54.77, 9.44)), ..Sighting::default() };
    for (first, second, same) in [
        (german, copenhagens, false),
        (copenhagens, german, false),
        (german, near, true),
        (near, german, true),
        (copenhagens, copenhagens, true),
    ] {
        let mut stations = Stations::default();
        let case = format!("{} {:?} / {} {:?}", first.name, first.position, second.name, second.position);
        let (a, b) = (stations.intern(first), stations.intern(second));
        assert_eq!(a == b, same, "{case}");
        // Each seen again, whichever of them the name was last.
        assert_eq!((stations.intern(first), stations.intern(second)), (a, b), "{case}");
    }
}

// Origin: review — hunter on the fix above: without DB's keys no stop has DB's number, and Transitous's "Husum" was still Copenhagen's "Husum St."; Husum St.'s number invented, the positions rough
#[test]
fn a_planners_german_station_is_apart_from_the_one_alike_abroad_without_dbs_number() {
    let german = Sighting {
        name: "Husum",
        position: Some((54.47, 9.06)),
        motis_id: Some("de-DELFI_de:01054:44660"),
        ..Sighting::default()
    };
    let copenhagens = Sighting {
        name: "Husum St.",
        position: Some((55.71, 12.48)),
        motis_id: Some("dk-rejseplanen_000008600999"),
        ..Sighting::default()
    };
    // A bus stop's id tells too, though it isn't kept for asking about trains.
    let bus = Sighting { bus: true, ..german };
    for (first, second) in [(german, copenhagens), (copenhagens, german), (bus, copenhagens), (copenhagens, bus)] {
        let case = format!("{} (bus: {}), {} (bus: {})", first.name, first.bus, second.name, second.bus);
        let mut stations = Stations::default();
        let a = stations.intern(first);
        // As `add_stops` goes on with a finished timetable's stations.
        let mut stations = Stations::from_list(stations.list);
        let b = stations.intern(second);
        assert_ne!(a, b, "{case}");
        // Each seen again, whichever of them the name was last.
        assert_eq!((stations.intern(first), stations.intern(second)), (a, b), "{case}");
        for (idx, seen) in [(a, first), (b, second)] {
            let kept = stations.list[idx.0].id(crate::motis::SOURCE);
            assert_eq!(kept, seen.motis_id.filter(|_| !seen.bus), "{case}");
        }
    }
    // Flensburg St., by Rejseplanen's feed in the box around Germany, is
    // still DELFI's Flensburg.
    let flensburg = Sighting {
        name: "Flensburg",
        position: Some((54.774, 9.437)),
        motis_id: Some("de-DELFI_de:01001:27253"),
        ..Sighting::default()
    };
    let rejseplanens = Sighting {
        name: "Flensburg St.",
        position: Some((54.77, 9.44)),
        motis_id: Some("dk-rejseplanen_000008600313"),
        ..Sighting::default()
    };
    for (first, second) in [(flensburg, rejseplanens), (rejseplanens, flensburg)] {
        let mut stations = Stations::default();
        assert_eq!(stations.intern(first), stations.intern(second), "{} first", first.name);
    }
}

// Origin: review — as above: a search from Copenhagen's Husum St. boarded the RE6 to Westerland at Husum, and then still a bus there, whose stops' ids were dropped; the times and Husum St.'s number invented, the positions rough
#[tokio::test]
async fn without_db_a_search_from_copenhagens_husum_boards_nothing_at_the_german_one() {
    let husum = Place {
        lat: Some(54.47),
        lon: Some(9.06),
        ..place("Husum", Some("de-DELFI_de:01054:44660"), "13:50", "13:52")
    };
    let re6 = ride("re6", vec![stop("Hamburg-Altona", "", "12:00"), husum, stop("Westerland (Sylt)", "14:52", "")]);
    let origin = Stop {
        id: "dk-rejseplanen_000008600999".to_owned(),
        name: "Husum St.".to_owned(),
        position: Some((55.71, 12.48)),
    };
    let rp = crate::rejseplanen::Rejseplanen::new(&rejseplanen_at_kolding(&[]).await, "t").unwrap();
    let motis = crate::motis::Motis::new(&transitous_at_kolding().await, "t").unwrap();
    // The train, its replacement bus, and a train of no known class.
    for mode in [Mode::RegionalRail, Mode::Bus, Mode::Rail] {
        let itineraries = [Itinerary { legs: vec![Leg { mode, ..re6.clone() }] }];
        let boarders = super::Boarders::default().then(Some(&rp));
        let tt = build(&motis, boarders, &itineraries, &origin, &end("Westerland (Sylt)"), false).await.timetable;
        let [trip] = tt.trips.as_slice() else { panic!("{mode:?}: one trip: {:?}", tt.trips) };
        let called: Vec<&str> = trip.calls.iter().map(|c| tt.stations[c.station.0].name.as_str()).collect();
        assert_eq!(called, ["Hamburg-Altona", "Husum", "Westerland (Sylt)"], "{mode:?}");
        assert!(trip.calls.iter().all(|c| c.station != tt.origin), "{mode:?}");
        // Departures are asked for at a train's stop only, not at a bus's.
        let asked_at = tt.stations[trip.calls[1].station.0].id(crate::motis::SOURCE);
        assert_eq!(asked_at.is_some(), mode == Mode::RegionalRail, "{mode:?}: {asked_at:?}");
    }
}

// Origin: feature — stations unify by proximity unless their EVA numbers differ, aac781a (direct commit, no PR); data invented
#[test]
fn stations_unify_by_proximity_unless_both_have_different_evas() {
    let altona = (53.551_853, 9.934_554);
    // (first eva, second eva, distance in metres, same station)
    let cases = [
        (None, None, 78.0, true),
        (None, None, 299.0, true),
        (None, None, 301.0, false),
        (Some("8002553"), None, 200.0, true),
        (None, Some("8002553"), 200.0, true),
        (Some("8002553"), Some("8002553"), 200.0, true),
        (Some("8002553"), Some("8098553"), 50.0, false),
    ];
    for (eva_a, eva_b, distance, same) in cases {
        let mut stations = Stations::default();
        let ids = |eva: Option<&str>| eva.map(|e| db_id(e, None)).into_iter().collect::<Vec<_>>();
        let (ids_a, ids_b) = (ids(eva_a), ids(eva_b));
        let a =
            stations.intern(Sighting { name: "Altona", idents: &ids_a, position: Some(altona), ..Sighting::default() });
        let b = stations.intern(Sighting {
            name: "Hamburg-Altona",
            idents: &ids_b,
            position: Some(north(altona, distance)),
            ..Sighting::default()
        });
        assert_eq!(a == b, same, "{eva_a:?} / {eva_b:?} at {distance} m");
    }
    // Without a position on both sides there is nothing to compare.
    let mut stations = Stations::default();
    let a = stations.intern(Sighting { name: "Altona", position: Some(altona), ..Sighting::default() });
    let b = stations.intern(Sighting { name: "Hamburg-Altona", ..Sighting::default() });
    assert_ne!(a, b);
}

// Origin: bug — Heidelberg Hbf's coach stop out front (290 m / 311 m from two platforms) stayed a station of its own, seen in a search, 24552e5 (PR #126); data real
#[test]
fn a_stop_near_any_platform_of_a_station_is_that_station() {
    // Heidelberg Hbf's platforms lie up to 150 m apart, the coach stop out
    // front 290 m from one of them and 311 m from another.
    let platform = (49.403_57, 8.675_442);
    for (first, second) in [(north(platform, 0.0), north(platform, 150.0)), (north(platform, 150.0), platform)] {
        let mut stations = Stations::default();
        let hbf = stations.intern(Sighting {
            name: "Heidelberg, Hauptbahnhof",
            position: Some(first),
            ..Sighting::default()
        });
        stations.intern(Sighting { name: "Heidelberg, Hauptbahnhof", position: Some(second), ..Sighting::default() });
        let coach = stations.intern(Sighting {
            name: "Heidelberg central train station",
            position: Some(north(platform, 440.0)),
            bus: true,
            ..Sighting::default()
        });
        assert_eq!(coach, hbf, "platforms at {first:?} and {second:?}");
        assert_eq!(stations.list[hbf.0].name, "Heidelberg, Hauptbahnhof");
    }
}

// Origin: bug — a stop joining by distance must not widen the station (follows the Heidelberg Hbf coach-stop fix), 24552e5 (PR #126); data invented
#[test]
fn a_stop_joining_by_proximity_does_not_widen_the_station() {
    // Stops of a line 280 m apart, each seen by every train passing: only the
    // first is near the station, by name or by its own EVA number seen again.
    let hbf = (49.403_57, 8.675_442);
    // (Stops with EVA numbers of their own beyond the first stay apart anyway.)
    for evas in [[None, None, None], [Some("8000001"), None, None]] {
        let mut stations = Stations::default();
        let station = stations.intern(Sighting { name: "Hbf", position: Some(hbf), ..Sighting::default() });
        let mut stops: Vec<StationIdx> = Vec::new();
        for (m, eva) in [280.0, 560.0, 840.0].into_iter().zip(evas) {
            let name = format!("Stop {m}");
            let idents: Vec<Ident> = eva.map(|e| db_id(e, None)).into_iter().collect();
            for _ in 0..2 {
                stops.push(stations.intern(Sighting {
                    name: &name,
                    idents: &idents,
                    position: Some(north(hbf, m)),
                    bus: eva.is_none(),
                    ..Sighting::default()
                }));
            }
        }
        assert_eq!(stops[..2], [station, station], "{evas:?}");
        assert!(stops[2..].iter().all(|&s| s != station), "{evas:?}: {stops:?}");
    }
}

// Origin: bug — Heidelberg Hbf's coach stop out front, platforms kept on the finished station, 24552e5 (PR #126); data real
#[test]
fn a_finished_timetable_still_knows_every_platform_of_a_station() {
    let platform = (49.403_57, 8.675_442);
    let mut stations = Stations::default();
    let hbf =
        stations.intern(Sighting { name: "Heidelberg, Hauptbahnhof", position: Some(platform), ..Sighting::default() });
    stations.intern(Sighting {
        name: "Heidelberg, Hauptbahnhof",
        position: Some(north(platform, 150.0)),
        ..Sighting::default()
    });
    // As `add_stops` interns a leg's stops into a finished timetable.
    let mut stations = Stations::from_list(stations.list);
    let coach = stations.intern(Sighting {
        name: "Heidelberg central train station",
        position: Some(north(platform, 440.0)),
        bus: true,
        ..Sighting::default()
    });
    assert_eq!(coach, hbf);
}

// Origin: feature — later sightings fill unknown station fields, first wins, aac781a (direct commit, no PR); data invented
#[test]
fn stations_fill_unknown_fields_from_later_sightings_first_wins() {
    let mut stations = Stations::default();
    let a = stations.intern(Sighting { name: "Fulda", ..Sighting::default() });
    stations.intern(Sighting {
        name: "Fulda",
        idents: &[db_id("8000115", Some("Fulda"))],
        position: Some((50.554, 9.684)),
        motis_id: Some("de-DELFI_de:06631:1234_G"),
        bus: false,
    });
    stations.intern(Sighting {
        name: "Fulda",
        idents: &[tv_id("Fu")],
        position: Some((50.6, 9.7)),
        motis_id: Some("other"),
        bus: false,
    });
    // The same name with another EVA number is another station.
    let other = stations.intern(Sighting { name: "Fulda", idents: &[db_id("1234567", None)], ..Sighting::default() });
    assert_ne!(other, a);
    let s = &stations.list[a.0];
    assert_eq!(stations.list.len(), 2);
    let known = [db_id("8000115", Some("Fulda")), transitous_id("de-DELFI_de:06631:1234_G"), tv_id("Fu")];
    assert_eq!((s.idents.as_slice(), s.position), (&known[..], Some((50.554, 9.684))));
}

// Origin: feature — nearby stations kept apart get minimum walks both ways, aac781a (direct commit, no PR); data invented
#[test]
fn nearby_stations_kept_apart_get_minimum_walks_both_ways() {
    let hbf = (53.552_734, 10.006_909);
    let positioned = |name: &str, eva: &str, position| Station {
        idents: vec![db_id(eva, Some(name))],
        position: Some(position),
        stops: vec![position],
        ..station(name, Some(name))
    };
    // The main station's platforms reach 350 m north: "Nord" lies 270 m
    // from the farthest, 620 m from where the station was first seen.
    let mut main = positioned("Hamburg Hbf", "8002549", hbf);
    main.stops.push(north(hbf, 350.0));
    let stations = [
        main,
        positioned("Hamburg Hbf (S-Bahn)", "8098549", north(hbf, 120.0)),
        positioned("Hamburg Hbf (U)", "1", north(hbf, 299.0)),
        positioned("Hamburg Dammtor", "8002548", north(hbf, 1500.0)),
        station("Somewhere", None),
        positioned("Nord", "2", north(hbf, 620.0)),
    ];
    // MOTIS knows a quicker way from the S-Bahn station up to the main hall.
    let motis = HashMap::from([((StationIdx(1), StationIdx(0)), minutes(2))]);
    let got: Vec<(usize, usize, SignedDuration)> = footpaths(&stations, motis)
        .into_iter()
        .map(|Footpath { from, to, duration }| (from.0, to.0, duration))
        .collect();
    // 299 m at 1 m/s is just under the 5 minute minimum.
    let expected = [
        (0, 1, minutes(5)),
        (0, 2, minutes(5)),
        (0, 5, minutes(5)),
        (1, 0, minutes(2)),
        (1, 2, minutes(5)),
        (2, 0, minutes(5)),
        (2, 1, minutes(5)),
        (5, 0, minutes(5)),
    ];
    assert_eq!(got, expected);
}

// ---------------------------------------------------------------- MOTIS legs

// Origin: feature — DB places are rail stops in Germany plus the ends, aac781a (direct commit, no PR); data invented. Which of them DB looks up is DB's (`db_tests`).
#[test]
fn places_are_rail_stops_plus_the_ends_with_their_time_zones() {
    let mut copenhagen = stop("København H", "15:38", "");
    copenhagen.tz = Some("Europe/Copenhagen".to_owned());
    let mut hamburg = stop("Hamburg Hbf", "10:28", "10:36");
    hamburg.tz = Some("Europe/Berlin".to_owned());
    let itinerary = Itinerary {
        legs: vec![
            walk(place("START", None, "", "04:28"), stop("Bad Dürkheim", "04:29", ""), "04:28", "04:29"),
            leg(
                Mode::Bus,
                Some("bus"),
                vec![stop("Bad Dürkheim", "", "04:29"), stop("Ring", "04:40", "")],
                "04:29",
                "04:40",
            ),
            ride("ice", vec![stop("Mannheim Hbf", "", "06:03"), hamburg, stop("Flensburg", "12:00", "")]),
            ride("rj", vec![stop("Flensburg", "", "12:10"), copenhagen]),
            // A foreign feed's leg naming Hamburg Hbf after DELFI's (hunter
            // on #180): its mention in Berlin's time zone stays, for DB.
            ride(
                "ece",
                vec![
                    {
                        let mut foreign = stop("Hamburg Hbf", "", "16:28");
                        foreign.tz = Some("Europe/Copenhagen".to_owned());
                        foreign
                    },
                    stop("Flensburg", "18:00", ""),
                ],
            ),
        ],
    };
    // The destination as asked for, København H, in place of the leg's stop
    // of that name (tz Europe/Copenhagen), so DB is asked about the end as
    // before; and once only, not also as the leg's stop (hunter on #180).
    let origin = Stop { id: "o-id".to_owned(), name: "Origin".to_owned(), position: None };
    let destination = Stop { id: "d-id".to_owned(), name: "København H".to_owned(), position: None };
    let places: Vec<(&str, Option<&str>, Option<&str>)> =
        places(std::slice::from_ref(&itinerary), &origin, &destination)
            .into_iter()
            .map(|p| (p.name, p.stop_id, p.tz))
            .collect();
    let expected = [
        ("Flensburg", Some("Flensburg"), None),
        ("Hamburg Hbf", Some("Hamburg Hbf"), Some("Europe/Berlin")),
        ("Hamburg Hbf", Some("Hamburg Hbf"), Some("Europe/Copenhagen")),
        ("København H", Some("d-id"), None),
        ("Mannheim Hbf", Some("Mannheim Hbf"), None),
        ("Origin", Some("o-id"), None),
    ];
    assert_eq!(places, expected);
}

// Origin: recorded — Neustadt (Weinstr) → Göteborg C, Transitous plan for
// 24 Oct 2026 (testdata/motis/plan_neustadt_goeteborg.json): Entur's
// Öresundståg calls at Laholm station (no-Entur_NSR:Quay:109083, 56.5023° N
// 12.9989° E, tz Europe/Berlin), whose id names no country; DELFI's Mannheim
// Hauptbahnhof (de-DELFI_de:08222:2417:4:2) is at 49.4792° N 8.4700° E.
// Their positions, latitude first, are what tells DB's lookup that Laholm
// lies outside Germany and Mannheim inside (hunter on #168).
#[test]
fn places_carry_their_stops_positions() {
    let plan: serde_json::Value =
        serde_json::from_str(include_str!("../testdata/motis/plan_neustadt_goeteborg.json")).unwrap();
    let itineraries: Vec<Itinerary> = serde_json::from_value(plan["itineraries"].clone()).unwrap();
    let end = |name: &str| Stop { id: name.to_owned(), name: name.to_owned(), position: None };
    let (from, to) = (end("Neustadt"), end("Göteborg"));
    let places: HashMap<&str, super::Spot<'_>> =
        places(&itineraries, &from, &to).into_iter().map(|p| (p.name, p)).collect();
    let at = |name: &str| (places[name].stop_id, places[name].position);
    assert_eq!(at("Laholm station"), (Some("no-Entur_NSR:Quay:109083"), Some((56.502_316_000_000_01, 12.998_937))));
    assert_eq!(at("Mannheim, Hauptbahnhof"), (Some("de-DELFI_de:08222:2417:4:2"), Some((49.479_23, 8.470_026))));
}

// Origin: recorded — the fixture itinerary Bad Dürkheim → Hamburg-Altona (RB45, S4, ICE 774, S1), Transitous, 24 Oct 2026 (testdata/timetable/motis-itinerary.json); test added aac781a
#[test]
fn motis_itinerary_becomes_trips_keyed_by_trip_id() {
    let (stations, rough) = rough(&[fixture_itinerary()], false);
    let ids: HashSet<&str> = rough.trips.keys().map(String::as_str).collect();
    assert_eq!(
        ids,
        HashSet::from([
            "20261024_06:14_de-DELFI_3448990207",
            "20261024_07:06_de-DELFI_3449008863",
            "20261024_07:23_de-DELFI_3448677552",
            "20261024_12:29_de-DELFI_3449055858",
        ])
    );
    let ice = &rough.trips["20261024_07:23_de-DELFI_3448677552"].trip;
    assert_eq!((ice.label.as_str(), ice.numbers.as_slice(), ice.class), ("ICE 774", &[774][..], Some(LongDistance)));
    assert_eq!(ice.headsign.as_deref(), Some("Kiel Hbf"));
    let names: Vec<&str> = ice.calls.iter().map(|c| stations.list[c.station.0].name.as_str()).collect();
    assert_eq!(
        names,
        [
            "Mannheim, Hauptbahnhof",
            "Frankfurt (Main) Südbahnhof",
            "Kassel Bahnhof Wilhelmshöhe",
            "Göttingen",
            "Hamburg Hbf"
        ]
    );
    let first = &ice.calls[0];
    let last = &ice.calls[4];
    assert_eq!((first.arrival, first.departure.map(|t| t.planned)), (None, Some(at("06:03"))));
    assert_eq!((last.arrival, last.departure), (time("10:28+8"), None));
    assert_eq!(ice.calls[1].departure, time("06:39+12"));
    assert!(ice.calls.iter().all(|c| !c.from_board));

    let s4 = &rough.trips["20261024_07:06_de-DELFI_3449008863"].trip;
    assert_eq!((s4.label.as_str(), s4.class), ("S4 (38415)", Some(SBahn)));

    // Changes on one platform name (two Böbig stop ids, two Mannheim ones) and
    // the walk to the nearby Danish stop id of Altona need no footpath; the
    // only one is from the queried start coordinate to the first station.
    let duerkheim = index_of(&stations, "Bad Dürkheim, Bahnhof");
    assert_eq!(rough.footpaths, HashMap::from([((StationIdx(0), duerkheim), minutes(1))]));
    assert!(stations.list.iter().all(|s| s.name != "Hamburg-Altona"));
    assert_eq!(stations.list.iter().filter(|s| s.name == "Neustadt, Böbig").count(), 1);
}

// Origin: recorded — the fixture itinerary Bad Dürkheim → Hamburg-Altona (RB45, S4, ICE 774, S1), Transitous, 24 Oct 2026 (testdata/timetable/motis-itinerary.json); test added aac781a
#[test]
fn corridor_is_ride_ends_or_all_non_s_bahn_stops() {
    let itinerary = fixture_itinerary();
    let names = |all_stops| {
        let (stations, rough) = rough(std::slice::from_ref(&itinerary), all_stops);
        let mut names: Vec<String> = rough.corridor.keys().map(|&i| stations.list[i.0].name.clone()).collect();
        names.sort();
        (
            names,
            rough.corridor.into_iter().map(|(i, r)| (stations.list[i.0].name.clone(), r)).collect::<HashMap<_, _>>(),
        )
    };
    let (ends, ranges) = names(false);
    assert_eq!(ends, ["Altona", "Bad Dürkheim, Bahnhof", "Hamburg Hbf", "Mannheim, Hauptbahnhof", "Neustadt, Böbig"]);
    // Planned times, from the train arriving to the one leaving.
    assert_eq!(ranges["Hamburg Hbf"], (at("10:28"), at("10:42")));
    assert_eq!(ranges["Neustadt, Böbig"], (at("04:51"), at("05:08")));
    assert_eq!(ranges["Mannheim, Hauptbahnhof"], (at("05:48"), at("06:03")));

    let (all, _) = names(true);
    let extra: Vec<&String> = all.iter().filter(|n| !ends.contains(n)).collect();
    assert_eq!(
        extra,
        [
            "Deidesheim, Bahnhof",
            "Frankfurt (Main) Südbahnhof",
            "Göttingen",
            "Kassel Bahnhof Wilhelmshöhe",
            "Mußbach, Bahnhof",
            "Wachenheim/Wstr, Bahnhof",
        ]
    );
}

// Origin: recorded — the fixture itinerary Bad Dürkheim → Hamburg-Altona (RB45, S4, ICE 774, S1), Transitous, 24 Oct 2026 (testdata/timetable/motis-itinerary.json), one stop's times removed; test added aac781a
#[test]
fn stops_without_times_are_skipped() {
    let mut itinerary = fixture_itinerary();
    let ice = itinerary.legs.iter_mut().find(|l| l.mode == Mode::HighspeedRail).expect("fixture has the ICE");
    let sued = &mut ice.intermediate_stops[0];
    assert_eq!(sued.name, "Frankfurt (Main) Südbahnhof");
    (sued.arrival, sued.departure, sued.scheduled_arrival, sued.scheduled_departure) = (None, None, None, None);
    let (stations, rough) = rough(&[itinerary], true);
    let ice = &rough.trips["20261024_07:23_de-DELFI_3448677552"].trip;
    assert_eq!(ice.calls.len(), 4);
    let sued = index_of(&stations, "Frankfurt (Main) Südbahnhof");
    assert!(ice.call_at(sued).is_none());
    assert!(!rough.corridor.contains_key(&sued));
}
// Origin: mutant — kills a surviving cargo-mutants mutant in from_motis (mutation not recorded), afbfda2 (direct commit, no PR); data invented
#[test]
fn rides_have_no_arrival_where_boarded_and_no_departure_where_left() {
    // MOTIS gives every stop its times, also arriving where we board.
    let legs =
        vec![ride("t", vec![stop("A", "07:58", "08:00"), stop("B", "08:30", "08:32"), stop("C", "09:00", "09:02")])];
    let (_, rough) = rough(&[Itinerary { legs }], false);
    let times: Vec<_> = rough.trips["t"].trip.calls.iter().map(|c| (c.arrival, c.departure)).collect();
    assert_eq!(times, [(None, time("08:00")), (time("08:30"), time("08:32")), (time("09:00"), None)]);
}

// Origin: mutant — kills a surviving cargo-mutants mutant in from_motis (mutation not recorded), afbfda2 (direct commit, no PR); data invented
#[test]
fn boarding_after_a_stop_without_times_needs_no_walk() {
    let places = vec![stop("X", "", ""), stop("A", "", "08:00"), stop("B", "08:30", "")];
    let legs = vec![leg(Mode::RegionalRail, Some("t"), places, "08:00", "08:30")];
    let (stations, rough) = rough(&[Itinerary { legs }], false);
    let names: Vec<&str> =
        rough.trips["t"].trip.calls.iter().map(|c| stations.list[c.station.0].name.as_str()).collect();
    assert_eq!(names, ["A", "B"]);
    assert_eq!(rough.footpaths, HashMap::new(), "no walk from X: the itinerary starts with the ride");
}

// Origin: feature — MOTIS walks become footpaths, aac781a (direct commit, no PR); data invented
#[test]
fn walks_become_footpaths_between_their_stations() {
    let itineraries = [
        // Ride, two walks in a row, bus, walk to the queried destination.
        Itinerary {
            legs: vec![
                ride("t1", vec![stop("A", "", "08:00"), stop("B", "08:30", "")]),
                walk(stop("B", "08:30", ""), stop("B2", "08:33", ""), "08:30", "08:33"),
                walk(stop("B2", "08:33", ""), stop("C", "08:35", ""), "08:33", "08:35"),
                leg(Mode::Bus, Some("t2"), vec![stop("C", "", "08:45"), stop("D", "09:00", "")], "08:45", "09:00"),
                walk(stop("D", "09:00", ""), place("END", None, "09:04", ""), "09:00", "09:04"),
            ],
        },
        // The same change with a shorter walk.
        Itinerary {
            legs: vec![
                ride("t3", vec![stop("A", "", "09:00"), stop("B", "09:30", "")]),
                walk(stop("B", "09:30", ""), stop("C", "09:31", ""), "09:30", "09:31"),
                ride("t4", vec![stop("C", "", "09:40"), stop("D", "10:00", "")]),
            ],
        },
        // From the queried start coordinate.
        Itinerary {
            legs: vec![
                walk(place("START", None, "", "07:54"), stop("A", "08:00", ""), "07:54", "08:00"),
                ride("t5", vec![stop("A", "", "08:00"), stop("B", "08:30", "")]),
            ],
        },
        // From a hub stop (a half route starting there).
        Itinerary {
            legs: vec![
                walk(stop("Hub", "", "07:58"), stop("A", "08:00", ""), "07:58", "08:00"),
                ride("t6", vec![stop("A", "", "08:00"), stop("B", "08:30", "")]),
                walk(stop("B", "08:30", ""), stop("Hub2", "08:37", ""), "08:30", "08:37"),
            ],
        },
    ];
    let (stations, rough) = rough(&itineraries, false);
    let s = |name| index_of(&stations, name);
    let expected = HashMap::from([
        ((s("B"), s("C")), minutes(1)),
        ((s("D"), StationIdx(1)), minutes(4)),
        ((StationIdx(0), s("A")), minutes(6)),
        ((s("Hub"), s("A")), minutes(2)),
        ((s("B"), s("Hub2")), minutes(7)),
    ]);
    assert_eq!(rough.footpaths, expected);
    // Buses don't make corridor stations.
    let corridor: HashSet<StationIdx> = rough.corridor.keys().copied().collect();
    assert_eq!(corridor, HashSet::from([s("A"), s("B"), s("C"), s("D")]));
    assert_eq!(rough.corridor[&s("C")], (at("09:40"), at("09:40")));
}

// Origin: bug — a MOTIS trip split across itineraries lost its departure at the split, aac781a (direct commit, no PR); data invented
#[test]
fn legs_of_one_trip_from_different_itineraries_unite() {
    // The RJ ridden to a hub in one itinerary and on from there in another.
    let itineraries = [
        Itinerary { legs: vec![ride("rj", vec![stop("A", "", "08:00"), stop("B", "09:00", "")])] },
        Itinerary { legs: vec![ride("rj", vec![stop("B", "", "09:05"), stop("C", "10:00", "")])] },
    ];
    let (stations, rough) = rough(&itineraries, false);
    assert_eq!(rough.trips.len(), 1);
    let rj = &rough.trips["rj"].trip;
    let names: Vec<&str> = rj.calls.iter().map(|c| stations.list[c.station.0].name.as_str()).collect();
    assert_eq!(names, ["A", "B", "C"]);
    let b = &rj.calls[1];
    assert_eq!((b.arrival, b.departure), (time("09:00"), time("09:05")));
    // One stop, where one leg ends and the next starts: not stops in a row.
    assert!(!b.several_stops);
}

// Origin: review — once calls merged only as one visit, legs meeting at a stop without dwell (one arriving at the minute the next leaves) stayed two calls when the starting leg's answer came first, so the train could be neither ridden through nor left there; add_trip matched calls by station alone since aac781a (direct commit, no PR); data invented: which answer a planner returns first, and hops taking no minute next to the meeting stop, can't be picked in a recorded search. Made up: a train A, B, C, one answer riding A to B, another B to C, B at 09:00 without dwell, the hops next to B taking 10 minutes or none. Point: B is one call with both halves, between A and C, whichever answer comes first.
#[test]
fn legs_meeting_at_a_stop_without_dwell_unite_in_either_order() {
    // (what, A's departure, C's arrival): the hops next to B can take no minute either.
    let cases = [
        ("no hop at B's minute", "08:50", "09:10"),
        ("A to B", "09:00", "09:10"),
        ("B to C", "08:50", "09:00"),
        ("A to B to C", "09:00", "09:00"),
    ];
    for (hop, a, c) in cases {
        let ending = || Itinerary { legs: vec![ride("t", vec![stop("A", "", a), stop("B", "09:00", "")])] };
        let starting = || Itinerary { legs: vec![ride("t", vec![stop("B", "", "09:00"), stop("C", c, "")])] };
        for (order, itineraries) in
            [("ending first", [ending(), starting()]), ("starting first", [starting(), ending()])]
        {
            let (stations, rough) = rough(&itineraries, false);
            let calls: Vec<_> = rough.trips["t"]
                .trip
                .calls
                .iter()
                .map(|c| (stations.list[c.station.0].name.as_str(), c.arrival, c.departure))
                .collect();
            assert_eq!(
                calls,
                [("A", None, time(a)), ("B", time("09:00"), time("09:00")), ("C", time(c), None)],
                "{hop}, {order}"
            );
        }
    }
}

// Origin: review — calls at one minute (hops taking none) went in the sort's order, not the train's: a boarding answer's stop before another answer's alighting stop, and a leg's zero-minute hop next to a joined stop backwards, as since aac781a (direct commit, no PR); data invented: zero-minute hops between different answers' stops, in every answer order, can't be picked in a recorded search. Made up: trains of stops W, X, Y, Z and others, hopping at 09:00 in no minute, ridden by answers alighting, boarding and passing at that minute. Point: calls at one minute keep the order a leg gives them, and a leg sharing no known call goes where it cuts no other leg's hop, in any answer order.
#[test]
fn calls_at_one_minute_keep_the_order_a_leg_gives_them() {
    let names = |itineraries: &[Itinerary]| {
        let (stations, rough) = rough(itineraries, false);
        rough.trips["t"].trip.calls.iter().map(|c| stations.list[c.station.0].name.clone()).collect::<Vec<_>>()
    };
    let one = |places| Itinerary { legs: vec![ride("t", places)] };
    // One answer alights at Y, another boards at X, both at 09:00. Had the
    // train reached X first, the ride to Y, started before, would list X.
    let alighting = || one(vec![stop("W", "", "08:50"), stop("Y", "09:00", "")]);
    let boarding = || one(vec![stop("X", "", "09:00"), stop("C", "09:10", "")]);
    let through = || {
        one(vec![
            stop("W", "", "08:50"),
            stop("Y", "09:00", "09:00"),
            stop("X", "09:00", "09:00"),
            stop("C", "09:10", ""),
        ])
    };
    let orders = [
        ("alighting, boarding", vec![alighting(), boarding()]),
        ("boarding, alighting", vec![boarding(), alighting()]),
        ("alighting, boarding, through", vec![alighting(), boarding(), through()]),
        ("alighting, through, boarding", vec![alighting(), through(), boarding()]),
        ("boarding, alighting, through", vec![boarding(), alighting(), through()]),
        ("boarding, through, alighting", vec![boarding(), through(), alighting()]),
        ("through, alighting, boarding", vec![through(), alighting(), boarding()]),
        ("through, boarding, alighting", vec![through(), boarding(), alighting()]),
    ];
    for (order, itineraries) in orders {
        assert_eq!(names(&itineraries), ["W", "Y", "X", "C"], "{order}");
    }
    // A leg hops B to C in no minute, C joining the other answer's start
    // there: B, a whole call like C, stays before it.
    let starting = || one(vec![stop("C", "", "09:00"), stop("D", "09:10", "")]);
    let ending = || one(vec![stop("A", "", "08:50"), stop("B", "09:00", "09:00"), stop("C", "09:00", "")]);
    for (order, itineraries) in [("starting first", [starting(), ending()]), ("ending first", [ending(), starting()])] {
        assert_eq!(names(&itineraries), ["A", "B", "C", "D"], "{order}");
    }
    // A leg's new calls after the last it shares go on in its order, before
    // a stop another answer boards at that minute.
    let to_k = one(vec![stop("A", "", "08:50"), stop("K", "09:00", "")]);
    let from_z = one(vec![stop("Z", "", "09:00"), stop("E", "09:10", "")]);
    let past_k = one(vec![
        stop("A", "", "08:50"),
        stop("K", "09:00", "09:00"),
        stop("N1", "09:00", "09:00"),
        stop("N2", "09:00", ""),
    ]);
    assert_eq!(names(&[to_k, from_z, past_k]), ["A", "K", "N1", "N2", "Z", "E"], "after the last shared");
    // ... and after the first shared, past the new calls it gave before it.
    let from_r = one(vec![stop("R", "", "09:00"), stop("T", "09:10", "")]);
    let past_r = one(vec![
        stop("P", "", "08:50"),
        stop("Q", "09:00", "09:00"),
        stop("R", "09:00", "09:00"),
        stop("S", "09:00", ""),
    ]);
    assert_eq!(names(&[from_r, past_r]), ["P", "Q", "R", "S", "T"], "after the first shared");
    // A leg taking no minute, sharing no known call, goes before a stop
    // another answer leaves at that minute: that answer's leg runs on to its
    // next stop, so the hop can't come between.
    let hop = || one(vec![stop("Y", "", "09:00"), stop("X", "09:00", "")]);
    let from_z = || one(vec![stop("Z", "", "09:00"), stop("Q", "09:10", "")]);
    let whole = || {
        one(vec![
            stop("W", "", "08:50"),
            stop("Y", "09:00", "09:00"),
            stop("X", "09:00", "09:00"),
            stop("Z", "09:00", "09:00"),
            stop("Q", "09:10", ""),
        ])
    };
    let orders = [
        ("hop, from Z", vec![hop(), from_z()], &["Y", "X", "Z", "Q"][..]),
        ("from Z, hop", vec![from_z(), hop()], &["Y", "X", "Z", "Q"]),
        ("hop, from Z, whole", vec![hop(), from_z(), whole()], &["W", "Y", "X", "Z", "Q"]),
        ("hop, whole, from Z", vec![hop(), whole(), from_z()], &["W", "Y", "X", "Z", "Q"]),
        ("from Z, hop, whole", vec![from_z(), hop(), whole()], &["W", "Y", "X", "Z", "Q"]),
        ("from Z, whole, hop", vec![from_z(), whole(), hop()], &["W", "Y", "X", "Z", "Q"]),
        ("whole, hop, from Z", vec![whole(), hop(), from_z()], &["W", "Y", "X", "Z", "Q"]),
        ("whole, from Z, hop", vec![whole(), from_z(), hop()], &["W", "Y", "X", "Z", "Q"]),
    ];
    for (order, itineraries, expected) in orders {
        assert_eq!(names(&itineraries), expected, "{order}");
    }
}

// Origin: guard — once add_trip stopped matching calls by station alone (as it had since aac781a, direct commit, no PR), legs of one trip that don't meet must still keep their ends; data invented: the point is the shape alone, two legs of one trip with the stops between them unknown. Made up: one answer riding A to B, another C to D. Point: B's arrival and C's departure stay two calls, not one stop.
#[test]
fn legs_of_one_trip_not_meeting_keep_their_ends() {
    // One answer rides the train A to B, another C to D, the stops between B
    // and C unknown: B's arrival and C's departure are two stops, not one.
    let itineraries = [
        Itinerary { legs: vec![ride("t", vec![stop("A", "", "08:00"), stop("B", "08:30", "")])] },
        Itinerary { legs: vec![ride("t", vec![stop("C", "", "08:40"), stop("D", "09:00", "")])] },
    ];
    let (stations, rough) = rough(&itineraries, false);
    let calls: Vec<_> = rough.trips["t"]
        .trip
        .calls
        .iter()
        .map(|c| (stations.list[c.station.0].name.as_str(), c.arrival, c.departure))
        .collect();
    assert_eq!(
        calls,
        [
            ("A", None, time("08:00")),
            ("B", time("08:30"), None),
            ("C", None, time("08:40")),
            ("D", time("09:00"), None)
        ]
    );
}

// Origin: recorded — bus 150 Flensburg → Husum (Autokraft, DELFI), leaving Flensburg Bahnhof/Tegelbarg 21 Dec 2026 12:29 local, Transitous plan Flensburg → Husum queried 14 Dec 2026 (testdata/motis/plan_flensburg_husum_bus_150.json: the bus leg only, the fields a leg is read by); a trip calling at a station twice lost its second visit, add_trip matching calls by station alone since aac781a (direct commit, no PR)
#[test]
fn a_trip_calling_twice_at_a_station_keeps_both_visits() {
    // In Viöl the bus turns off to the ZOB, 600 m east, and comes back past
    // Burmeister: one leg, Burmeister twice.
    let plan: serde_json::Value =
        serde_json::from_str(include_str!("../testdata/motis/plan_flensburg_husum_bus_150.json")).unwrap();
    let itineraries: Vec<Itinerary> = serde_json::from_value(plan["itineraries"].clone()).unwrap();
    let (stations, rough) = rough(&itineraries, false);
    let hm = |t: Option<Time>| t.map_or_else(|| "-".to_owned(), |t| t.planned.strftime("%H:%M").to_string());
    let calls: Vec<String> = rough.trips["20261221_12:23_de-DELFI_3454281337"]
        .trip
        .calls
        .iter()
        .map(|c| format!("{} {}/{}", stations.list[c.station.0].name, hm(c.arrival), hm(c.departure)))
        .collect();
    // Times in UTC.
    let haselund = calls.iter().position(|c| c.starts_with("Haselund Hauptstraße")).unwrap();
    assert_eq!(
        calls[haselund..haselund + 5],
        [
            "Haselund Hauptstraße 12:00/12:00",
            "Viöl Burmeister 12:03/12:03",
            "Viöl ZOB 12:05/12:05",
            "Viöl Burmeister 12:07/12:07",
            "Viöl Abzw. Hochviöl 12:08/12:08",
        ],
        "{calls:#?}"
    );
}

// Origin: review — once a trip's repeat visits were kept, a ride passing two stops interned as one station (within 300 m) got two calls there in a row, and every ride through it was cut; add_trip matched calls by station alone since aac781a (direct commit, no PR); data invented: no recorded train passes such a pair mid-ride (recorded buses and trams do, e.g. Borås bus 155 past Lorensbergsgatan and Borås Göta, 288 m apart); the train half needs a made-up leg, and the bus half rides the same leg so the two differ only in mode. Made up: a leg O, Marktplatz, Rathaus 200 m on, D. Point: the pair is one call and the ride O → D is listed.
#[tokio::test]
async fn a_ride_passes_two_stops_close_enough_to_be_one_station() {
    let motis = unused_motis();
    let marktplatz = (49.0, 8.4);
    let at_ = |name: &str, position: (f64, f64), arrival: &str, departure: &str| {
        let mut p = stop(name, arrival, departure);
        (p.lat, p.lon) = (Some(position.0), Some(position.1));
        p
    };
    let mut wrong = Vec::new();
    for mode in [Mode::Bus, Mode::RegionalRail] {
        // Rathaus, 200 m on, interns as Marktplatz's station.
        let places = vec![
            stop("O", "", "08:00"),
            at_("Marktplatz", marktplatz, "08:05", "08:05"),
            at_("Rathaus", north(marktplatz, 200.0), "08:07", "08:07"),
            stop("D", "08:15", ""),
        ];
        let mut leg = ride("t", places);
        leg.mode = mode;
        let itineraries = [Itinerary { legs: vec![leg] }];
        let built = build(&motis, super::Boarders::default(), &itineraries, &end("O"), &end("D"), false).await;
        let tt = built.timetable;
        let stops: Vec<Vec<&str>> =
            tt.trips.iter().map(|t| t.calls.iter().map(|c| tt.stations[c.station.0].name.as_str()).collect()).collect();
        let shown = crate::testkit::ridden(&tt, "08:00");
        if stops != [["O", "Marktplatz", "D"]] || shown.len() != 1 {
            wrong.push(format!("{mode:?}: trips {stops:?}, connections {shown:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

// Origin: review — a leg left at the second of two stops interned as one station kept the first stop's departure there, so another answer's leg boarding the train at that minute went before the station, whichever answer came first; data invented: recorded rides end at such pairs (1557 legs, buses, trams and on-demand) and recorded buses hop through such pairs in no minute (bus 204 at Dannike kyrka, Dannike affär and Dannike skola, all at 08:57), but no recorded trip has one answer left at such a pair and another boarding it elsewhere at the minute it leaves the pair's first stop. Made up: a train W, Marktplatz, Rathaus 200 m on, Y, Z, hopping from Marktplatz to Y in no minute; one answer rides W to Rathaus, another Y to Z, a third Marktplatz to Rathaus. Point: where a leg leaves the train it gives no departure, so the train runs Marktplatz, then Y, in either order.
#[test]
fn a_leg_left_at_two_stops_close_enough_to_be_one_station_gives_no_departure_there() {
    let marktplatz = (49.0, 8.4);
    let at_ = |name: &str, position: (f64, f64), arrival: &str, departure: &str| {
        let mut p = stop(name, arrival, departure);
        (p.lat, p.lon) = (Some(position.0), Some(position.1));
        p
    };
    // Rathaus, 200 m on, interns as Marktplatz's station.
    let rathaus = || at_("Rathaus", north(marktplatz, 200.0), "09:00", "");
    let one = |places| Itinerary { legs: vec![ride("t", places)] };
    let ending = || one(vec![stop("W", "", "08:50"), at_("Marktplatz", marktplatz, "09:00", "09:00"), rathaus()]);
    let within = || one(vec![at_("Marktplatz", marktplatz, "", "09:00"), rathaus()]);
    let starting = || one(vec![stop("Y", "", "09:00"), stop("Z", "09:10", "")]);
    let (w, markt) = (("W", None, time("08:50")), ("Marktplatz", time("09:00"), None));
    let (y, z) = (("Y", None, time("09:00")), ("Z", time("09:10"), None));
    let cases = [
        ("ending first", vec![ending(), starting()], vec![w, markt, y, z]),
        ("starting first", vec![starting(), ending()], vec![w, markt, y, z]),
        // A ride within the station says nothing of where the train runs.
        ("within first", vec![within(), starting()], vec![y, z]),
        ("starting before within", vec![starting(), within()], vec![y, z]),
    ];
    for (order, itineraries, want) in cases {
        let (stations, rough) = rough(&itineraries, false);
        let calls: Vec<_> = rough.trips["t"]
            .trip
            .calls
            .iter()
            .map(|c| (stations.list[c.station.0].name.as_str(), c.arrival, c.departure))
            .collect();
        assert_eq!(calls, want, "{order}");
    }
}

// Origin: review — a leg left at the second of two stops interned as one station kept the first stop's boarding rule there (clearing it at the leg's last call went untested), so a no-pickup at the first stop barred boarding the train at the station where another answer boards it at the second; and a leg riding past both kept the first's rule, so the station couldn't be boarded from it alone; data invented: no recorded leg ends at such a pair with no pickup at the first stop (1557 recorded legs end at one, buses, trams and on-demand, none of them so), and no recorded leg passes one with pickup rules differing. Made up: a train W, Marktplatz (no pickup), Rathaus 200 m on, Z; one answer rides W to Rathaus, another Rathaus to Z, a third W to Z. Point: the station's one call can be boarded, in either order, and from the ride through.
#[test]
fn a_leg_left_at_two_stops_close_enough_to_be_one_station_says_nothing_of_boarding_there() {
    let marktplatz = (49.0, 8.4);
    let at_ = |name: &str, position: (f64, f64), arrival: &str, departure: &str| {
        let mut p = stop(name, arrival, departure);
        (p.lat, p.lon) = (Some(position.0), Some(position.1));
        p
    };
    // Rathaus, 200 m on, interns as Marktplatz's station.
    let rathaus = |arrival: &str, departure: &str| at_("Rathaus", north(marktplatz, 200.0), arrival, departure);
    let one = |places| Itinerary { legs: vec![ride("t", places)] };
    let ending = || {
        let mut markt = at_("Marktplatz", marktplatz, "09:00", "09:01");
        markt.pickup_type = Some(crate::plan::Rule::NotAllowed);
        one(vec![stop("W", "", "08:50"), markt, rathaus("09:02", "")])
    };
    let starting = || one(vec![rathaus("", "09:03"), stop("Z", "09:10", "")]);
    let want = [
        ("W", None, time("08:50"), true),
        ("Marktplatz", time("09:00"), time("09:03"), true),
        ("Z", time("09:10"), None, true),
    ];
    for (order, itineraries) in [("ending first", [ending(), starting()]), ("starting first", [starting(), ending()])] {
        let (stations, rough) = rough(&itineraries, false);
        // Whichever answer is first names the station.
        let name = |c: &Call| match stations.list[c.station.0].name.as_str() {
            "Rathaus" => "Marktplatz",
            name => name,
        };
        let calls: Vec<_> = rough.trips["t"]
            .trip
            .calls
            .iter()
            .map(|c| (name(c), c.arrival, c.departure, c.access.may_board()))
            .collect();
        assert_eq!(calls, want, "{order}");
    }
    let through = {
        let mut markt = at_("Marktplatz", marktplatz, "09:00", "09:01");
        markt.pickup_type = Some(crate::plan::Rule::NotAllowed);
        one(vec![stop("W", "", "08:50"), markt, rathaus("09:02", "09:03"), stop("Z", "09:10", "")])
    };
    let (stations, rough) = rough(&[through], false);
    let calls: Vec<_> = rough.trips["t"]
        .trip
        .calls
        .iter()
        .map(|c| (stations.list[c.station.0].name.as_str(), c.arrival, c.departure, c.access.may_board()))
        .collect();
    assert_eq!(
        calls,
        [("W", None, time("08:50"), true), ("Marktplatz", time("09:00"), time("09:03"), true), want[2]],
        "through"
    );
}

// Origin: maintainer — a leg's call for stops of one station is boarded up to the departure of the last stop that lets passengers on, left at the arrival of the first that lets them off; where every boarding stop comes before every drop-off stop that would leave the call after it is left, which every reader of a call's times assumes can't be, so such a station keeps the first stop's times; data invented: no recorded answer passes such a station (the maintainer's call, 15 Dec 2026). Made up: a train W, Marktplatz (no drop-off, 09:00), Rathaus 200 m on (no pickup, 09:01), Z. Point: the call is 09:00/09:00, not 09:01/09:00.
#[test]
fn a_station_boarded_only_before_it_may_be_left_keeps_its_first_stop_s_times() {
    let marktplatz = (49.0, 8.4);
    let at_ = |name: &str, position: (f64, f64), time: &str| {
        let mut p = stop(name, time, time);
        (p.lat, p.lon) = (Some(position.0), Some(position.1));
        p
    };
    let mut markt = at_("Marktplatz", marktplatz, "09:00");
    markt.dropoff_type = Some(crate::plan::Rule::NotAllowed);
    // Rathaus, 200 m on, interns as Marktplatz's station.
    let mut rathaus = at_("Rathaus", north(marktplatz, 200.0), "09:01");
    rathaus.pickup_type = Some(crate::plan::Rule::NotAllowed);
    let leg = ride("t", vec![stop("W", "", "08:50"), markt, rathaus, stop("Z", "09:10", "")]);
    let (stations, rough) = rough(&[Itinerary { legs: vec![leg] }], false);
    let calls: Vec<_> = rough.trips["t"]
        .trip
        .calls
        .iter()
        .map(|c| (stations.list[c.station.0].name.as_str(), c.arrival, c.departure))
        .collect();
    assert_eq!(
        calls,
        [("W", None, time("08:50")), ("Marktplatz", time("09:00"), time("09:00")), ("Z", time("09:10"), None)]
    );
}

// Origin: mutant — kills join_legs' `earlier.departure.is_none() && later.arrival.is_none()` → `||` (cargo-mutants on this PR's diff); data invented: a leg's stop without times is dropped (`stops_without_times_are_skipped`), so a leg passing Marktplatz and an untimed Rathaus 200 m on lists the station once, unfolded; no recorded answer does so next to another boarding or left at Rathaus. Made up: a train W, Marktplatz, Rathaus, Z; one answer rides past Marktplatz, another boards at Rathaus (09:02), a third, past an untimed Marktplatz, is left at Rathaus (09:02). Point: the call stands for both stops and keeps Marktplatz's times, whichever answer comes first; the train isn't left at Rathaus's 09:02 after leaving the station at 09:01.
#[test]
fn a_leg_listing_one_stop_of_a_station_meets_another_at_the_other_as_one_call_of_several_stops() {
    let marktplatz = (49.0, 8.4);
    let at_ = |name: &str, position: (f64, f64), arrival: &str, departure: &str| {
        let mut p = stop(name, arrival, departure);
        (p.lat, p.lon) = (Some(position.0), Some(position.1));
        p
    };
    // Rathaus, 200 m on, interns as Marktplatz's station.
    let rathaus = |arrival: &str, departure: &str| at_("Rathaus", north(marktplatz, 200.0), arrival, departure);
    let one = |places| Itinerary { legs: vec![ride("t", places)] };
    let past = || {
        one(vec![
            stop("W", "", "08:50"),
            at_("Marktplatz", marktplatz, "09:00", "09:01"),
            rathaus("", ""),
            stop("Z", "09:10", ""),
        ])
    };
    let boarding = || one(vec![rathaus("", "09:02"), stop("Z", "09:10", "")]);
    let left = || one(vec![stop("W", "", "08:50"), at_("Marktplatz", marktplatz, "", ""), rathaus("09:02", "")]);
    let hm = |t: Option<Time>| t.map_or_else(|| "-".to_owned(), |t| t.planned.strftime("%H:%M").to_string());
    let mut wrong = Vec::new();
    for (order, itineraries, want) in [
        ("past, then boarding", [past(), boarding()], ["W -/08:50", "Marktplatz 09:00/09:01 +", "Z 09:10/-"]),
        ("boarding, then past", [boarding(), past()], ["W -/08:50", "Marktplatz 09:00/09:01 +", "Z 09:10/-"]),
        ("past, then left", [past(), left()], ["W -/08:50", "Marktplatz 09:00/09:01 +", "Z 09:10/-"]),
        ("left, then past", [left(), past()], ["W -/08:50", "Marktplatz 09:00/09:01 +", "Z 09:10/-"]),
    ] {
        let (stations, rough) = rough(&itineraries, false);
        let call = |c: &Call| {
            // Whichever answer is first names the station.
            let name = match stations.list[c.station.0].name.as_str() {
                "Rathaus" => "Marktplatz",
                name => name,
            };
            let several = if c.several_stops { " +" } else { "" };
            format!("{name} {}/{}{several}", hm(c.arrival), hm(c.departure))
        };
        let calls: Vec<String> = rough.trips["t"].trip.calls.iter().map(call).collect();
        if calls != want {
            wrong.push(format!("{order}: {calls:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The recorded ride on Graz's night bus 710 to Burenstraße, and an invented
/// one on the same trip past it to Hitzendorf (origins at the tests).
fn graz_bus_710() -> (Itinerary, Itinerary) {
    let plan: serde_json::Value =
        serde_json::from_str(include_str!("../testdata/motis/plan_graz_bus_710.json")).unwrap();
    let itineraries: Vec<Itinerary> = serde_json::from_value(plan["itineraries"].clone()).unwrap();
    let recorded = itineraries[0].clone();
    let through = {
        let mut leg = recorded.legs[0].clone();
        let mut burenstrasse = leg.to.clone();
        burenstrasse.departure = burenstrasse.arrival;
        burenstrasse.scheduled_departure = burenstrasse.scheduled_arrival;
        leg.intermediate_stops.push(burenstrasse);
        let end: Timestamp = "2026-12-14T22:22:00Z".parse().unwrap();
        leg.to = Place {
            name: "Hitzendorf Busbahnhof".to_owned(),
            stop_id: None,
            lat: Some(47.0365),
            lon: Some(15.2962),
            arrival: Some(end),
            scheduled_arrival: Some(end),
            ..leg.to
        };
        leg.end_time = end;
        Itinerary { legs: vec![leg] }
    };
    (recorded, through)
}

// Origin: recorded — RegioBus Steiermark's night bus 710 (at-PTA-Styria-Flex), 14 Dec 2026, from Graz Hauptbahnhof 21:53 UTC to Graz Wetzelsdorfer Straße/Burenstraße 22:01, past stops with no drop-off, the last of them Graz Kienzlkreuz (22:00, 240 m before Burenstraße: one station); Transitous plan answer Graz Hauptbahnhof → Graz P+R Webling, queried 14 Dec 2026 (testdata/motis/plan_graz_bus_710.json: cut down to the bus, the first of `itineraries[0]`'s 5 legs, of the answer's 5 itineraries); invented — a ride on the same trip past Burenstraße (leaving at its arrival minute) to Hitzendorf Busbahnhof 22:22, the trip's headsign, with Hitzendorf's position made up: no recorded answer rides through, and the point needs one; review — a leg left at the second of two stops of one station kept the first stop's drop-off rule there, so a no-drop-off at Kienzlkreuz barred leaving the bus where the planner's own ride leaves it; and a ride passing both stops still kept it, and kept it over the recorded ride's where its answer came first. Point: the ride the planner found is found, from the recorded ride, the ride through or both in either order.
#[tokio::test]
async fn a_leg_left_at_the_second_of_two_stops_of_one_station_may_be_left_there() {
    use crate::reach::{At, Limits, Network, connections};
    // The search's ends where the leg's are.
    let at_place =
        |place: &Place| Stop { id: place.name.clone(), name: place.name.clone(), position: place.lat.zip(place.lon) };
    let (recorded, through) = graz_bus_710();
    let bus = &recorded.legs[0];
    let want = Some(vec!["RegioBus Steiermark 710 Graz Hauptbahnhof-Graz Wetzelsdorfer Straße/Burenstraße".to_owned()]);
    for (case, answers) in [
        ("recorded", vec![recorded.clone()]),
        ("through", vec![through.clone()]),
        ("recorded, then through", vec![recorded.clone(), through.clone()]),
        ("through, then recorded", vec![through, recorded.clone()]),
    ] {
        let built = build(
            &unused_motis(),
            super::Boarders::default(),
            &answers,
            &at_place(&bus.from),
            &at_place(&bus.to),
            false,
        )
        .await;
        let tt = built.timetable;
        let limits = Limits {
            at: At::Departure("2026-12-14T21:53:00Z".parse().unwrap()),
            extra: SignedDuration::from_hours(1),
            missed_by: SignedDuration::ZERO,
        };
        let found = connections(&Network::new(&tt).unwrap(), &limits).unwrap();
        let rides = found.map(|f| crate::testkit::drawn(&tt, &f.pieces.usable()));
        assert_eq!(rides, want, "{case}");
    }
}

// Origin: review — a leg's call for stops in a row at one station took a later stop's drop-off rule but kept the first stop's arrival, so Graz's night bus 710 counted as left at Kienzlkreuz's 22:00, where nobody may get off, a minute before it reaches Burenstraße, and a change to a bus leaving there at 22:00 was offered; maintainer — a ride through then kept Kienzlkreuz's departure, boarded at 22:00 before it was left at 22:01, while Burenstraße boards at 22:01 too; recorded — the 710 ride to Burenstraße (testdata/motis/plan_graz_bus_710.json, as in the test above); invented — the ride through to Hitzendorf of the test above, a ride on the same trip boarded at Kienzlkreuz (no recorded answer boards there; the point needs a ride boarding where the recorded one may not be left), and a bus 999 from Burenstraße to a made-up "Far Away" at 22:00 or 22:01 (no recorded bus leaves there then, and the point needs one). Point: the 710 is left at the station at Burenstraße's 22:01 whether ridden to it or through, also where another answer boards at Kienzlkreuz, in either order, so the 999 at 22:00 can't be reached and the one at 22:01 can; the ride through is there 22:01/22:01, boarded up to Burenstraße's departure, and keeps its later minutes.
#[tokio::test]
async fn a_bus_left_at_the_second_of_two_stops_of_one_station_is_left_at_its_minute() {
    use crate::reach::{At, Limits, Network, connections};
    let at_place =
        |place: &Place| Stop { id: place.name.clone(), name: place.name.clone(), position: place.lat.zip(place.lon) };
    let (recorded, through) = graz_bus_710();
    let bus = &recorded.legs[0];
    let boarding = {
        let mut leg = through.legs[0].clone();
        let at = leg.intermediate_stops.iter().position(|p| p.name == "Graz Kienzlkreuz").unwrap();
        leg.from = leg.intermediate_stops.drain(..=at).next_back().unwrap();
        leg.start_time = leg.from.scheduled_departure.unwrap();
        Itinerary { legs: vec![leg] }
    };
    let far_away = Place {
        name: "Far Away".to_owned(),
        stop_id: None,
        lat: Some(47.2),
        lon: Some(15.0),
        arrival: Some("2026-12-14T22:40:00Z".parse().unwrap()),
        scheduled_arrival: Some("2026-12-14T22:40:00Z".parse().unwrap()),
        ..bus.to.clone()
    };
    let onwards = |minute: &str| {
        let start: Timestamp = format!("2026-12-14T22:{minute}:00Z").parse().unwrap();
        let from = Place {
            arrival: None,
            scheduled_arrival: None,
            departure: Some(start),
            scheduled_departure: Some(start),
            ..bus.to.clone()
        };
        let leg = Leg {
            trip_id: Some(format!("999 at {minute}")),
            display_name: Some("999".to_owned()),
            route_short_name: Some("999".to_owned()),
            route_long_name: None,
            headsign: Some("Far Away".to_owned()),
            from,
            to: far_away.clone(),
            start_time: start,
            end_time: far_away.scheduled_arrival.unwrap(),
            intermediate_stops: Vec::new(),
            ..bus.clone()
        };
        Itinerary { legs: vec![leg] }
    };
    let hm = |t: Option<Timestamp>| t.map(|t| t.strftime("%H:%M").to_string());
    for (case, rides) in [
        ("recorded", vec![recorded.clone()]),
        ("through", vec![through.clone()]),
        ("boarding, then recorded", vec![boarding.clone(), recorded.clone()]),
        ("recorded, then boarding", vec![recorded.clone(), boarding.clone()]),
    ] {
        for (minute, reached) in [("00", false), ("01", true)] {
            let answers: Vec<Itinerary> = rides.iter().cloned().chain([onwards(minute)]).collect();
            let built = build(
                &unused_motis(),
                super::Boarders::default(),
                &answers,
                &at_place(&bus.from),
                &at_place(&far_away),
                false,
            )
            .await;
            let tt = built.timetable;
            let limits = Limits {
                at: At::Departure("2026-12-14T21:53:00Z".parse().unwrap()),
                extra: SignedDuration::from_hours(1),
                missed_by: SignedDuration::ZERO,
            };
            let found = connections(&Network::new(&tt).unwrap(), &limits).unwrap();
            assert_eq!(found.is_some(), reached, "{case}, the 999 at 22:{minute}");
            if case == "through" {
                let bus = tt.trips.iter().find(|t| t.label.ends_with("710")).unwrap();
                let at = |c: &&Call| {
                    ["Graz Kienzlkreuz", "Graz Wetzelsdorfer Straße/Burenstraße"]
                        .contains(&tt.stations[c.station.0].name.as_str())
                };
                let station = bus.calls.iter().find(at).unwrap();
                let end = bus.calls.last().unwrap();
                assert_eq!(
                    [hm(station.arrival_time()), hm(station.departure_time()), hm(end.arrival_time())],
                    [Some("22:01".to_owned()), Some("22:01".to_owned()), Some("22:22".to_owned())],
                    "{case}: left at the station, boarded there, at Hitzendorf"
                );
            }
        }
    }
}

// Origin: recorded — RNV 7 (DELFI), 16 Dec 2026, from Mannheim Paradeplatz 07:29 UTC past Mannheim Schloss and Mannheim Universität (282 m apart: one station) to Ludwigshafen Berliner Platz; Transitous plan answers queried 14 Dec 2026 10:39–10:41: Paradeplatz → Bad Dürkheim (riding through), Paradeplatz → Universität (left at Universität), Universität → Bad Dürkheim (boarding at Universität) (testdata/motis/plan_mannheim_rnv_7.json: each answer cut down to one itinerary's RNV 7 leg — `itineraries[4]` (5 legs) of each of the two Bad Dürkheim answers' 9, and `itineraries[8]` (1 leg) of the Paradeplatz → Universität answer's 18; the cut decides interning: whole, the Paradeplatz → Universität answer interns RNV 5's Universität platform, 380 m from Schloss, as a station of its own, RNV 7's Universität stop then joins it by name, and when that answer comes first Schloss and Universität are two stations, in 2 of the 6 orders). KVV's S11 971 (AVG), 16 Dec 2026, boarded at KA Hauptbahnhof (Vorplatz) 08:35 UTC and at Karlsruhe Poststraße (297 m on: one station) 08:36 UTC, on to KA Marktplatz (Pyramide U); Transitous plan answers of one search Heidelberg Bismarckplatz → KA Marktplatz, queried 14 Dec 2026, two boarding at each stop (testdata/motis/plan_karlsruhe_s11_971.json: one leg of each kind; the whole answers give one station in every order). Both files keep each leg's fields a leg is read by; review — answers riding a trip past two stops interned as one station, or boarding it at either, split that station's call in two once add_trip stopped matching by station alone (as it had since aac781a, direct commit, no PR)
#[test]
fn answers_boarding_at_either_of_two_stops_close_enough_to_be_one_station_give_one_call() {
    let answers = |text: &str| -> Vec<Itinerary> {
        let plan: serde_json::Value = serde_json::from_str(text).unwrap();
        serde_json::from_value(plan["itineraries"].clone()).unwrap()
    };
    let rnv_7 = answers(include_str!("../testdata/motis/plan_mannheim_rnv_7.json"));
    let s11 = answers(include_str!("../testdata/motis/plan_karlsruhe_s11_971.json"));
    let answer = |label: &str| match label {
        "through" => &rnv_7[0],
        "left at Universität" => &rnv_7[1],
        "boarding at Universität" => &rnv_7[2],
        "boarding at Vorplatz" => &s11[0],
        _ => &s11[1],
    };
    let hm = |t: Option<Time>| t.map_or_else(|| "-".to_owned(), |t| t.planned.strftime("%H:%M").to_string());
    // A call marked "+" stands for several stops in a row. Times in UTC.
    let past_universitat =
        ["Mannheim, Paradeplatz -/07:29", "Mannheim, Schloss 07:30/07:32 +", "Ludwigsh., B. Pl. Bf LU Mitte 07:35/-"];
    let from_vorplatz = [
        "KA Hauptbahnhof (Vorplatz) -/08:36 +",
        "Karlsruhe Augartenstraße 08:37/08:38",
        "Karlsruhe Kongresszentrum (U) 08:38/08:39",
        "KA Ettlinger Tor/Staatstheater (U) 08:40/08:40",
        "KA Marktplatz (Pyramide U) 08:41/-",
    ];
    let (through, left, boarding) = ("through", "left at Universität", "boarding at Universität");
    let (vorplatz, poststrasse) = ("boarding at Vorplatz", "boarding at Poststraße");
    // (the answers in each order, the trip's calls)
    let cases = [
        (
            vec![
                vec![through, left, boarding],
                vec![through, boarding, left],
                vec![left, through, boarding],
                vec![left, boarding, through],
                vec![boarding, through, left],
                vec![boarding, left, through],
            ],
            &past_universitat[..],
        ),
        (vec![vec![vorplatz, poststrasse], vec![poststrasse, vorplatz]], &from_vorplatz[..]),
    ];
    let mut wrong = Vec::new();
    for (orders, want) in cases {
        for order in orders {
            let itineraries: Vec<Itinerary> = order.iter().map(|&label| answer(label).clone()).collect();
            // As `build` has planner answers: the legs joined once all are in, then merged.
            let (stations, rough) = rough(&itineraries, false);
            let trips = finish(merge(&stations.list, &Boards::new(), rough.trips, Vec::new(), false));
            let calls: Vec<Vec<String>> = trips
                .iter()
                .map(|t| {
                    let call = |c: &Call| {
                        // Whichever answer is first names the station.
                        let name = match stations.list[c.station.0].name.as_str() {
                            "Mannheim, Universität" => "Mannheim, Schloss",
                            "Karlsruhe Poststraße" => "KA Hauptbahnhof (Vorplatz)",
                            name => name,
                        };
                        let several = if c.several_stops { " +" } else { "" };
                        format!("{name} {}/{}{several}", hm(c.arrival), hm(c.departure))
                    };
                    t.calls.iter().map(call).collect()
                })
                .collect();
            if calls != [want] {
                wrong.push(format!("{order:?}: {calls:#?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

// Origin: recorded — bus 150 Flensburg → Husum (Autokraft, DELFI), 21 Dec 2026, which turns off at Viöl Burmeister to Viöl ZOB and comes back past Burmeister; Transitous plan answers Flensburg → Husum, queried 14 Dec 2026 (testdata/motis/plan_flensburg_husum_bus_150.json: the whole run, Burmeister 12:03 UTC, ZOB 12:05, Burmeister 12:07) and Viöl ZOB → Viöl Burmeister, queried 15 Dec 2026 (testdata/motis/plan_viol_zob_burmeister_bus_150.json: `itineraries[0]`, the same trip ridden from ZOB to its second Burmeister visit, cut down to the fields a leg is read by); a ride to a loop's second visit vanished next to the whole run from another answer, the second visit merged into the first, add_trip matching calls by station alone since aac781a (direct commit, no PR)
#[tokio::test]
async fn a_ride_to_a_loops_second_visit_survives_the_whole_run_from_another_answer() {
    use crate::reach::{At, Limits, Network, connections};
    let answer = |text: &str| -> Itinerary {
        let plan: serde_json::Value = serde_json::from_str(text).unwrap();
        let mut itineraries: Vec<Itinerary> = serde_json::from_value(plan["itineraries"].clone()).unwrap();
        itineraries.remove(0)
    };
    let whole = answer(include_str!("../testdata/motis/plan_flensburg_husum_bus_150.json"));
    let to_second = answer(include_str!("../testdata/motis/plan_viol_zob_burmeister_bus_150.json"));
    // The search's ends where the ride's are.
    let at_place =
        |place: &Place| Stop { id: place.name.clone(), name: place.name.clone(), position: place.lat.zip(place.lon) };
    let ride = &to_second.legs[0];
    for (what, answers) in [
        ("the ride first", [to_second.clone(), whole.clone()]),
        ("the whole run first", [whole.clone(), to_second.clone()]),
    ] {
        let built = build(
            &unused_motis(),
            super::Boarders::default(),
            &answers,
            &at_place(&ride.from),
            &at_place(&ride.to),
            false,
        )
        .await;
        let tt = built.timetable;
        let [bus] = &tt.trips[..] else { panic!("{what}: {} trips", tt.trips.len()) };
        let viol: Vec<&str> = bus
            .calls
            .iter()
            .map(|c| tt.stations[c.station.0].name.as_str())
            .filter(|name| name.starts_with("Viöl"))
            .collect();
        assert_eq!(viol, ["Viöl Burmeister", "Viöl ZOB", "Viöl Burmeister", "Viöl Abzw. Hochviöl"], "{what}");
        let limits = Limits {
            at: At::Departure("2026-12-21T12:00:00Z".parse().unwrap()),
            extra: SignedDuration::from_hours(1),
            missed_by: SignedDuration::ZERO,
        };
        let found = connections(&Network::new(&tt).unwrap(), &limits).unwrap();
        let rides = found.map(|f| crate::testkit::drawn(&tt, &f.pieces.usable()));
        assert_eq!(rides, Some(vec!["Autokraft Kiel GmbH 150 (150031) Viöl ZOB-Viöl Burmeister".to_owned()]), "{what}");
    }
}

// ---------------------------------------------------------------- merge: DB runs

// Origin: feature — a DB run joins its visits across boards in sequence order, aac781a (direct commit, no PR); data invented
#[test]
fn db_run_joins_visits_across_boards_in_sequence_order() {
    let stations = db_stations(&["Mannheim Hbf", "Frankfurt(M) Süd", "Fulda", "Kassel-Wilhelmshöhe", "Hamburg Hbf"]);
    // Station indices deliberately out of route order.
    let mut visits = vec![
        (4, visit("r1", 1, "ICE 378", Some(LongDistance), "", "06:39+1")),
        (0, visit("r1", 2, "ICE 378", Some(LongDistance), "07:15+2", "07:17+2")),
        (3, visit("r1", 3, "ICE 378", Some(LongDistance), "08:21", "08:23")),
        (2, visit("r1", 4, "ICE 378", Some(LongDistance), "09:30", "")),
        (1, visit("r2", 1, "RE 7", Some(Regional), "", "07:00")),
        (3, visit("r2", 2, "RE 7", Some(Regional), "07:30", "")),
    ];
    {
        let (_, frankfurt) = &mut visits[1];
        let departure = frankfurt.departure.as_mut().expect("departs");
        departure.planned_path = vec!["Fulda".to_owned(), "Kassel-Wilhelmshöhe".to_owned(), "Hamburg Hbf".to_owned()];
        let (_, fulda) = &mut visits[2];
        fulda.departure.as_mut().expect("departs").planned_path = vec!["Kiel Hbf".to_owned()];
        let (_, last) = &mut visits[3];
        last.arrival.as_mut().expect("arrives").cancelled = true;
    }
    let trips = merge(&stations, &boards(visits), HashMap::new(), Vec::new(), false);
    assert_eq!(labels(&trips), ["ICE 378", "RE 7"]);
    let ice = &trips[0];
    assert_eq!(calls_of(ice), [(4, true), (0, true), (3, true), (2, true)]);
    assert_eq!((ice.numbers.as_slice(), ice.class), (&[378][..], Some(LongDistance)));
    // The last stop with a departure names the destination.
    assert_eq!(ice.headsign.as_deref(), Some("Kiel Hbf"));
    assert_eq!(ice.calls[1].arrival, time("07:15+2"));
    assert_eq!(ice.calls[1].departure, time("07:17+2"));
    assert_eq!(ice.calls.iter().map(|c| c.cancelled).collect::<Vec<_>>(), [false, false, false, true]);
}

// Origin: bug — a DB train turned short couldn't be left at its new end or boarded at its new start (call marked fully cancelled), 6607911 (PR #42, Flourish finding 6347); data invented
#[test]
fn a_db_train_turned_short_can_be_left_at_its_new_end_and_boarded_at_its_new_start() {
    let stations = db_stations(&["A", "B", "C", "D"]);
    let mut visits = run(
        "r1",
        "RE 70",
        Some(Regional),
        &[(0, "", "08:00"), (1, "08:10", "08:11"), (2, "08:20", "08:21"), (3, "08:30", "")],
    );
    // IRIS's short turn: cs="c" on B's <dp> alone, then on C's <ar> alone.
    visits[1].1.departure.as_mut().expect("departs").cancelled = true;
    visits[2].1.arrival.as_mut().expect("arrives").cancelled = true;
    let trips = merge(&stations, &boards(visits), HashMap::new(), Vec::new(), false);
    let calls: Vec<Vec<_>> = trips
        .iter()
        .map(|t| t.calls.iter().map(|c| (c.station.0, c.cancelled, c.arrival, c.departure)).collect())
        .collect();
    assert_eq!(
        calls,
        [
            vec![(0, false, None, time("08:00")), (1, false, time("08:10"), None)],
            vec![(2, false, None, time("08:21")), (3, false, time("08:30"), None)],
        ],
        "B: arrives, doesn't leave; C: leaves, isn't arrived at, and starts another train"
    );
    // And starts there as the board says no origin would: a change onto it counts leaving's delay
    // (review of PR #174).
    assert_eq!(
        trips.iter().map(|t| t.calls.iter().map(|c| c.starts == Some(true)).collect::<Vec<_>>()).collect::<Vec<_>>(),
        [vec![false, false], vec![true, false]]
    );
    assert_eq!(labels(&trips), ["RE 70", "RE 70"]);

    let mut both = run("r2", "RE 70", Some(Regional), &[(0, "", "09:00"), (1, "09:10", "09:11"), (2, "09:20", "")]);
    let b = &mut both[1].1;
    for e in [&mut b.arrival, &mut b.departure] {
        e.as_mut().expect("runs").cancelled = true;
    }
    let trips = merge(&stations, &boards(both), HashMap::new(), Vec::new(), false);
    assert!(
        trips[0].calls[1].cancelled && trips[0].calls[1].departure.is_some(),
        "a stop cancelled both ways is ridden through"
    );
}

// Origin: mutant — kills `||` → `&&` and dropped `!` in board_trip's `starts` (cargo-mutants on PR #174); data invented: no recorded board has a short turn, so RE 70's run is made up as above. Point: a board's origin starts unless cancelled, and so does a new start, whether its arrival is cancelled or a known end comes before it
#[test]
fn a_board_train_starts_at_its_origin_unless_cancelled_and_again_after_a_short_turn() {
    let stations = db_stations(&["A", "B", "C", "D"]);
    let stops = [(0, "", "08:00"), (1, "08:10", "08:11"), (2, "08:20", "08:21"), (3, "08:30", "")];
    let starts = |visits: Vec<(usize, Visit)>| -> Vec<Vec<(usize, bool)>> {
        merge(&stations, &boards(visits), HashMap::new(), Vec::new(), false)
            .iter()
            .map(|t| t.calls.iter().map(|c| (c.station.0, c.starts == Some(true))).collect())
            .collect()
    };
    // Its origin A, as Timetables says (no arrival): it starts there.
    let mut visits = run("r1", "RE 70", Some(Regional), &stops);
    visits[0].1.starts = true;
    assert_eq!(starts(visits.clone()), [vec![(0, true), (1, false), (2, false), (3, false)]]);
    // A cancelled both ways: no start there.
    let mut cancelled = visits.clone();
    let a = &mut cancelled[0].1;
    for e in [&mut a.arrival, &mut a.departure].into_iter().flatten() {
        e.cancelled = true;
    }
    assert!(starts(cancelled).iter().flatten().all(|&(s, starts)| s != 0 || !starts));
    // Turned at B, C's arrival not cancelled: after the known end it starts again at C.
    let mut turned = visits;
    turned[1].1.departure.as_mut().expect("departs").cancelled = true;
    assert_eq!(starts(turned), [vec![(0, true), (1, false)], vec![(2, true), (3, false)]]);
}

// Origin: bug — a DB train turned short couldn't be left at its new end or boarded at its new start (call marked fully cancelled), 6607911 (PR #42, Flourish finding 6347); data invented
#[test]
fn a_db_train_turned_short_isnt_ridden_across_the_stretch_it_doesnt_run() {
    let mut b = Builder::new();
    for name in ["A", "B", "X", "C", "D"] {
        b.station(name);
    }
    let mut visits = run(
        "r1",
        "RE 70",
        Some(Regional),
        &[(0, "", "08:00"), (1, "08:10", "08:11"), (2, "08:20", "08:21"), (3, "08:40", "08:41"), (4, "08:50", "")],
    );
    // Turned at B, X not served, started again at C.
    let cancel = |e: &mut Option<Event>| e.as_mut().expect("runs").cancelled = true;
    cancel(&mut visits[1].1.departure);
    cancel(&mut visits[2].1.arrival);
    cancel(&mut visits[2].1.departure);
    cancel(&mut visits[3].1.arrival);
    b.trips = merge(&b.stations, &boards(visits), HashMap::new(), Vec::new(), false);
    b.trip("Bus 1", &[("B", "", "08:16"), ("C", "08:30", "")]);
    let mut tt = b.build("A", "D");
    let mut ridden = |destination: usize| {
        tt.destination = StationIdx(destination);
        crate::testkit::ridden(&tt, "08:00")
    };
    assert_eq!(ridden(3), ["Bus 1 B-C", "RE 70 A-B"], "C, where the RE starts again, isn't reached on it");
    assert_eq!(ridden(4), ["Bus 1 B-C", "RE 70 A-B", "RE 70 C-D"], "nor D, past the stretch it doesn't run");
}

// Origin: bug — a DB train turned short couldn't be left at its new end or boarded at its new start (call marked fully cancelled), 6607911 (PR #42, Flourish finding 6347); data invented
#[test]
fn motis_stops_of_a_db_train_turned_short_go_where_it_runs() {
    let mut stations = db_stations(&["A", "B", "C", "D", "E", "G"]);
    // U: unknown to DB, between C and D; G: on DB's route, no board, between B and C.
    stations.push(station("U", None));
    let visits = run(
        "r1",
        "RE 70",
        Some(Regional),
        &[(0, "", "08:00"), (1, "08:10", "08:11"), (2, "08:20", "08:21"), (3, "08:30", "08:31")],
    );
    let mut visits = path_after(path_after(visits, 0, &["B", "G", "C", "D", "E"]), 3, &["E"]);
    visits[1].1.departure.as_mut().expect("departs").cancelled = true;
    visits[2].1.arrival.as_mut().expect("arrives").cancelled = true;
    let mut b = boards(visits);
    for s in 0..4 {
        cover(&mut b, s, &[(at("08:00"), Regional)]);
    }
    let motis = motis_trip(
        "RE 70",
        Some(Regional),
        &[
            (0, "", "08:00"),
            (1, "08:10", "08:11"),
            (5, "08:15", "08:16"),
            (2, "08:20", "08:21"),
            (6, "08:25", "08:26"),
            (3, "08:30", "08:31"),
            (4, "08:40", ""),
        ],
    );
    let trips = finish(merge(&stations, &b, raw(vec![("re", motis)]), Vec::new(), false));
    let calls = call_times(&trips);
    assert_eq!(
        calls,
        [
            vec![(0, None, time("08:00")), (1, time("08:10"), None)],
            vec![(2, None, time("08:21")), (3, time("08:30"), time("08:31")), (4, time("08:40"), None)],
        ],
        "nothing from the stretch between B and C (G); U as on base, E after D"
    );
}

// Origin: bug — a DB train turned short couldn't be left at its new end or boarded at its new start (call marked fully cancelled), 6607911 (PR #42, Flourish finding 6347); data invented
#[test]
fn a_db_train_turned_short_where_no_board_says_so_runs_up_to_its_new_start() {
    // Boards only at A, C and D (leg ends): no DB call says where the train ends.
    let stations = db_stations(&["A", "B", "C", "D"]);
    let mut visits = path_after(
        run("r1", "RE 70", Some(Regional), &[(0, "", "08:00"), (2, "08:20", "08:21"), (3, "08:30", "")]),
        0,
        &["B", "C", "D"],
    );
    visits[1].1.arrival.as_mut().expect("arrives").cancelled = true;
    let motis = motis_trip(
        "RE 70",
        Some(Regional),
        &[(0, "", "08:00"), (1, "08:10", "08:11"), (2, "08:20", "08:21"), (3, "08:30", "")],
    );
    let trips = finish(merge(&stations, &boards(visits), raw(vec![("re", motis)]), Vec::new(), false));
    let calls = call_times(&trips);
    assert_eq!(
        calls,
        [
            vec![(0, None, time("08:00")), (1, time("08:10"), time("08:11"))],
            vec![(2, None, time("08:21")), (3, time("08:30"), None)],
        ],
        "A to B still runs; from C it's another train"
    );
}

// Origin: bug — no board marks where a DB train turned short ends, so it was ridden past its changed route's end, c9a9f31 (PR #60, Flourish finding 6455); data invented
#[test]
fn a_db_train_turned_short_where_no_board_says_so_ends_where_its_changed_route_does() {
    // Boards only at A, C and D; A's changed route ends at B, so the train
    // doesn't reach G, a MOTIS stop between B and C.
    let stations = db_stations(&["A", "B", "G", "C", "D"]);
    let mut visits = path_after(
        run("r1", "RE 70", Some(Regional), &[(0, "", "08:00"), (3, "08:20", "08:21"), (4, "08:30", "")]),
        0,
        &["B", "G", "C", "D"],
    );
    visits[0].1.departure.as_mut().expect("departs").changed_path = Some(vec!["B".to_owned()]);
    visits[1].1.arrival.as_mut().expect("arrives").cancelled = true;
    visits[1].1.arrival.as_mut().expect("arrives").planned_path = ["A", "B", "G"].map(str::to_owned).to_vec();
    let motis = motis_trip(
        "RE 70",
        Some(Regional),
        &[(0, "", "08:00"), (1, "08:10", "08:11"), (2, "08:15", "08:16"), (3, "08:20", "08:21"), (4, "08:30", "")],
    );
    let trips = finish(merge(&stations, &boards(visits), raw(vec![("re", motis)]), Vec::new(), false));
    let calls = call_times(&trips);
    assert_eq!(
        calls,
        [
            vec![(0, None, time("08:00")), (1, time("08:10"), time("08:11"))],
            vec![(3, None, time("08:21")), (4, time("08:30"), None)],
        ],
        "A to B runs, G doesn't; from C it's another train"
    );
}

// Origin: bug — a DB train turned short with no boarded new start was ridden past its new end, 959d9bd (PR #56, Flourish finding 6453); data invented
#[test]
fn a_db_train_turned_short_without_a_boarded_new_start_isnt_ridden_past_its_new_end() {
    // Boards at A, B and D only: B says the train ends there; no board says
    // where it starts again. G and C: no board, from MOTIS.
    let stations = db_stations(&["A", "B", "G", "C", "D"]);
    let mut visits = path_after(
        run("r1", "RE 70", Some(Regional), &[(0, "", "08:00"), (1, "08:10", "08:11"), (4, "08:30", "")]),
        0,
        &["B", "G", "C", "D"],
    );
    visits[1].1.departure.as_mut().expect("departs").cancelled = true;
    let motis = motis_trip(
        "RE 70",
        Some(Regional),
        &[(0, "", "08:00"), (1, "08:10", "08:11"), (2, "08:15", "08:16"), (3, "08:20", "08:21"), (4, "08:30", "")],
    );
    let trips = finish(merge(&stations, &boards(visits), raw(vec![("re", motis)]), Vec::new(), false));
    assert_eq!(
        call_times(&trips).into_iter().next(),
        Some(vec![(0, None, time("08:00")), (1, time("08:10"), None)]),
        "A to B still runs"
    );
    assert!(
        trips.iter().all(|t| !t.calls.iter().any(|c| c.station.0 == 0) || t.calls.iter().all(|c| c.station.0 <= 1)),
        "the train from A doesn't reach G, C or D: {trips:?}"
    );
}

// Origin: bug — a DB train turned short with no boarded new start was ridden past its new end, 959d9bd (PR #56, Flourish finding 6453); data invented
#[test]
fn a_db_train_turned_short_without_a_boarded_new_start_runs_again_from_its_next_running_call() {
    // Boards at A, B, C and D: B says the train ends there; C runs, so the
    // train started again by then. G: no board, from MOTIS.
    let stations = db_stations(&["A", "B", "G", "C", "D"]);
    let mut visits = path_after(
        run(
            "r1",
            "RE 70",
            Some(Regional),
            &[(0, "", "08:00"), (1, "08:10", "08:11"), (3, "08:20", "08:21"), (4, "08:30", "")],
        ),
        0,
        &["B", "G", "C", "D"],
    );
    visits[1].1.departure.as_mut().expect("departs").cancelled = true;
    let motis = motis_trip(
        "RE 70",
        Some(Regional),
        &[(0, "", "08:00"), (1, "08:10", "08:11"), (2, "08:15", "08:16"), (3, "08:20", "08:21"), (4, "08:30", "")],
    );
    let trips = finish(merge(&stations, &boards(visits), raw(vec![("re", motis)]), Vec::new(), false));
    let calls = call_times(&trips);
    assert_eq!(
        calls,
        [
            vec![(0, None, time("08:00")), (1, time("08:10"), None)],
            vec![(3, time("08:20"), time("08:21")), (4, time("08:30"), None)],
        ],
        "A to B runs; from C it's another train, and G between isn't served"
    );
}

// Origin: bug — a DB train turned short with no boarded new start was ridden past its new end, 959d9bd (PR #56, Flourish finding 6453); data invented
#[test]
fn a_db_train_only_cut_short_ends_at_its_new_end() {
    // Boards at A and B only: B says the train ends there; it doesn't start again.
    let stations = db_stations(&["A", "B", "C", "D"]);
    let mut visits =
        path_after(run("r1", "RE 70", Some(Regional), &[(0, "", "08:00"), (1, "08:10", "08:11")]), 0, &["B", "C", "D"]);
    visits[1].1.departure.as_mut().expect("departs").cancelled = true;
    let motis = motis_trip(
        "RE 70",
        Some(Regional),
        &[(0, "", "08:00"), (1, "08:10", "08:11"), (2, "08:20", "08:21"), (3, "08:30", "")],
    );
    let trips = finish(merge(&stations, &boards(visits), raw(vec![("re", motis)]), Vec::new(), false));
    let calls = call_times(&trips);
    assert_eq!(calls, [vec![(0, None, time("08:00")), (1, time("08:10"), None)]], "nothing runs after B");
}

// Origin: bug — a DB train only cut short with no board at its new end got no gap, d38390f (PR #68, Flourish finding 6475); data invented
#[test]
fn a_db_train_only_cut_short_without_a_board_at_its_new_end_ends_where_its_changed_route_does() {
    // Boards at A and D only: A's changed route ends at B; D isn't called at.
    // B, G and C: no board, from MOTIS.
    let stations = db_stations(&["A", "B", "G", "C", "D"]);
    let mut visits =
        path_after(run("r1", "RE 70", Some(Regional), &[(0, "", "08:00"), (4, "08:30", "")]), 0, &["B", "G", "C", "D"]);
    visits[0].1.departure.as_mut().expect("departs").changed_path = Some(vec!["B".to_owned()]);
    visits[1].1.arrival.as_mut().expect("arrives").cancelled = true;
    visits[1].1.arrival.as_mut().expect("arrives").planned_path = ["A", "B", "G", "C"].map(str::to_owned).to_vec();
    let motis = motis_trip(
        "RE 70",
        Some(Regional),
        &[(0, "", "08:00"), (1, "08:10", "08:11"), (2, "08:15", "08:16"), (3, "08:20", "08:21"), (4, "08:30", "")],
    );
    let trips = finish(merge(&stations, &boards(visits), raw(vec![("re", motis)]), Vec::new(), false));
    let calls = call_times(&trips);
    assert_eq!(calls, [vec![(0, None, time("08:00")), (1, time("08:10"), time("08:11"))]], "nothing runs after B");
}

// Origin: review — hunter on #165: a cut-short train's changed route under
// Rejseplanen's names ("Bramming St.") met no station under DB's ("Bramming
// st"), so it lost every stop it still served. Recorded: IC 863's run past
// Kolding (Rejseplanen, 6 Dec 2026: Kolding St. 18:48, Vejen St. 19:01/19:02,
// Bramming St. 19:15/19:17, Esbjerg St. 19:26; here in UTC). Invented: the
// train cut short at Bramming, its Esbjerg arrival cancelled, as no
// recorded run was.
#[test]
fn a_train_cut_short_ends_where_its_changed_route_does_under_another_feeds_spelling() {
    let stations = db_stations(&["Kolding st", "Vejen st", "Bramming st", "Esbjerg st"]);
    let mut visits = path_after(
        run("r1", "IC 863", Some(LongDistance), &[(0, "", "17:48"), (3, "18:26", "")]),
        0,
        &["Vejen St.", "Bramming St.", "Esbjerg St."],
    );
    visits[0].1.departure.as_mut().expect("departs").changed_path =
        Some(vec!["Vejen St.".to_owned(), "Bramming St.".to_owned()]);
    visits[1].1.arrival.as_mut().expect("arrives").cancelled = true;
    visits[1].1.arrival.as_mut().expect("arrives").planned_path =
        ["Kolding St.", "Vejen St.", "Bramming St."].map(str::to_owned).to_vec();
    let motis = motis_trip(
        "IC 863",
        Some(LongDistance),
        &[(0, "", "17:48"), (1, "18:01", "18:02"), (2, "18:15", "18:17"), (3, "18:26", "")],
    );
    let trips = finish(merge(&stations, &boards(visits), raw(vec![("ic", motis)]), Vec::new(), false));
    let calls: Vec<Vec<usize>> = trips.iter().map(|t| t.calls.iter().map(|c| c.station.0).collect()).collect();
    assert_eq!(calls, [vec![0, 1, 2]], "runs to Bramming, not on to Esbjerg");
}

// Origin: bug — a changed route (IRIS cpth) ending at no call trimmed nothing, f434160 (PR #73, Flourish finding 6531); data invented
#[test]
fn a_db_train_only_cut_short_where_its_changed_route_ends_at_none_of_the_stations_isnt_ridden_past_it() {
    // Boards at A and D only: A's changed route ends at B, which isn't one of
    // the stations; D isn't called at. G and C: no board, from MOTIS, past B.
    let stations = db_stations(&["A", "G", "C", "D"]);
    let mut visits =
        path_after(run("r1", "RE 70", Some(Regional), &[(0, "", "08:00"), (3, "08:30", "")]), 0, &["B", "G", "C", "D"]);
    visits[0].1.departure.as_mut().expect("departs").changed_path = Some(vec!["B".to_owned()]);
    visits[1].1.arrival.as_mut().expect("arrives").cancelled = true;
    visits[1].1.arrival.as_mut().expect("arrives").planned_path = ["A", "B", "G", "C"].map(str::to_owned).to_vec();
    let motis = motis_trip(
        "RE 70",
        Some(Regional),
        &[(0, "", "08:00"), (1, "08:15", "08:16"), (2, "08:20", "08:21"), (3, "08:30", "")],
    );
    let trips = finish(merge(&stations, &boards(visits), raw(vec![("re", motis)]), Vec::new(), false));
    assert!(
        trips.iter().all(|t| !t.calls.iter().any(|c| c.station.0 == 0) || t.calls.iter().all(|c| c.station.0 == 0)),
        "the train from A doesn't reach G, C or D: {trips:?}"
    );
}

// Origin: bug — a DB train skipping its last boarded stop and running on abroad vanished; cut short, it was ridden on abroad, 41977d4 (PR #89, Flourish finding 7519); data invented
#[test]
fn a_db_train_only_cut_short_where_its_changed_route_runs_on_to_stations_db_doesnt_know_runs_to_them() {
    // Boards at A and D only: D is skipped, A's changed route runs on to L
    // and X abroad, which DB's boards don't name. L and X: from MOTIS.
    let stations = [station("A", Some("A")), station("D", Some("D")), station("L", None), station("X", None)];
    let mut visits = path_after(
        run("r1", "ICE 10", Some(LongDistance), &[(0, "", "08:00"), (1, "08:30", "08:32")]),
        0,
        &["D", "L", "X"],
    );
    visits[0].1.departure.as_mut().expect("departs").changed_path = Some(vec!["L".to_owned(), "X".to_owned()]);
    let d = &mut visits[1].1;
    for e in [&mut d.arrival, &mut d.departure].into_iter().flatten() {
        e.cancelled = true;
    }
    let motis = motis_trip(
        "ICE 10",
        Some(LongDistance),
        &[(0, "", "08:00"), (1, "08:30", "08:32"), (2, "09:00", "09:01"), (3, "09:30", "")],
    );
    let trips = finish(merge(&stations, &boards(visits), raw(vec![("ice", motis)]), Vec::new(), false));
    let calls: Vec<Vec<_>> =
        trips.iter().map(|t| t.calls.iter().map(|c| (c.station.0, c.cancelled)).collect()).collect();
    assert_eq!(calls, [vec![(0, false), (1, true), (2, false), (3, false)]], "A to L and X still runs");
}

// Origin: bug — a DB train skipping its last boarded stop and running on abroad vanished; cut short, it was ridden on abroad, 41977d4 (PR #89, Flourish finding 7519); data invented
#[test]
fn a_db_train_only_cut_short_where_its_changed_route_ends_at_a_station_isnt_ridden_on_to_stations_db_doesnt_know() {
    // Boards at A and D only: D is skipped, A's changed route ends at B; X
    // past D, abroad, isn't named by DB's boards. B and X: from MOTIS.
    let stations = [station("A", Some("A")), station("B", Some("B")), station("D", Some("D")), station("X", None)];
    let mut visits = path_after(
        run("r1", "ICE 10", Some(LongDistance), &[(0, "", "08:00"), (2, "08:30", "08:32")]),
        0,
        &["B", "D", "X"],
    );
    visits[0].1.departure.as_mut().expect("departs").changed_path = Some(vec!["B".to_owned()]);
    let d = &mut visits[1].1;
    for e in [&mut d.arrival, &mut d.departure].into_iter().flatten() {
        e.cancelled = true;
    }
    let motis = motis_trip(
        "ICE 10",
        Some(LongDistance),
        &[(0, "", "08:00"), (1, "08:10", "08:11"), (2, "08:30", "08:32"), (3, "09:30", "")],
    );
    let trips = finish(merge(&stations, &boards(visits), raw(vec![("ice", motis)]), Vec::new(), false));
    let calls: Vec<Vec<_>> =
        trips.iter().map(|t| t.calls.iter().map(|c| (c.station.0, c.cancelled)).collect()).collect();
    assert_eq!(calls, [vec![(0, false), (1, false)]], "A to B runs, nothing past B");
}

// Origin: bug — a DB train skipping its last boarded stop and running on abroad vanished; cut short, it was ridden on abroad, 41977d4 (PR #89, Flourish finding 7519); data invented
#[test]
fn a_db_train_only_cut_short_before_every_station_isnt_ridden_on_to_ones_db_doesnt_know() {
    // Boards at A and D only: D is skipped, A's changed route ends at B, which
    // isn't one of the stations. G and C: from MOTIS, past B; X past D,
    // abroad, isn't named by DB's boards: the train may reach it, but not via G and C.
    let stations = [station("A", Some("A")), station("G", Some("G")), station("C", Some("C"))]
        .into_iter()
        .chain([station("D", Some("D")), station("X", None)])
        .collect::<Vec<_>>();
    let mut visits = path_after(
        run("r1", "ICE 10", Some(LongDistance), &[(0, "", "08:00"), (3, "08:30", "08:32")]),
        0,
        &["B", "G", "C", "D", "X"],
    );
    visits[0].1.departure.as_mut().expect("departs").changed_path = Some(vec!["B".to_owned()]);
    let d = &mut visits[1].1;
    for e in [&mut d.arrival, &mut d.departure].into_iter().flatten() {
        e.cancelled = true;
    }
    d.arrival.as_mut().expect("arrives").planned_path = ["A", "B", "G", "C"].map(str::to_owned).to_vec();
    let motis = motis_trip(
        "ICE 10",
        Some(LongDistance),
        &[(0, "", "08:00"), (1, "08:15", "08:16"), (2, "08:20", "08:21"), (3, "08:30", "08:32"), (4, "09:30", "")],
    );
    let trips = finish(merge(&stations, &boards(visits), raw(vec![("ice", motis)]), Vec::new(), false));
    assert!(
        trips.iter().all(|t| !t.calls.iter().any(|c| c.station.0 == 0) || t.calls.iter().all(|c| c.station.0 == 0)),
        "the train from A doesn't reach G, C, D or X: {trips:?}"
    );
}

// Origin: bug — a DB train skipping its last boarded stop and running on abroad vanished; cut short, it was ridden on abroad, 41977d4 (PR #89, Flourish finding 7519); data invented
#[test]
fn a_db_train_only_cut_short_at_a_station_db_doesnt_know_isnt_ridden_past_it() {
    // Boards at A and D only: D is skipped, A's changed route ends at U,
    // abroad, which DB's boards don't name; nor Y past it. U and Y: from MOTIS.
    let stations = [station("A", Some("A")), station("D", Some("D")), station("U", None), station("Y", None)];
    let mut visits = path_after(
        run("r1", "ICE 10", Some(LongDistance), &[(0, "", "08:00"), (1, "08:30", "08:32")]),
        0,
        &["D", "U", "Y"],
    );
    visits[0].1.departure.as_mut().expect("departs").changed_path = Some(vec!["U".to_owned()]);
    let d = &mut visits[1].1;
    for e in [&mut d.arrival, &mut d.departure].into_iter().flatten() {
        e.cancelled = true;
    }
    let motis = motis_trip(
        "ICE 10",
        Some(LongDistance),
        &[(0, "", "08:00"), (1, "08:30", "08:32"), (2, "09:00", "09:01"), (3, "09:30", "")],
    );
    let trips = finish(merge(&stations, &boards(visits), raw(vec![("ice", motis)]), Vec::new(), false));
    let calls: Vec<Vec<_>> =
        trips.iter().map(|t| t.calls.iter().map(|c| (c.station.0, c.cancelled)).collect()).collect();
    assert_eq!(calls, [vec![(0, false), (1, true), (2, false)]], "A to U runs, nothing past U");
}

// Origin: bug — a DB train skipping its last boarded stop and running on abroad vanished; cut short, it was ridden on abroad, 41977d4 (PR #89, Flourish finding 7519); data invented
#[test]
fn a_db_train_only_cut_short_before_its_skipped_boards_isnt_ridden_on_to_stations_db_doesnt_know() {
    // Boards at A, G, C and D: A's changed route ends at B, which isn't one of
    // the stations, so G, C and D are skipped. X past D, abroad, isn't named by
    // DB's boards nor on the changed route. X: from MOTIS.
    let stations = [station("A", Some("A")), station("G", Some("G")), station("C", Some("C"))]
        .into_iter()
        .chain([station("D", Some("D")), station("X", None)])
        .collect::<Vec<_>>();
    let stops = [(0, "", "08:00"), (1, "08:15", "08:16"), (2, "08:20", "08:21"), (3, "08:30", "08:32")];
    let mut visits = path_after(run("r1", "ICE 10", Some(LongDistance), &stops), 0, &["B", "G", "C", "D", "X"]);
    visits[0].1.departure.as_mut().expect("departs").changed_path = Some(vec!["B".to_owned()]);
    for (_, v) in &mut visits[1..] {
        for e in [&mut v.arrival, &mut v.departure].into_iter().flatten() {
            e.cancelled = true;
        }
    }
    let motis = motis_trip("ICE 10", Some(LongDistance), &[&stops[..], &[(4, "09:30", "")]].concat());
    let trips = finish(merge(&stations, &boards(visits), raw(vec![("ice", motis)]), Vec::new(), false));
    assert!(
        trips.iter().all(|t| !t.calls.iter().any(|c| c.station.0 == 0) || t.calls.iter().all(|c| c.station.0 == 0)),
        "the train from A doesn't reach X: {trips:?}"
    );
}

// Origin: bug — a changed route ending back where it started (IRIS cpth), 23f5ffa (PR #73, Flourish finding 6531); data invented
#[test]
fn a_db_train_only_cut_short_where_its_changed_route_ends_back_where_it_started_runs_to_its_last_departure() {
    // Boards at B, A and D only: from A the train goes back to B, its changed
    // route ends there; B's board shows only its start, D isn't called at.
    let stations = db_stations(&["A", "B", "C", "D"]);
    let mut visits = path_after(
        run("r1", "RE 70", Some(Regional), &[(1, "", "08:00"), (0, "08:10", "08:11"), (3, "08:30", "")]),
        0,
        &["B", "D"],
    );
    visits[1].1.departure.as_mut().expect("departs").changed_path = Some(vec!["B".to_owned()]);
    visits[2].1.arrival.as_mut().expect("arrives").cancelled = true;
    visits[2].1.arrival.as_mut().expect("arrives").planned_path = ["B", "A", "B"].map(str::to_owned).to_vec();
    let trips = finish(merge(&stations, &boards(visits), raw(Vec::new()), Vec::new(), false));
    let calls = call_times(&trips);
    assert_eq!(
        calls,
        [vec![(1, None, time("08:00")), (0, time("08:10"), time("08:11"))]],
        "B to A runs: its start at B isn't where it ends"
    );
}

// Origin: bug — a DB train turned short couldn't be left at its new end or boarded at its new start (call marked fully cancelled), 6607911 (PR #42, Flourish finding 6347); data invented
#[test]
fn a_db_train_starting_late_doesnt_run_before_its_new_start() {
    // The train doesn't leave A; it starts at C. B: no board, from MOTIS.
    let stations = db_stations(&["A", "B", "C", "D"]);
    let mut visits = path_after(
        run("r1", "RE 70", Some(Regional), &[(0, "", "08:00"), (2, "08:20", "08:21"), (3, "08:30", "")]),
        0,
        &["B", "C", "D"],
    );
    visits[0].1.departure.as_mut().expect("departs").cancelled = true;
    visits[1].1.arrival.as_mut().expect("arrives").cancelled = true;
    let motis = motis_trip(
        "RE 70",
        Some(Regional),
        &[(0, "", "08:00"), (1, "08:10", "08:11"), (2, "08:20", "08:21"), (3, "08:30", "")],
    );
    let trips = finish(merge(&stations, &boards(visits), raw(vec![("re", motis)]), Vec::new(), false));
    let calls = call_times(&trips);
    assert_eq!(
        calls,
        [vec![(2, None, time("08:21")), (3, time("08:30"), None)]],
        "nothing before C, so C isn't reached on it"
    );
}

// Origin: bug — a DB train turned short couldn't be left at its new end or boarded at its new start (call marked fully cancelled), 6607911 (PR #42, Flourish finding 6347); data invented
#[test]
fn a_db_train_whose_origin_has_no_board_may_run_before_its_new_start() {
    // A and B: no board, from MOTIS; the train may run A to B, turned short at B.
    let stations = db_stations(&["A", "B", "C", "D", "X"]);
    let motis = || {
        motis_trip(
            "RE 70",
            Some(Regional),
            &[(0, "", "08:00"), (1, "08:10", "08:11"), (2, "08:20", "08:21"), (3, "08:30", "")],
        )
    };
    let stations_of = |visits: Vec<(usize, Visit)>| {
        let trips = finish(merge(&stations, &boards(visits), raw(vec![("re", motis())]), Vec::new(), false));
        trips.iter().map(|t| t.calls.iter().map(|c| c.station.0).collect()).collect::<Vec<Vec<_>>>()
    };
    let cancel = |e: &mut Option<Event>| e.as_mut().expect("event").cancelled = true;

    // C, the new start, is the first board.
    let mut visits = run("r1", "RE 70", Some(Regional), &[(2, "08:20", "08:21"), (3, "08:30", "")]);
    visits[0].1.arrival.as_mut().expect("arrives").planned_path = vec!["A".to_owned(), "B".to_owned()];
    cancel(&mut visits[0].1.arrival);
    assert_eq!(stations_of(visits), [vec![0, 1], vec![2, 3]], "A to B still runs");

    // Before C only X, cancelled both ways, has a board: still not the origin.
    let mut visits =
        run("r2", "RE 70", Some(Regional), &[(4, "08:14", "08:15"), (2, "08:20", "08:21"), (3, "08:30", "")]);
    visits[0].1.arrival.as_mut().expect("arrives").planned_path = vec!["A".to_owned(), "B".to_owned()];
    cancel(&mut visits[0].1.arrival);
    cancel(&mut visits[0].1.departure);
    cancel(&mut visits[1].1.arrival);
    assert_eq!(stations_of(visits), [vec![0, 1, 4], vec![2, 3]], "nor does a cancelled X before C say it ran nowhere");
}

// Origin: feature — a DB run's label is its majority label, aac781a (direct commit, no PR); data invented
#[test]
fn db_run_label_is_the_majority_label() {
    // (labels in sequence, expected label, expected numbers)
    let cases: [(&[&str], &str, &[u32]); 4] = [
        (&["ICE 2558", "ICE 76", "ICE 76"], "ICE 76", &[76, 2558]),
        (&["ICE 76", "ICE 2558"], "ICE 2558", &[76, 2558]),
        // Visits without a category don't vote.
        (&["5", "5", "IC 5"], "IC 5", &[5]),
        (&["7", "8"], "7", &[7, 8]),
    ];
    for (labels_in_order, expected, numbers) in cases {
        let stations: Vec<Station> = (0..labels_in_order.len()).map(|i| station(&i.to_string(), None)).collect();
        let visits = (0..).zip(labels_in_order).map(|(i, &label)| {
            let t = format!("{:02}:00", 8 + i);
            (i as usize, visit("r", i + 1, label, Some(LongDistance), &t, &t))
        });
        let trips = merge(&stations, &boards(visits), HashMap::new(), Vec::new(), false);
        assert_eq!(trips.len(), 1);
        assert_eq!((trips[0].label.as_str(), trips[0].numbers.as_slice()), (expected, numbers), "{labels_in_order:?}");
    }
}

// Origin: feature — coupled DB runs with identical calls become one train, aac781a (direct commit, no PR); data invented
#[test]
fn coupled_db_runs_with_identical_calls_become_one_train() {
    let stations = db_stations(&["A", "B", "C"]);
    let ice_774 = || run("1-774", "ICE 774", Some(LongDistance), &[(0, "", "08:00"), (1, "09:00+5", "")]);
    // (second run's calls, expected labels)
    let cases: [(&Stops<'_>, &[&str]); 4] = [
        (&[(0, "", "08:00"), (1, "09:00", "")], &["ICE 774 + ICE 2808"]),
        (&[(0, "", "08:00+3"), (1, "09:00+1", "")], &["ICE 774 + ICE 2808"]),
        (&[(0, "", "08:00"), (1, "09:01", "")], &["ICE 774", "ICE 2808"]),
        (&[(0, "", "08:00"), (1, "09:00", "09:02"), (2, "10:00", "")], &["ICE 774", "ICE 2808"]),
    ];
    for (second, expected) in cases {
        let visits = ice_774().into_iter().chain(run("2-2808", "ICE 2808", Some(LongDistance), second));
        let trips = merge(&stations, &boards(visits), HashMap::new(), Vec::new(), false);
        assert_eq!(labels(&trips), expected, "{second:?}");
        if let [one] = trips.as_slice() {
            assert_eq!(one.numbers, [774, 2808]);
            // The first run's live data stays.
            assert_eq!(one.calls[1].arrival, time("09:00+5"));
        }
    }
}

// Origin: feature — coupled runs share routes and numbers, aac781a (direct commit, no PR); data invented
#[test]
fn coupled_runs_share_their_routes_and_numbers() {
    // MOTIS knows only ICE 2808 and its stop at D, which only that run's path lists.
    let stations = db_stations(&["A", "B", "D"]);
    // Either run's trip id may sort first: the one whose route tells more too.
    for (id_774, id_2808, label) in
        [("1-774", "2-2808", "ICE 774 + ICE 2808"), ("2-774", "1-2808", "ICE 2808 + ICE 774")]
    {
        let visits = run(id_774, "ICE 774", Some(LongDistance), &[(0, "", "08:00"), (1, "09:00", "09:02")])
            .into_iter()
            .chain(path_after(
                run(id_2808, "ICE 2808", Some(LongDistance), &[(0, "", "08:00"), (1, "09:00", "09:02")]),
                1,
                &["D"],
            ));
        let motis =
            motis_trip("ICE 2808", Some(LongDistance), &[(0, "", "08:00"), (1, "09:00", "09:02"), (2, "10:00", "")]);
        let trips = merge(&stations, &boards(visits), raw(vec![("m", motis)]), Vec::new(), false);
        assert_eq!(labels(&trips), [label]);
        assert_eq!(calls_of(&trips[0]), [(0, true), (1, true), (2, false)], "{label}");
    }
}

// Origin: recorded — Hamburg Dammtor's OpenBoards boards 11:00–12:00 for 16 Dec 2026 and Transitous's `plan` Hamburg Dammtor → Sternschanze (Messe) and → Berliner Tor from 11:00 that day, queried 15 Dec 2026. As seen in searches Hamburg Hbf → Rendsburg and Hamburg Dammtor → Reinbek (16 Dec), where of the S2's stations only Dammtor had a board: every S2 pair meeting there was joined (hunter finding 7140's probe).
#[test]
fn trains_meeting_at_a_board_at_the_same_minute_in_opposite_directions_stay_two_trains() {
    // The S2 runs both ways through Dammtor every 20 minutes, the trains to
    // Altona and those to Bergedorf or Aumühle arriving and departing there
    // at the same minutes (42096 to Altona and 42097 to Aumühle at
    // 11:00/11:01). Coupled portions run the same way; these meet.
    use crate::openboards::{Board, hour_window, pair, parse};
    let plans = [
        include_str!("../testdata/motis/plan_dammtor_sternschanze.json"),
        include_str!("../testdata/motis/plan_dammtor_berliner_tor.json"),
    ]
    .map(|p| serde_json::from_str::<serde_json::Value>(p).unwrap());
    let itineraries: Vec<Itinerary> = plans
        .iter()
        .flat_map(|p| serde_json::from_value::<Vec<Itinerary>>(p["itineraries"].clone()).unwrap())
        .collect();
    let (stations, rough) = rough(&itineraries, false);
    let window = hour_window("2026-12-16T11:00:00+01:00".parse().unwrap()).unwrap();
    let departures = include_str!("../testdata/openboards/departures_8002548_261216_11.json");
    let arrivals = include_str!("../testdata/openboards/arrivals_8002548_261216_11.json");
    let mut halves = parse(departures, Board::Departures, window).unwrap().visits;
    halves.extend(parse(arrivals, Board::Arrivals, window).unwrap().visits);
    let dammtor = index_of(&stations, "Hamburg Dammtor");
    let trips = merge(
        &stations.list,
        &boards(pair(halves).into_iter().map(|v| (dammtor.0, v))),
        rough.trips,
        Vec::new(),
        false,
    );
    // Every S2 ride Transitous offers from Dammtor, on its own train: (number,
    // departure from Dammtor, where to, arrival there).
    let rides: Vec<(u32, Timestamp, String, Timestamp, String)> = plans
        .iter()
        .flat_map(|p| p["itineraries"].as_array().unwrap())
        .flat_map(|i| i["legs"].as_array().unwrap())
        .filter(|l| l["routeShortName"] == "S2")
        .map(|l| {
            let time = |f: &str| l[f].as_str().unwrap().parse::<Timestamp>().unwrap();
            let number = l["tripShortName"].as_str().unwrap().parse().unwrap();
            let to = l["to"]["name"].as_str().unwrap().to_owned();
            (number, time("startTime"), to, time("endTime"), l["headsign"].as_str().unwrap().to_owned())
        })
        .collect();
    assert_eq!(rides.len(), 14, "as recorded");
    for (number, departs, to, arrives, headsign) in rides {
        let to = index_of(&stations, &to);
        let ridden = trips.iter().find(|t| {
            t.numbers == [number]
                && t.call_at(dammtor).and_then(|c| c.departure).is_some_and(|d| d.planned == departs)
                && t.call_at(to).and_then(|c| c.arrival).is_some_and(|a| a.planned == arrives)
        });
        let s2: Vec<_> = trips.iter().filter(|t| t.label.starts_with("S2")).map(|t| &t.label).collect();
        let ridden =
            ridden.unwrap_or_else(|| panic!("S2 {number} from Dammtor {departs} to {to:?} at {arrives}: {s2:?}"));
        // Heading its own way: DB's "Hamburg-Altona(S)" for Transitous's
        // "Altona", "Hamburg-Bergedorf" for "Bergedorf".
        let heads = ridden.headsign.as_deref().unwrap_or_default();
        assert!(heads.contains(headsign.as_str()), "S2 {number} to {headsign} shown to {heads}");
    }
}

/// (station, cancelled) per call of each trip numbered `number`.
fn calls_numbered(trips: &[Trip], number: u32) -> Vec<Vec<(usize, bool)>> {
    trips
        .iter()
        .filter(|t| t.numbers.contains(&number))
        .map(|t| t.calls.iter().map(|c| (c.station.0, c.cancelled)).collect())
        .collect()
}

// Origin: bug — join_coupled joined coupled DB runs by planned times only, ignoring cancellations and gaps, 28033d2 (PR #71, Flourish finding 6568); data invented
#[test]
fn a_coupled_db_run_cancelled_throughout_doesnt_cancel_the_portion_that_runs() {
    // Boards at A, B and C; G and H: no board, from MOTIS if it knows the
    // train, under either portion's number or one of neither (by shared
    // times). The portions may part past C, each to its own end.
    let stations = db_stations(&["A", "B", "G", "H", "C"]);
    let motis_stops: &Stops<'_> =
        &[(0, "", "08:00"), (1, "09:00", "09:02"), (2, "09:20", "09:21"), (3, "09:40", "09:41"), (4, "10:00", "")];
    let all = [(0, false), (1, false), (2, false), (3, false), (4, false)];
    let cases: [(Option<&str>, &[_]); 4] = [
        (None, &[(0, false), (1, false), (4, false)]),
        (Some("ICE 2808"), &all),
        (Some("ICE 774"), &all),
        (Some("ICE 9999"), &all),
    ];
    for split in [false, true] {
        let portion = |id, label, end: &str| {
            let c = if split { "10:05" } else { "" };
            let visits =
                run(id, label, Some(LongDistance), &[(0, "", "08:00"), (1, "09:00", "09:02"), (4, "10:00", c)]);
            let to = ["B", "G", "H", "C", end];
            let visits = path_after(visits, 0, if split { &to } else { &to[..4] });
            if split { path_after(visits, 4, &[end]) } else { visits }
        };
        // Either run's trip id may sort first.
        for (cancelled_id, running_id) in [("1-774", "2-2808"), ("2-774", "1-2808")] {
            for (motis, expected) in cases {
                let mut cancelled = portion(cancelled_id, "ICE 774", "X");
                for (_, v) in &mut cancelled {
                    for e in [&mut v.arrival, &mut v.departure].into_iter().flatten() {
                        e.cancelled = true;
                    }
                }
                let visits = cancelled.into_iter().chain(portion(running_id, "ICE 2808", "Y"));
                let raw = raw(motis
                    .map(|label| ("m", motis_trip(label, Some(LongDistance), motis_stops)))
                    .into_iter()
                    .collect());
                let trips = finish(merge(&stations, &boards(visits), raw, Vec::new(), false));
                let case = format!("{cancelled_id} cancelled, MOTIS {motis:?}, parting past C: {split}");
                assert_eq!(calls_numbered(&trips, 2808), [expected], "{case}");
                // The cancelled portion isn't ridden anywhere.
                let ridden =
                    trips.iter().filter(|t| !t.numbers.contains(&2808)).flat_map(|t| &t.calls).any(|c| !c.cancelled);
                assert!(!ridden, "{case}: {trips:?}");
            }
        }
    }
}

// Origin: bug — a DB train cancelled at every board call kept its MOTIS copy's stops uncancelled, 6e43cc3 (PR #93, Flourish finding 6934); data invented
#[test]
fn a_db_train_cancelled_at_every_board_call_isnt_ridden_between_its_boards() {
    // Boards at A and B only; O, X, G, H, C and D: no board, from MOTIS,
    // which doesn't know of the cancellation. G and H lie between the
    // boards: the train runs neither into A nor out of B, so not there.
    // Before A and past B it may run, cut short or starting late.
    let stations = db_stations(&["O", "X", "A", "G", "H", "B", "C", "D"]);
    let mut visits = path_after(
        run("1-774", "ICE 774", Some(LongDistance), &[(2, "08:00", "08:02"), (5, "09:00", "09:02")]),
        2,
        &["G", "H", "B", "C", "D"],
    );
    visits = path_after(visits, 5, &["C", "D"]);
    visits[0].1.arrival.as_mut().expect("arrives").planned_path = vec!["O".to_owned(), "X".to_owned()];
    for (_, v) in &mut visits {
        for e in [&mut v.arrival, &mut v.departure].into_iter().flatten() {
            e.cancelled = true;
        }
    }
    let motis = motis_trip(
        "ICE 774",
        Some(LongDistance),
        &[
            (0, "", "06:00"),
            (1, "07:00", "07:01"),
            (2, "08:00", "08:02"),
            (3, "08:20", "08:21"),
            (4, "08:40", "08:41"),
            (5, "09:00", "09:02"),
            (6, "10:00", "10:01"),
            (7, "11:00", ""),
        ],
    );
    let trips = finish(merge(&stations, &boards(visits), raw(vec![("m", motis)]), Vec::new(), false));
    // Past B it starts again, at C at the earliest: a train of its own.
    assert_eq!(
        calls_numbered(&trips, 774),
        [vec![(0, false), (1, false), (2, true), (3, true), (4, true), (5, true)], vec![(6, false), (7, false)]]
    );
}

// Origin: bug — a DB train cancelled at every board call was still ridden from before its first board to past its last, 3572e30 (PR #118, Flourish finding 8409); data invented
#[test]
fn a_db_train_cancelled_at_every_board_call_isnt_ridden_across_its_boards() {
    // As above, with boards at A and B: the train runs neither into its first
    // board nor out of its last, so nobody rides it from X, before them, to
    // C, past them. With A's board alone, a stop cancelled both ways is only
    // skipped (`board_trip`): the train is ridden through it.
    let two: &[(usize, &str, &str)] = &[(2, "08:00", "08:02"), (5, "09:00", "09:02")];
    for (boarded, expected) in [(two, &[][..]), (&two[..1], &["ICE 774 X-C"])] {
        let mut visits =
            path_after(run("1-774", "ICE 774", Some(LongDistance), boarded), 2, &["G", "H", "B", "C", "D"]);
        visits[0].1.arrival.as_mut().expect("arrives").planned_path = vec!["O".to_owned(), "X".to_owned()];
        for (_, v) in &mut visits {
            for e in [&mut v.arrival, &mut v.departure].into_iter().flatten() {
                e.cancelled = true;
            }
        }
        let motis = motis_trip(
            "ICE 774",
            Some(LongDistance),
            &[
                (0, "", "06:00"),
                (1, "07:00", "07:01"),
                (2, "08:00", "08:02"),
                (3, "08:20", "08:21"),
                (4, "08:40", "08:41"),
                (5, "09:00", "09:02"),
                (6, "10:00", "10:01"),
                (7, "11:00", ""),
            ],
        );
        let mut b = Builder::new();
        b.stations = ["O", "X", "A", "G", "H", "B", "C", "D"].iter().map(|&n| station(n, Some(n))).collect();
        let trips = merge(&b.stations, &boards(visits), raw(vec![("m", motis)]), Vec::new(), false);
        // Running again from C, past its last board: it starts there (review of PR #174).
        let restarts: Vec<(usize, bool)> =
            trips.iter().filter_map(|t| t.calls.first()).map(|c| (c.station.0, c.starts == Some(true))).collect();
        assert_eq!(restarts.contains(&(6, true)), boarded.len() == 2, "boards {boarded:?}: {restarts:?}");
        b.trips = finish(trips);
        let tt = b.build("X", "C");
        assert_eq!(crate::testkit::ridden(&tt, "07:00"), expected, "boards {boarded:?}");
    }
}

// Origin: bug — the running coupled portion got none of the MOTIS copy's stops past the boards, d3c0cfc (PR #97, Flourish finding 7520); data invented
#[test]
fn a_coupled_db_run_cancelled_throughout_doesnt_keep_the_portion_that_runs_from_its_stops_abroad() {
    // Boards at A and B; both portions' routes go on to X, unknown to DB
    // (abroad). ICE 774 is cancelled throughout. MOTIS knows the train under
    // either portion's number or one of neither (by shared times).
    let stations = vec![station("A", Some("A")), station("B", Some("B")), station("X", None)];
    let stops: &Stops<'_> = &[(0, "", "08:00"), (1, "09:00", "09:02")];
    let portion =
        |id, label| path_after(path_after(run(id, label, Some(LongDistance), stops), 0, &["B", "X"]), 1, &["X"]);
    // Either run's trip id may sort first.
    for (cancelled_id, running_id) in [("1-774", "2-2808"), ("2-774", "1-2808")] {
        for label in ["ICE 2808", "ICE 774", "ICE 9999"] {
            let mut cancelled = portion(cancelled_id, "ICE 774");
            for (_, v) in &mut cancelled {
                for e in [&mut v.arrival, &mut v.departure].into_iter().flatten() {
                    e.cancelled = true;
                }
            }
            let visits = cancelled.into_iter().chain(portion(running_id, "ICE 2808"));
            let motis =
                motis_trip(label, Some(LongDistance), &[(0, "", "08:00"), (1, "09:00", "09:02"), (2, "10:00", "")]);
            let trips = finish(merge(&stations, &boards(visits), raw(vec![("m", motis)]), Vec::new(), false));
            let case = format!("{cancelled_id} cancelled, MOTIS {label}");
            assert_eq!(calls_numbered(&trips, 2808), [vec![(0, false), (1, false), (2, false)]], "{case}");
            let ridden =
                trips.iter().filter(|t| !t.numbers.contains(&2808)).flat_map(|t| &t.calls).any(|c| !c.cancelled);
            assert!(!ridden, "{case}: {trips:?}");
        }
    }
}

// Origin: bug — join_coupled joined coupled DB runs by planned times only, ignoring cancellations and gaps, 28033d2 (PR #71, Flourish finding 6568); data invented
#[test]
fn a_coupled_db_run_cut_short_doesnt_cut_short_the_portion_that_runs() {
    // Boards at A and D only: ICE 774's changed route at A ends at B, it
    // doesn't reach D; ICE 2808 runs on. B, G and C: no board, from MOTIS,
    // under either portion's number or one of neither (by shared times).
    // The portions may part past D, each to its own end.
    let stations = db_stations(&["A", "B", "G", "C", "D"]);
    for split in [false, true] {
        let portion = |id, label, end: &str| {
            let d = if split { "08:31" } else { "" };
            let visits = run(id, label, Some(LongDistance), &[(0, "", "08:00"), (4, "08:30", d)]);
            let to = ["B", "G", "C", "D", end];
            let visits = path_after(visits, 0, if split { &to } else { &to[..4] });
            if split { path_after(visits, 4, &[end]) } else { visits }
        };
        // Either run's trip id may sort first.
        for (short_id, running_id) in [("1-774", "2-2808"), ("2-774", "1-2808")] {
            for label in ["ICE 2808", "ICE 774", "ICE 9999"] {
                let mut short = portion(short_id, "ICE 774", "X");
                short[0].1.departure.as_mut().expect("departs").changed_path = Some(vec!["B".to_owned()]);
                let d = &mut short[1].1;
                for e in [&mut d.arrival, &mut d.departure].into_iter().flatten() {
                    e.cancelled = true;
                }
                let motis = motis_trip(
                    label,
                    Some(LongDistance),
                    &[
                        (0, "", "08:00"),
                        (1, "08:10", "08:11"),
                        (2, "08:15", "08:16"),
                        (3, "08:20", "08:21"),
                        (4, "08:30", ""),
                    ],
                );
                let visits = short.into_iter().chain(portion(running_id, "ICE 2808", "Y"));
                let trips = finish(merge(&stations, &boards(visits), raw(vec![("m", motis)]), Vec::new(), false));
                assert_eq!(
                    calls_numbered(&trips, 2808),
                    [vec![(0, false), (1, false), (2, false), (3, false), (4, false)]],
                    "{short_id} cut short, MOTIS {label}, parting past D: {split}"
                );
            }
        }
    }
}

// Origin: bug — join_coupled joined coupled DB runs by planned times only, ignoring cancellations and gaps, 28033d2 (PR #71, Flourish finding 6568); data invented
#[test]
fn a_coupled_db_run_cut_short_at_its_partners_end_isnt_ridden_past_it() {
    // ICE 774 ends at C. ICE 2808 would go on to E and F, but its departure
    // at C is cancelled. E and F: no board, from MOTIS; DB may not know
    // their names (abroad).
    for named in [true, false] {
        let stations: Vec<Station> = ["A", "B", "C", "E", "F"]
            .iter()
            .map(|&n| station(n, (named || !["E", "F"].contains(&n)).then_some(n)))
            .collect();
        // Either run's trip id may sort first.
        for (ends_id, short_id) in [("1-774", "2-2808"), ("2-774", "1-2808")] {
            let ends = run(
                ends_id,
                "ICE 774",
                Some(LongDistance),
                &[(0, "", "08:00"), (1, "09:00", "09:02"), (2, "10:00", "")],
            );
            let mut short = path_after(
                run(
                    short_id,
                    "ICE 2808",
                    Some(LongDistance),
                    &[(0, "", "08:00"), (1, "09:00", "09:02"), (2, "10:00", "10:05")],
                ),
                2,
                &["E", "F"],
            );
            short[2].1.departure.as_mut().expect("departs").cancelled = true;
            let motis = motis_trip(
                "ICE 2808",
                Some(LongDistance),
                &[
                    (0, "", "08:00"),
                    (1, "09:00", "09:02"),
                    (2, "10:00", "10:05"),
                    (3, "11:00", "11:01"),
                    (4, "12:00", ""),
                ],
            );
            let visits = ends.into_iter().chain(short);
            let trips = finish(merge(&stations, &boards(visits), raw(vec![("m", motis)]), Vec::new(), false));
            let past_c: Vec<_> =
                trips.iter().filter(|t| t.calls.iter().any(|c| c.station.0 > 2)).map(|t| &t.label).collect();
            assert!(past_c.is_empty(), "{short_id} cut short, E and F named: {named}: {past_c:?} runs past C");
        }
    }
}

// Origin: bug — join_coupled joined coupled DB runs by planned times only, ignoring cancellations and gaps, 28033d2 (PR #71, Flourish finding 6568); data invented
#[test]
fn coupled_db_runs_splitting_past_the_boards_dont_take_each_others_copies() {
    // Boards at A and B, where ICE 774 and ICE 2808 run coupled. Then 774
    // goes to C and 2808 to E, neither named by DB (abroad). One of them is
    // cut short at B: its departure there is cancelled.
    let stations = vec![station("A", Some("A")), station("B", Some("B")), station("C", None), station("E", None)];
    let stops: &Stops<'_> = &[(0, "", "08:00"), (1, "09:00", "09:02")];
    let portion = |id, label, to: &str| {
        path_after(path_after(run(id, label, Some(LongDistance), stops), 0, &["B", to]), 1, &[to])
    };
    for short in [774, 2808] {
        // Either run's trip id may sort first.
        for (id_774, id_2808) in [("1-774", "2-2808"), ("2-774", "1-2808")] {
            let mut visits = portion(id_774, "ICE 774", "C")
                .into_iter()
                .chain(portion(id_2808, "ICE 2808", "E"))
                .collect::<Vec<_>>();
            let cut = if short == 774 { id_774 } else { id_2808 };
            for (_, v) in visits.iter_mut().filter(|(s, v)| *s == 1 && v.trip == cut) {
                v.departure.as_mut().expect("departs").cancelled = true;
            }
            let motis = raw(vec![
                (
                    "m774",
                    motis_trip(
                        "ICE 774",
                        Some(LongDistance),
                        &[(0, "", "08:00"), (1, "09:00", "09:02"), (2, "10:00", "")],
                    ),
                ),
                (
                    "m2808",
                    motis_trip(
                        "ICE 2808",
                        Some(LongDistance),
                        &[(0, "", "08:00"), (1, "09:00", "09:02"), (3, "10:00", "")],
                    ),
                ),
            ]);
            let trips = finish(merge(&stations, &boards(visits), motis, Vec::new(), false));
            let (runs_on, ends) = if short == 774 { (2808, 774) } else { (774, 2808) };
            let to = if short == 774 { 3 } else { 2 };
            let case = format!("{cut} cut short");
            assert_eq!(calls_numbered(&trips, runs_on), [vec![(0, false), (1, false), (to, false)]], "{case}");
            assert_eq!(calls_numbered(&trips, ends), [vec![(0, false), (1, false)]], "{case}");
        }
    }
}

// Origin: review — hunter's review of PR #172 (a coupled portion took the other portion's departure where they part); data invented, after the coupled ICE 774 and ICE 2808 of the tests above: no recording has coupled portions parting at a station without a board where a planner's ride ends. The point: each portion keeps its own departure there, whichever trip ids sort first.
#[test]
fn coupled_portions_parting_where_a_planners_ride_ends_each_take_their_own_departure() {
    // Boards at A and B, where ICE 774 and ICE 2808 run coupled; they part at
    // P, unboarded: 774 leaves at 10:03 for C, 2808 at 10:08 for E. EFA's ride
    // on 2808 ends at P; Transitous's copies pass it, each with its departure.
    let stations: Vec<Station> = [("A", Some("A")), ("B", Some("B")), ("P", None), ("C", None), ("E", None)]
        .iter()
        .map(|&(n, b)| station(n, b))
        .collect();
    let stops: &Stops<'_> = &[(0, "", "08:00"), (1, "09:00", "09:02")];
    let portion = |id, label, to: &str| {
        path_after(path_after(run(id, label, Some(LongDistance), stops), 0, &["B", "P", to]), 1, &["P", to])
    };
    let copy = |label, departs, to| {
        motis_trip(
            label,
            Some(LongDistance),
            &[(0, "", "08:00"), (1, "09:00", "09:02"), (2, "10:00", departs), (to, "11:00", "")],
        )
    };
    let efa = motis_trip("ICE 2808", Some(LongDistance), &[(1, "", "09:02"), (2, "10:00", "")]);
    for (id_774, id_2808) in [("1-774", "2-2808"), ("2-774", "1-2808")] {
        for (m774, m2808) in [("m1-774", "m2-2808"), ("m2-774", "m1-2808")] {
            let visits = portion(id_774, "ICE 774", "C").into_iter().chain(portion(id_2808, "ICE 2808", "E"));
            let motis = raw(vec![
                ("efa:x:2808:20261024", efa.clone()),
                (m774, copy("ICE 774", "10:03", 3)),
                (m2808, copy("ICE 2808", "10:08", 4)),
            ]);
            let trips = merge(&stations, &boards(visits), motis, Vec::new(), false);
            let departs = |number: u32| -> Vec<Option<Timestamp>> {
                let at_p =
                    trips.iter().filter(|t| t.numbers.contains(&number)).filter_map(|t| t.call_at(StationIdx(2)));
                at_p.map(|c| c.departure.map(|d| d.planned)).collect()
            };
            let case = format!("{id_774}, {id_2808}, {m774}, {m2808}");
            assert_eq!(departs(774), [time("10:03").map(|t| t.planned)], "{case}");
            assert_eq!(departs(2808), [time("10:08").map(|t| t.planned)], "{case}");
        }
    }
}

// Origin: bug — coupled DB runs parting past the boards took both portions' MOTIS copies, 11cfff6 (PR #84, Flourish finding 6933); data invented
#[test]
fn coupled_db_runs_parting_past_the_boards_dont_take_each_others_copies() {
    // Boards at A and B, where ICE 774 and ICE 2808 run coupled with the
    // very same calls. Then 774 goes on to C and X, 2808 to E and Y, none
    // named by DB (abroad). No ride runs between their ends.
    let stations: Vec<Station> =
        [("A", Some("A")), ("B", Some("B")), ("C", None), ("E", None), ("X", None), ("Y", None)]
            .iter()
            .map(|&(n, b)| station(n, b))
            .collect();
    let stops: &Stops<'_> = &[(0, "", "08:00"), (1, "09:00", "09:02")];
    let portion = |id, label, tail: [&str; 2]| {
        path_after(path_after(run(id, label, Some(LongDistance), stops), 0, &["B", tail[0], tail[1]]), 1, &tail)
    };
    // Either run's trip id may sort first.
    for (id_774, id_2808) in [("1-774", "2-2808"), ("2-774", "1-2808")] {
        let visits = portion(id_774, "ICE 774", ["C", "X"]).into_iter().chain(portion(id_2808, "ICE 2808", ["E", "Y"]));
        let motis = raw(vec![
            (
                "m774",
                motis_trip(
                    "ICE 774",
                    Some(LongDistance),
                    &[(0, "", "08:00"), (1, "09:00", "09:02"), (2, "10:00", "10:01"), (4, "11:00", "")],
                ),
            ),
            (
                "m2808",
                motis_trip(
                    "ICE 2808",
                    Some(LongDistance),
                    &[(0, "", "08:00"), (1, "09:00", "09:02"), (3, "10:00", "10:01"), (5, "11:30", "")],
                ),
            ),
        ]);
        let trips = finish(merge(&stations, &boards(visits), motis, Vec::new(), false));
        let case = format!("{id_774} and {id_2808}: {:?}", labels(&trips));
        assert_eq!(calls_numbered(&trips, 774), [vec![(0, false), (1, false), (2, false), (4, false)]], "{case}");
        assert_eq!(calls_numbered(&trips, 2808), [vec![(0, false), (1, false), (3, false), (5, false)]], "{case}");
    }
}

// Origin: bug — a coupled portion took its partner's arrival at a shared end past the boards, 45344ab (PR #128, Flourish finding 9011); data invented
#[test]
fn coupled_db_runs_parting_to_one_end_each_keep_their_own_time_there() {
    // Boards at A and B, where ICE 774 and ICE 2808 run coupled with the
    // very same calls. Then 774 goes by C, 2808 by E, both to Z, none named
    // by DB (abroad): 774 reaches Z at 11:00, 2808 at 11:30. A copy may
    // carry a number neither portion has: it joins them by shared times.
    let stations: Vec<Station> = [("A", Some("A")), ("B", Some("B")), ("C", None), ("E", None), ("Z", None)]
        .iter()
        .map(|&(n, b)| station(n, b))
        .collect();
    let stops: &Stops<'_> = &[(0, "", "08:00"), (1, "09:00", "09:02")];
    let portion = |id, label, tail: [&str; 2]| {
        path_after(path_after(run(id, label, Some(LongDistance), stops), 0, &["B", tail[0], tail[1]]), 1, &tail)
    };
    let copy_774 = &[(0, "", "08:00"), (1, "09:00", "09:02"), (2, "10:00", "10:01"), (4, "11:00", "")];
    let copy_2808 = &[(0, "", "08:00"), (1, "09:00", "09:02"), (3, "10:00", "10:01"), (4, "11:30", "")];
    // Either run's trip id, and either copy's, may sort first.
    for (id_774, id_2808) in [("1-774", "2-2808"), ("2-774", "1-2808")] {
        for (m774, m2808) in [("m1", "m2"), ("m2", "m1")] {
            for (label_774, label_2808) in [("ICE 774", "ICE 2808"), ("ICE 9999", "ICE 2808"), ("ICE 774", "ICE 9999")]
            {
                let visits =
                    portion(id_774, "ICE 774", ["C", "Z"]).into_iter().chain(portion(id_2808, "ICE 2808", ["E", "Z"]));
                let motis = raw(vec![
                    (m774, motis_trip(label_774, Some(LongDistance), copy_774)),
                    (m2808, motis_trip(label_2808, Some(LongDistance), copy_2808)),
                ]);
                let trips = finish(merge(&stations, &boards(visits), motis, Vec::new(), false));
                let case = format!("{id_774}/{m774} {label_774} and {id_2808}/{m2808} {label_2808}: {trips:?}");
                let at_z = |number| -> Vec<_> {
                    trips
                        .iter()
                        .filter(|t| t.numbers.contains(&number))
                        .filter_map(|t| t.call_at(StationIdx(4)))
                        .map(|c| c.arrival.map(|t| t.planned))
                        .collect()
                };
                let ends = [vec![(0, false), (1, false), (2, false), (4, false)]];
                assert_eq!(calls_numbered(&trips, 774), ends, "{case}");
                let ends = [vec![(0, false), (1, false), (3, false), (4, false)]];
                assert_eq!(calls_numbered(&trips, 2808), ends, "{case}");
                assert_eq!(at_z(774), [Some(at("11:00"))], "{case}");
                assert_eq!(at_z(2808), [Some(at("11:30"))], "{case}");
            }
        }
    }
}

// Origin: bug — an unnamed MOTIS copy fitting both coupled portions' routes gave one the other's end time, bc229ac (PR #139, Flourish finding 9046); data invented
#[test]
fn coupled_db_runs_parting_to_one_end_each_keep_their_own_time_there_where_a_copy_fits_both() {
    // As above, but 2808's copy carries a number neither portion has and goes
    // by E under a name DB's route doesn't know: past the boards it fits both
    // portions' routes at Z only. 774's own copy names 774, so the other copy
    // is 2808's: 774 keeps its own time at Z, whichever copy goes in first.
    let stations: Vec<Station> =
        [("A", Some("A")), ("B", Some("B")), ("C", None), ("E", None), ("Z", None), ("E other name", None)]
            .iter()
            .map(|&(n, b)| station(n, b))
            .collect();
    let stops: &Stops<'_> = &[(0, "", "08:00"), (1, "09:00", "09:02")];
    let portion = |id, label, tail: [&str; 2]| {
        path_after(path_after(run(id, label, Some(LongDistance), stops), 0, &["B", tail[0], tail[1]]), 1, &tail)
    };
    let copy_774 = &[(0, "", "08:00"), (1, "09:00", "09:02"), (2, "10:00", "10:01"), (4, "11:00", "")];
    let copy_2808 = &[(0, "", "08:00"), (1, "09:00", "09:02"), (5, "10:00", "10:01"), (4, "11:30", "")];
    for (id_774, id_2808) in [("1-774", "2-2808"), ("2-774", "1-2808")] {
        for (m774, m2808) in [("m1", "m2"), ("m2", "m1")] {
            let visits =
                portion(id_774, "ICE 774", ["C", "Z"]).into_iter().chain(portion(id_2808, "ICE 2808", ["E", "Z"]));
            let motis = raw(vec![
                (m774, motis_trip("ICE 774", Some(LongDistance), copy_774)),
                (m2808, motis_trip("ICE 9999", Some(LongDistance), copy_2808)),
            ]);
            let trips = finish(merge(&stations, &boards(visits), motis, Vec::new(), false));
            let case = format!("{id_774}/{m774} and {id_2808}/{m2808}: {trips:?}");
            let at_z = |number| -> Vec<_> {
                trips
                    .iter()
                    .filter(|t| t.numbers.contains(&number))
                    .filter_map(|t| t.call_at(StationIdx(4)))
                    .map(|c| c.arrival.map(|t| t.planned))
                    .collect()
            };
            assert_eq!(calls_numbered(&trips, 774), [vec![(0, false), (1, false), (2, false), (4, false)]], "{case}");
            assert_eq!(at_z(774), [Some(at("11:00"))], "{case}");
            assert_eq!(at_z(2808), [Some(at("11:30"))], "{case}");
        }
    }
}

// Origin: bug — an unnamed MOTIS copy fitting both coupled portions' routes gave one the other's end time, bc229ac (PR #139, Flourish finding 9046); data invented
#[test]
fn coupled_db_runs_parting_to_one_end_each_keep_their_own_time_there_where_both_are_named_and_a_copy_fits_both() {
    // As above, but 2808 has a copy naming it too: a copy fitting both at Z
    // gives neither its time there, whichever copy goes in first.
    let stations: Vec<Station> =
        [("A", Some("A")), ("B", Some("B")), ("C", None), ("E", None), ("Z", None), ("E other name", None)]
            .iter()
            .map(|&(n, b)| station(n, b))
            .collect();
    let stops: &Stops<'_> = &[(0, "", "08:00"), (1, "09:00", "09:02")];
    let portion = |id, label, tail: [&str; 2]| {
        path_after(path_after(run(id, label, Some(LongDistance), stops), 0, &["B", tail[0], tail[1]]), 1, &tail)
    };
    let copy_774 = &[(0, "", "08:00"), (1, "09:00", "09:02"), (2, "10:00", "10:01"), (4, "11:00", "")];
    let copy_2808 = &[(0, "", "08:00"), (1, "09:00", "09:02"), (3, "10:00", "10:01"), (4, "11:30", "")];
    let copy_9999 = &[(0, "", "08:00"), (1, "09:00", "09:02"), (5, "10:00", "10:01"), (4, "11:30", "")];
    for (id_774, id_2808) in [("1-774", "2-2808"), ("2-774", "1-2808")] {
        for [m774, m2808, m9999] in [["m1", "m2", "m3"], ["m2", "m3", "m1"], ["m3", "m1", "m2"], ["m3", "m2", "m1"]] {
            let visits =
                portion(id_774, "ICE 774", ["C", "Z"]).into_iter().chain(portion(id_2808, "ICE 2808", ["E", "Z"]));
            let motis = raw(vec![
                (m774, motis_trip("ICE 774", Some(LongDistance), copy_774)),
                (m2808, motis_trip("ICE 2808", Some(LongDistance), copy_2808)),
                (m9999, motis_trip("ICE 9999", Some(LongDistance), copy_9999)),
            ]);
            let trips = finish(merge(&stations, &boards(visits), motis, Vec::new(), false));
            let case = format!("{id_774}/{m774} and {id_2808}/{m2808}, 9999/{m9999}: {trips:?}");
            let at_z = |number| -> Vec<_> {
                trips
                    .iter()
                    .filter(|t| t.numbers.contains(&number))
                    .filter_map(|t| t.call_at(StationIdx(4)))
                    .map(|c| c.arrival.map(|t| t.planned))
                    .collect()
            };
            assert_eq!(calls_numbered(&trips, 774), [vec![(0, false), (1, false), (2, false), (4, false)]], "{case}");
            assert_eq!(calls_numbered(&trips, 2808), [vec![(0, false), (1, false), (3, false), (4, false)]], "{case}");
            assert_eq!(at_z(774), [Some(at("11:00"))], "{case}");
            assert_eq!(at_z(2808), [Some(at("11:30"))], "{case}");
        }
    }
}

// Origin: bug — an unnamed MOTIS copy fitting both coupled portions' routes gave one the other's end time, bc229ac (PR #139, Flourish finding 9046); data invented
#[test]
fn coupled_db_portion_named_by_a_copy_stopping_short_keeps_its_end_from_an_unnamed_copy() {
    // As above, but the copy naming 774 (EFA's) ends at B, and 774's run on
    // to Z comes from a copy numbered neither, by C under a name DB's route
    // doesn't know: nothing else gives 774 its end, so it takes this one's.
    let stations: Vec<Station> =
        [("A", Some("A")), ("B", Some("B")), ("C", None), ("E", None), ("Z", None), ("C other name", None)]
            .iter()
            .map(|&(n, b)| station(n, b))
            .collect();
    let stops: &Stops<'_> = &[(0, "", "08:00"), (1, "09:00", "09:02")];
    let portion = |id, label, tail: [&str; 2]| {
        path_after(path_after(run(id, label, Some(LongDistance), stops), 0, &["B", tail[0], tail[1]]), 1, &tail)
    };
    let short_774 = &[(0, "", "08:00"), (1, "09:00", "")];
    let copy_774 = &[(0, "", "08:00"), (1, "09:00", "09:02"), (5, "10:00", "10:01"), (4, "11:00", "")];
    for (id_774, id_2808) in [("1-774", "2-2808"), ("2-774", "1-2808")] {
        let visits = portion(id_774, "ICE 774", ["C", "Z"]).into_iter().chain(portion(id_2808, "ICE 2808", ["E", "Z"]));
        let motis = raw(vec![
            ("efa:774", motis_trip("ICE 774", Some(LongDistance), short_774)),
            ("m1", motis_trip("ICE 9999", Some(LongDistance), copy_774)),
        ]);
        let trips = finish(merge(&stations, &boards(visits), motis, Vec::new(), false));
        let case = format!("{id_774} and {id_2808}: {trips:?}");
        let at_z: Vec<_> = trips
            .iter()
            .filter(|t| t.numbers.contains(&774))
            .filter_map(|t| t.call_at(StationIdx(4)))
            .map(|c| c.arrival.map(|t| t.planned))
            .collect();
        assert_eq!(at_z, [Some(at("11:00"))], "{case}");
    }
}

// ---------------------------------------------------------------- merge: MOTIS into DB

/// DB's ICE 616 at A and B; MOTIS has it at A and at E (unknown to DB, after
/// DB's last stop) shifted by `offset` minutes, under `label`.
fn merge_by_number(label: &str, offset: i64) -> Vec<Trip> {
    let stations = vec![station("A", Some("A")), station("B", Some("B")), station("E", None)];
    let visits = run("r", "ICE 616", Some(LongDistance), &[(0, "", "08:00"), (1, "09:00", "")]);
    let [start, end] = [at("08:00"), at("11:00")].map(|t| (t + minutes(offset)).strftime("%H:%M").to_string());
    let motis = motis_trip(label, Some(LongDistance), &[(0, "", start.as_str()), (2, end.as_str(), "")]);
    merge(&stations, &boards(visits), raw(vec![("m", motis)]), Vec::new(), false)
}

// Origin: feature — MOTIS trains merge into DB trains by number within an hour, aac781a (direct commit, no PR); data invented
#[test]
fn motis_merges_by_train_number_within_an_hour() {
    // (MOTIS label, offset in minutes, merged)
    let cases = [
        ("ICE 616", 0, true),
        ("ICE 616", 60, true),
        ("ICE 616", -60, true),
        ("ICE 616", 61, false),
        ("ICE 616", -61, false),
        ("ICE 617", 0, false),
    ];
    for (label, offset, merged) in cases {
        let trips = merge_by_number(label, offset);
        if merged {
            assert_eq!(labels(&trips), ["ICE 616"], "{label} {offset:+}");
            // DB's call at A stays; MOTIS adds E.
            assert_eq!(calls_of(&trips[0]), [(0, true), (1, true), (2, false)], "{label} {offset:+}");
        } else {
            assert_eq!(labels(&trips), ["ICE 616", label], "{label} {offset:+}");
            assert_eq!(calls_of(&trips[1]), [(0, false), (2, false)], "{label} {offset:+}");
        }
    }
}

// Origin: feature — MOTIS trains merge by identical times at two stations of one class, aac781a (direct commit, no PR); data invented
#[test]
fn motis_merges_by_identical_times_at_two_stations_of_the_same_class() {
    // DB's ICE 76: A 08:00, B 09:00/09:05, C 10:00. MOTIS calls it ICE 2558
    // and also stops at E (unknown to DB) at 11:00.
    let stations = vec![station("A", Some("A")), station("B", Some("B")), station("C", Some("C")), station("E", None)];
    let visits =
        || run("r", "ICE 76", Some(LongDistance), &[(0, "", "08:00"), (1, "09:00", "09:05"), (2, "10:00", "")]);
    let cases: [SameTimeCase<'_>; 7] = [
        ("two stations, 2 min off", Some(LongDistance), &[(0, "", "08:00"), (1, "09:02", "")], true),
        ("departures compared too", Some(LongDistance), &[(0, "", "07:58"), (1, "", "09:07")], true),
        ("3 min off at one of them", Some(LongDistance), &[(0, "", "08:00"), (1, "09:03", "")], false),
        ("one station only", Some(LongDistance), &[(0, "", "08:00")], false),
        ("S-Bahn on an ICE's times", Some(SBahn), &[(0, "", "08:00"), (1, "09:00", "")], false),
        (
            "regional train on an ICE's times",
            Some(Regional),
            &[(0, "", "08:00"), (1, "09:00", ""), (2, "10:00", "")],
            false,
        ),
        ("foreign train without class", None, &[(0, "", "08:00"), (1, "09:00", "")], true),
    ];
    for (name, class, stops, merged) in cases {
        let mut calls = stops.to_vec();
        calls.push((3, "11:00", ""));
        let motis = motis_trip("ICE 2558", class, &calls);
        let trips = merge(&stations, &boards(visits()), raw(vec![("m", motis)]), Vec::new(), false);
        if merged {
            assert_eq!(labels(&trips), ["ICE 76"], "{name}");
            assert_eq!(calls_of(&trips[0]), [(0, true), (1, true), (2, true), (3, false)], "{name}");
        } else {
            assert_eq!(labels(&trips), ["ICE 76", "ICE 2558"], "{name}");
            assert_eq!(trips[1].calls.len(), stops.len() + 1, "{name}: MOTIS train kept whole");
        }
    }
}

// Origin: feature — a MOTIS train merges into the train sharing most stations, aac781a (direct commit, no PR); data invented
#[test]
fn motis_merges_into_the_train_sharing_most_stations() {
    let mut stations = db_stations(&["A", "B", "C", "D"]);
    stations.push(station("E", None));
    let visits = run("1", "IC 1", Some(LongDistance), &[(0, "", "08:00"), (1, "09:00", "09:01"), (3, "11:00", "")])
        .into_iter()
        .chain(run("2", "IC 2", Some(LongDistance), &[(0, "", "08:00"), (1, "09:00", "09:01"), (2, "10:00", "")]));
    let motis = motis_trip(
        "Train",
        Some(LongDistance),
        &[(0, "", "08:00"), (1, "09:00", "09:01"), (2, "10:00", "10:01"), (4, "12:00", "")],
    );
    let trips = merge(&stations, &boards(visits), raw(vec![("m", motis)]), Vec::new(), false);
    assert_eq!(labels(&trips), ["IC 1", "IC 2"]);
    assert_eq!(trips[0].calls.len(), 3);
    assert_eq!(calls_of(&trips[1]), [(0, true), (1, true), (2, true), (4, false)]);
}

// Origin: feature — merge picks the first of equally matching twins (coverage), 223ea1b (PR #5, Flourish finding 6048); data invented
#[test]
fn motis_merges_into_the_first_of_equally_matching_trains() {
    // IC 1 and IC 2 share A and B at the same times, so MOTIS matches both at
    // two stations; the first run by id takes it, however the candidates hash.
    let mut stations = db_stations(&["A", "B", "C", "D"]);
    stations.push(station("E", None));
    for _ in 0..32 {
        let visits = run("1", "IC 1", Some(LongDistance), &[(0, "", "08:00"), (1, "09:00", "09:01"), (2, "10:00", "")])
            .into_iter()
            .chain(run("2", "IC 2", Some(LongDistance), &[(0, "", "08:00"), (1, "09:00", "09:01"), (3, "11:00", "")]));
        let motis =
            motis_trip("Train", Some(LongDistance), &[(0, "", "08:00"), (1, "09:00", "09:01"), (4, "12:00", "")]);
        let trips = merge(&stations, &boards(visits), raw(vec![("m", motis)]), Vec::new(), false);
        assert_eq!(labels(&trips), ["IC 1", "IC 2"]);
        assert_eq!(calls_of(&trips[0]), [(0, true), (1, true), (2, true), (4, false)]);
        assert_eq!(calls_of(&trips[1]), [(0, true), (1, true), (3, true)]);
    }
}

// Origin: feature — MOTIS stops join a DB train only where DB lacks them, aac781a (direct commit, no PR); data invented
#[test]
fn motis_stops_merged_into_a_db_train_only_where_db_lacks_them() {
    const MANNHEIM: usize = 0;
    const SUED: usize = 1;
    const FULDA: usize = 2;
    const FRANKFURT_HBF: usize = 3;
    const AIRPORT: usize = 4;
    const HANAU: usize = 5;
    const KASSEL: usize = 6;
    const GOETTINGEN: usize = 7;
    const HAMBURG: usize = 8;
    const COPENHAGEN: usize = 9;
    const BEFORE: usize = 10;
    let stations = vec![
        station("Mannheim Hbf", Some("Mannheim Hbf")),
        station("Frankfurt (Main) Südbahnhof", Some("Frankfurt(Main)Süd")),
        station("Fulda", Some("Fulda")),
        station("Frankfurt (Main) Hbf", Some("Frankfurt(Main)Hbf")),
        station("Frankfurt (Main) Flughafen Fernbahnhof", None),
        station("Hanau Hbf", Some("Hanau Hbf")),
        station("Kassel Bahnhof Wilhelmshöhe", Some("Kassel-Wilhelmshöhe")),
        station("Göttingen", Some("Göttingen")),
        station("Hamburg Hbf", Some("Hamburg Hbf")),
        station("København H", None),
        station("Somewhere", None),
    ];
    // DB's ICE 378: Mannheim 06:39, Frankfurt Süd 07:15, Fulda 08:21; its
    // paths name Hanau, Kassel and Göttingen, whose boards weren't fetched.
    let ice = || {
        let visits = run(
            "r",
            "ICE 378",
            Some(LongDistance),
            &[(MANNHEIM, "", "06:39"), (SUED, "07:15", "07:17"), (FULDA, "08:21", "08:23")],
        );
        let visits = path_after(visits, SUED, &["Hanau Hbf", "Fulda", "Kassel-Wilhelmshöhe", "Göttingen"]);
        path_after(visits, FULDA, &["Kassel-Wilhelmshöhe", "Göttingen"])
    };
    let cases: [StopCase<'_>; 13] = [
        ("off DB's route (MOTIS via Frankfurt Hbf)", Some(LongDistance), FRANKFURT_HBF, "07:20", &[], false),
        ("off DB's route, after its last stop", Some(LongDistance), HAMBURG, "11:00", &[], false),
        ("unknown to DB inside its span (other name)", Some(LongDistance), AIRPORT, "07:00", &[], false),
        ("unknown to DB after its span (abroad)", Some(LongDistance), COPENHAGEN, "13:00", &[], true),
        ("unknown to DB before its span", Some(LongDistance), BEFORE, "06:00", &[], true),
        // At the time of DB's first or last call it can only be that station, named differently.
        ("unknown to DB at its first call's time", Some(LongDistance), BEFORE, "06:39", &[], false),
        ("unknown to DB at its last call's time", Some(LongDistance), COPENHAGEN, "08:21", &[], false),
        ("on DB's route, no board", Some(LongDistance), HANAU, "07:40", &[], true),
        ("on DB's route after its last board", Some(LongDistance), KASSEL, "09:00", &[], true),
        (
            "board lists other long-distance trains that hour",
            Some(LongDistance),
            GOETTINGEN,
            "09:30",
            &[(at("09:00"), LongDistance)],
            false,
        ),
        (
            "board covers only regional trains",
            Some(LongDistance),
            GOETTINGEN,
            "09:30",
            &[(at("09:00"), Regional)],
            true,
        ),
        ("board covers another hour", Some(LongDistance), GOETTINGEN, "09:30", &[(at("10:00"), LongDistance)], true),
        ("MOTIS train without class is never covered", None, GOETTINGEN, "09:30", &[(at("09:00"), LongDistance)], true),
    ];
    for (name, class, extra, t, coverage, kept) in cases {
        let mut b = boards(ice());
        if !coverage.is_empty() {
            cover(&mut b, extra, coverage);
        }
        // MOTIS has Frankfurt Süd 5 minutes early; DB's time wins.
        let motis = motis_trip("ICE 378", class, &[(MANNHEIM, "", "06:39"), (SUED, "07:10", "07:12"), (extra, t, "")]);
        let trips = merge(&stations, &b, raw(vec![("m", motis)]), Vec::new(), false);
        assert_eq!(labels(&trips), ["ICE 378"], "{name}");
        let mut expected = vec![(MANNHEIM, true), (SUED, true), (FULDA, true)];
        if kept {
            expected.push((extra, false));
        }
        assert_eq!(calls_of(&trips[0]), expected, "{name}");
        assert_eq!(trips[0].calls[1].arrival, time("07:15"), "{name}");
    }
}

// Origin: feature — without route knowledge MOTIS stops are kept, aac781a (direct commit, no PR); data invented
#[test]
fn without_route_knowledge_motis_stops_are_kept() {
    // A DB train whose stations DB names nothing for (no names, no paths).
    let stations = vec![station("X", None), station("Y", None), station("Z", None)];
    let visits = run("r", "EC 8", Some(LongDistance), &[(0, "", "08:00"), (2, "10:00", "")]);
    let motis = motis_trip("EC 8", Some(LongDistance), &[(0, "", "08:00"), (1, "09:00", "09:01"), (2, "10:00", "")]);
    let trips = merge(&stations, &boards(visits), raw(vec![("m", motis)]), Vec::new(), false);
    assert_eq!(labels(&trips), ["EC 8"]);
    assert_eq!(calls_of(&trips[0]), [(0, true), (2, true), (1, false)]);
}

/// The board trains' departures at Neustadt-Böbig, merged from the recording
/// of 16 Dec 2026 (EFA's Mannheim Hbf → Neustadt-Böbig, Mannheim Hbf's
/// OpenBoards boards 13:00–14:00) and Transitous's `plan` Mannheim Hbf →
/// Neustadt (Weinstr) Hbf, with keys.
fn boebig_departures(plan: &serde_json::Value) -> Vec<(String, Option<Timestamp>)> {
    use crate::openboards::{Board, hour_window, pair, parse};
    let mut itineraries = crate::efa::parse(include_str!("../testdata/efa/trips_mannheim_boebig.json")).unwrap();
    itineraries.extend(serde_json::from_value::<Vec<Itinerary>>(plan["itineraries"].clone()).unwrap());
    let (stations, rough) = rough(&itineraries, false);
    let window = hour_window("2026-12-16T13:00:00+01:00".parse().unwrap()).unwrap();
    let departures = include_str!("../testdata/openboards/departures_8000244_261216_13.json");
    let arrivals = include_str!("../testdata/openboards/arrivals_8000244_261216_13.json");
    let mut halves = parse(departures, Board::Departures, window).unwrap().visits;
    halves.extend(parse(arrivals, Board::Arrivals, window).unwrap().visits);
    let mannheim = index_of(&stations, "Mannheim, Hauptbahnhof").0;
    let trips =
        merge(&stations.list, &boards(pair(halves).into_iter().map(|v| (mannheim, v))), rough.trips, Vec::new(), false);
    let boebig = index_of(&stations, "Neustadt, Böbig");
    let mut departs: Vec<(String, Option<Timestamp>)> = trips
        .iter()
        .filter(|t| t.calls.iter().any(|c| c.from_board))
        .filter_map(|t| Some((t.label.clone(), t.call_at(boebig)?.departure.map(|d| d.planned))))
        .collect();
    departs.sort_unstable();
    departs
}

fn plan_mannheim_neustadt() -> serde_json::Value {
    serde_json::from_str(include_str!("../testdata/motis/plan_mannheim_neustadt.json")).unwrap()
}

// Origin: review — hunter's reviews of PR #172 (a ride ending where the next copy's ride starts left the stop without a departure; then, filled without a time check, a copy 22 minutes early gave it a departure before its arrival); data invented, after hunter's probes: no recording has one copy's ride ending at an unboarded stop where another copy's ride starts, and six live searches with keys (14 Dec 2026) showed none. Invented: RE 8 with boards at A (08:00) and D (10:00), EFA's ride A → B (arrives 09:00), Transitous's B → C → D either on time (B departs 09:01, D 10:00) or 22 minutes early throughout (the 22 minutes Transitous' ICE 273 was off). The point: with no half both copies give, the copy's half is taken where it agrees with the board at the stops beside, not where it doesn't.
#[test]
fn a_board_trains_stop_where_one_copys_ride_ends_and_the_nexts_starts_takes_both_halves_if_the_copy_agrees_beside_it() {
    let stations = vec![station("A", Some("A")), station("B", None), station("C", None), station("D", Some("D"))];
    let planned = |t: Option<Time>| t.map(|t| t.planned);
    let at = |s| time(s).map(|t| t.planned);
    let cases = [
        ("on time", [(1, "", "09:01"), (2, "09:30", "09:31"), (3, "10:00", "")], at("09:01")),
        ("22 minutes early", [(1, "", "08:39"), (2, "09:08", "09:09"), (3, "09:38", "")], None),
    ];
    for (what, stops, departs) in cases {
        // A's board names the route on (the stops between are on it).
        let visits =
            path_after(run("re8", "RE 8", Some(Regional), &[(0, "", "08:00"), (3, "10:00", "")]), 0, &["B", "C", "D"]);
        let efa = motis_trip("RE 8", Some(Regional), &[(0, "", "08:00"), (1, "09:00", "")]);
        let motis = raw(vec![("efa:x:8:20261024", efa), ("m8", motis_trip("RE 8", Some(Regional), &stops))]);
        let trips = merge(&stations, &boards(visits), motis, Vec::new(), false);
        let b = trips.iter().find_map(|t| t.call_at(StationIdx(1))).expect("B is called at");
        assert_eq!((planned(b.arrival), planned(b.departure)), (at("09:00"), departs), "{what}: {trips:?}");
    }
}

/// Transitous's rides München → Tutzing on 16 Dec 2026 08:00–10:00 (local)
/// that the merged timetable lacks from München Hbf, with OpenBoards' München
/// Hbf departures `muenchen` (08:00 and 09:00) and Tutzing's arrivals, as a
/// search with those two boards merges them: DB's names, the classes each
/// hour lists but those cut short.
fn rides_missing_muenchen_tutzing(muenchen: [&str; 2]) -> Vec<String> {
    use crate::openboards::{Board, hour_window, pair, parse};
    let plan: serde_json::Value =
        serde_json::from_str(include_str!("../testdata/motis/plan_muenchen_tutzing.json")).unwrap();
    let itineraries = serde_json::from_value::<Vec<Itinerary>>(plan["itineraries"].clone()).unwrap();
    let (mut stations, rough) = rough(&itineraries, false);
    let (hbf, tutzing) = (index_of(&stations, "München Hbf"), index_of(&stations, "Tutzing"));
    stations.list[hbf.0].idents = vec![db_id("8000261", Some("München Hbf"))];
    stations.list[tutzing.0].idents = vec![db_id("8005927", Some("Tutzing"))];
    let tutzing_arrivals = [
        include_str!("../testdata/openboards/arrivals_8005927_261216_08.json"),
        include_str!("../testdata/openboards/arrivals_8005927_261216_09.json"),
    ];
    let mut b = Boards::new();
    for (station, board, answers) in [(hbf, Board::Departures, muenchen), (tutzing, Board::Arrivals, tutzing_arrivals)]
    {
        let mut halves = Vec::new();
        let mut covered = Vec::new();
        for (json, hour) in answers.into_iter().zip(["08", "09"]) {
            let start = format!("2026-12-16T{hour}:00:00+01:00").parse().unwrap();
            let answer = parse(json, board, hour_window(start).unwrap()).unwrap();
            covered.extend(
                answer.visits.iter().filter_map(|v| v.class).filter(|c| !answer.cut.contains(c)).map(|c| (start, c)),
            );
            halves.extend(answer.visits);
        }
        b.entry(station).or_default().visits = pair(halves);
        cover(&mut b, station.0, &covered);
    }
    let trips = merge(&stations.list, &b, rough.trips, Vec::new(), false);
    let by_time = |f: &str, l: &serde_json::Value| l[f].as_str().unwrap().parse::<Timestamp>().unwrap();
    let end: Timestamp = "2026-12-16T09:00:00Z".parse().unwrap();
    plan["itineraries"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|i| i["legs"].as_array().unwrap())
        .filter(|l| l["mode"] != "WALK" && by_time("endTime", l) < end)
        .filter(|l| {
            let number: u32 = l["tripShortName"].as_str().unwrap().parse().unwrap();
            !trips.iter().any(|t| {
                t.numbers.contains(&number)
                    && t.call_at(hbf).and_then(|c| c.departure).is_some_and(|d| d.planned == by_time("startTime", l))
                    && t.call_at(tutzing).and_then(|c| c.arrival).is_some_and(|a| a.planned == by_time("endTime", l))
            })
        })
        .map(|l| format!("{} {}", l["routeShortName"].as_str().unwrap(), l["startTime"].as_str().unwrap()))
        .collect()
}

// Origin: recorded — Transitous's `plan` München Hbf → Tutzing, 16 Dec 2026 from 08:00, with OpenBoards' München Hbf departures (asked for its interchange area, and for 8000261 alone with boardConfigurations NONE) and Tutzing arrivals 08:00–10:00, queried 15 Dec 2026. A search München Hbf → Tutzing (16 Dec, 08:00) found no connection: München Hbf's board, asked for 8000261 alone, lacked the trains of "München Hbf Gl.27-36" (8098261) and "München Hbf (tief)" (8098263).
#[test]
fn a_stations_board_holds_the_trains_of_its_other_db_stations() {
    // RB60, RB65 and RB6 to Tutzing leave from Gl.27-36, the S6 from the
    // S-Bahn station below (Transitous's "Hauptbahnhof (U, Tram)"): all of
    // them within the hours asked, from München Hbf.
    let area = [
        include_str!("../testdata/openboards/departures_8000261_261216_08.json"),
        include_str!("../testdata/openboards/departures_8000261_261216_09.json"),
    ];
    assert_eq!(rides_missing_muenchen_tutzing(area), Vec::<String>::new());
    // The main hall's board alone has none of them.
    let alone = [
        include_str!("../testdata/openboards/departures_8000261_261216_08_none.json"),
        include_str!("../testdata/openboards/departures_8000261_261216_09_none.json"),
    ];
    let missing = [
        "S6 2026-12-16T07:10:00Z",
        "RB60 2026-12-16T07:32:00Z",
        "RB65 2026-12-16T08:00:00Z",
        "S6 2026-12-16T08:10:00Z",
        "RB6 2026-12-16T08:32:00Z",
    ];
    assert_eq!(rides_missing_muenchen_tutzing(alone), missing);
}

// Origin: review — hunter's review of PR #177 (a part of an interchange area boarded as a station of its own got the whole area's board); data recorded: OpenBoards' departures 08:00–09:00, 16 Dec 2026, of Köln Messe/Deutz (8003368) and "Köln Messe/Deutz Gl.11-12" (8073368), each asked for its interchange area, queried 15 Dec 2026. Frankfurt Hbf's ICE 626 names Gl.11-12 on its path (testdata/openboards/departures_8000105_261206_16.json), so a search can board both.
#[test]
fn two_boarded_stations_of_one_interchange_area_list_each_train_once() {
    use crate::openboards::{Board, hour_window, pair, parse};
    let answers = [
        ("8003368", include_str!("../testdata/openboards/departures_8003368_261216_08.json")),
        ("8073368", include_str!("../testdata/openboards/departures_8073368_261216_08.json")),
    ];
    let start: Timestamp = "2026-12-16T08:00:00+01:00".parse().unwrap();
    let stations: Vec<Station> = answers.iter().map(|&(eva, _)| station(eva, Some(eva))).collect();
    let board_of = |stations: &[Station], boarded: &[usize]| {
        let mut b = Boards::new();
        for &i in boarded {
            let answer = parse(answers[i].1, Board::Departures, hour_window(start).unwrap()).unwrap();
            let covered: Vec<_> = answer.visits.iter().filter_map(|v| Some((start, v.class?))).collect();
            b.entry(StationIdx(i)).or_default().visits = pair(answer.visits);
            cover(&mut b, i, &covered);
        }
        one_board_per_stop(&mut b, stations, |_| Some(crate::db::SOURCE));
        b
    };
    let labels = |b: &Boards, i: usize| -> Vec<String> {
        let mut l: Vec<String> = b[&StationIdx(i)].visits.iter().map(Visit::label).collect();
        l.sort();
        l
    };
    // Alone, Gl.11-12's board lists the whole area's trains.
    let area = labels(&board_of(&stations, &[1]), 1);
    // Both boarded: the ICEs on Gl.11-12's, the REs and S-Bahn on the other.
    let both = board_of(&stations, &[0, 1]);
    let (main, ice) = (labels(&both, 0), labels(&both, 1));
    let mut each = [main.clone(), ice.clone()].concat();
    each.sort();
    assert_eq!(each, area, "each train once");
    assert!(ice.iter().all(|l| l.starts_with("ICE")) && ice.len() == 4, "{ice:?}");
    assert!(main.iter().all(|l| !l.starts_with("ICE")), "{main:?}");
    let covers = |i: usize, class| both[&StationIdx(i)].coverage.covers(start, class);
    assert_eq!([covers(1, LongDistance), covers(1, Regional), covers(1, SBahn)], [true, false, false]);
    assert_eq!([covers(0, LongDistance), covers(0, Regional), covers(0, SBahn)], [false, true, true]);
}

// Origin: review — hunter's review of PR #177 (the boards of one area cover different hours: a train listed only on the other board, in an hour its station's board wasn't asked for, was dropped from both); data recorded: OpenBoards' departures of Köln Messe/Deutz (8003368) 08:00–09:00 and of "Köln Messe/Deutz Gl.11-12" (8073368) 08:00–10:00, 16 Dec 2026, each asked for its interchange area, queried 15 Dec 2026. A discovered station's hours span its train's ride, a corridor station's its own.
#[test]
fn a_train_only_another_board_of_its_area_lists_stays_on_it() {
    use crate::openboards::{Board, hour_window, pair, parse};
    let boards = [
        ("8003368", vec![("08", include_str!("../testdata/openboards/departures_8003368_261216_08.json"))]),
        (
            "8073368",
            vec![
                ("08", include_str!("../testdata/openboards/departures_8073368_261216_08.json")),
                ("09", include_str!("../testdata/openboards/departures_8073368_261216_09.json")),
            ],
        ),
    ];
    let stations: Vec<Station> = boards.iter().map(|(eva, _)| station(eva, Some(eva))).collect();
    let mut b = Boards::new();
    for (i, (_, hours)) in boards.iter().enumerate() {
        let mut visits = Vec::new();
        for (hour, json) in hours {
            let start = format!("2026-12-16T{hour}:00:00+01:00").parse().unwrap();
            visits.extend(parse(json, Board::Departures, hour_window(start).unwrap()).unwrap().visits);
        }
        b.entry(StationIdx(i)).or_default().visits = pair(visits);
    }
    one_board_per_stop(&mut b, &stations, |_| Some(crate::db::SOURCE));
    let nine: Timestamp = "2026-12-16T09:00:00+01:00".parse().unwrap();
    let at_nine = |i: usize| -> Vec<String> {
        b[&StationIdx(i)]
            .visits
            .iter()
            .filter(|v| v.departure.as_ref().and_then(|e| e.planned) >= Some(nine))
            .map(Visit::label)
            .collect()
    };
    // 09:00–10:00: only Gl.11-12's board lists the area's REs and S-Bahn.
    assert_eq!(at_nine(0), Vec::<String>::new());
    let nine_on_gl = at_nine(1);
    assert!(
        nine_on_gl.iter().any(|l| l.starts_with("RE")) && nine_on_gl.iter().any(|l| l.starts_with('S')),
        "{nine_on_gl:?}"
    );
    // 08:00–09:00 as with the same hours: the REs and S-Bahn on Köln Messe/Deutz's.
    assert!(
        b[&StationIdx(1)]
            .visits
            .iter()
            .filter(|v| v.departure.as_ref().and_then(|e| e.planned) < Some(nine))
            .all(|v| v.label().starts_with("ICE"))
    );
}

// Origin: mutant — cargo-mutants on PR #177 (`||` → `&&` in Coverage::drop_moved survived: in Köln no class is on both boards); data recorded: OpenBoards' departures 08:00–09:00, 16 Dec 2026, of München Hbf (8000261) and "München Hbf Gl.27-36" (8098261), each asked for its interchange area, queried 15 Dec 2026.
#[test]
fn a_board_handing_trains_of_a_class_over_still_covers_the_class_for_its_own() {
    use crate::openboards::{Board, hour_window, pair, parse};
    let answers = [
        ("8000261", include_str!("../testdata/openboards/departures_8000261_261216_08.json")),
        ("8098261", include_str!("../testdata/openboards/departures_8098261_261216_08.json")),
    ];
    let start: Timestamp = "2026-12-16T08:00:00+01:00".parse().unwrap();
    let stations: Vec<Station> = answers.iter().map(|&(eva, _)| station(eva, Some(eva))).collect();
    let mut b = Boards::new();
    for (i, (_, json)) in answers.iter().enumerate() {
        let answer = parse(json, Board::Departures, hour_window(start).unwrap()).unwrap();
        let covered: Vec<_> = answer.visits.iter().filter_map(|v| Some((start, v.class?))).collect();
        b.entry(StationIdx(i)).or_default().visits = pair(answer.visits);
        cover(&mut b, i, &covered);
    }
    one_board_per_stop(&mut b, &stations, |_| Some(crate::db::SOURCE));
    // The main hall hands Gl.27-36's RBs over and keeps its REs; Gl.27-36
    // hands the main hall's ICEs over and keeps its own ICE.
    let covers = |i: usize, class| b[&StationIdx(i)].coverage.covers(start, class);
    assert_eq!([covers(0, Regional), covers(1, Regional), covers(0, LongDistance), covers(1, LongDistance)], [true; 4]);
}

// Origin: recorded — Mannheim Hbf → Neustadt-Böbig (EFA, vrn.de) and → Neustadt (Weinstr) Hbf (Transitous plan), 16 Dec 2026 from 13:20, with OpenBoards' Mannheim Hbf boards 13:00–14:00, queried 14 Dec 2026. As seen in a search Mannheim Paradeplatz → Bad Dürkheim, 16 Dec, where of the S1's stations only Mannheim Hbf had a board (hunter finding 6451).
#[test]
fn a_board_trains_stop_where_a_planners_ride_ends_takes_the_departure_of_a_copy_passing_it() {
    // EFA's S1 38128 and S2 38236 from Mannheim Hbf end at Neustadt-Böbig,
    // Transitous's go on to Neustadt (Weinstr) Hbf at the same minutes. Only
    // Mannheim Hbf has a board: Böbig is a planner's call in the board train,
    // and it can be boarded there.
    let at = |t: &str| Some(t.parse::<Timestamp>().unwrap());
    // 13:54 and 14:29 local, Transitous's departures.
    let expected =
        [("S1 (38128)".to_owned(), at("2026-12-16T12:54:00Z")), ("S2 (38236)".to_owned(), at("2026-12-16T13:29:00Z"))];
    assert_eq!(boebig_departures(&plan_mannheim_neustadt()), expected);
}

// Origin: review — hunter's review of PR #172 (removing `agree` from the fill left every test green); data invented in part: the recording of a_board_trains_stop_where_a_planners_ride_ends_takes_the_departure_of_a_copy_passing_it with Transitous's S1 38128 made 10 minutes late at Neustadt-Böbig (13:54 → 14:04, arrival and departure, scheduled too), as copies disagreeing there were seen in no recording nor in six live searches (14 Dec 2026). The point: with nothing saying which copy is right, the disagreeing copy gives no departure.
#[test]
fn a_board_trains_stop_where_a_planners_ride_ends_takes_no_departure_from_a_copy_disagreeing_there() {
    let mut plan = plan_mannheim_neustadt();
    let s1 = plan["itineraries"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .flat_map(|i| i["legs"].as_array_mut().unwrap())
        .find(|l| l["tripShortName"] == "038128")
        .unwrap();
    let boebig =
        s1["intermediateStops"].as_array_mut().unwrap().iter_mut().find(|s| s["name"] == "Neustadt, Böbig").unwrap();
    for field in ["arrival", "departure", "scheduledArrival", "scheduledDeparture"] {
        assert_eq!(boebig[field], "2026-12-16T12:54:00Z", "{field} as recorded");
        boebig[field] = "2026-12-16T13:04:00Z".into();
    }
    let departs = boebig_departures(&plan);
    let s1 = departs.iter().find(|(label, _)| label == "S1 (38128)");
    assert_eq!(s1, Some(&("S1 (38128)".to_owned(), None)), "{departs:?}");
}

// Origin: feature — unmerged MOTIS trains lose calls their board rules out, aac781a (direct commit, no PR); data invented
#[test]
fn a_board_trains_calls_go_in_time_order() {
    // ICE 7 on OpenBoards, 6 Dec 2026: Frankfurt(Main)Hbf 16:14/16:20 from its
    // 16:00 boards, Mannheim Hbf 16:57/17:00 from its 17:00 boards only (as a
    // search asks each station for its own hours). Mannheim's visit is a
    // departure alone, with no position in the run; Frankfurt's arrival says
    // six stops came before.
    use crate::openboards::{Board, hour_window, pair, parse};
    let board = |departures: &str, arrivals: &str, hour: &str| {
        let hour: Timestamp = hour.parse().unwrap();
        let mut halves = parse(departures, Board::Departures, hour_window(hour).unwrap()).unwrap().visits;
        halves.extend(parse(arrivals, Board::Arrivals, hour_window(hour).unwrap()).unwrap().visits);
        pair(halves).into_iter().filter(|v| v.label() == "ICE 7").collect::<Vec<_>>()
    };
    let frankfurt = board(
        include_str!("../testdata/openboards/departures_8000105_261206_16.json"),
        include_str!("../testdata/openboards/arrivals_8000105_261206_16.json"),
        "2026-12-06T16:00:00+01:00",
    );
    let mannheim = board(
        include_str!("../testdata/openboards/departures_8000244_261206_17.json"),
        include_str!("../testdata/openboards/arrivals_8000244_261206_17.json"),
        "2026-12-06T17:00:00+01:00",
    );
    assert_eq!((frankfurt.len(), mannheim.len()), (1, 1));
    assert!(frankfurt[0].seq > mannheim[0].seq, "positions alone would put Mannheim first");
    let stations = db_stations(&["Frankfurt(Main)Hbf", "Mannheim Hbf"]);
    let visits = frankfurt.into_iter().map(|v| (0, v)).chain(mannheim.into_iter().map(|v| (1, v)));
    let trips = merge(&stations, &boards(visits), HashMap::new(), Vec::new(), false);
    assert_eq!(labels(&trips), ["ICE 7"]);
    assert_eq!(calls_of(&trips[0]), [(0, true), (1, true)]);
    // OpenBoards doesn't say whether travellers may board or alight (review of
    // PR #162: it claimed they may, overriding Transitous' rules in merge).
    let unknown = Access { board: None, alight: None };
    assert!(trips[0].calls.iter().all(|c| c.access == unknown), "{:?}", trips[0].calls);
}

#[test]
fn danish_stops_are_on_a_db_trains_route_under_rejseplanens_names() {
    // IC 5762 Flensburg 18:05 → Fredericia, 6 Dec 2026. OpenBoards' Flensburg
    // board (recorded) names the stops after Flensburg "Padborg st", "Roedekro
    // st" and "Kolding st"; Transitous, whose Danish data is Rejseplanen's, and
    // Rejseplanen name them "Padborg St.", "Rødekro St.", "Kolding St.". The
    // copy's times are Rejseplanen's recorded run's.
    use crate::openboards::{Board, parse};
    let at = |s: &str| -> Timestamp { format!("2026-12-06T{s}:00+01:00").parse().unwrap() };
    let board = parse(
        include_str!("../testdata/openboards/departures_8000103_261206_18.json"),
        Board::Departures,
        (at("18:00"), at("19:00")),
    )
    .unwrap();
    let ic: Vec<_> = board.visits.into_iter().filter(|v| v.number == Some(5762)).map(|v| (0, v)).collect();
    assert_eq!(ic.len(), 1);
    let stations = db_stations(&["Flensburg", "Padborg St.", "Rødekro St.", "Kolding St."]);
    let stop = |station: usize, arrival: Option<&str>, departure: Option<&str>| Call {
        station: StationIdx(station),
        arrival: arrival.map(|a| Time { planned: at(a), actual: at(a) }),
        departure: departure.map(|d| Time { planned: at(d), actual: at(d) }),
        ..call(station, false, "", "")
    };
    let copy = Trip {
        calls: vec![
            stop(0, None, Some("18:05")),
            stop(1, Some("18:15"), Some("18:21")),
            stop(2, Some("18:40"), Some("18:41")),
            stop(3, Some("19:16"), Some("19:18")),
        ],
        ..motis_trip("IC 5762", Some(LongDistance), &[])
    };
    let trips = merge(&stations, &boards(ic), raw(vec![("m", copy)]), Vec::new(), false);
    assert_eq!(labels(&trips), ["IC 5762"]);
    assert_eq!(calls_of(&trips[0]), [(0, true), (1, false), (2, false), (3, false)]);
}

#[tokio::test]
async fn danish_stations_take_rejseplanens_boards_others_dbs() {
    // Rejseplanen's stations named "Kolding st" (DELFI's name), recorded 6 Dec
    // 2026: Kolding St., 8600083, first.
    let found = include_str!("../testdata/rejseplanen/locmatch_kolding_st.json");
    let rejseplanen = crate::testkit::serve(axum::Router::new().fallback(move || async move { found })).await;
    let rp = crate::rejseplanen::Rejseplanen::new(&rejseplanen, "t").unwrap();
    let db = crate::db::Db::new(
        "http://unused.test",
        crate::db::Credentials { client_id: "id".to_owned(), api_key: "key".to_owned() },
        "t",
    )
    .unwrap();
    // Kolding as Transitous's Rejseplanen stops name it, and as DELFI's (its
    // number DB's), at the position a search had for it (Odense St. → Kolding
    // St., 6 Dec 2026): 28 m from Rejseplanen's. Flensburg's position is rough.
    // Each as DB identified it already, at the corridor: boards asked for.
    let (kolding_eva, flensburg_eva) = ([db_id("8601318", None)], [db_id("8000103", None)]);
    let kolding = super::Spot {
        station_id: Some("dk-rejseplanen_000008600083"),
        idents: &kolding_eva,
        ..super::Spot::named("Kolding St.")
    };
    let delfi = super::Spot {
        station_id: Some("de-DELFI_000008601318"),
        position: Some((55.49084, 9.48153)),
        idents: &kolding_eva,
        ..super::Spot::named("Kolding st")
    };
    let flensburg = super::Spot {
        station_id: Some("de-DELFI_de:01001:27253"),
        position: Some((54.774, 9.437)),
        idents: &flensburg_eva,
        ..super::Spot::named("Flensburg")
    };
    let source = async |boarders: &super::Boarders<'_>, spot: super::Spot<'_>| {
        let (idents, warnings) = boarders.identify(spot).await;
        let station = Station { idents, ..station(spot.name, None) };
        let source = boarders
            .source(&station, 0)
            .map_or_else(|| "none".to_owned(), |s| format!("{} {}", boarders.sources[s.at].name(), s.id));
        (source, !warnings.missing.is_empty() || !warnings.failed.is_empty())
    };
    let both = super::Boarders::default().then(Some(&rp)).then(Some(&db));
    assert_eq!(source(&both, kolding).await, ("Rejseplanen 8600083".to_owned(), false));
    assert_eq!(source(&both, delfi).await, ("Rejseplanen 8600083".to_owned(), false), "found by name, near it");
    assert_eq!(source(&both, flensburg).await, ("DB 8000103".to_owned(), false), "not Danish: not looked up");
    // Invented: DELFI's Kolding st placed at Flensburg. Rejseplanen's Kolding
    // St. is too far away to be it: DB's board, with a warning.
    let misplaced = super::Spot { position: flensburg.position, ..delfi };
    assert_eq!(source(&both, misplaced).await, ("DB 8601318".to_owned(), true));
    let db_only = super::Boarders::default().then(Some(&db));
    assert_eq!(source(&db_only, kolding).await.0, "DB 8601318", "without Rejseplanen, DB's board as before");
    let rp_only = super::Boarders::default().then(Some(&rp));
    assert_eq!(source(&rp_only, delfi).await.0, "Rejseplanen 8600083");
    assert_eq!(source(&rp_only, flensburg).await.0, "none");
    // A stop a train passes, its board not asked for, costs no request: one
    // each for every Danish stop on the planners' legs would be many, three
    // each with Rejseplanen down.
    let asked = rp.request_count();
    let passed =
        super::BoardSource::identify(&rp, super::Spot { board: false, name: "Kolding st (passed)", ..delfi }).await;
    assert_eq!((passed, rp.request_count()), (super::Identified::Later, asked));
}

#[tokio::test]
async fn a_danish_station_whose_rejseplanen_board_fails_gets_dbs() {
    // Kolding st's Timetables plan for 7 Dec 2026, 08:00 (recorded 6 Dec:
    // RJ 383 and IC 5755). Invented: Rejseplanen refuses every request, as it
    // once refused one ("HAMM", Fredericia St., 6 Dec 2026). DB's board,
    // DB's own trains, stands in, with a warning (hunter on #165).
    let plan = include_str!("../testdata/db/plan_8601318_261207_08.xml");
    let db_base = crate::testkit::serve(axum::Router::new().fallback(move |uri: axum::http::Uri| async move {
        if uri.path() == "/timetables/v1/plan/8601318/261207/08" {
            (axum::http::StatusCode::OK, plan)
        } else {
            (axum::http::StatusCode::NOT_FOUND, "")
        }
    }))
    .await;
    let refusing = crate::testkit::serve(
        axum::Router::new().fallback(|| async { r#"{"err":"OK","svcResL":[{"meth":"StationBoard","err":"HAMM"}]}"# }),
    )
    .await;
    let db = crate::db::Db::new(
        &db_base,
        crate::db::Credentials { client_id: "id".to_owned(), api_key: "key".to_owned() },
        "t",
    )
    .unwrap();
    let rp = crate::rejseplanen::Rejseplanen::new(&refusing, "t").unwrap();
    let motis = crate::motis::Motis::new("http://127.0.0.1:9", "t").unwrap();
    let mut stations = Stations::default();
    let kolding = stations.intern(Sighting {
        name: "Kolding St.",
        idents: &[
            db_id("8601318", None),
            Ident { source: crate::rejseplanen::SOURCE, id: "8600083".to_owned(), name: None },
        ],
        motis_id: Some("dk-rejseplanen_000008600083"),
        ..Sighting::default()
    });
    let at = |s: &str| -> Timestamp { format!("2026-12-07T{s}:00+01:00").parse().unwrap() };
    let corridor = HashMap::from([(kolding, (at("08:40"), at("08:45")))]);
    let (mut discovered, mut warnings) = (Vec::new(), Vec::new());
    for rejseplanen in [Some(&rp), None] {
        warnings.clear();
        let boarders = super::Boarders::default().then(rejseplanen).then(Some(&db));
        let boards = super::fetch_boards(
            &motis,
            &boarders,
            &mut stations,
            &corridor,
            &mut super::Taken::default(),
            &mut discovered,
            &mut warnings,
        )
        .await;
        let mut labels: Vec<String> = boards[&kolding].visits.iter().map(Visit::label).collect();
        labels.sort_unstable();
        assert_eq!(labels, ["IC 5755", "RJ 383"], "{warnings:?}");
    }
    let rp = super::Boarders::default().then(Some(&rp)).then(Some(&db));
    warnings.clear();
    super::fetch_boards(
        &motis,
        &rp,
        &mut stations,
        &corridor,
        &mut super::Taken::default(),
        &mut discovered,
        &mut warnings,
    )
    .await;
    assert!(warnings.iter().any(|w| w.starts_with("Rejseplanen board 8600083") && w.contains("HAMM")), "{warnings:?}");
}

// Origin: bug — since the station table (6b8fb7d) the way to Freiburg, Berlin and others went undiscovered: routes had OpenBoards' names, idents the table's
#[tokio::test]
async fn stations_on_the_way_to_one_openboards_spells_otherwise_are_found() {
    // Mannheim Hbf's departures of 16 Dec 2026, 13:00-14:00 (recorded). Their
    // routes say "Freiburg(Breisgau) Hbf" and "Berlin Hbf", the station table
    // "Freiburg (Breisgau) Hbf" and "Berlin Hauptbahnhof". Invented: every
    // other board is empty, Timetables answers no lookup and Transitous knows
    // none of the stations.
    let departures = include_str!("../testdata/openboards/departures_8000244_261216_13.json");
    let db_base = fake_db(&[], vec![("8000244", departures.to_owned())]).await;
    let geocode = transitous_at_kolding().await;
    let motis = crate::motis::Motis::new(&geocode, "t").unwrap();
    let at = |s: &str| -> Timestamp { format!("2026-12-16T{s}:00+01:00").parse().unwrap() };
    let to_freiburg = ["Baden-Baden", "Karlsruhe Hbf", "Offenburg"].as_slice();
    let to_berlin = [
        "Berlin Südkreuz",
        "Eisenach Hbf",
        "Erfurt Hbf",
        "Frankfurt (Main) Hbf",
        "Fulda",
        "Leipzig Hbf",
        "Lutherstadt Wittenberg Hbf",
    ]
    .as_slice();
    for (end, stop_id, between) in [
        ("Freiburg (Breisgau) Hauptbahnhof", "de-DELFI_de:08311:6508", to_freiburg),
        ("Berlin Hauptbahnhof", "de-DELFI_de:11000:900003201", to_berlin),
    ] {
        let credentials = crate::db::Credentials { client_id: "id".to_owned(), api_key: "key".to_owned() };
        let db = crate::db::Db::new(&db_base, credentials, "t").unwrap();
        let mut stations = Stations::default();
        let mut corridor = HashMap::new();
        for (name, stop_id, span) in [
            ("Mannheim Hauptbahnhof", "de-DELFI_de:08222:2417", (at("13:00"), at("13:59"))),
            (end, stop_id, (at("14:00"), at("14:59"))),
        ] {
            let spot = super::Spot { stop_id: Some(stop_id), ..super::Spot::named(name) };
            let super::Identified::Found(ident) = super::BoardSource::identify(&db, spot).await else {
                panic!("DB has {name}");
            };
            let idx = stations.intern(Sighting { name, idents: &[ident], ..Sighting::default() });
            corridor.insert(idx, span);
        }
        let (mut discovered, mut warnings) = (Vec::new(), Vec::new());
        super::fetch_boards(
            &motis,
            &super::Boarders::default().then(Some(&db)),
            &mut stations,
            &corridor,
            &mut super::Taken::default(),
            &mut discovered,
            &mut warnings,
        )
        .await;
        discovered.sort_unstable();
        assert_eq!(discovered, between, "to {end}: {warnings:?}");
    }
}

// Origin: review — hunter's review of the routes' names: Bürstadt's second number is "Bürstadt (Ried)" in the station table, so routes naming it so lost the stop
#[tokio::test]
async fn a_stop_whose_second_number_has_another_name_in_the_table_stays_on_its_trains() {
    // RE 4568 leaves Mannheim Hbf 16 Dec 2026 by Lampertheim, Bürstadt
    // (8098360 there, 8000360 by its DHID) and Biblis (recorded). Invented:
    // the planner's times, and its stop id with the second number.
    use crate::openboards::{Board, hour_window, parse};
    let window = hour_window("2026-12-16T13:00:00+01:00".parse().unwrap()).unwrap();
    let departures = include_str!("../testdata/openboards/departures_8000244_261216_13.json");
    let mut visits = parse(departures, Board::Departures, window).unwrap().visits;
    visits.retain(|v| v.number == Some(4568));
    let [visit] = visits.as_slice() else { panic!("RE 4568 once: {visits:?}") };
    let departs = visit.departure.as_ref().unwrap().planned.unwrap();
    let after = |minutes| Time::new(departs.checked_add(SignedDuration::from_mins(minutes)).ok(), None);
    let credentials = crate::db::Credentials { client_id: "id".to_owned(), api_key: "key".to_owned() };
    let db = crate::db::Db::new(&fake_db(&[], Vec::new()).await, credentials, "t").unwrap();
    for buerstadt in ["de-DELFI_de:06431:416", "x_000008098360"] {
        let mut stations = Vec::new();
        for (name, stop_id) in [
            ("Mannheim Hbf", "de-DELFI_de:08222:2417"),
            ("Lampertheim", "x_000008003503"),
            ("Bürstadt", buerstadt),
            ("Biblis", "x_000008000503"),
        ] {
            let spot = super::Spot { stop_id: Some(stop_id), ..super::Spot::named(name) };
            let super::Identified::Found(ident) = super::BoardSource::identify(&db, spot).await else {
                panic!("DB has {name}");
            };
            stations.push(Station { idents: vec![ident], ..station(name, None) });
        }
        let mut copy = motis_trip("RE 4568", Some(Regional), &[(0, "", ""), (1, "", ""), (2, "", ""), (3, "", "")]);
        for (call, minutes) in copy.calls.iter_mut().zip([0, 10, 20, 30]) {
            (call.arrival, call.departure) = (after(minutes), after(minutes));
        }
        let trips = merge(&stations, &boards([(0, visit.clone())]), raw(vec![("m", copy)]), Vec::new(), false);
        let [trip] = trips.as_slice() else { panic!("one train: {trips:?}") };
        let mut called: Vec<usize> = trip.calls.iter().map(|c| c.station.0).collect();
        called.sort_unstable();
        assert_eq!(called, [0, 1, 2, 3], "Bürstadt as {buerstadt}: {:?}", stations[2].idents);
    }
}

// Origin: bug — Timetables' routes said "Köln Messe/Deutz Gl.11-12", the station's ident "Köln Messe/Deutz": a train only Graz's board lists lost its stop there, and the way there went undiscovered
#[tokio::test]
async fn a_train_from_abroad_keeps_its_stop_at_a_station_timetables_names_by_its_platforms() {
    // ICE 119 on Graz Hbf's Timetables plan of 14 Dec 2026, 19:00 (recorded).
    // Invented: ICE 118 back, the planner's copy of ICE 119 (its times but
    // Graz's), and that OpenBoards' boards are empty, Timetables answers no
    // lookup and Transitous knows none of the stations.
    let plan = r#"<timetable station='Graz Hbf'>
<s id="8056505330798593907-2612140703-34"><tl f="F" t="p" o="80" c="ICE" n="119"/><ar pt="2612141955" pp="4D-F" fb="ICE 119" ppth="Münster(Westf)Hbf|Recklinghausen Hbf|Gelsenkirchen Hbf|Essen Hbf|Duisburg Hbf|Düsseldorf Hbf|Köln Messe/Deutz Gl.11-12|Frankfurt(M) Flughafen Fernbf|Mannheim Hbf|Vaihingen(Enz)|Stuttgart Hbf|Ulm Hbf|Günzburg|Augsburg Hbf|München Hbf|München Ost|Rosenheim|Prien am Chiemsee|Traunstein|Freilassing|Salzburg Hbf|Golling-Abtenau|Bischofshofen|St. Johann im Pongau|Schwarzach-St.Veit|Bad Gastein|Mallnitz-Obervellach|Spittal-Millstätter See|Villach Hbf|Velden am Wörther See|Klagenfurt Hbf|St. Paul im Lavanttal|Weststeiermark"/></s>
<s id="1-2612141905-1"><tl f="F" t="p" o="80" c="ICE" n="118"/><dp pt="2612141905" ppth="München Hbf|Mannheim Hbf|Köln Messe/Deutz Gl.11-12|Düsseldorf Hbf"/></s>
</timetable>"#;
    let db_base = crate::testkit::serve(axum::Router::new().fallback(move |uri: axum::http::Uri| async move {
        match uri.path() {
            "/timetables/v1/plan/8100173/261214/19" => (axum::http::StatusCode::OK, plan.to_owned()),
            "/open-boards/v1/departures" => (axum::http::StatusCode::OK, openboards_answer("departures", &[], &[])),
            "/open-boards/v1/arrivals" => (axum::http::StatusCode::OK, openboards_answer("arrivals", &[], &[])),
            _ => (axum::http::StatusCode::NOT_FOUND, String::new()),
        }
    }))
    .await;
    let credentials = crate::db::Credentials { client_id: "id".to_owned(), api_key: "key".to_owned() };
    let db = crate::db::Db::new(&db_base, credentials, "t").unwrap();
    let motis = crate::motis::Motis::new(&transitous_at_kolding().await, "t").unwrap();
    let name = "Köln Messe/Deutz Bf";
    let spot = super::Spot { stop_id: Some("de-DELFI_de:05315:11901"), ..super::Spot::named(name) };
    let super::Identified::Found(ident) = super::BoardSource::identify(&db, spot).await else {
        panic!("DB has {name}");
    };
    let mut stations = Stations::default();
    let koeln = stations.intern(Sighting { name, idents: &[ident], ..Sighting::default() });
    let graz = stations.intern(Sighting {
        name: "Graz Hbf",
        idents: &[db_id("8100173", Some("Graz Hbf"))],
        ..Sighting::default()
    });
    let at = |s: &str| -> Timestamp { format!("2026-12-14T{s}:00+01:00").parse().unwrap() };
    let corridor = HashMap::from([(koeln, (at("09:44"), at("09:44"))), (graz, (at("19:05"), at("19:55")))]);
    let (mut discovered, mut warnings) = (Vec::new(), Vec::new());
    let boards = super::fetch_boards(
        &motis,
        &super::Boarders::default().then(Some(&db)),
        &mut stations,
        &corridor,
        &mut super::Taken::default(),
        &mut discovered,
        &mut warnings,
    )
    .await;
    discovered.sort_unstable();
    assert_eq!(discovered, ["Mannheim Hbf", "München Hbf"], "on ICE 118's way: {warnings:?}");

    let mut copy = motis_trip("ICE 119", Some(LongDistance), &[(koeln.0, "", ""), (graz.0, "", "")]);
    copy.calls[0].departure = Time::new(Some(at("09:44")), None);
    copy.calls[1].arrival = Time::new(Some(at("19:55")), None);
    let trips = merge(&stations.list, &boards, raw(vec![("m", copy)]), Vec::new(), false);
    let ice = trips.iter().find(|t| t.label == "ICE 119").unwrap();
    let mut called: Vec<StationIdx> = ice.calls.iter().map(|c| c.station).collect();
    called.sort_unstable();
    assert_eq!(called, [koeln, graz], "{ice:?}");
}

/// A fake DB API: station lookups by name, `Some(eva)` found and `None`
/// refused (400), other names unknown; OpenBoards' departures per EVA number
/// as given, other boards empty.
async fn fake_db(
    lookups: &'static [(&'static str, Option<&'static str>)],
    departures: Vec<(&'static str, String)>,
) -> String {
    use axum::http::StatusCode;
    let departures = std::sync::Arc::new(departures);
    let answer = move |uri: axum::http::Uri, body: String| {
        let departures = departures.clone();
        async move {
            let path = uri.path().replace("%20", " ");
            if let Some(name) = path.strip_prefix("/timetables/v1/station/") {
                return match lookups.iter().find(|(n, _)| *n == name) {
                    Some((_, Some(eva))) => (
                        StatusCode::OK,
                        format!(
                            r#"<stations><station p="" meta="" name="{name}" eva="{eva}" ds100="X" db="true"/></stations>"#
                        ),
                    ),
                    Some((_, None)) => (StatusCode::BAD_REQUEST, "refused".to_owned()),
                    None => (StatusCode::NOT_FOUND, String::new()),
                };
            }
            match path.as_str() {
                "/open-boards/v1/departures" => {
                    let listed = departures.iter().find(|(eva, _)| body.contains(&format!("\"{eva}\"")));
                    (
                        StatusCode::OK,
                        listed.map_or_else(|| openboards_answer("departures", &[], &[]), |(_, a)| a.clone()),
                    )
                }
                "/open-boards/v1/arrivals" => (StatusCode::OK, openboards_answer("arrivals", &[], &[])),
                _ => (StatusCode::NOT_FOUND, String::new()),
            }
        }
    };
    crate::testkit::serve(axum::Router::new().fallback(answer)).await
}

/// A fake Rejseplanen gate: Kolding St.'s boards and runs recorded on 6 Dec
/// 2026 (`testdata/rejseplanen/kolding_261206_18.json`) for the stations in
/// `boarded` (other stations' boards are empty), and the station lookups
/// recorded on 15 Dec 2026 for every station name in those runs
/// (`testdata/rejseplanen/locmatch_kolding_routes_261215.json`; each answer
/// trimmed to its stations' name, number, position and type).
async fn rejseplanen_at_kolding(boarded: &'static [&'static str]) -> String {
    rejseplanen_at_kolding_edited(boarded, str::to_owned).await
}

/// `rejseplanen_at_kolding` with each recorded run's answer passed through
/// `edit` (to invent a variant of a run).
async fn rejseplanen_at_kolding_edited(boarded: &'static [&'static str], edit: fn(&str) -> String) -> String {
    use std::sync::Arc;
    #[derive(serde::Deserialize)]
    struct Recorded {
        boards: HashMap<String, String>,
        journeys: HashMap<String, String>,
    }
    let mut recorded: Recorded =
        serde_json::from_str(include_str!("../testdata/rejseplanen/kolding_261206_18.json")).unwrap();
    for run in recorded.journeys.values_mut() {
        *run = edit(run);
    }
    let recorded = Arc::new(recorded);
    let found: Arc<HashMap<String, String>> = Arc::new(
        serde_json::from_str(include_str!("../testdata/rejseplanen/locmatch_kolding_routes_261215.json")).unwrap(),
    );
    let nothing = r#"{"err":"OK","svcResL":[{"meth":"LocMatch","err":"OK","res":{"match":{"locL":[]}}}]}"#;
    let empty = r#"{"err":"OK","svcResL":[{"meth":"StationBoard","err":"OK","res":{"common":{},"jnyL":[]}}]}"#;
    let answer = move |body: String| {
        let body: serde_json::Value = serde_json::from_str(&body).unwrap();
        let (meth, req) = (&body["svcReqL"][0]["meth"], &body["svcReqL"][0]["req"]);
        match meth.as_str().unwrap() {
            "LocMatch" => found.get(req["input"]["loc"]["name"].as_str().unwrap()).map_or(nothing, String::as_str),
            "StationBoard" => {
                let lid = req["stbLoc"]["lid"].as_str().unwrap();
                if boarded.iter().any(|id| lid.contains(&format!("L={id}@"))) {
                    &recorded.boards[req["type"].as_str().unwrap()]
                } else {
                    empty
                }
            }
            _ => recorded.journeys.get(req["jid"].as_str().unwrap()).map_or("", String::as_str),
        }
        .to_owned()
    };
    crate::testkit::serve(axum::Router::new().fallback(move |body: String| async move { answer(body) })).await
}

/// A fake Transitous geocoder knowing the Danish rail stations of
/// `rejseplanen_at_kolding`'s recorded lookups, each by Rejseplanen's very
/// name, at Rejseplanen's position. Invented: Transitous's answers, its ids
/// made after its Rejseplanen feed's ("dk-rejseplanen_000008600083" for
/// Kolding St.). Other names it doesn't know.
async fn transitous_at_kolding() -> String {
    let found: HashMap<String, String> =
        serde_json::from_str(include_str!("../testdata/rejseplanen/locmatch_kolding_routes_261215.json")).unwrap();
    let stops: HashMap<String, serde_json::Value> = found
        .values()
        .flat_map(|answer| {
            let answer: serde_json::Value = serde_json::from_str(answer).unwrap();
            answer["svcResL"][0]["res"]["match"]["locL"].as_array().cloned().unwrap_or_default()
        })
        .filter(|loc| loc["extId"].as_str().is_some_and(|id| id.len() == 7 && id.starts_with("860")))
        .map(|loc| {
            let (name, id) = (loc["name"].as_str().unwrap().to_owned(), loc["extId"].as_str().unwrap());
            let stop = serde_json::json!({
                "type": "STOP",
                "name": name,
                "id": format!("dk-rejseplanen_{id:0>12}"),
                "lat": loc["crd"]["y"].as_f64().unwrap() / 1e6,
                "lon": loc["crd"]["x"].as_f64().unwrap() / 1e6,
            });
            (name, stop)
        })
        .collect();
    let answer = move |axum::extract::Query(q): axum::extract::Query<HashMap<String, String>>| {
        let stop = q.get("text").and_then(|text| stops.get(text)).cloned();
        async move { serde_json::Value::Array(stop.into_iter().collect()).to_string() }
    };
    crate::testkit::serve(axum::Router::new().fallback(answer)).await
}

/// Rejseplanen's ident for a station: its number and name.
fn rp_id(number: &str, name: &str) -> Ident {
    Ident { source: crate::rejseplanen::SOURCE, id: number.to_owned(), name: Some(name.to_owned()) }
}

#[tokio::test]
async fn stations_along_a_boards_routes_are_found_by_the_routes_source() {
    // Kolding St. on Rejseplanen (recorded, `rejseplanen_at_kolding`), and
    // Flensburg on DB: IC 5765 leaves Kolding 18:43 for Flensburg by
    // Lunderskov St., Vamdrup St., Vojens St., Rødekro St., Tinglev St. and
    // Padborg St. (hunter on #165: a DB board at Kolding used to find them).
    // Rejseplanen knows each by that very name (recorded lookups), DB none
    // (invented: it answers no lookup), and Transitous has their stops
    // (`transitous_at_kolding`). Invented too: Flensburg's DB board lists one
    // train (IC 9999 at 19:30) to Kolding by "Tinglev St.", Rejseplanen's
    // spelling, and "Nowhere". A route's names are its source's, then the
    // others' at MOTIS's stop of that name: Tinglev St. on DB's route is
    // Rejseplanen's there (hunter on #180: asked about DB's bare names,
    // Rejseplanen took namesakes, "Husum St." in
    // Copenhagen for DB's Husum).
    let rejseplanen = rejseplanen_at_kolding(&["8600083"]).await;
    let departures = openboards_answer(
        "departures",
        &[openboards_entry(
            ("8000103", "2026-12-06T19:30:00+01:00"),
            ("IC", "INTERCITY_TRAIN", 9999, "2026-12-06T19:30:00+01:00"),
            ("8000103", &["8600139", "5599999"], "8601318"),
        )],
        &[("8000103", "Flensburg"), ("8600139", "Tinglev St."), ("5599999", "Nowhere"), ("8601318", "Kolding St.")],
    );
    let db_base = fake_db(&[], vec![("8000103", departures)]).await;
    let db = crate::db::Db::new(
        &db_base,
        crate::db::Credentials { client_id: "id".to_owned(), api_key: "key".to_owned() },
        "t",
    )
    .unwrap();
    let rp = crate::rejseplanen::Rejseplanen::new(&rejseplanen, "t").unwrap();
    let geocode = transitous_at_kolding().await;
    let motis = crate::motis::Motis::new(&geocode, "t").unwrap();
    let mut stations = Stations::default();
    let kolding = stations.intern(Sighting {
        name: "Kolding St.",
        idents: &[rp_id("8600083", "Kolding St.")],
        motis_id: Some("dk-rejseplanen_000008600083"),
        ..Sighting::default()
    });
    let flensburg = stations.intern(Sighting {
        name: "Flensburg",
        idents: &[db_id("8000103", Some("Flensburg"))],
        ..Sighting::default()
    });
    let at = |s: &str| -> Timestamp { format!("2026-12-06T{s}:00+01:00").parse().unwrap() };
    let corridor = HashMap::from([(kolding, (at("18:30"), at("19:00"))), (flensburg, (at("19:30"), at("20:00")))]);
    let (mut discovered, mut warnings) = (Vec::new(), Vec::new());
    let boarders = super::Boarders::default().then(Some(&rp)).then(Some(&db));
    let boards = super::fetch_boards(
        &motis,
        &boarders,
        &mut stations,
        &corridor,
        &mut super::Taken::default(),
        &mut discovered,
        &mut warnings,
    )
    .await;
    discovered.sort_unstable();
    assert_eq!(
        discovered,
        ["Lunderskov St.", "Padborg St.", "Rødekro St.", "Tinglev St.", "Vamdrup St.", "Vojens St."],
        "{warnings:?}"
    );
    let tinglev = stations.list.iter().position(|s| s.name == "Tinglev St.").unwrap();
    assert_eq!(stations.list[tinglev].id(crate::rejseplanen::SOURCE), Some("8600097"));
    assert!(boards.contains_key(&StationIdx(tinglev)));
    warnings.sort_unstable();
    assert_eq!(warnings, ["DB has no station named Nowhere"]);
    // Rejseplanen's "Flensburg St." (8600313, recorded for "Flensburg") is
    // DB's Flensburg, but Rejseplanen lists only the Danish operators' trains
    // there: DB's board, also where Transitous's stop for it comes from
    // Rejseplanen's feed (invented id after that feed's, whose digits are
    // Rejseplanen's number: hunter on #180).
    for motis_id in [None, Some("dk-rejseplanen_000008600313")] {
        let idents = [db_id("8000103", Some("Flensburg")), rp_id("8600313", "Flensburg St.")];
        let idents = idents.into_iter().chain(motis_id.map(transitous_id)).collect();
        let flensburg = Station { idents, ..station("Flensburg", None) };
        let at_flensburg = boarders.source(&flensburg, 0).unwrap();
        assert_eq!((boarders.sources[at_flensburg.at].name(), at_flensburg.id.as_str()), ("DB", "8000103"));
    }
}

// Origin: bug — DB's routes say "Kolding st", the boarded station Rejseplanen's "Kolding St." alone, so no station on the way was found (deferred from PR #198)
#[tokio::test]
async fn danish_stops_on_dbs_routes_are_found_by_rejseplanens_name() {
    // IC 5762 leaves Flensburg 18:05 for Fredericia by "Padborg st" ...
    // "Kolding st" (OpenBoards' board, recorded 6 Dec 2026). Kolding St. has
    // Rejseplanen's ident only, as where Timetables can't be asked; its board
    // is empty (invented).
    let departures = include_str!("../testdata/openboards/departures_8000103_261206_18.json");
    let db_base = fake_db(&[], vec![("8000103", departures.to_owned())]).await;
    let credentials = crate::db::Credentials { client_id: "id".to_owned(), api_key: "key".to_owned() };
    let db = crate::db::Db::new(&db_base, credentials, "t").unwrap();
    let rp = crate::rejseplanen::Rejseplanen::new(&rejseplanen_at_kolding(&[]).await, "t").unwrap();
    let motis = crate::motis::Motis::new(&transitous_at_kolding().await, "t").unwrap();
    let mut stations = Stations::default();
    let flensburg = stations.intern(Sighting {
        name: "Flensburg",
        idents: &[db_id("8000103", Some("Flensburg"))],
        ..Sighting::default()
    });
    let kolding = stations.intern(Sighting {
        name: "Kolding St.",
        idents: &[rp_id("8600083", "Kolding St.")],
        motis_id: Some("dk-rejseplanen_000008600083"),
        ..Sighting::default()
    });
    let at = |s: &str| -> Timestamp { format!("2026-12-06T{s}:00+01:00").parse().unwrap() };
    let corridor = HashMap::from([(flensburg, (at("18:00"), at("18:59"))), (kolding, (at("18:30"), at("20:00")))]);
    let (mut discovered, mut warnings) = (Vec::new(), Vec::new());
    super::fetch_boards(
        &motis,
        &super::Boarders::default().then(Some(&rp)).then(Some(&db)),
        &mut stations,
        &corridor,
        &mut super::Taken::default(),
        &mut discovered,
        &mut warnings,
    )
    .await;
    discovered.sort_unstable();
    assert_eq!(
        discovered,
        ["Lunderskov st", "Padborg st", "Roedekro st", "Tinglev st", "Vamdrup st", "Vojens st"],
        "{warnings:?}"
    );
}

/// A fake `source` (DB) knowing any station, by the station table's number or
/// its name as one, and listing at each board's id at most one train; it keeps
/// what was asked.
struct Listed {
    source: &'static str,
    visits: HashMap<&'static str, Visit>,
    asked: std::sync::Mutex<Vec<(String, Vec<Timestamp>)>>,
}
impl super::BoardSource for Listed {
    fn name(&self) -> &'static str {
        self.source
    }
    fn identify<'a>(&'a self, place: super::Spot<'a>) -> super::BoxFuture<'a, super::Identified> {
        let eva = crate::db_stations::by_name(place.name).map_or(place.name, |s| s.eva);
        let ident = Ident { source: self.source, ..db_id(eva, Some(place.name)) };
        Box::pin(async move { super::Identified::Found(ident) })
    }
    fn board<'a>(&'a self, ask: &'a super::Ask<'a>) -> super::BoxFuture<'a, Result<Board, super::Unboarded>> {
        self.asked.lock().unwrap().push((ask.id.to_owned(), ask.hours.to_vec()));
        let visits = self.visits.get(ask.id).cloned().into_iter().collect();
        Box::pin(async { Ok(Board { visits, ..Board::default() }) })
    }
}

// Origin: feature — exact names go before folded ones on routes (with the fix above); data invented but for the stations' names
#[tokio::test]
async fn a_routes_exact_name_goes_before_another_stations_alike() {
    // Husum and Copenhagen's Husum St., told apart by their numbers (the
    // latter's invented), are both boarded, and alike but for "St.". A train
    // leaves Flensburg 10:00 by Jübek for "Husum", arriving 14:00: Jübek's
    // board is asked until then, not for the one hour taken where the next
    // station's board doesn't list the train.
    let mut leaving = visit("r", 1, "IC 1", Some(LongDistance), "", "10:00");
    leaving.departure.as_mut().unwrap().planned_path = vec!["Jübek".to_owned(), "Husum".to_owned()];
    let arriving = visit("r", 3, "IC 1", Some(LongDistance), "14:00", "");
    let source = Listed {
        source: crate::db::SOURCE,
        visits: HashMap::from([("8000103", leaving), ("8000181", arriving)]),
        asked: std::sync::Mutex::default(),
    };
    let motis = crate::motis::Motis::new(&transitous_at_kolding().await, "t").unwrap();
    let mut stations = Stations::default();
    let mut boarded =
        |name, eva| stations.intern(Sighting { name, idents: &[db_id(eva, Some(name))], ..Sighting::default() });
    let flensburg = boarded("Flensburg", "8000103");
    let husum = boarded("Husum", "8000181");
    let copenhagens = boarded("Husum St.", "8699999");
    assert_ne!(husum, copenhagens);
    let corridor = [flensburg, husum, copenhagens].map(|i| (i, (at("10:00"), at("14:00")))).into();
    let (mut discovered, mut warnings) = (Vec::new(), Vec::new());
    super::fetch_boards(
        &motis,
        &super::Boarders::default().then(Some(&source)),
        &mut stations,
        &corridor,
        &mut super::Taken::default(),
        &mut discovered,
        &mut warnings,
    )
    .await;
    assert_eq!(discovered, ["Jübek"], "{warnings:?}");
    let asked = source.asked.into_inner().unwrap();
    let (_, hours) = asked.iter().find(|(id, _)| id == "8000334").unwrap();
    assert_eq!((hours.first(), hours.last()), (Some(&at("09:00")), Some(&at("14:00"))));
}

// Origin: bug — since the fix above a DB route's "Husum" was Copenhagen's "Husum St.", so stations towards Westerland were boarded; data invented but for the stations' names, Rejseplanen's Flensburg number and the rough positions
#[tokio::test]
async fn a_german_station_on_a_route_is_not_the_one_alike_abroad() {
    // A train leaves Hamburg 10:00 for a German station by another one. The
    // German one isn't boarded, but one alike is: Husum St. in Copenhagen, by
    // Rejseplanen's number and its position or by DB's Danish number, is
    // another; Flensburg St. is DB's Flensburg.
    let husum = ["Heide (Holst)", "Husum"];
    let flensburg = ["Schleswig", "Flensburg"];
    let copenhagen = Some((55.71, 12.48));
    let cases = [
        (husum, rp_id("8600999", "Husum St."), Some("dk-rejseplanen_000008600999"), copenhagen, None),
        (husum, db_id("8699999", Some("Husum St.")), None, None, None),
        (
            flensburg,
            rp_id("8600313", "Flensburg St."),
            Some("dk-rejseplanen_000008600313"),
            Some((54.77, 9.44)),
            Some("Schleswig"),
        ),
    ];
    let motis = crate::motis::Motis::new(&transitous_at_kolding().await, "t").unwrap();
    let rp = crate::rejseplanen::Rejseplanen::new(&rejseplanen_at_kolding(&[]).await, "t").unwrap();
    for (route, alike, motis_id, position, expected) in cases {
        let mut leaving = visit("r", 1, "IC 1", Some(LongDistance), "", "10:00");
        leaving.departure.as_mut().unwrap().planned_path = route.map(str::to_owned).into();
        let visits = HashMap::from([("8002549", leaving)]);
        let db = Listed { source: crate::db::SOURCE, visits, asked: std::sync::Mutex::default() };
        let mut stations = Stations::default();
        let hamburg = stations.intern(Sighting {
            name: "Hamburg Hbf",
            idents: &[db_id("8002549", Some("Hamburg Hauptbahnhof"))],
            ..Sighting::default()
        });
        let name = alike.name.clone().unwrap();
        let alike = stations.intern(Sighting {
            name: &name,
            idents: std::slice::from_ref(&alike),
            position,
            motis_id,
            ..Sighting::default()
        });
        let corridor = [hamburg, alike].map(|i| (i, (at("10:00"), at("14:00")))).into();
        let (mut discovered, mut warnings) = (Vec::new(), Vec::new());
        let boards = super::fetch_boards(
            &motis,
            &super::Boarders::default().then(Some(&rp)).then(Some(&db)),
            &mut stations,
            &corridor,
            &mut super::Taken::default(),
            &mut discovered,
            &mut warnings,
        )
        .await;
        assert!(boards.contains_key(&alike), "{name}: {warnings:?}");
        assert_eq!(discovered, Vec::from_iter(expected), "{name}, {position:?}: {warnings:?}");
    }
}

// Origin: review — hunter on the fix above: an end is asked at DB whatever its time zone, whose Husum Copenhagen's then was; the train and Husum St.'s number are invented, its position rough
#[tokio::test]
async fn a_search_to_copenhagens_husum_boards_no_station_on_the_way_to_dbs() {
    // DB's station search finds only the German Husum. IC 1 leaves Hamburg
    // 10:00 by Heide (Holst) and Husum for Westerland.
    let names = [
        ("8002549", "Hamburg Hbf"),
        ("8000155", "Heide(Holst)"),
        ("8000181", "Husum"),
        ("8006369", "Westerland(Sylt)"),
    ];
    let start = "2026-12-06T10:00:00+01:00";
    let ic = openboards_entry(
        ("8002549", start),
        ("IC", "INTERCITY_TRAIN", 1, start),
        ("8002549", &["8000155", "8000181"], "8006369"),
    );
    let departures = vec![("8002549", openboards_answer("departures", &[ic], &names))];
    let db_base = fake_db(&[("Husum", Some("8000181"))], departures).await;
    let credentials = crate::db::Credentials { client_id: "id".to_owned(), api_key: "key".to_owned() };
    let db = crate::db::Db::new(&db_base, credentials, "t").unwrap();
    let rp = crate::rejseplanen::Rejseplanen::new(&rejseplanen_at_kolding(&[]).await, "t").unwrap();
    let motis = crate::motis::Motis::new(&transitous_at_kolding().await, "t").unwrap();
    let boarders = super::Boarders::default().then(Some(&rp)).then(Some(&db));
    let end = |name: &str, id: &str, position| Stop { name: name.to_owned(), id: id.to_owned(), position };
    let hamburg = end("Hamburg Hbf", "de-DELFI_de:02000:10950", Some((53.553, 10.007)));
    let husum = end("Husum St.", "dk-rejseplanen_000008600999", Some((55.71, 12.48)));
    let mut stations = Stations::default();
    let mut corridor = HashMap::new();
    let hours: super::Span = (start.parse().unwrap(), "2026-12-06T14:00:00+01:00".parse().unwrap());
    for place in places(&[], &hamburg, &husum) {
        let (idents, _) = boarders.identify(place).await;
        let position = place.position;
        let idx = stations.intern(Sighting {
            name: place.name,
            idents: &idents,
            position,
            motis_id: place.stop_id,
            ..Sighting::default()
        });
        corridor.insert(idx, hours);
    }
    let (mut discovered, mut warnings) = (Vec::new(), Vec::new());
    let boards = super::fetch_boards(
        &motis,
        &boarders,
        &mut stations,
        &corridor,
        &mut super::Taken::default(),
        &mut discovered,
        &mut warnings,
    )
    .await;
    assert_eq!(boards[&index_of(&stations, "Hamburg Hbf")].visits.len(), 1, "{warnings:?}");
    let copenhagens = &stations.list[index_of(&stations, "Husum St.").0];
    assert_eq!(copenhagens.id(crate::db::SOURCE), None);
    assert_eq!(discovered, Vec::<String>::new(), "{warnings:?}");
}

// Origin: review — hunter on the fix above: a route's "Husum", no longer Copenhagen's boarded "Husum St.", was looked up and gave that one DB's number; the train and the numbers are invented, the positions rough
#[tokio::test]
async fn a_german_station_found_on_a_route_is_apart_from_the_one_alike_abroad() {
    // A train leaves Westerland 10:00 by Husum and Heide (Holst) for Hamburg.
    // Transitous knows Husum, or lacks it, or takes Husum St. in Copenhagen,
    // boarded, for it.
    let copenhagen = (55.71, 12.48);
    let stop = |name: &str, id: &str, (lat, lon): (f64, f64)| {
        serde_json::json!([{ "type": "STOP", "name": name, "id": id, "lat": lat, "lon": lon }]).to_string()
    };
    let answers = [
        (stop("Husum", "de-DELFI_de:01054:44660", (54.47, 9.06)), Some((54.47, 9.06))),
        ("[]".to_owned(), None),
        (stop("Husum St.", "dk-rejseplanen_000008600999", copenhagen), None),
    ];
    let rp = crate::rejseplanen::Rejseplanen::new(&rejseplanen_at_kolding(&[]).await, "t").unwrap();
    for (answer, position) in answers {
        let geocode = {
            let answer = answer.clone();
            move |axum::extract::Query(q): axum::extract::Query<HashMap<String, String>>| {
                let husum = q.get("text").is_some_and(|text| text == "Husum");
                let answer = if husum { answer.clone() } else { "[]".to_owned() };
                async move { answer }
            }
        };
        let motis = crate::testkit::serve(axum::Router::new().fallback(geocode)).await;
        let motis = crate::motis::Motis::new(&motis, "t").unwrap();
        let mut leaving = visit("r", 1, "IC 1", Some(LongDistance), "", "10:00");
        leaving.departure.as_mut().unwrap().planned_path =
            ["Husum", "Heide (Holst)", "Hamburg Hbf"].map(str::to_owned).into();
        let visits = HashMap::from([("8006369", leaving)]);
        let db = Listed { source: crate::db::SOURCE, visits, asked: std::sync::Mutex::default() };
        let mut stations = Stations::default();
        let [westerland, hamburg] =
            [("Westerland (Sylt)", "8006369"), ("Hamburg Hbf", "8002549")].map(|(name, eva)| {
                stations.intern(Sighting { name, idents: &[db_id(eva, Some(name))], ..Sighting::default() })
            });
        let copenhagens = stations.intern(Sighting {
            name: "Husum St.",
            idents: &[rp_id("8600999", "Husum St.")],
            position: Some(copenhagen),
            motis_id: Some("dk-rejseplanen_000008600999"),
            ..Sighting::default()
        });
        let corridor = [westerland, hamburg, copenhagens].map(|i| (i, (at("10:00"), at("14:00")))).into();
        let (mut discovered, mut warnings) = (Vec::new(), Vec::new());
        let boards = super::fetch_boards(
            &motis,
            &super::Boarders::default().then(Some(&rp)).then(Some(&db)),
            &mut stations,
            &corridor,
            &mut super::Taken::default(),
            &mut discovered,
            &mut warnings,
        )
        .await;
        discovered.sort_unstable();
        assert_eq!(discovered, ["Heide (Holst)", "Husum"], "{answer}: {warnings:?}");
        let danish = &stations.list[copenhagens.0];
        assert_eq!((danish.id(crate::db::SOURCE), danish.position), (None, Some(copenhagen)), "{answer}");
        let german = index_of(&stations, "Husum");
        assert!(boards.contains_key(&german), "{answer}");
        assert_eq!(stations.list[german.0].id(crate::rejseplanen::SOURCE), None, "{answer}");
        assert_eq!(stations.list[german.0].position, position, "{answer}");
    }
}

// Origin: bug — Rejseplanen's routes said "Berlin Hbf", the station's DB ident "Berlin Hauptbahnhof" since 6b8fb7d, so no station on the way was found and merge dropped the stop
#[tokio::test]
async fn german_stops_on_rejseplanens_routes_are_found_by_dbs_name() {
    // Kolding St.'s Rejseplanen board and runs (recorded 6 Dec 2026,
    // `rejseplanen_at_kolding`). No recorded run goes from Kolding to Berlin,
    // so invented: IC 5765, leaving 18:43, ends in "Berlin Hbf", not Flensburg.
    let rejseplanen =
        rejseplanen_at_kolding_edited(&["8600083"], |run| run.replace("\"Flensburg\"", "\"Berlin Hbf\"")).await;
    let credentials = crate::db::Credentials { client_id: "id".to_owned(), api_key: "key".to_owned() };
    let db = crate::db::Db::new(&fake_db(&[], Vec::new()).await, credentials, "t").unwrap();
    let rp = crate::rejseplanen::Rejseplanen::new(&rejseplanen, "t").unwrap();
    let motis = crate::motis::Motis::new(&transitous_at_kolding().await, "t").unwrap();
    let mut stations = Stations::default();
    let kolding = stations.intern(Sighting {
        name: "Kolding St.",
        idents: &[rp_id("8600083", "Kolding St.")],
        motis_id: Some("dk-rejseplanen_000008600083"),
        ..Sighting::default()
    });
    let stop_id = Some("de-DELFI_de:11000:900003201");
    let spot = super::Spot { stop_id, ..super::Spot::named("S+U Berlin Hauptbahnhof") };
    let super::Identified::Found(berlin) = super::BoardSource::identify(&db, spot).await else {
        panic!("DB has Berlin");
    };
    assert_eq!(berlin, db_id("8011160", Some("Berlin Hauptbahnhof")));
    let berlin =
        stations.intern(Sighting { name: "S+U Berlin Hauptbahnhof", idents: &[berlin], ..Sighting::default() });
    let at = |s: &str| -> Timestamp { format!("2026-12-06T{s}:00+01:00").parse().unwrap() };
    let corridor = HashMap::from([(kolding, (at("18:30"), at("19:00"))), (berlin, (at("19:30"), at("20:00")))]);
    let (mut discovered, mut warnings) = (Vec::new(), Vec::new());
    super::fetch_boards(
        &motis,
        &super::Boarders::default().then(Some(&rp)).then(Some(&db)),
        &mut stations,
        &corridor,
        &mut super::Taken::default(),
        &mut discovered,
        &mut warnings,
    )
    .await;
    discovered.sort_unstable();
    assert_eq!(
        discovered,
        ["Lunderskov St.", "Padborg St.", "Rødekro St.", "Tinglev St.", "Vamdrup St.", "Vojens St."],
        "{warnings:?}"
    );
}

// Origin: bug — as above: the planner's Berlin stop was off Rejseplanen's route, so merge dropped it
#[tokio::test]
async fn a_planners_german_stop_stays_on_a_train_only_rejseplanen_lists() {
    // The Praha-København run 382 at Kolding St. (19:44/19:46, recorded 6 Dec
    // 2026, `rejseplanen_at_kolding`), by Berlin Hbf 14:29/14:34 and Hamburg
    // Hbf 16:24/16:28. Invented: a planner's copy with those three stops.
    let rejseplanen = rejseplanen_at_kolding(&["8600083"]).await;
    let rp = crate::rejseplanen::Rejseplanen::new(&rejseplanen, "t").unwrap();
    let at = |s: &str| -> Timestamp { format!("2026-12-06T{s}:00+01:00").parse().unwrap() };
    let Board { visits, .. } = rp.visits("8600083", &[at("19:00")], &|_, _| {}).await.unwrap();
    let visit = visits.into_iter().find(|v| v.trip == "382@2612061031").unwrap();
    let stations = [
        Station { idents: vec![rp_id("8600083", "Kolding St.")], ..station("Kolding St.", None) },
        Station { idents: vec![db_id("8011160", Some("Berlin Hauptbahnhof"))], ..station("Berlin Hbf", None) },
        Station { idents: vec![db_id("8002549", Some("Hamburg Hbf"))], ..station("Hamburg Hbf", None) },
    ];
    let mut copy = motis_trip("EC 382", Some(LongDistance), &[(1, "", ""), (2, "", ""), (0, "", "")]);
    for (call, (arrival, departure)) in
        copy.calls.iter_mut().zip([("14:29", "14:34"), ("16:24", "16:28"), ("19:44", "19:46")])
    {
        (call.arrival, call.departure) = (Time::new(Some(at(arrival)), None), Time::new(Some(at(departure)), None));
    }
    let trips = merge(&stations, &boards([(0, visit)]), raw(vec![("m", copy)]), Vec::new(), false);
    let [trip] = trips.as_slice() else { panic!("one train: {trips:?}") };
    let mut called: Vec<usize> = trip.calls.iter().map(|c| c.station.0).collect();
    called.sort_unstable();
    assert_eq!(called, [0, 1, 2]);
}

// Origin: review — hunter's reviews of the routes' German names: without DB's keys the planner's Berlin has no DB ident, and by its own name, then by DELFI's, it was off the route
#[tokio::test]
async fn without_db_a_train_skipping_its_last_danish_stop_still_runs_to_berlin() {
    // IC 5765 leaves Kolding St. 18:43 for Padborg St. (19:39/19:42) and
    // Flensburg 19:53 (recorded 6 Dec 2026, `rejseplanen_at_kolding`).
    // Invented: it skips Padborg and ends in "Berlin Hbf", not Flensburg; a
    // planner's copy, naming Berlin as Rejseplanen, as the station table or as
    // DELFI (name recorded, `plan_neustadt_goeteborg.json`), by its id there.
    let rejseplanen = rejseplanen_at_kolding_edited(&["8600083", "8600100"], |run| {
        run.replace("\"Flensburg\"", "\"Berlin Hbf\"")
            .replace("\"aTimeS\":\"193900\"", "\"aCncl\":true,\"aTimeS\":\"193900\"")
            .replace("\"dTimeS\":\"194200\"", "\"dCncl\":true,\"dTimeS\":\"194200\"")
    })
    .await;
    let rp = crate::rejseplanen::Rejseplanen::new(&rejseplanen, "t").unwrap();
    let at = |s: &str| -> Timestamp { format!("2026-12-06T{s}:00+01:00").parse().unwrap() };
    let mut listed = Vec::new();
    for (station, id) in ["8600083", "8600100"].into_iter().enumerate() {
        let Board { visits, .. } = rp.visits(id, &[at("18:00"), at("19:00")], &|_, _| {}).await.unwrap();
        listed.extend(visits.into_iter().filter(|v| v.number == Some(5765)).map(|v| (station, v)));
    }
    assert_eq!(listed.len(), 2);
    for (berlin, id) in [
        ("Berlin Hbf", None),
        ("Berlin Hauptbahnhof", None),
        ("S+U Berlin Hauptbahnhof", Some("de-DELFI_de:11000:900003201")),
    ] {
        let stations = [
            Station { idents: vec![rp_id("8600083", "Kolding St.")], ..station("Kolding St.", None) },
            Station { idents: vec![rp_id("8600100", "Padborg St.")], ..station("Padborg St.", None) },
            Station { idents: id.map(transitous_id).into_iter().collect(), ..station(berlin, None) },
        ];
        let mut copy = motis_trip("IC 5765", Some(LongDistance), &[(0, "", ""), (1, "", ""), (2, "", "")]);
        for (call, (arrival, departure)) in
            copy.calls.iter_mut().zip([("18:40", "18:43"), ("19:39", "19:42"), ("19:53", "19:53")])
        {
            (call.arrival, call.departure) = (Time::new(Some(at(arrival)), None), Time::new(Some(at(departure)), None));
        }
        let mut trips = merge(&stations, &boards(listed.clone()), raw(vec![("m", copy)]), Vec::new(), true);
        // Past the stretch it skips to the end, a train without calls is left.
        trips.retain(|t| !t.calls.is_empty());
        assert_eq!(calls_numbered(&trips, 5765), [[(0, false), (1, true), (2, false)]], "{berlin}");
    }
}

#[tokio::test]
async fn a_german_name_on_rejseplanens_routes_boarded_by_db_warns_nothing() {
    // Hunter on #180. Kolding St.'s Rejseplanen board and runs (recorded 6
    // Dec 2026, `rejseplanen_at_kolding`). No recorded run names a German
    // station after Kolding, so invented: the Praha-København EC's run
    // (Kolding 19:44/19:46) names Odense St., its next stop, "Schleswig",
    // for which Rejseplanen's recorded lookup has no rail station; MOTIS's
    // stop for it (DELFI's id, Schleswig's position) and DB's lookup
    // answering 8005362, DB's number. DB boards it, so Rejseplanen lacking
    // its own route's name says nothing; with no board found it would.
    let rejseplanen = rejseplanen_at_kolding_edited(&["8600083"], |run| {
        if run.contains("Schleswig") { run.replace("Odense St.", "Schleswig") } else { run.to_owned() }
    })
    .await;
    let db_base = fake_db(&[("Schleswig", Some("8005362"))], Vec::new()).await;
    let db = crate::db::Db::new(
        &db_base,
        crate::db::Credentials { client_id: "id".to_owned(), api_key: "key".to_owned() },
        "t",
    )
    .unwrap();
    let rp = crate::rejseplanen::Rejseplanen::new(&rejseplanen, "t").unwrap();
    let geocode = crate::testkit::serve(axum::Router::new().fallback(
        |axum::extract::Query(q): axum::extract::Query<HashMap<String, String>>| async move {
            let stop = serde_json::json!({
                "type": "STOP", "name": "Schleswig", "id": "de-DELFI_de:01059:8005362", "lat": 54.509, "lon": 9.543,
            });
            serde_json::Value::Array(q.get("text").filter(|t| *t == "Schleswig").map(|_| stop).into_iter().collect())
                .to_string()
        },
    ))
    .await;
    let motis = crate::motis::Motis::new(&geocode, "t").unwrap();
    let mut stations = Stations::default();
    let kolding = stations.intern(Sighting {
        name: "Kolding St.",
        idents: &[rp_id("8600083", "Kolding St.")],
        motis_id: Some("dk-rejseplanen_000008600083"),
        ..Sighting::default()
    });
    let at = |s: &str| -> Timestamp { format!("2026-12-06T{s}:00+01:00").parse().unwrap() };
    // København H too, a station the run reaches boarded (its board empty).
    let copenhagen = stations.intern(Sighting {
        name: "København H",
        idents: &[rp_id("8600626", "København H")],
        motis_id: Some("dk-rejseplanen_000008600626"),
        ..Sighting::default()
    });
    let corridor = HashMap::from([(kolding, (at("19:30"), at("20:00"))), (copenhagen, (at("21:30"), at("22:00")))]);
    let (mut discovered, mut warnings) = (Vec::new(), Vec::new());
    let boarders = super::Boarders::default().then(Some(&rp)).then(Some(&db));
    super::fetch_boards(
        &motis,
        &boarders,
        &mut stations,
        &corridor,
        &mut super::Taken::default(),
        &mut discovered,
        &mut warnings,
    )
    .await;
    assert!(discovered.iter().any(|d| d == "Schleswig"), "{discovered:?} {warnings:?}");
    assert!(!warnings.iter().any(|w| w.contains("Schleswig")), "{warnings:?}");
}

#[tokio::test]
async fn a_station_named_on_both_sources_routes_takes_its_board_once_all_its_names_are_known() {
    // Hunter on #180. Rejseplanen's Kolding St. board (recorded,
    // `rejseplanen_at_kolding`) names Tinglev St., its 8600097. Invented:
    // Flensburg's DB board lists 20 trains (IC 9900-9919), more than
    // Rejseplanen's routes mention Tinglev St., to Kolding by "Tinglev",
    // DB's 8600139 by its lookup, which Rejseplanen's lookup of
    // that bare name misses (no recorded answer, no MOTIS stop); and DB's
    // own Tinglev board is empty, and Rejseplanen's answers Kolding St.'s
    // recorded board for Tinglev St. too. DB's mentions come first, so its
    // name is interned first: the station still takes Rejseplanen's board,
    // as Rejseplanen's name adds its number, not DB's partial one.
    let rejseplanen = rejseplanen_at_kolding(&["8600083", "8600097"]).await;
    let train = |number: u32, time: &str| {
        openboards_entry(
            ("8000103", time),
            ("IC", "INTERCITY_TRAIN", number, time),
            ("8000103", &["8600139"], "8601318"),
        )
    };
    let names = [("8000103", "Flensburg"), ("8600139", "Tinglev"), ("8601318", "Kolding St.")];
    let times: Vec<String> = (0..20).map(|i| format!("2026-12-06T19:{:02}:00+01:00", i * 3)).collect();
    let trains: Vec<_> = times.iter().zip(9900..).map(|(time, number)| train(number, time)).collect();
    let flensburg_departures = openboards_answer("departures", &trains, &names);
    let db_base = fake_db(&[("Tinglev", Some("8600139"))], vec![("8000103", flensburg_departures)]).await;
    let db = crate::db::Db::new(
        &db_base,
        crate::db::Credentials { client_id: "id".to_owned(), api_key: "key".to_owned() },
        "t",
    )
    .unwrap();
    let rp = crate::rejseplanen::Rejseplanen::new(&rejseplanen, "t").unwrap();
    let geocode = transitous_at_kolding().await;
    let motis = crate::motis::Motis::new(&geocode, "t").unwrap();
    let mut stations = Stations::default();
    let kolding = stations.intern(Sighting {
        name: "Kolding St.",
        idents: &[rp_id("8600083", "Kolding St.")],
        motis_id: Some("dk-rejseplanen_000008600083"),
        ..Sighting::default()
    });
    let flensburg = stations.intern(Sighting {
        name: "Flensburg",
        idents: &[db_id("8000103", Some("Flensburg"))],
        ..Sighting::default()
    });
    let at = |s: &str| -> Timestamp { format!("2026-12-06T{s}:00+01:00").parse().unwrap() };
    let corridor = HashMap::from([(kolding, (at("18:30"), at("19:00"))), (flensburg, (at("19:00"), at("20:00")))]);
    let (mut discovered, mut warnings) = (Vec::new(), Vec::new());
    let boarders = super::Boarders::default().then(Some(&rp)).then(Some(&db));
    let boards = super::fetch_boards(
        &motis,
        &boarders,
        &mut stations,
        &corridor,
        &mut super::Taken::default(),
        &mut discovered,
        &mut warnings,
    )
    .await;
    let tinglev = stations.list.iter().position(|s| s.id(crate::db::SOURCE) == Some("8600139")).unwrap();
    assert_eq!(stations.list[tinglev].id(crate::rejseplanen::SOURCE), Some("8600097"), "{warnings:?}");
    let visits = &boards[&StationIdx(tinglev)].visits;
    assert!(!visits.is_empty(), "Rejseplanen's board, not DB's (empty)");
    // Rejseplanen lacking DB's bare name says nothing then (hunter on #180).
    assert!(!warnings.iter().any(|w| w.contains("Tinglev")), "{warnings:?}");
}

// Origin: feature — DB takes no new Timetables subscriptions (Nov 2026) and
// switches it off around mid-2027. Flensburg's OpenBoards departures recorded
// 6 Dec 2026, Rejseplanen's lookup of "Kolding St." 15 Dec; invented: it answers
// DB's "Kolding st" alike, and DB refuses its lookup
#[tokio::test]
async fn danish_stations_on_dbs_routes_are_boarded_by_rejseplanen_without_timetables() {
    let recorded: HashMap<String, String> =
        serde_json::from_str(include_str!("../testdata/rejseplanen/locmatch_kolding_routes_261215.json")).unwrap();
    let kolding_st = recorded["Kolding St."].clone();
    let rejseplanen = crate::testkit::serve(axum::Router::new().fallback(|| async { kolding_st })).await;
    let departures = include_str!("../testdata/openboards/departures_8000103_261206_18.json");
    let refused = &[("Kolding st", None), ("Kolding", None)];
    let db_base = fake_db(refused, vec![("8000103", departures.to_owned())]).await;
    let credentials = crate::db::Credentials { client_id: "id".to_owned(), api_key: "key".to_owned() };
    let db = crate::db::Db::new(&db_base, credentials, "t").unwrap();
    let rp = crate::rejseplanen::Rejseplanen::new(&rejseplanen, "t").unwrap();
    let boarders = super::Boarders::default().then(Some(&rp)).then(Some(&db));
    let (idents, said) = super::route_station(&boarders, 1, "Kolding st", None).await;
    assert_eq!(idents, Vec::<Ident>::new(), "before Flensburg's board: {said:?}");

    db.visits("8000103", &["2026-12-06T18:00:00+01:00".parse().unwrap()], &|_, _| {}).await.unwrap();
    let stop = Stop {
        id: "de-DELFI_000008601318".to_owned(),
        name: "Kolding St.".to_owned(),
        position: Some((55.49084, 9.48153)),
    };
    let (idents, said) = super::route_station(&boarders, 1, "Kolding st", Some(&stop)).await;
    assert_eq!(said.failed, Vec::<String>::new());
    let kolding = Station { idents, ..station("Kolding st", None) };
    assert_eq!(kolding.id(crate::db::SOURCE), Some("8601318"));
    let source = boarders.source(&kolding, 0).unwrap();
    assert_eq!((boarders.sources[source.at].name(), source.id.as_str()), ("Rejseplanen", "8600083"));
}

#[tokio::test]
async fn a_route_name_whose_lookup_fails_is_not_boarded_by_another_source() {
    // Hunter on #180. Kolding St. on Rejseplanen (recorded,
    // `rejseplanen_at_kolding`), whose lookup finds Aarup St.
    // (8600506, recorded), which DB's station table lacks. Invented:
    // Schleswig's DB board lists one train (IC 9999 at 19:30) to Kolding by
    // "Aarup St.", under a number that isn't a rail station's to DB
    // (`is_rail_eva`), so it is looked up, and that fails (400). Not knowing
    // whether DB has the station, it isn't discovered, and DB's failure is said.
    let rejseplanen = rejseplanen_at_kolding(&["8600083"]).await;
    let departures = openboards_answer(
        "departures",
        &[openboards_entry(
            ("8005362", "2026-12-06T19:30:00+01:00"),
            ("IC", "INTERCITY_TRAIN", 9999, "2026-12-06T19:30:00+01:00"),
            ("8005362", &["5599998"], "8601318"),
        )],
        &[("8005362", "Schleswig"), ("5599998", "Aarup St."), ("8601318", "Kolding St.")],
    );
    let db_base = fake_db(&[("Aarup St.", None)], vec![("8005362", departures)]).await;
    let db = crate::db::Db::new(
        &db_base,
        crate::db::Credentials { client_id: "id".to_owned(), api_key: "key".to_owned() },
        "t",
    )
    .unwrap();
    let rp = crate::rejseplanen::Rejseplanen::new(&rejseplanen, "t").unwrap();
    let geocode = transitous_at_kolding().await;
    let motis = crate::motis::Motis::new(&geocode, "t").unwrap();
    let mut stations = Stations::default();
    let kolding = stations.intern(Sighting {
        name: "Kolding St.",
        idents: &[rp_id("8600083", "Kolding St.")],
        motis_id: Some("dk-rejseplanen_000008600083"),
        ..Sighting::default()
    });
    let schleswig = stations.intern(Sighting {
        name: "Schleswig",
        idents: &[db_id("8005362", Some("Schleswig"))],
        ..Sighting::default()
    });
    let at = |s: &str| -> Timestamp { format!("2026-12-06T{s}:00+01:00").parse().unwrap() };
    let corridor = HashMap::from([(kolding, (at("18:30"), at("19:00"))), (schleswig, (at("19:30"), at("20:00")))]);
    let (mut discovered, mut warnings) = (Vec::new(), Vec::new());
    let boarders = super::Boarders::default().then(Some(&rp)).then(Some(&db));
    super::fetch_boards(
        &motis,
        &boarders,
        &mut stations,
        &corridor,
        &mut super::Taken::default(),
        &mut discovered,
        &mut warnings,
    )
    .await;
    assert_eq!(discovered, Vec::<String>::new(), "{warnings:?}");
    assert!(warnings.iter().any(|w| w.starts_with("DB station lookup for Aarup St.")), "{warnings:?}");
}

#[tokio::test]
async fn german_names_on_rejseplanens_routes_are_dbs_and_unknown_ones_get_no_partial_board() {
    // Hunter on #180. Rejseplanen's routes name German stations as DB does:
    // its recorded lookup of "Schleswig" (15 Dec 2026) has no rail station
    // of that name, so DB is asked about MOTIS's stop of that name (invented;
    // DB's station table has Schleswig, 8005362). Its recorded lookup of
    // "Aarup St." finds 8600506, which DB's table lacks: with DB's lookup
    // failing (invented: 400), the station may be DB's, so it gets no source's board, also where MOTIS's
    // stop has an id from Rejseplanen's feed (invented after that feed's,
    // hunter on #180), and DB's failure is said.
    let rejseplanen = rejseplanen_at_kolding(&[]).await;
    let db_base = fake_db(&[("Aarup St.", None)], Vec::new()).await;
    let db = crate::db::Db::new(
        &db_base,
        crate::db::Credentials { client_id: "id".to_owned(), api_key: "key".to_owned() },
        "t",
    )
    .unwrap();
    let rp = crate::rejseplanen::Rejseplanen::new(&rejseplanen, "t").unwrap();
    let boarders = super::Boarders::default().then(Some(&rp)).then(Some(&db));
    let board_of = |idents: Vec<Ident>| {
        let station = Station { idents, ..station("x", None) };
        boarders.source(&station, 0).map(|s| (boarders.sources[s.at].name(), s.id))
    };

    let schleswig = Stop {
        id: "de-DELFI_de:01059:8005362".to_owned(),
        name: "Schleswig".to_owned(),
        position: Some((54.509, 9.543)),
    };
    let (idents, said) = super::route_station(&boarders, 0, "Schleswig", Some(&schleswig)).await;
    assert_eq!(said.missing, [("Rejseplanen", "Rejseplanen has no rail station named Schleswig".to_owned())]);
    assert_eq!(board_of(idents), Some(("DB", "8005362".to_owned())));
    // Without MOTIS's stop the others aren't asked about the bare name.
    let (idents, _) = super::route_station(&boarders, 0, "Schleswig", None).await;
    assert_eq!(idents, Vec::<Ident>::new());

    let aarup = Stop {
        id: "dk-rejseplanen_000008600506".to_owned(),
        name: "Aarup St.".to_owned(),
        position: Some((55.382_945, 10.051_226)),
    };
    for stop in [None, Some(&aarup)] {
        let (idents, said) = super::route_station(&boarders, 0, "Aarup St.", stop).await;
        assert_eq!(idents, Vec::<Ident>::new(), "{stop:?}");
        assert!(said.failed.iter().any(|w| w.starts_with("DB station lookup for Aarup St.")), "{said:?}");
    }

    // A name DB lacks on its route is Rejseplanen's at MOTIS's stop, near it:
    // Kolding St. (recorded lookup) at DELFI's stop for it (its position as
    // a search had it, Odense St. → Kolding St., 6 Dec 2026). Invented, for
    // cargo-mutants on #180: the stop placed at Flensburg, where Rejseplanen's
    // Kolding St. is too far away to be it.
    for (position, found) in [((55.49084, 9.48153), true), ((54.774, 9.437), false)] {
        let stop =
            Stop { id: "de-DELFI_000008601318".to_owned(), name: "Kolding St.".to_owned(), position: Some(position) };
        let (idents, _) = super::route_station(&boarders, 1, "Kolding St.", Some(&stop)).await;
        let kolding = found.then(|| rp_id("8600083", "Kolding St."));
        assert_eq!(idents.into_iter().find(|i| i.source == crate::rejseplanen::SOURCE), kolding, "at {position:?}");
    }

    // DB failing to look up a name on its route, Rejseplanen isn't asked
    // about MOTIS's stop of that name either (hunter on #180).
    let (idents, said) = super::route_station(&boarders, 1, "Aarup St.", Some(&aarup)).await;
    assert_eq!(idents, Vec::<Ident>::new());
    assert!(said.failed.iter().any(|w| w.starts_with("DB station lookup for Aarup St.")), "{said:?}");
}

// Origin: review — follow-up from PR #199: DB takes no new Timetables subscriptions (Nov 2026), and its refused lookup kept Rejseplanen's board from Danish stations; Rejseplanen's lookup of "Aarup St." recorded 15 Dec 2026, DB's 401 to everything invented, as in openboards_refusing_the_credentials_is_said_once_and_boards_nothing. The point: Aarup St. is Rejseplanen's on its own routes and on DB's, as without DB; Timetables is asked once and its refusal said once.
#[tokio::test]
async fn timetables_refusing_the_credentials_keeps_no_station_from_rejseplanens_board() {
    let rejseplanen = rejseplanen_at_kolding(&[]).await;
    let db_base =
        crate::testkit::serve(axum::Router::new().fallback(|| async { (axum::http::StatusCode::UNAUTHORIZED, "") }))
            .await;
    let credentials = crate::db::Credentials { client_id: "id".to_owned(), api_key: "key".to_owned() };
    let db = crate::db::Db::new(&db_base, credentials, "t").unwrap();
    let rp = crate::rejseplanen::Rejseplanen::new(&rejseplanen, "t").unwrap();
    let boarders = super::Boarders::default().then(Some(&rp)).then(Some(&db));
    let aarup = Stop {
        id: "dk-rejseplanen_000008600506".to_owned(),
        name: "Aarup St.".to_owned(),
        position: Some((55.382_945, 10.051_226)),
    };
    let mut warnings = Vec::new();
    for (at, stop) in [(0, Some(&aarup)), (0, None), (1, Some(&aarup))] {
        let (idents, said) = super::route_station(&boarders, at, "Aarup St.", stop).await;
        let ids: Vec<_> = idents.iter().map(|i| (i.source, i.id.as_str())).collect();
        assert_eq!(ids, [(crate::rejseplanen::SOURCE, "8600506")], "source {at}'s route, {stop:?}: {said:?}");
        super::say(&mut warnings, said.failed);
    }
    assert_eq!(warnings, [crate::db::TIMETABLES_REFUSED]);
    assert_eq!(db.request_count(), 1, "Timetables isn't asked again");
}

#[tokio::test]
async fn rejseplanen_failing_doesnt_keep_db_from_finding_stations_on_its_routes() {
    // Hunter on #180. Invented: Schleswig's DB board lists one train (IC
    // 9999 at 19:30) to Flensburg by Rendsburg, which DB knows (8000308,
    // DB's number), and by "Nowhere", which no one knows; Flensburg's board
    // is empty, and Rejseplanen refuses every request. A name on DB's route
    // is DB's to find; Rejseplanen is asked only about what DB found, a
    // German station, or about MOTIS's stop of a name DB lacks (none here),
    // so not at all: DB's warning alone.
    let departures = openboards_answer(
        "departures",
        &[openboards_entry(
            ("8005362", "2026-12-06T19:30:00+01:00"),
            ("IC", "INTERCITY_TRAIN", 9999, "2026-12-06T19:30:00+01:00"),
            ("8005362", &["8000308", "5599999"], "8000103"),
        )],
        &[("8005362", "Schleswig"), ("8000308", "Rendsburg"), ("5599999", "Nowhere"), ("8000103", "Flensburg")],
    );
    let lookups = &[("Rendsburg", Some("8000308")), ("Padborg", Some("8601899"))];
    let db_base = fake_db(lookups, vec![("8005362", departures)]).await;
    let db = crate::db::Db::new(
        &db_base,
        crate::db::Credentials { client_id: "id".to_owned(), api_key: "key".to_owned() },
        "t",
    )
    .unwrap();
    let refusing =
        crate::testkit::serve(axum::Router::new().fallback(|| async { (axum::http::StatusCode::BAD_GATEWAY, "") }))
            .await;
    let rp = crate::rejseplanen::Rejseplanen::new(&refusing, "t").unwrap();
    let geocode = crate::testkit::serve(axum::Router::new().fallback(|| async { "[]" })).await;
    let motis = crate::motis::Motis::new(&geocode, "t").unwrap();
    let mut stations = Stations::default();
    let mut db_station = |name: &'static str, eva: &str| {
        let ids = [db_id(eva, Some(name))];
        stations.intern(Sighting { name, idents: &ids, ..Sighting::default() })
    };
    let (schleswig, flensburg) = (db_station("Schleswig", "8005362"), db_station("Flensburg", "8000103"));
    let at = |s: &str| -> Timestamp { format!("2026-12-06T{s}:00+01:00").parse().unwrap() };
    let corridor = HashMap::from([(schleswig, (at("19:30"), at("20:00"))), (flensburg, (at("20:00"), at("20:30")))]);
    let (mut discovered, mut warnings) = (Vec::new(), Vec::new());
    let boarders = super::Boarders::default().then(Some(&rp)).then(Some(&db));
    super::fetch_boards(
        &motis,
        &boarders,
        &mut stations,
        &corridor,
        &mut super::Taken::default(),
        &mut discovered,
        &mut warnings,
    )
    .await;
    assert_eq!(discovered, ["Rendsburg"], "{warnings:?}");
    assert_eq!(warnings, ["DB has no station named Nowhere"]);
    // A Danish station DB knows on its route (Padborg, DB's number 8601899,
    // invented answer) keeps DB's board with Rejseplanen's lookup failing,
    // as a corridor station does (hunter on #180).
    let (idents, said) = super::route_station(&boarders, 1, "Padborg", None).await;
    assert_eq!(idents, [db_id("8601899", Some("Padborg"))]);
    assert!(said.failed.iter().any(|w| w.starts_with("Rejseplanen station lookup for Padborg")), "{said:?}");
}

// Origin: review — PR #177 (the user: no silent fallback to Timetables' boards, which lack an interchange area's trains, when OpenBoards refuses the credentials, but a warning; hunter's review: a foreign station's Timetables refusal isn't OpenBoards'); data invented: DB answers 401 to everything, as it did to an application not subscribed to OpenBoards (review of PR #162). The point: two German stations, one warning, no boards; a foreign station's refusal is its own warning.
#[tokio::test]
async fn openboards_refusing_the_credentials_is_said_once_and_boards_nothing() {
    let db_base =
        crate::testkit::serve(axum::Router::new().fallback(|| async { (axum::http::StatusCode::UNAUTHORIZED, "") }))
            .await;
    let credentials = crate::db::Credentials { client_id: "id".to_owned(), api_key: "key".to_owned() };
    let db = crate::db::Db::new(&db_base, credentials, "t").unwrap();
    let geocode = crate::testkit::serve(axum::Router::new().fallback(|| async { "[]" })).await;
    let motis = crate::motis::Motis::new(&geocode, "t").unwrap();
    let mut stations = Stations::default();
    let mut german =
        |name, eva| stations.intern(Sighting { name, idents: &[db_id(eva, Some(name))], ..Sighting::default() });
    let (frankfurt, mannheim) = (german("Frankfurt(Main)Hbf", "8000105"), german("Mannheim Hbf", "8000244"));
    let salzburg = german("Salzburg Hbf", "8100002");
    let corridor = HashMap::from([
        (frankfurt, (at("08:00"), at("08:00"))),
        (mannheim, (at("09:00"), at("09:00"))),
        (salzburg, (at("10:00"), at("10:00"))),
    ]);
    let (mut discovered, mut warnings) = (Vec::new(), Vec::new());
    let boarders = super::Boarders::default().then(Some(&db));
    let boards = super::fetch_boards(
        &motis,
        &boarders,
        &mut stations,
        &corridor,
        &mut super::Taken::default(),
        &mut discovered,
        &mut warnings,
    )
    .await;
    assert!(boards.is_empty());
    warnings.sort();
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert_eq!(warnings[0], crate::db::OPENBOARDS_REFUSED);
    assert!(warnings[1].starts_with("DB board 8100002: credentials refused: "), "{warnings:?}");
}

#[tokio::test]
async fn rejseplanens_boards_keep_the_stops_they_name_and_names_db_lacks_warn_nothing() {
    // Kolding St. and Bramming St. on Rejseplanen (recorded,
    // `rejseplanen_at_kolding`; Bramming is given Kolding's boards, whose
    // runs call there too). IC 863 runs Kolding → Vejen St. → Bramming St.:
    // DB doesn't know "Vejen St.", Rejseplanen's name (invented: DB answers
    // no lookup), so a search once warned "DB has no station named Rødekro
    // St." (Flensburg → Kolding St.). Rejseplanen knows it (recorded lookup):
    // a station between the boards, boarded (its board is empty here), and
    // no warning.
    use std::sync::{Arc, Mutex};
    let rejseplanen = rejseplanen_at_kolding(&["8600083", "8600219"]).await;
    let asked_db = Arc::new(Mutex::new(Vec::new()));
    let log = asked_db.clone();
    let db_base = crate::testkit::serve(axum::Router::new().fallback(move |uri: axum::http::Uri| async move {
        log.lock().unwrap().push(uri.path().to_owned());
        (axum::http::StatusCode::NOT_FOUND, "")
    }))
    .await;
    let db = crate::db::Db::new(
        &db_base,
        crate::db::Credentials { client_id: "id".to_owned(), api_key: "key".to_owned() },
        "t",
    )
    .unwrap();
    let rp = crate::rejseplanen::Rejseplanen::new(&rejseplanen, "t").unwrap();
    let geocode = transitous_at_kolding().await;
    let motis = crate::motis::Motis::new(&geocode, "t").unwrap();

    let mut stations = Stations::default();
    let mut danish = |name: &'static str, id: &'static str| {
        let ident = [rp_id(id.trim_start_matches("dk-rejseplanen_").trim_start_matches('0'), name)];
        stations.intern(Sighting { name, idents: &ident, motis_id: Some(id), ..Sighting::default() })
    };
    let kolding = danish("Kolding St.", "dk-rejseplanen_000008600083");
    let bramming = danish("Bramming St.", "dk-rejseplanen_000008600219");
    let span = |from: &str, to: &str| -> (Timestamp, Timestamp) {
        let at = |s: &str| format!("2026-12-06T{s}:00+01:00").parse().unwrap();
        (at(from), at(to))
    };
    let corridor = HashMap::from([(kolding, span("18:30", "19:00")), (bramming, span("19:00", "19:30"))]);
    let (mut discovered, mut warnings) = (Vec::new(), Vec::new());
    let boarders = super::Boarders::default().then(Some(&rp)).then(Some(&db));
    let boards = super::fetch_boards(
        &motis,
        &boarders,
        &mut stations,
        &corridor,
        &mut super::Taken::default(),
        &mut discovered,
        &mut warnings,
    )
    .await;
    assert!(boards[&kolding].visits.iter().any(|v| v.label() == "IC 863"), "{warnings:?}");
    assert!(boards[&bramming].visits.iter().any(|v| v.label() == "IC 863"), "{warnings:?}");
    assert!(discovered.contains(&"Vejen St.".to_owned()), "{discovered:?}");
    assert_eq!(warnings, Vec::<String>::new());
    assert!(asked_db.lock().unwrap().contains(&"/timetables/v1/station/Vejen".to_owned()));

    // Transitous's IC 863 (its times Rejseplanen's) also stops at Vejen St.,
    // a station no board names: it is on the run's route under Transitous's
    // name, so between the boards' calls it is the train's stop, not
    // another name for a station called at.
    let vejen = stations.intern(Sighting {
        name: "Vejen St.",
        motis_id: Some("dk-rejseplanen_000008600223"),
        ..Sighting::default()
    });
    let at = |s: &str| -> Timestamp { format!("2026-12-06T{s}:00+01:00").parse().unwrap() };
    let stop = |station: StationIdx, arrival: &str, departure: &str| Call {
        arrival: Some(Time { planned: at(arrival), actual: at(arrival) }),
        departure: Some(Time { planned: at(departure), actual: at(departure) }),
        ..call(station.0, false, "", "")
    };
    let copy = Trip {
        calls: vec![stop(kolding, "18:46", "18:48"), stop(vejen, "19:01", "19:02"), stop(bramming, "19:15", "19:17")],
        ..motis_trip("IC 863", Some(LongDistance), &[])
    };
    let trips = merge(&stations.list, &boards, raw(vec![("m", copy)]), Vec::new(), false);
    let ic = trips.iter().find(|t| t.label == "IC 863").unwrap();
    let mut calls = calls_of(ic);
    calls.sort_unstable();
    assert_eq!(calls, [(kolding.0, true), (bramming.0, true), (vejen.0, false)]);
}

// Origin: review — hunter on PR #188: with Trafikverket's station list failing, every station on Rejseplanen's routes was dropped (Trafikverket, after Rejseplanen, failed to identify each, which keeps the route's station unboarded) and the failure was said once per route name; data as in `rejseplanens_boards_keep_the_stops_they_name_and_names_db_lacks_warn_nothing` (Kolding St. and Bramming St. recorded, DB answering no lookup invented), with Trafikverket and Transitous's departures asked, Trafikverket refusing everything (invented: 400). Point: a source that can board nothing this search keeps no other's station from being boarded, and its failure is said once.
#[tokio::test]
async fn trafikverket_without_its_station_list_keeps_no_station_on_rejseplanens_routes_from_its_board() {
    let rejseplanen = rejseplanen_at_kolding(&["8600083", "8600219"]).await;
    let db_base =
        crate::testkit::serve(axum::Router::new().fallback(|| async { (axum::http::StatusCode::NOT_FOUND, "") })).await;
    let db = crate::db::Db::new(
        &db_base,
        crate::db::Credentials { client_id: "id".to_owned(), api_key: "key".to_owned() },
        "t",
    )
    .unwrap();
    let rp = crate::rejseplanen::Rejseplanen::new(&rejseplanen, "t").unwrap();
    let refusing = crate::testkit::serve(
        axum::Router::new().fallback(|| async { (axum::http::StatusCode::BAD_REQUEST, "refused") }),
    )
    .await;
    let tv = crate::trafikverket::Trafikverket::new(&refusing, "key", "t").unwrap();
    let geocode = transitous_at_kolding().await;
    let motis = crate::motis::Motis::new(&geocode, "t").unwrap();
    let swedish = Swedish::new(&tv, &motis);

    let mut stations = Stations::default();
    let mut danish = |name: &'static str, id: &'static str| {
        let ident = [rp_id(id.trim_start_matches("dk-rejseplanen_").trim_start_matches('0'), name)];
        stations.intern(Sighting { name, idents: &ident, motis_id: Some(id), ..Sighting::default() })
    };
    let kolding = danish("Kolding St.", "dk-rejseplanen_000008600083");
    let bramming = danish("Bramming St.", "dk-rejseplanen_000008600219");
    let span = |from: &str, to: &str| -> (Timestamp, Timestamp) {
        let at = |s: &str| format!("2026-12-06T{s}:00+01:00").parse().unwrap();
        (at(from), at(to))
    };
    let corridor = HashMap::from([(kolding, span("18:30", "19:00")), (bramming, span("19:00", "19:30"))]);
    let (mut discovered, mut warnings) = (Vec::new(), Vec::new());
    let boarders = super::Boarders::default()
        .then(Some(&rp))
        .then(Some(&swedish.boarding))
        .then(Some(&swedish.stand_in))
        .then(Some(&db));
    super::fetch_boards(
        &motis,
        &boarders,
        &mut stations,
        &corridor,
        &mut super::Taken::default(),
        &mut discovered,
        &mut warnings,
    )
    .await;
    assert!(discovered.contains(&"Vejen St.".to_owned()), "{discovered:?} {warnings:?}");
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].starts_with("Trafikverket stations: "), "{warnings:?}");
    assert_eq!(tv.request_count(), 1);
}

#[test]
fn unmerged_motis_trains_lose_calls_their_board_rules_out() {
    let stations = db_stations(&["A", "B", "C"]);
    let mut b = Boards::new();
    cover(&mut b, 0, &[(at("08:00"), Regional)]);
    cover(&mut b, 1, &[(at("08:00"), LongDistance)]);
    let re = motis_trip("RE 4711", Some(Regional), &[(0, "", "08:00"), (1, "08:30", "08:31"), (2, "09:00", "")]);
    let bus = motis_trip("Bus 12", None, &[(0, "", "08:10"), (2, "08:50", "")]);
    let trips = merge(&stations, &b, raw(vec![("bus", bus), ("re", re)]), Vec::new(), false);
    assert_eq!(labels(&trips), ["Bus 12", "RE 4711"]);
    assert_eq!(calls_of(&trips[0]), [(0, false), (2, false)]);
    assert_eq!(calls_of(&trips[1]), [(1, false), (2, false)]);
}

// Origin: bug — without DB data, Transitous and EFA copies of a train stayed apart (Transitous had ICE 273 22 min off at Mannheim), d637623 (direct commit, no PR); data invented
#[test]
fn copies_of_a_train_from_two_feeds_become_one_with_efa_times() {
    // ICE 273 without DB data, EFA's times are right: Transitous has it 10
    // minutes later at Karlsruhe (and 22 at Mannheim), one at Freiburg. The
    // feeds also disagree on its class.
    let stations = db_stations(&["Mannheim", "Karlsruhe", "Offenburg", "Freiburg", "Basel"]);
    let efa = motis_trip("ICE 273", Some(Regional), &[(1, "06:49", "06:51"), (3, "08:00", "")]);
    let transitous = |karlsruhe: (&'static str, &'static str), mannheim: &'static str| {
        motis_trip(
            "ICE 273",
            Some(LongDistance),
            &[
                (0, "", mannheim),
                (1, karlsruhe.0, karlsruhe.1),
                (2, "07:29", "07:30"),
                (3, "08:01", "08:03"),
                (4, "08:45", ""),
            ],
        )
    };
    let cases = [
        // Stops are taken only where the copies agree around them: Basel after
        // Freiburg, but not Mannheim and Offenburg next to Karlsruhe.
        (
            "disagreeing at Karlsruhe",
            transitous(("06:59", "07:01"), "06:37"),
            vec![(1, "06:49"), (3, "08:00"), (4, "08:45")],
        ),
        (
            "agreeing everywhere",
            transitous(("06:49", "06:51"), "06:15"),
            vec![(0, "06:15"), (1, "06:49"), (2, "07:29"), (3, "08:00"), (4, "08:45")],
        ),
    ];
    for (what, transitous, expected) in cases {
        // Either key order: EFA's copy is the base.
        for (efa_id, transitous_id) in [("efa:z:1:20261025", "0-delfi"), ("efa:a:1:20261025", "zz-delfi")] {
            let trips = merge(
                &stations,
                &Boards::new(),
                raw(vec![(transitous_id, transitous.clone()), (efa_id, efa.clone())]),
                Vec::new(),
                false,
            );
            assert_eq!(trips.len(), 1, "{what}, {efa_id}");
            let mut times: Vec<_> = trips[0].calls.iter().map(|c| (c.station.0, c.planned())).collect();
            times.sort_unstable();
            let expected: Vec<_> = expected.iter().map(|&(s, t)| (s, Some(at(t)))).collect();
            assert_eq!(times, expected, "{what}, {efa_id}");
        }
    }
}

// Origin: bug — one train from several feeds without DB data, d637623 (direct commit, no PR); data invented
#[test]
fn feed_trains_sharing_a_number_but_no_time_stay_apart() {
    // An hour apart: two runs whose feeds give the line's number ("RE7" → 7).
    let stations = db_stations(&["A", "B"]);
    let early = motis_trip("RE7", Some(Regional), &[(0, "", "08:00"), (1, "08:30", "")]);
    let late = motis_trip("RE7", Some(Regional), &[(0, "", "09:00"), (1, "09:30", "")]);
    let trips = merge(&stations, &Boards::new(), raw(vec![("a", early), ("b", late)]), Vec::new(), false);
    assert_eq!(trips.len(), 2);
    // Two minutes apart at one station is the same train, whatever the class.
    let a = motis_trip("ICE 5", Some(LongDistance), &[(0, "", "08:00"), (1, "08:30", "")]);
    let b = motis_trip("5", Some(Regional), &[(0, "", "08:02"), (1, "08:45", "")]);
    let trips = merge(&stations, &Boards::new(), raw(vec![("a", a), ("b", b)]), Vec::new(), false);
    assert_eq!(labels(&trips), ["ICE 5"]);
    // Trams and buses: line numbers, so no merging by number.
    let a = motis_trip("4", None, &[(0, "", "08:00"), (1, "08:30", "")]);
    let b = motis_trip("4", None, &[(0, "", "08:01"), (1, "08:45", "")]);
    let trips = merge(&stations, &Boards::new(), raw(vec![("a", a), ("b", b)]), Vec::new(), false);
    assert_eq!(trips.len(), 2);
}

// Origin: bug — without DB credentials EFA and Transitous copies of one train stayed two trips, 699f662 (PR #24, Flourish finding 6006); data invented
#[test]
fn feed_copies_without_a_shared_number_merge_by_the_same_times_at_two_stations() {
    // Where DB has no data (past days, abroad), its board-less trains still
    // come together by times: copies whose numbers differ or are missing.
    let stations: Vec<Station> = ["A", "B", "C", "D"].iter().map(|&n| station(n, None)).collect();
    let trip = |label: &str, class, numbers: &[u32], stops: &[(usize, &str, &str)]| Trip {
        numbers: numbers.to_vec(),
        ..motis_trip(label, class, stops)
    };
    let three = [(0, "", "08:00"), (1, "08:30", "08:31"), (2, "09:00", "")];
    let ice_76 = [(0, "", "08:00"), (1, "09:00", "09:05"), (2, "10:00", "")];
    let ice_2558 = [(1, "", "09:05"), (2, "10:00", "")];
    let further = |a, b_arr, b_dep, c_arr, c_dep| [(0, "", a), (1, b_arr, b_dep), (2, c_arr, c_dep), (3, "09:30", "")];
    let late_b = [(0, "", "08:00"), (1, "08:31", "08:31"), (2, "09:00", "")];
    let cases = [
        // EFA names the number "Zug 4711" but gives no train number; Transitous names the line.
        (
            "EFA without a train number",
            trip("Zug 4711", Some(Regional), &[], &three),
            trip("RB44 (4711)", Some(Regional), &[4711], &three),
        ),
        // Coupled, the second boarded where the first stops.
        (
            "coupled ICEs",
            trip("ICE 76", Some(LongDistance), &[76], &ice_76),
            trip("ICE 2558", Some(LongDistance), &[2558], &ice_2558),
        ),
        // Transitous's copy goes on to D; the feeds disagree at C, next to it.
        (
            "copies disagreeing next to a stop one lists",
            trip("Zug 4711", Some(Regional), &[], &three),
            trip("RB44 (4711)", Some(Regional), &[4711], &further("08:00", "08:30", "08:31", "09:05", "09:06")),
        ),
        (
            "copies two minutes apart",
            trip("Zug 4711", Some(Regional), &[], &three),
            trip("RB44 (4711)", Some(Regional), &[4711], &further("08:02", "08:32", "08:33", "09:02", "09:03")),
        ),
        // One copy without the number, a minute off at B: the same name.
        (
            "a named copy a minute off",
            trip("Öresundståg", Some(Regional), &[], &three),
            trip("Öresundståg (1036)", Some(Regional), &[1036], &late_b),
        ),
        (
            "a line's copy a minute off",
            trip("RE2", Some(Regional), &[], &three),
            trip("RE2 (10234)", Some(Regional), &[10234], &late_b),
        ),
        // Bare RAIL and trams have no class; a trip name adds "(n)" to the label.
        ("bare rail copies", trip("RE2", None, &[], &three), trip("RE2 (10234)", None, &[10234], &three)),
        ("tram copies", trip("RNV 4", None, &[], &three), trip("RNV 4 (12345)", None, &[12345], &three)),
    ];
    // Copies of one train come from two feeds (EFA's, or two of Transitous's):
    // one feed lists a run once.
    let ids =
        [("efa:x:1:20261024", "20261024_08:00_de-DELFI_1"), ("20261024_08:00_de-DELFI_1", "20261024_08:00_de-VRN_2")];
    let mut apart = Vec::new();
    for (what, a, b) in cases {
        for (id_a, id_b) in ids {
            let trips =
                merge(&stations, &Boards::new(), raw(vec![(id_a, a.clone()), (id_b, b.clone())]), Vec::new(), false);
            if trips.len() != 1 {
                apart.push(format!("{what} ({id_a}): {:?}", labels(&trips)));
            }
        }
    }
    assert!(apart.is_empty(), "{apart:#?}");
    // A tram's or bus's copies keep their run's minute at every stop both
    // list (`in_step`), with DB as without: a copy three minutes off at one
    // stop is the line's other run, which can share the next stops' minutes
    // (line 58 at Nürnberg Wacholderweg, hunter on #178). This case expected
    // one trip from 699f662 on; its data was invented, never observed.
    let bus = |o| [(0, "", o), (1, "10:01", "10:01"), (2, "10:05", "10:05"), (3, "10:09", "")];
    let (a, b) = (trip("Bus 12", None, &[], &bus("09:57")), trip("Bus 12", None, &[], &bus("10:00")));
    for (id_a, id_b) in ids {
        let trips =
            merge(&stations, &Boards::new(), raw(vec![(id_a, a.clone()), (id_b, b.clone())]), Vec::new(), false);
        assert_eq!(labels(&trips), ["Bus 12", "Bus 12"], "copies disagreeing at a stop both list ({id_a})");
    }
}

#[test]
fn coupled_portions_of_one_feed_stay_separate_trains() {
    // Origin: recorded — Göteborg C → Bad Dürkheim, 21 Dec 2026 18:30, Transitous departures at Hässleholm/Eslöv/Lund and itineraries (queried 4 Dec 2026); the phantom "IC → Malmö C" of PR #147; test added 20743f0.
    // Past Trafikverket's horizon the boards are Transitous's. Entur lists
    // the Snälltåget from Stockholm as three trips, numbered none: the IC to
    // Malmö C (92b4) and the NT to Berlin (fae5) at the very same times up
    // to Malmö C, and the NT from Malmö C (e14b), the itineraries' ride, at
    // fae5's times from there. One feed lists a run once: three trains.
    let boards = [
        include_str!("../testdata/motis/stoptimes_hassleholm_snalltaget.json"),
        include_str!("../testdata/motis/stoptimes_eslov_snalltaget.json"),
        include_str!("../testdata/motis/stoptimes_lund_snalltaget.json"),
    ];
    let departures: Vec<Leg> = boards
        .iter()
        .flat_map(|text| {
            let answer: serde_json::Value = serde_json::from_str(text).unwrap();
            serde_json::from_value::<Vec<crate::motis::StopTime>>(answer["stopTimes"].clone()).unwrap()
        })
        .filter_map(crate::motis::StopTime::onward)
        .collect();
    let plan: serde_json::Value =
        serde_json::from_str(include_str!("../testdata/motis/plan_snalltaget_e14b.json")).unwrap();
    let itineraries: Vec<Itinerary> = serde_json::from_value(plan["itineraries"].clone()).unwrap();
    let (mut stations, mut rough) = rough(&itineraries, false);
    add_departures(&mut rough, &departures, &HashMap::new(), &mut stations).unwrap();
    let trips = merge(&stations.list, &Boards::new(), rough.trips, Vec::new(), false);

    let names = |t: &Trip| t.calls.iter().map(|c| stations.list[c.station.0].name.as_str()).collect::<Vec<_>>();
    let mut runs: Vec<_> = trips.iter().map(|t| (t.label.as_str(), t.headsign.as_deref(), names(t))).collect();
    runs.sort();
    let to_malmo = ["Hässleholm Centralstation", "Eslöv station", "Lund Centralstation", "Malmö Centralstation"];
    let from_malmo = ["Malmö Centralstation", "København syd station", "Hamburg Hauptbahnhof"];
    assert_eq!(
        runs,
        [
            // 92b4, ending at Malmö C: no "IC → Malmö C" beyond it.
            ("IC", Some("Malmö C"), to_malmo.to_vec()),
            // fae5, on to Berlin.
            ("NT", Some("Berlin Hbf"), [&to_malmo[..], &from_malmo[1..], &["Berlin Hauptbahnhof"]].concat()),
            // e14b, known as far as the itineraries ride it.
            ("NT", Some("Berlin Hbf"), from_malmo.to_vec()),
        ]
    );
}

#[test]
fn northbound_portions_and_the_day_train_they_meet_stay_three_trains() {
    // Origin: recorded — Snälltåget northbound, Berlin Hbf → Malmö C / Stockholm C
    // and 3940 Malmö C → Stockholm C, Transitous (Entur, Trafiklab), night
    // 21/22 Dec 2026 (queried 3 Dec); the case of review finding 4776980356 on
    // PR #147, test added 20743f0. Entur's two NTs, neither numbered, part after København syd:
    // one ends at Malmö C, the other passes it by for Lund and Stockholm.
    // Trafiklab's 3940 starts at Malmö C and has the Stockholm NT's very times
    // from Lund. Each has stops of its own on the same side of the stations it
    // shares (`one_run`): three trains. No Entur IC joins the NT at its times.
    let to_malmo = [
        ("Berlin Hbf", "", "20:52"),
        ("Hamburg Hbf", "23:45", "23:59"),
        ("København syd", "30:11", "30:14"),
        ("Malmö C", "30:45", ""),
    ];
    let sweden = [
        ("Lund C", "32:28", "32:30"),
        ("Eslöv", "32:41", "32:41"),
        ("Hässleholm C", "33:05", "33:05"),
        ("Alvesta", "33:45", "33:45"),
        ("Nässjö C", "34:25", "34:25"),
        ("Linköping C", "35:20", "35:20"),
        ("Norrköping C", "35:47", "35:47"),
        ("Södertälje syd", "36:55", "36:55"),
        ("Stockholm C", "37:17", ""),
    ];
    let to_stockholm: Vec<_> = to_malmo[..3].iter().chain(&sweden).copied().collect();
    let day: Vec<_> = std::iter::once(("Malmö C", "", "32:18")).chain(sweden).collect();
    let run = |id, mode, name, number, headsign: &str, stops: &[(&str, &str, &str)]| {
        let mut leg = service(id, mode, name, number, stops);
        leg.headsign = Some(headsign.to_owned());
        Itinerary { legs: vec![leg] }
    };
    // Either NT's trip id may sort first.
    let (one, other) = (
        "20261221_20:52_no-Entur_SNT:ServiceJourney:0f1b41f7-764f-52a6-9f0f-b1583b8aa85e",
        "20261221_20:52_no-Entur_SNT:ServiceJourney:006acd4b-978f-56d9-a958-f133caaaec6a",
    );
    for (malmo_id, stockholm_id) in [(one, other), (other, one)] {
        let itineraries = [
            run(malmo_id, Mode::NightRail, "NT", None, "Malmö C", &to_malmo),
            run(stockholm_id, Mode::NightRail, "NT", None, "Stockholm C", &to_stockholm),
            run(
                "20261222_08:18_se-Trafiklab_783940003940000020",
                Mode::LongDistance,
                "3940",
                Some("3940"),
                "Stockholm Centralstation",
                &day,
            ),
        ];
        let (stations, rough) = rough(&itineraries, false);
        let trips = merge(&stations.list, &Boards::new(), rough.trips, Vec::new(), false);
        let names = |t: &Trip| t.calls.iter().map(|c| stations.list[c.station.0].name.clone()).collect::<Vec<_>>();
        let mut runs: Vec<_> = trips.iter().map(|t| (t.label.as_str(), t.headsign.as_deref(), names(t))).collect();
        runs.sort();
        let stops = |stops: &[(&str, &str, &str)]| -> Vec<String> { stops.iter().map(|s| s.0.to_owned()).collect() };
        assert_eq!(
            runs,
            [
                ("3940", Some("Stockholm Centralstation"), stops(&day)),
                ("NT", Some("Malmö C"), stops(&to_malmo)),
                ("NT", Some("Stockholm C"), stops(&to_stockholm))
            ],
            "NT to Malmö C {malmo_id}"
        );
    }
}

// Origin: guard — two trips of one feed ending together stay two trains (the guard of the first merge rule), 20743f0 (PR #147); data invented
#[test]
fn coupled_portions_of_one_feed_ending_together_stay_two_trains() {
    // Invented shape, not observed: the guard of PR #147's first rule, which
    // let a feed's trip go into another of its trips where neither goes on.
    // ICE 2558, boarded at B, runs coupled to ICE 76 up to C, where both end:
    // two trips of one feed at the same times are coupled portions, two trains.
    let ice_76 = [("A", "", "08:00"), ("B", "09:00", "09:05"), ("C", "10:00", "")];
    let ice_2558 = [("B", "", "09:05"), ("C", "10:00", "")];
    let itineraries = [
        Itinerary {
            legs: vec![service("20261024_08:00_de-DELFI_1", Mode::HighspeedRail, "ICE 76", Some("76"), &ice_76)],
        },
        Itinerary {
            legs: vec![service("20261024_08:00_de-DELFI_2", Mode::HighspeedRail, "ICE 2558", Some("2558"), &ice_2558)],
        },
    ];
    let (stations, rough) = rough(&itineraries, false);
    let trips = merge(&stations.list, &Boards::new(), rough.trips, Vec::new(), false);
    assert_eq!(labels(&trips), ["ICE 76", "ICE 2558"]);
}

// Origin: recorded — IRIS plan boards of Hamburg-Harburg and Hamburg Hbf,
// 24 Oct 2026 10:00–11:00 (queried 24 Oct 2026): ICE 686 arrives at
// Harburg 10:44 and leaves 10:46 hidden (hi="1": not to be boarded there
// for Hamburg Hbf), arriving there 10:57.
#[test]
fn db_trains_are_boarded_and_left_only_where_iris_shows_the_event() {
    let stations = db_stations(&["Hamburg-Harburg", "Hamburg Hbf"]);
    let mut visits = run(
        "-3171428142048177713-2610240511",
        "ICE 686",
        Some(LongDistance),
        &[(0, "10:44", "10:46"), (1, "10:57", "")],
    );
    visits[0].1.departure.as_mut().unwrap().hidden = Some(true);
    let (trip, ..) = board_trip(&stations, visits.iter().map(|(s, v)| (StationIdx(*s), v)).collect());
    let access: Vec<Access> = trip.calls.iter().map(|c| c.access).collect();
    // The arrival's rule at Hamburg Hbf; it has no departure there to say one for.
    let hbf = Access { board: None, alight: Some(true) };
    assert_eq!(access, [Access { board: Some(false), alight: Some(true) }, hbf]);
}

// Origin: recorded — IRIS plan boards of Düsseldorf Hbf (24 Oct 2026, 23:00)
// and Frankfurt(Main)Hbf (25 Oct 2026, 03:00), queried 24 Oct 2026: NJ 403
// and IC 60403 coupled (runs -5851721557238592488 and 7582314568044505717 of
// 24 Oct 20:40), the NJ hiding its arrival at Düsseldorf (23:40) and both
// events at Frankfurt (02:58/03:21), the IC none; NJ 402 and IC 60402
// (runs 8868050453695511606 and 4753870957390372842 of 24 Oct 19:20) at
// Frankfurt 02:44/03:11, the NJ hiding both. Review of PR #157: the joined
// train had the rules of the run whose trip id sorts first. Times CEST.
#[test]
fn coupled_db_runs_are_boarded_and_left_where_either_lets_passengers() {
    let stations = db_stations(&["Düsseldorf Hbf", "Frankfurt(Main)Hbf"]);
    let event = |t: &str, hidden: bool| {
        Some(Event {
            planned: Some(format!("2026-{t}:00+02:00").parse::<Timestamp>().unwrap()),
            hidden: Some(hidden),
            ..Event::default()
        })
    };
    let visit = |trip: &str, seq, label: &str, arrival: (&str, bool), departure: (&str, bool)| {
        let (category, number) = label.split_once(' ').unwrap();
        Visit {
            starts: false,
            trip: trip.to_owned(),
            seq,
            number: number.parse().ok(),
            class: Some(LongDistance),
            category: Some(category.to_owned()),
            line: None,
            arrival: event(arrival.0, arrival.1),
            departure: event(departure.0, departure.1),
            stop: None,
        }
    };
    let (nj, ic) = ("-5851721557238592488-2610242040", "7582314568044505717-2610242040");
    let night = boards([
        (0, visit(nj, 6, "NJ 403", ("10-24T23:40", true), ("10-24T23:42", false))),
        (1, visit(nj, 12, "NJ 403", ("10-25T02:58", true), ("10-25T03:21", true))),
        (0, visit(ic, 6, "IC 60403", ("10-24T23:40", false), ("10-24T23:42", false))),
        (1, visit(ic, 12, "IC 60403", ("10-25T02:58", false), ("10-25T03:21", false))),
    ]);
    let (nj, ic) = ("8868050453695511606-2610241920", "4753870957390372842-2610241920");
    let south = boards([
        (1, visit(nj, 8, "NJ 402", ("10-25T02:44", true), ("10-25T03:11", true))),
        (1, visit(ic, 8, "IC 60402", ("10-25T02:44", false), ("10-25T03:11", false))),
    ]);
    // NJ 403's trip id sorts before IC 60403's, IC 60402's before NJ 402's.
    for (boards, label, calls) in [(night, "NJ 403 + IC 60403", 2), (south, "IC 60402 + NJ 402", 1)] {
        let trips = merge(&stations, &boards, HashMap::new(), Vec::new(), false);
        assert_eq!(labels(&trips), [label]);
        let may: Vec<_> = trips[0].calls.iter().map(|c| (c.access.may_board(), c.access.may_alight())).collect();
        assert_eq!(may, vec![(true, true); calls], "{label}");
    }
}

// Origin: recorded — Göteborg C → Bad Dürkheim, 21 Dec 2026 06:00, searched
// 7 Dec 2026 (Trafikverket had published 21 Dec since): no Öresundståg
// reached København H, earliest arrival Tue 22 Dec 05:19 instead of Mon
// 20:58. Trafikverket announces Öresundståg 1043 (ToLocation Dk.kh,
// Köpenhamn H) from Göteborg C 06:25 up to Malmö C 09:18/09:20, Triangeln
// 09:23 and Hyllie 09:27/09:29, nothing past; 1046 (FromLocation Hie) from
// Hyllie 10:27/10:33 on. Transitous's copies (Rejseplanen's feed) go on to
// or come from Københavns Lufthavn St. and København H, which DB names
// "Koebenhavn H". The runs cut to Hyllie, Triangeln and Malmö C; times UTC.
#[test]
fn a_copy_keeps_its_stops_past_where_trafikverket_announces_the_train() {
    let stations = tv_stations(&[("Mc", (55.609, 13.000)), ("Tri", (55.594, 13.001)), ("Hie", (55.563, 12.975))]);
    let by_sig = stations.iter().map(|s| (s.signature.as_str(), s)).collect();
    let moment = |hhmm: &str| {
        (!hhmm.is_empty()).then(|| crate::timetable::Moment { planned: at(hhmm), live: None, cancelled: false })
    };
    let stop = |sig: &str, arrival: &str, departure: &str| crate::trafikverket::Stop {
        signature: sig.to_owned(),
        arrival: moment(arrival),
        departure: moment(departure),
    };
    let south = [("Mc", "08:18", "08:20"), ("Tri", "08:23", "08:23"), ("Hie", "08:27", "08:29")];
    let south_copy = [("Lufthavn", "08:43", "08:45"), ("København H", "08:58", "09:01")];
    let north = [("Hie", "09:27", "09:33"), ("Tri", "09:36", "09:36"), ("Mc", "09:40", "09:42")];
    let north_copy = [("København H", "08:56", "08:59"), ("Lufthavn", "09:13", "09:15")];
    for (ident, announced, danish, southbound) in
        [("1043", south, south_copy, true), ("1046", north, north_copy, false)]
    {
        let run = crate::trafikverket::Run {
            key: crate::trafikverket::RunKey { ident: ident.to_owned(), date: "2026-12-21".to_owned() },
            product: Some("Öresundståg".to_owned()),
            class: Regional,
            stops: announced.iter().map(|&(sig, a, d)| stop(sig, a, d)).collect(),
        };
        let mut interned = Stations::default();
        let fed = run_trip(&run.timetable_run(&by_sig), &mut interned);
        let airport = interned.intern(Sighting { name: "Københavns Lufthavn St.", ..Sighting::default() });
        let copenhagen = interned.intern(Sighting {
            name: "København H",
            idents: &[db_id("8600626", Some("Koebenhavn H"))],
            ..Sighting::default()
        });
        let at_danish = |name: &str| if name == "Lufthavn" { airport.0 } else { copenhagen.0 };
        let swedish = announced.iter().enumerate().map(|(i, &(_, a, d))| (i, a, d));
        let danish = danish.iter().map(|&(name, a, d)| (at_danish(name), a, d));
        let stops: Vec<(usize, &str, &str)> =
            if southbound { swedish.chain(danish).collect() } else { danish.chain(swedish).collect() };
        let label = format!("Öresundståg {ident}");
        let copy = motis_trip(&label, Some(Regional), &stops);
        let trips = merge(&interned.list, &Boards::new(), raw(vec![("m", copy)]), vec![fed], false);
        assert_eq!(labels(&trips), [label.as_str()]);
        let mut called: Vec<usize> = trips[0].calls.iter().map(|c| c.station.0).collect();
        called.sort_unstable();
        assert_eq!(called, [0, 1, 2, airport.0, copenhagen.0], "{label}");
    }
}

// Origin: bug — the user's search of 9 Jan 2027, as in
// `a_train_running_on_into_sweden_comes_as_a_ride_of_its_whole_run`: no planner
// rode Öresundståg 1045. Recorded: its run from Rejseplanen's board of
// København H, and Trafikverket's announcements from Malmö C 09:33/09:35 to
// Hyllie 09:42/09:44, cut to these; times UTC.
#[tokio::test]
async fn rejseplanens_ride_takes_a_swedish_train_on_to_copenhagen() {
    let recorded: serde_json::Value =
        serde_json::from_str(include_str!("../testdata/rejseplanen/koebenhavn_270109_10.json")).unwrap();
    let answer = move |body: String| {
        let body: serde_json::Value = serde_json::from_str(&body).unwrap();
        let req = &body["svcReqL"][0]["req"];
        let of = |kind: &str, key: &str| recorded[kind][req[key].as_str()?].as_str();
        of("boards", "type").or_else(|| of("journeys", "jid")).unwrap().to_owned()
    };
    let rejseplanen =
        crate::testkit::serve(axum::Router::new().fallback(move |body: String| async move { answer(body) })).await;
    let rp = crate::rejseplanen::Rejseplanen::new(&rejseplanen, "t").unwrap();
    let at = |s: &str| -> Timestamp { format!("2027-01-09T{s}:00Z").parse().unwrap() };
    let board = rp.visits("8600626", &[at("09:00")], &|_, _| {}).await.unwrap();
    let list = tv_stations(&[("Mc", (55.609, 13.000)), ("Tri", (55.594, 13.001)), ("Hie", (55.563, 12.975))]);
    let by_sig = list.iter().map(|s| (s.signature.as_str(), s)).collect();
    let moment = |s: &str| Some(crate::timetable::Moment { planned: at(s), live: None, cancelled: false });
    let stops = [("Mc", "08:33", "08:35"), ("Tri", "08:38", "08:38"), ("Hie", "08:42", "08:44")];
    let run = crate::trafikverket::Run {
        key: crate::trafikverket::RunKey { ident: "1045".to_owned(), date: "2027-01-09".to_owned() },
        product: Some("Öresundståg".to_owned()),
        class: Regional,
        stops: stops
            .iter()
            .map(|&(sig, a, d)| crate::trafikverket::Stop {
                signature: sig.to_owned(),
                arrival: moment(a),
                departure: moment(d),
            })
            .collect(),
    };
    let mut stations = Stations::default();
    let fed = run_trip(&run.timetable_run(&by_sig), &mut stations);
    let mut rough = Rough {
        trips: HashMap::new(),
        corridor: HashMap::new(),
        footpaths: HashMap::new(),
        precedence: vec![PlannerId::Transitous],
    };
    add_departures(&mut rough, &board.legs, &HashMap::new(), &mut stations).unwrap();
    let trips = merge(&stations.list, &Boards::new(), rough.trips, vec![fed], false);
    let trips: Vec<&Trip> = trips.iter().filter(|t| t.numbers == [1045]).collect();
    let [trip] = trips.as_slice() else { panic!("one train: {trips:?}") };
    assert_eq!((trip.label.as_str(), trip.headsign.as_deref()), ("Öresundståg 1045", Some("Østerport St.")));
    let mut calls: Vec<&Call> = trip.calls.iter().collect();
    calls.sort_by_key(|c| c.planned());
    let names: Vec<&str> = calls.iter().map(|c| stations.list[c.station.0].name.as_str()).collect();
    let past: Vec<&str> =
        names.iter().copied().skip_while(|&n| !n.starts_with("Hie") && !n.starts_with("Hyllie")).collect();
    assert_eq!(
        past[1..],
        ["CPH Lufthavn", "Tårnby St.", "Ørestad St.", "København H", "Nørreport St.", "Østerport St."]
    );
    let known: HashSet<StationIdx> = calls.iter().map(|c| c.station).collect();
    assert_eq!(known.len(), calls.len(), "no stop twice: {names:?}");
}

// Origin: bug — the user's search of 9 Jan 2027: Öresundståg drawn to København H were "→ Hyllie", the last stop
// Trafikverket announces. Recorded: 1045's times at Malmö C, Hyllie and København H (UTC). Invented: a copy ending at
// Hyllie by another headsign, one without any, and Trafikverket's run ending there.
#[test]
fn a_train_running_on_past_its_announced_stops_is_headed_where_a_copy_says() {
    let stations = tv_stations(&[("Mc", (55.609, 13.000)), ("Hie", (55.563, 12.975))]);
    let by_sig = stations.iter().map(|s| (s.signature.as_str(), s)).collect();
    let moment = |hhmm: &str| Some(crate::timetable::Moment { planned: at(hhmm), live: None, cancelled: false });
    let on = [(0, "08:33", "08:35"), (1, "08:42", "08:44"), (2, "09:13", "")];
    let ends = [(0, "08:33", "08:35"), (1, "08:44", "")];
    for (announced_on, copy, headsign, expected) in [
        (true, &on[..], Some("Østerport"), "Østerport"),
        (true, &on[..], None, "Hie"),
        (true, &ends[..], Some("Hyllie St."), "Hie"),
        (false, &on[..], Some("Østerport"), "Hie"),
    ] {
        let stop = |signature: &str, arrival, departure| crate::trafikverket::Stop {
            signature: signature.to_owned(),
            arrival,
            departure,
        };
        let run = crate::trafikverket::Run {
            key: crate::trafikverket::RunKey { ident: "1045".to_owned(), date: "2027-01-09".to_owned() },
            product: Some("Öresundståg".to_owned()),
            class: Regional,
            stops: vec![
                stop("Mc", moment("08:33"), moment("08:35")),
                stop("Hie", moment("08:42"), moment("08:44").filter(|_| announced_on)),
            ],
        };
        let mut interned = Stations::default();
        let fed = run_trip(&run.timetable_run(&by_sig), &mut interned);
        interned.intern(Sighting { name: "København H", ..Sighting::default() });
        let mut motis = motis_trip("Re 1045", Some(Regional), copy);
        motis.headsign = headsign.map(str::to_owned);
        let trips = merge(&interned.list, &Boards::new(), raw(vec![("m", motis)]), vec![fed], false);
        let [trip] = trips.as_slice() else { panic!("one train: {trips:?}") };
        assert_eq!(trip.headsign.as_deref(), Some(expected), "{announced_on} {headsign:?}");
    }
}

// Origin: recorded — Snälltåget 3943 Stockholm C → Malmö C on 10 Dec 2026,
// queried 5 Dec 2026: Trafikverket's announcements (Cst departs 16:25 CET,
// Södertälje syd departs 16:45 only, Norrköping and Hässleholm arrive and
// depart, Malmö C arrives 21:30) and Transitous' departures at Stockholm C
// (Trafiklab's 3943: Södertälje boarding only, Hässleholm and Malmö C
// alighting only, Norrköping both). Review finding 4810173481 on PR #157:
// Trafikverket's run, the base, wiped Transitous' rules. Times UTC.
#[test]
fn trafikverket_runs_keep_their_announced_events_and_take_a_copys_other_rules() {
    let sigs = [("Cst", (59.33, 18.06)), ("Söö", (59.16, 17.65)), ("Nr", (58.6, 16.18)), ("Hm", (56.16, 13.77))];
    let stations = tv_stations(&[sigs[0], sigs[1], sigs[2], sigs[3], ("Mc", (55.61, 13.0))]);
    let by_sig = stations.iter().map(|s| (s.signature.as_str(), s)).collect();
    let moment = |hhmm: &str| {
        (!hhmm.is_empty()).then(|| crate::timetable::Moment { planned: at(hhmm), live: None, cancelled: false })
    };
    let stop = |sig: &str, arrival: &str, departure: &str| crate::trafikverket::Stop {
        signature: sig.to_owned(),
        arrival: moment(arrival),
        departure: moment(departure),
    };
    let run = crate::trafikverket::Run {
        key: crate::trafikverket::RunKey { ident: "3943".to_owned(), date: "2026-12-10".to_owned() },
        product: Some("Snälltåget".to_owned()),
        class: LongDistance,
        stops: vec![
            stop("Cst", "", "15:25"),
            stop("Söö", "", "15:45"),
            stop("Nr", "16:53", "16:53"),
            stop("Hm", "19:40", "19:40"),
            stop("Mc", "20:30", ""),
        ],
    };
    let mut interned = Stations::default();
    let fed = run_trip(&run.timetable_run(&by_sig), &mut interned);
    // What Trafikverket says itself: an event left unannounced may not be used.
    // Announced departing with nothing before: Stockholm C, where 3943 starts; Södertälje syd only departs too.
    let starts: Vec<bool> = fed.0.calls.iter().map(|c| c.starts == Some(true)).collect();
    assert_eq!(starts, [true, false, false, false, false]);
    let own: Vec<_> = fed.0.calls.iter().map(|c| c.access).collect();
    let says = |board, alight| Access { board, alight };
    assert_eq!(own[1..3], [says(None, Some(false)), says(None, None)]);
    // Transitous' copy, its ends' halves without rules as `leg_calls` gives them.
    let mut copy = motis_trip(
        "3943",
        Some(LongDistance),
        &[(0, "", "15:25"), (1, "15:45", "15:45"), (2, "16:53", "16:53"), (3, "19:40", "19:40"), (4, "20:30", "")],
    );
    let rules = [(Some(true), None), (Some(true), Some(false)), (Some(true), Some(true)), (Some(false), Some(true))];
    for (call, (board, alight)) in copy.calls.iter_mut().zip(rules.into_iter().chain([(None, Some(true))])) {
        call.access = says(board, alight);
    }
    let trips = merge(&interned.list, &Boards::new(), raw(vec![("3943", copy)]), vec![fed], false);
    // Merged with the copy, which begins there as any planner's leg: still where it starts.
    assert_eq!(trips[0].calls[0].starts, Some(true));
    assert_eq!(labels(&trips), ["Snälltåget 3943"]);
    let may: Vec<_> = trips[0].calls.iter().map(|c| (c.access.may_board(), c.access.may_alight())).collect();
    assert_eq!(may, [(true, false), (true, false), (true, true), (false, true), (false, true)]);
}

// Origin: recorded — Entur's NT e14b9d82 Malmö C → Hamburg Hbf, Transitous
// plan answers for 21 Dec 2026 (queried 4 Dec 2026): Malmö C, its first
// stop, has drop-off NOT_ALLOWED. Review finding 4810173486 on PR #157: a
// copy passing through there gives the train an arrival, and then its own
// rule for it, not the first stop's.
#[test]
fn a_ride_says_only_the_rules_of_the_halves_it_rides() {
    let plan: serde_json::Value =
        serde_json::from_str(include_str!("../testdata/motis/plan_snalltaget_e14b.json")).unwrap();
    let itineraries: Vec<Itinerary> = serde_json::from_value(plan["itineraries"].clone()).unwrap();
    let (stations, rough) = rough(&itineraries, false);
    let [(_, nt)] = rough.trips.iter().collect::<Vec<_>>()[..] else { panic!("one train") };
    let rules: Vec<_> = nt
        .trip
        .calls
        .iter()
        .map(|c| (stations.list[c.station.0].name.as_str(), c.access.board, c.access.alight))
        .collect();
    assert_eq!(
        rules,
        [
            ("Malmö Centralstation", Some(true), None),
            ("København syd station", Some(true), Some(true)),
            ("Hamburg Hauptbahnhof", None, Some(true)),
        ]
    );
}

// ---------------------------------------------------------------- DB boards

/// `fetch_boards` from Westend and Osthafen against a fake DB and MOTIS whose
/// geocoder answers `geocode`; DB trains run via `middle`. `evas` are
/// Westend's, `middle`'s and Osthafen's: each test uses its own, as DB
/// answers are cached across tests. Westend lies at `WESTEND`, the others
/// nowhere known. Discovered names, warnings, stations, boards, the requests
/// made (GET paths; OpenBoards' as "path eva HH", the window's Berlin hour)
/// and what was drawn.
async fn discover_between_westend_and_osthafen(
    geocode: axum::http::StatusCode,
    middle: &'static str,
    evas: [&'static str; 3],
) -> (Vec<String>, Vec<String>, Stations, Boards, Vec<String>, Vec<crate::sketch::Item>) {
    use std::sync::{Arc, Mutex};

    use axum::extract::{Request, State};
    use axum::http::StatusCode;

    #[derive(Clone)]
    struct Fake {
        log: Arc<Mutex<Vec<String>>>,
        geocode: StatusCode,
        middle: &'static str,
        evas: [&'static str; 3],
    }
    // ICE 1 leaves Westend at 08:00 UTC via `middle` (not in the corridor)
    // for Osthafen, arriving 12:00; ICE 2 arrives at Osthafen at 09:00. All
    // three are German stations: their boards are OpenBoards'.
    async fn answer(State(fake): State<Fake>, request: Request) -> (StatusCode, String) {
        let path = request.uri().path().to_owned();
        let (middle, [west, eva, east]) = (fake.middle, fake.evas);
        if let Some(board) = path.strip_prefix("/open-boards/v1/") {
            let body = axum::body::to_bytes(request.into_body(), usize::MAX).await.unwrap();
            let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
            let asked = body["stopPlaceOrStation"]["evaNumbers"][0].as_str().unwrap().to_owned();
            let hour = body["timeWindow"]["timeStart"].as_str().and_then(|s| s.get(11..13)).unwrap().to_owned();
            fake.log.lock().unwrap().push(format!("{path} {asked} {hour}"));
            let ice = |at: &str, number, start: &str, path: (&str, &[&str], &str)| {
                openboards_entry((&asked, at), ("ICE", "HIGH_SPEED_TRAIN", number, start), path)
            };
            let entries = match (board, asked.as_str()) {
                ("departures", a) if a == west => {
                    vec![ice("2026-10-24T10:00:00+02:00", 1, "2026-10-24T10:00:00+02:00", (west, &[eva], east))]
                }
                ("arrivals", a) if a == east => vec![
                    ice("2026-10-24T11:00:00+02:00", 2, "2026-10-24T10:30:00+02:00", (west, &[], east)),
                    ice("2026-10-24T14:00:00+02:00", 1, "2026-10-24T10:00:00+02:00", (west, &[eva], east)),
                ],
                _ => Vec::new(),
            };
            let names = [(west, "Westend"), (eva, middle), (east, "Osthafen")];
            return (StatusCode::OK, openboards_answer(board, &entries, &names));
        }
        fake.log.lock().unwrap().push(path.clone());
        let body = if path.starts_with("/timetables/v1/station/") {
            format!(r#"<station p="" meta="" name="{middle}" eva="{eva}" ds100="X" db="true"/>"#)
        } else if path == "/api/v1/geocode" {
            return (fake.geocode, "[]".to_owned());
        } else {
            String::new()
        };
        (StatusCode::OK, format!("<timetable>{body}</timetable>"))
    }
    let log = Arc::new(Mutex::new(Vec::new()));
    let fake = Fake { log: log.clone(), geocode, middle, evas };
    let base = crate::testkit::serve(axum::Router::new().fallback(answer).with_state(fake)).await;
    let (sketch, drawn) = crate::testkit::recording();
    let motis = crate::motis::Motis::new(&base, "umstieg-test").unwrap().sketching(sketch);
    let credentials = crate::db::Credentials { client_id: "id".to_owned(), api_key: "key".to_owned() };
    let db = crate::db::Db::new(&base, credentials, "umstieg-test").unwrap();

    let mut stations = Stations::default();
    let mut db_station = |name, eva, position| {
        let ids = [db_id(eva, Some(name))];
        stations.intern(Sighting { name, idents: &ids, position, ..Sighting::default() })
    };
    let (westend, osthafen) = (db_station("Westend", evas[0], Some(WESTEND)), db_station("Osthafen", evas[2], None));
    let corridor = HashMap::from([(westend, (at("08:00"), at("08:00"))), (osthafen, (at("12:00"), at("12:00")))]);
    let (mut discovered, mut warnings) = (Vec::new(), Vec::new());
    let boards = super::fetch_boards(
        &motis,
        &super::Boarders::default().then(Some(&db)),
        &mut stations,
        &corridor,
        &mut super::Taken::default(),
        &mut discovered,
        &mut warnings,
    )
    .await;
    let asked = log.lock().unwrap().clone();
    (discovered, warnings, stations, boards, asked, crate::testkit::taken(&drawn))
}

/// Where Westend lies.
const WESTEND: (f64, f64) = (50.119_051, 8.653_513);

/// An invented OpenBoards board entry: at `(eva, planned)` the train
/// `(category, transport type, number, scheduled start)` runs `(origin, via,
/// destination)`, the vias in travel order (as departures list them).
fn openboards_entry(
    (eva, planned): (&str, &str),
    (category, kind, number, start): (&str, &str, u32, &str),
    (origin, via, destination): (&str, &[&str], &str),
) -> serde_json::Value {
    serde_json::json!({
        "evaNumber": eva,
        "timeSchedule": planned,
        "time": planned,
        "timeType": "SCHEDULE",
        "journeyInfo": {
            "origin": { "evaNumber": origin },
            "destination": { "evaNumber": destination },
            "scheduledStartTime": start,
        },
        "transport": {
            "type": kind,
            "category": category,
            "journeyNumber": number,
            "via": via.iter().map(|e| serde_json::json!({ "evaNumber": e })).collect::<Vec<_>>(),
        },
    })
}

/// An OpenBoards answer listing `entries` as its `board` ("departures" or
/// "arrivals"), the stations named as `names` (eva, name) say.
fn openboards_answer(board: &str, entries: &[serde_json::Value], names: &[(&str, &str)]) -> String {
    let stop_places: Vec<serde_json::Value> = names
        .iter()
        .map(|(eva, name)| serde_json::json!({ "evaNumber": eva, "localizedNames": [{ "language": "deu", "name": name }] }))
        .collect();
    serde_json::json!({ board: entries, "stopPlaces": stop_places }).to_string()
}

// Origin: mutant — kills a surviving cargo-mutants mutant in discover/fetch_boards (mutation not recorded), afbfda2 (direct commit, no PR); data invented (OpenBoards-shaped answers since German boards come from OpenBoards)
#[tokio::test]
async fn stations_on_db_train_paths_get_boards_until_the_train_arrives() {
    // MOTIS knows no Mittelfeld: no position, but nothing to warn about.
    let (discovered, warnings, stations, boards, log, _) = discover_between_westend_and_osthafen(
        axum::http::StatusCode::OK,
        "Mittelfeld",
        ["8099701", "8099702", "8099703"],
    )
    .await;

    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(discovered, ["Mittelfeld"]);
    let mittelfeld = index_of(&stations, "Mittelfeld");
    assert!(boards.contains_key(&mittelfeld));
    // From 30 minutes before ICE 1 leaves Westend to 30 after it reaches
    // Osthafen, in Berlin hours: departures and arrivals of each, plus the
    // arrivals of the hour before and the departures of the hour after.
    let asked = |board: &str| -> Vec<String> {
        let prefix = format!("/open-boards/v1/{board} 8099702 ");
        let mut hours: Vec<String> = log.iter().filter_map(|p| p.strip_prefix(&prefix).map(str::to_owned)).collect();
        hours.sort();
        hours
    };
    assert_eq!(asked("departures"), ["09", "10", "11", "12", "13", "14", "15"]);
    assert_eq!(asked("arrivals"), ["08", "09", "10", "11", "12", "13", "14"]);
}

// Origin: bug — a failed MOTIS stop lookup was discarded with .ok() unlogged, a42fea9 (PR #17, Flourish finding 6067); data invented (OpenBoards-shaped answers since German boards come from OpenBoards)
#[tokio::test]
async fn a_failed_motis_stop_lookup_for_a_discovered_station_is_a_warning() {
    let (discovered, warnings, stations, boards, _, _) = discover_between_westend_and_osthafen(
        axum::http::StatusCode::INTERNAL_SERVER_ERROR,
        "Mittelberg",
        ["8099711", "8099712", "8099713"],
    )
    .await;

    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].starts_with("MOTIS stop lookup for Mittelberg: GET "), "{warnings:?}");
    assert!(warnings[0].ends_with("500 Internal Server Error"), "{warnings:?}");
    // The station is still used, from DB alone.
    assert_eq!(discovered, ["Mittelberg"]);
    let mittelberg = index_of(&stations, "Mittelberg");
    assert!(boards.contains_key(&mittelberg));
    assert_eq!(stations.list[mittelberg.0].position, None);
}

// Origin: feature — the progress sketch draws each DB board hour at its station, d6caa8b (PR #115); data invented (OpenBoards-shaped answers since German boards come from OpenBoards)
#[tokio::test]
async fn each_hour_of_a_db_board_is_drawn_at_its_station_if_it_has_a_position() {
    use crate::sketch::{Item, Place, Seen};
    let (_, _, _, _, _, drawn) = discover_between_westend_and_osthafen(
        axum::http::StatusCode::OK,
        "Mittelhof",
        ["8099721", "8099722", "8099723"],
    )
    .await;
    // ICE 1 leaves Westend at 08:00 UTC: OpenBoards lists it in that hour's
    // board only, the hour before is drawn with no trains seen. Osthafen and
    // Mittelhof lie nowhere known: not drawn.
    let hour = |h: &str, seen: Vec<Seen>| Item::Asked {
        place: Place { name: "Westend".to_owned(), at: (50.11905, 8.65351) },
        span: Some((at(h).as_second(), at(h).as_second() + 3600)),
        seen,
    };
    let ice_1 = Seen("db:1@2610241000".to_owned(), None, Some(at("08:00").as_second()));
    assert_eq!(drawn, [hour("07:00", Vec::new()), hour("08:00", vec![ice_1])]);
}

// ---------------------------------------------------------------- Trafikverket

/// Stand-in stations around Emmaboda (positions as on the map, roughly).
const GOTEBORG: (f64, f64) = (57.709, 11.974);

/// Transitous where it is never asked: the test supplies the trains another way.
fn unused_motis() -> crate::motis::Motis {
    crate::motis::Motis::new("http://127.0.0.1:9", "umstieg-test").unwrap()
}

/// Trafikverket's boards and Transitous's departures standing in for them,
/// as a search with Trafikverket's key asks them.
struct Swedish<'a> {
    boarding: crate::trafikverket::Boarding<'a>,
    stand_in: crate::departures::Departures<'a>,
}

impl<'a> Swedish<'a> {
    fn new(tv: &'a crate::trafikverket::Trafikverket, motis: &'a crate::motis::Motis) -> Self {
        Self {
            boarding: crate::trafikverket::Boarding::new(tv, motis.sketch().clone()),
            stand_in: crate::departures::Departures::new(motis, tv),
        }
    }

    fn boarders(&self) -> super::Boarders<'_> {
        super::Boarders::default().then(Some(&self.boarding)).then(Some(&self.stand_in))
    }
}

/// What a search makes of Sweden: Trafikverket's runs as trains, the
/// coverage of Trafikverket's boards, and whose boards were taken.
struct Sweden {
    trips: Vec<super::Fed>,
    coverage: Vec<(StationIdx, Coverage)>,
    boarded_by: BTreeSet<&'static str>,
    stood_in: BTreeSet<(&'static str, &'static str)>,
}

/// Sweden as `build` gets it: the corridor's stations as the sources identify
/// them, their boards and the change points', Trafikverket's or, where it
/// hasn't published them, Transitous's departures'.
async fn sweden(
    tv: &crate::trafikverket::Trafikverket,
    motis: &crate::motis::Motis,
    stations: &mut Stations,
    corridor: &HashMap<StationIdx, (Timestamp, Timestamp)>,
    ends: (StationIdx, StationIdx),
    discovered: &mut Vec<String>,
    warnings: &mut Vec<String>,
) -> Sweden {
    let swedish = Swedish::new(tv, motis);
    let boarders = swedish.boarders();
    let mut asked: Vec<StationIdx> = corridor.keys().copied().collect();
    asked.sort_unstable();
    for idx in asked {
        let (name, position) = (stations.list[idx.0].name.clone(), stations.list[idx.0].position);
        let (idents, said) = boarders.identify(super::Spot { position, ..super::Spot::named(&name) }).await;
        warnings.extend(said.failed);
        for ident in idents {
            stations.claim(idx, ident, None);
        }
    }
    let (mut boards, taken) = super::all_boards(motis, &boarders, stations, corridor, ends, discovered, warnings).await;
    let (runs, _) = super::trains_of(&mut boards);
    let trips = runs.iter().map(|run| run_trip(run, stations)).collect();
    let source = |idx: &StationIdx| taken.by.get(idx).and_then(|&at| boarders.sources.get(at)).map(|s| s.name());
    let mut coverage: Vec<(StationIdx, Coverage)> = boards
        .into_iter()
        .filter(|(idx, _)| source(idx) == Some(crate::trafikverket::SOURCE))
        .map(|(idx, board)| (idx, board.coverage))
        .collect();
    coverage.sort_unstable_by_key(|&(idx, _)| idx);
    let boarded_by = taken.by.values().filter_map(|&at| boarders.sources.get(at)).map(|s| s.name()).collect();
    Sweden { trips, coverage, boarded_by, stood_in: taken.stood_in }
}
const KARLSHAMN: (f64, f64) = (56.177, 14.866);

fn tv_world() -> std::sync::Arc<crate::testkit::TvWorld> {
    use crate::testkit::{TvRun, TvWorld};
    let run = |ident, product, traffic, stops| TvRun { ident, product, traffic, stops };
    TvWorld::new(
        vec![
            ("G", "Göteborg C", "SE", GOTEBORG.0, GOTEBORG.1),
            ("Av", "Alvesta", "SE", 56.899, 14.556),
            ("Lse", "Lessebo", "SE", 56.751, 15.270),
            ("Em", "Emmaboda", "SE", 56.630, 15.535),
            ("Ny", "Nybro", "SE", 56.744, 15.906),
            ("Cr", "Karlskrona C", "SE", 56.166, 15.590),
            ("Kh", "Karlshamn", "SE", KARLSHAMN.0, KARLSHAMN.1),
            ("Dk.kh", "Köpenhamn H", "DK", 55.672, 12.565),
            ("Bln", "Berlin Hbf", "DE", 52.525, 13.369),
        ],
        vec![
            // At Göteborg's board: via Lessebo and Emmaboda on to Nybro.
            run(
                "319",
                "SJ Regional",
                "Tåg",
                vec![("G", "", "06:04"), ("Lse", "08:50", "08:51"), ("Em", "09:27+3", "09:30+3"), ("Ny", "09:44", "")],
            ),
            // At Karlshamn's board: Karlskrona, Emmaboda, Alvesta.
            run(
                "7100",
                "Krösatågen",
                "Tåg",
                vec![("Kh", "", "07:00"), ("Cr", "07:40", "07:42"), ("Em", "08:30", "08:31"), ("Av", "09:30", "")],
            ),
            // At Karlshamn's board, on to Copenhagen and Berlin.
            run(
                "1060",
                "Öresundståg",
                "Tåg",
                vec![("Cr", "", "10:30"), ("Kh", "11:10", "11:12"), ("Dk.kh", "13:00", "13:05"), ("Bln", "15:00", "")],
            ),
            // Only at Emmaboda's board.
            run("7200", "Krösatågen", "Tåg", vec![("Em", "", "09:40"), ("Cr", "10:15", "")]),
            run("8000", "Pendeltåg", "Pendeltåg", vec![("Em", "", "09:45"), ("Ny", "10:00", "")]),
        ],
    )
}

// Origin: feature — Sweden comes from Trafikverket runs and junction boards, 8148ecc (direct commit, no PR); data invented
#[tokio::test]
async fn sweden_comes_from_trafikverket_runs_and_junction_boards() {
    let world = tv_world();
    let url = crate::testkit::serve_trafikverket(&world).await;
    let tv = crate::trafikverket::Trafikverket::new(&url, "key", "umstieg-test").unwrap();
    let mut stations = Stations::default();
    // MOTIS's names and positions, a few metres from Trafikverket's.
    let origin = stations.intern(Sighting {
        name: "Göteborg Centralstation",
        position: Some(north(GOTEBORG, 50.0)),
        ..Sighting::default()
    });
    // Too far for the same station and named otherwise: found by position
    // for Trafikverket, and its trains' stops there are this station.
    let destination = stations.intern(Sighting {
        name: "Karlshamns resecentrum",
        position: Some(north(KARLSHAMN, 450.0)),
        ..Sighting::default()
    });
    let corridor = HashMap::from([(origin, (at("06:00"), at("07:00"))), (destination, (at("06:30"), at("11:00")))]);
    let (mut discovered, mut warnings) = (Vec::new(), Vec::new());
    let found =
        sweden(&tv, &unused_motis(), &mut stations, &corridor, (origin, destination), &mut discovered, &mut warnings)
            .await;

    assert!(warnings.is_empty(), "{warnings:?}");
    // Emmaboda, a junction; the runs' ends: Nybro, Alvesta, Karlskrona.
    assert_eq!(discovered, ["Alvesta", "Emmaboda", "Karlskrona C", "Nybro"]);
    let mut log = world.log();
    log[2..4].sort();
    log[6..10].sort();
    // The days are published: the boards are Trafikverket's, each round's.
    assert_eq!(log[..4], ["stations", "published 2026-10-24", "board G", "board Kh"]);
    assert_eq!(log[5], "published 2026-10-24");
    assert_eq!(log[6..10], ["board Av", "board Cr", "board Em", "board Ny"]);
    // All runs of the first boards; then the new ones, but not Emmaboda's
    // and Nybro's commuter train.
    assert!(
        log[4].starts_with("runs ") && log[4].contains("319") && log[4].contains("7100") && log[4].contains("1060")
    );
    assert_eq!(log[10], "runs 7200");
    assert_eq!(log.len(), 11);

    let tv_of = |i: StationIdx| stations.list[i.0].id(crate::trafikverket::SOURCE).map(str::to_owned);
    assert_eq!((tv_of(origin), tv_of(destination)), (Some("G".to_owned()), Some("Kh".to_owned())));
    let mut labels: Vec<&str> = found.trips.iter().map(|(t, ..)| t.label.as_str()).collect();
    labels.sort_unstable();
    assert_eq!(labels, ["Krösatågen 7100", "Krösatågen 7200", "SJ Regional 319", "Öresundståg 1060"]);
    let trip = |label: &str| &found.trips.iter().find(|(t, ..)| t.label == label).unwrap().0;
    let names = |t: &Trip| t.calls.iter().map(|c| stations.list[c.station.0].name.clone()).collect::<Vec<_>>();
    assert_eq!(
        names(trip("Öresundståg 1060")),
        ["Karlskrona C", "Karlshamns resecentrum", "Köpenhamn H"],
        "no German stop"
    );
    let sj = trip("SJ Regional 319");
    assert_eq!(names(sj), ["Göteborg Centralstation", "Lessebo", "Emmaboda", "Nybro"]);
    assert_eq!((sj.class, &sj.numbers, sj.headsign.as_deref()), (Some(LongDistance), &vec![319], Some("Nybro")));
    assert!(sj.calls.iter().all(|c| c.from_board && !c.cancelled));
    assert_eq!(sj.calls[2].arrival, Some(Time { planned: at("09:27"), actual: at("09:30") }));
    let route = &found.trips.iter().find(|(t, ..)| t.label == "SJ Regional 319").unwrap().1;
    assert_eq!(route, &HashSet::from(["Göteborg C", "Lessebo", "Emmaboda", "Nybro"].map(str::to_owned)));
    // The boards' stations cover every class in the hours they list trains,
    // but for an hour with a train whose run is not fetched (Pendeltåg 8000).
    let emmaboda = index_of(&stations, "Emmaboda");
    let mut covered: Vec<&str> = found.coverage.iter().map(|(i, _)| stations.list[i.0].name.as_str()).collect();
    covered.sort_unstable();
    let boarded = ["Alvesta", "Emmaboda", "Göteborg Centralstation", "Karlshamns resecentrum", "Karlskrona C", "Nybro"];
    assert_eq!(covered, boarded);
    let (_, at_emmaboda) = found.coverage.iter().find(|(i, _)| *i == emmaboda).unwrap();
    assert!([LongDistance, Regional, SBahn].iter().all(|&c| at_emmaboda.covers(at("08:30"), c)));
    assert!([LongDistance, Regional, SBahn].iter().all(|&c| !at_emmaboda.covers(at("09:40"), c)));
    assert!(!at_emmaboda.covers(at("12:40"), Regional), "an hour without trains");

    // Transitous's SJ Regional 319: on to Kalmar (unknown to Trafikverket's
    // list here) and, wrongly, Karlskrona C, which its route doesn't have.
    // Its "Emmaboda station" is Trafikverket's Emmaboda, 100 m off.
    let kalmar = stations.intern(Sighting { name: "Kalmar C", ..Sighting::default() });
    let karlskrona = index_of(&stations, "Karlskrona C");
    let emmaboda_motis = stations.intern(Sighting {
        name: "Emmaboda station",
        position: Some(north((56.630, 15.535), 100.0)),
        ..Sighting::default()
    });
    assert_eq!(emmaboda_motis, emmaboda);
    let motis = motis_trip(
        "SJ Regional 319",
        Some(LongDistance),
        &[
            (origin.0, "", "06:04"),
            (emmaboda.0, "09:27", "09:30"),
            (karlskrona.0, "10:30", "10:31"),
            (kalmar.0, "10:20", ""),
        ],
    );
    let trips = merge(&stations.list, &Boards::new(), raw(vec![("m", motis)]), found.trips, false);
    let sj = trips.iter().find(|t| t.label == "SJ Regional 319").unwrap();
    let names: Vec<&str> = sj.calls.iter().map(|c| stations.list[c.station.0].name.as_str()).collect();
    assert_eq!(names, ["Göteborg Centralstation", "Lessebo", "Emmaboda", "Nybro", "Kalmar C"]);
}

// Origin: review — the second round's horizon fallback was untested (hunter on PR #160, the commit of the publication check); data invented: no recorded search has the change points' boards alone reach past Trafikverket's horizon, so this pins the intended behaviour. Invented, to make that point: `tv_world`'s 319 and 7100 moved to the evening (19:04 and 19:40 UTC, 21:04 and 21:40 Swedish), so the corridor's boards end on 24 Oct and Emmaboda's, Nybro's and Alvesta's reach past Swedish midnight; Trafikverket's horizon put at 24 Oct. Point: since Trafikverket is a board source deciding per station (the BoardSource refactoring; it used to make all of Sweden Transitous's and drop the first round), a change point's board past the horizon is Transitous's departures', while the corridor's published boards, their runs and coverage stay Trafikverket's.
#[tokio::test]
async fn change_point_boards_past_the_horizon_are_transitous_departures_the_corridors_stay_trafikverkets() {
    use crate::testkit::{TvRun, TvWorld};
    let run = |ident, product, stops| TvRun { ident, product, traffic: "Tåg", stops };
    let world = TvWorld::published_until(
        vec![
            ("G", "Göteborg C", "SE", GOTEBORG.0, GOTEBORG.1),
            ("Av", "Alvesta", "SE", 56.899, 14.556),
            ("Lse", "Lessebo", "SE", 56.751, 15.270),
            ("Em", "Emmaboda", "SE", 56.630, 15.535),
            ("Ny", "Nybro", "SE", 56.744, 15.906),
            ("Cr", "Karlskrona C", "SE", 56.166, 15.590),
            ("Kh", "Karlshamn", "SE", KARLSHAMN.0, KARLSHAMN.1),
        ],
        vec![
            run(
                "319",
                "SJ Regional",
                vec![("G", "", "19:04"), ("Lse", "21:50", "21:51"), ("Em", "22:27", "22:30"), ("Ny", "22:44", "")],
            ),
            run(
                "7100",
                "Krösatågen",
                vec![("Kh", "", "19:40"), ("Cr", "20:20", "20:22"), ("Em", "21:10", "21:11"), ("Av", "22:10", "")],
            ),
        ],
        Some("2026-10-24"),
    );
    let tv =
        crate::trafikverket::Trafikverket::new(&crate::testkit::serve_trafikverket(&world).await, "key", "t").unwrap();
    let none = || async { axum::Json(serde_json::json!({ "stopTimes": [] })) };
    let motis =
        crate::motis::Motis::new(&crate::testkit::serve(axum::Router::new().fallback(none)).await, "t").unwrap();
    let mut stations = Stations::default();
    let origin = stations.intern(Sighting { name: "Göteborg C", position: Some(GOTEBORG), ..Sighting::default() });
    let destination = stations.intern(Sighting { name: "Karlshamn", position: Some(KARLSHAMN), ..Sighting::default() });
    let corridor = HashMap::from([(origin, (at("19:00"), at("19:30"))), (destination, (at("19:30"), at("20:00")))]);
    let (mut discovered, mut warnings) = (Vec::new(), Vec::new());
    let found =
        sweden(&tv, &motis, &mut stations, &corridor, (origin, destination), &mut discovered, &mut warnings).await;

    let mut log = world.log();
    log[2..4].sort();
    // The corridor's boards end on 24 Oct, published; the change points'
    // reach 25 Oct, not published: none of their boards is asked.
    assert_eq!(
        log,
        [
            "stations",
            "published 2026-10-24",
            "board G",
            "board Kh",
            "runs 319,7100",
            "published 2026-10-24",
            "published 2026-10-25"
        ]
    );
    let both = BTreeSet::from([crate::trafikverket::SOURCE, crate::departures::SOURCE]);
    assert_eq!(found.boarded_by, both, "{warnings:?}");
    assert_eq!(found.stood_in, BTreeSet::from([(crate::trafikverket::SOURCE, crate::departures::SOURCE)]));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(discovered, ["Alvesta", "Emmaboda", "Nybro"]);
    let mut labels: Vec<&str> = found.trips.iter().map(|(t, ..)| t.label.as_str()).collect();
    labels.sort_unstable();
    assert_eq!(labels, ["Krösatågen 7100", "SJ Regional 319"]);
    let covered: Vec<StationIdx> = found.coverage.iter().map(|&(i, _)| i).collect();
    assert_eq!(covered, [origin, destination]);
}

// Origin: feature — the progress sketch draws Trafikverket boards and runs as they come, d6caa8b (PR #115); data invented
#[tokio::test]
async fn trafikverket_boards_and_runs_are_drawn_as_they_come() {
    use crate::sketch::{Item, Place, Seen, Stop};
    let url = crate::testkit::serve_trafikverket(&tv_world()).await;
    let tv = crate::trafikverket::Trafikverket::new(&url, "key", "umstieg-test").unwrap();
    let (sketch, drawn) = crate::testkit::recording();
    let motis = unused_motis().sketching(sketch);
    let mut stations = Stations::default();
    let origin = stations.intern(Sighting { name: "Göteborg C", position: Some(GOTEBORG), ..Sighting::default() });
    let destination = stations.intern(Sighting { name: "Karlshamn", position: Some(KARLSHAMN), ..Sighting::default() });
    let corridor = HashMap::from([(origin, (at("06:00"), at("07:00"))), (destination, (at("06:30"), at("11:00")))]);
    let (mut discovered, mut warnings) = (Vec::new(), Vec::new());
    sweden(&tv, &motis, &mut stations, &corridor, (origin, destination), &mut discovered, &mut warnings).await;
    assert!(warnings.is_empty(), "{warnings:?}");

    let drawn = crate::testkit::taken(&drawn);
    let id = |ident: &str| format!("tv:{ident}/{}", crate::testkit::TV_DATE);
    let mut kinds: Vec<String> = drawn
        .iter()
        .map(|item| match item {
            Item::Asked { place, .. } => format!("asked {}", place.name),
            Item::Train { id, .. } => id.clone(),
            _ => "other".to_owned(),
        })
        .collect();
    // The corridor's boards, their runs; the junctions' boards, their new long-distance and regional runs.
    let rounds = [
        vec!["asked Göteborg C".to_owned(), "asked Karlshamn".to_owned()],
        vec![id("1060"), id("319"), id("7100")],
        ["Alvesta", "Emmaboda", "Karlskrona C", "Nybro"].map(|s| format!("asked {s}")).to_vec(),
        vec![id("7200")],
    ];
    let mut rest = kinds.as_mut_slice();
    for round in rounds {
        let (this, next) = rest.split_at_mut(round.len().min(rest.len()));
        this.sort();
        assert_eq!(this, round.as_slice());
        rest = next;
    }
    assert!(rest.is_empty(), "{rest:?}");

    // Göteborg's board lists 319's departure only, as its run has it: an
    // arrival there would stand in the picture for the run's (none).
    let goteborg = Item::Asked {
        place: Place { name: "Göteborg C".to_owned(), at: GOTEBORG },
        span: Some((at("05:00").as_second(), at("08:00").as_second())),
        seen: vec![Seen(id("319"), None, Some(at("06:04").as_second()))],
    };
    assert!(drawn.contains(&goteborg), "{drawn:?}");
    let s = |hhmm: &str| Some(at(hhmm).as_second());
    let sj = Item::Train {
        id: id("319"),
        stops: vec![
            Stop(GOTEBORG.0, GOTEBORG.1, None, s("06:04")),
            Stop(56.751, 15.27, s("08:50"), s("08:51")),
            Stop(56.63, 15.535, s("09:30"), s("09:33")),
            Stop(56.744, 15.906, s("09:44"), None),
        ],
    };
    assert!(drawn.contains(&sj), "live times where known: {drawn:?}");
}

// Origin: bug — boards still covered their hours when Trafikverket's runs failed, b85691d (PR #31, Flourish finding 6250); data invented
#[tokio::test]
async fn junction_boards_cover_nothing_when_their_runs_fail() {
    // Trafikverket refuses only the junction boards' runs (Krösatågen 7200).
    let upstream = crate::testkit::serve_trafikverket(&tv_world()).await;
    let forward = move |body: String| {
        let upstream = upstream.clone();
        async move {
            if body.contains("name=\"AdvertisedTrainIdent\" value=\"7200\"") {
                return (axum::http::StatusCode::BAD_REQUEST, "runs failed".to_owned());
            }
            let answer = reqwest::Client::new().post(&upstream).body(body).send().await.unwrap();
            (axum::http::StatusCode::OK, answer.text().await.unwrap())
        }
    };
    let url = crate::testkit::serve(axum::Router::new().fallback(forward)).await;
    let tv = crate::trafikverket::Trafikverket::new(&url, "key", "umstieg-test").unwrap();
    let mut stations = Stations::default();
    let origin = stations.intern(Sighting {
        name: "Göteborg Centralstation",
        position: Some(north(GOTEBORG, 50.0)),
        ..Sighting::default()
    });
    let destination = stations.intern(Sighting {
        name: "Karlshamns resecentrum",
        position: Some(north(KARLSHAMN, 450.0)),
        ..Sighting::default()
    });
    let corridor = HashMap::from([(origin, (at("06:00"), at("07:00"))), (destination, (at("06:30"), at("11:00")))]);
    let (mut discovered, mut warnings) = (Vec::new(), Vec::new());
    let found =
        sweden(&tv, &unused_motis(), &mut stations, &corridor, (origin, destination), &mut discovered, &mut warnings)
            .await;

    assert!(warnings.iter().any(|w| w.starts_with("Trafikverket runs:")), "{warnings:?}");
    // The first boards' runs and coverage stay; the junction boards cover nothing.
    let mut labels: Vec<&str> = found.trips.iter().map(|(t, ..)| t.label.as_str()).collect();
    labels.sort_unstable();
    assert_eq!(labels, ["Krösatågen 7100", "SJ Regional 319", "Öresundståg 1060"]);
    let mut covered: Vec<&str> = found.coverage.iter().map(|(i, _)| stations.list[i.0].name.as_str()).collect();
    covered.sort_unstable();
    assert_eq!(covered, ["Göteborg Centralstation", "Karlshamns resecentrum"]);

    // So Transitous's Krösatågen 7200 keeps its stops at the junction boards.
    let (emmaboda, karlskrona) = (index_of(&stations, "Emmaboda"), index_of(&stations, "Karlskrona C"));
    let motis =
        motis_trip("Krösatågen 7200", Some(Regional), &[(emmaboda.0, "", "09:40"), (karlskrona.0, "10:15", "")]);
    let boards: Boards =
        found.coverage.into_iter().map(|(idx, coverage)| (idx, Board { coverage, ..Board::default() })).collect();
    let trips = merge(&stations.list, &boards, raw(vec![("m", motis)]), found.trips, false);
    let kt = trips.iter().find(|t| t.label == "Krösatågen 7200").expect("the Transitous train");
    assert_eq!(calls_of(kt).len(), 2);
}

// Origin: bug — junction boards covered hours of never-fetched Pendeltåg runs, 46fb17a (PR #100, Flourish finding 8012); data invented
#[tokio::test]
async fn junction_boards_cover_no_hour_of_their_unfetched_commuter_runs() {
    let world = tv_world();
    let url = crate::testkit::serve_trafikverket(&world).await;
    let tv = crate::trafikverket::Trafikverket::new(&url, "key", "umstieg-test").unwrap();
    let mut stations = Stations::default();
    let origin = stations.intern(Sighting {
        name: "Göteborg Centralstation",
        position: Some(north(GOTEBORG, 50.0)),
        ..Sighting::default()
    });
    let destination = stations.intern(Sighting {
        name: "Karlshamns resecentrum",
        position: Some(north(KARLSHAMN, 450.0)),
        ..Sighting::default()
    });
    let corridor = HashMap::from([(origin, (at("06:00"), at("07:00"))), (destination, (at("06:30"), at("11:00")))]);
    let (mut discovered, mut warnings) = (Vec::new(), Vec::new());
    let found =
        sweden(&tv, &unused_motis(), &mut stations, &corridor, (origin, destination), &mut discovered, &mut warnings)
            .await;
    assert!(warnings.is_empty(), "{warnings:?}");

    // Emmaboda's commuter train (Pendeltåg 8000) is on its board but its run
    // is not fetched: Transitous's copy, whatever its class, keeps its stops.
    let (emmaboda, nybro) = (index_of(&stations, "Emmaboda"), index_of(&stations, "Nybro"));
    let boards: Boards =
        found.coverage.into_iter().map(|(idx, coverage)| (idx, Board { coverage, ..Board::default() })).collect();
    for class in [SBahn, Regional] {
        let motis = motis_trip("Pendeltåg 8000", Some(class), &[(emmaboda.0, "", "09:45"), (nybro.0, "10:00", "")]);
        let trips = merge(&stations.list, &boards, raw(vec![("m", motis)]), found.trips.clone(), false);
        let pt = trips.iter().find(|t| t.label == "Pendeltåg 8000").expect("the Transitous train");
        assert_eq!(calls_of(pt).len(), 2, "{class:?}");
    }
}

// Origin: bug — Trafikverket boards fetched for a minute-precise span covered whole hours, 1f44dd4 (PR #121, Flourish finding 8917); data invented
#[tokio::test]
async fn boards_are_asked_about_whole_hours() {
    use crate::testkit::{TvRun, TvWorld};
    let world = TvWorld::new(
        vec![
            ("G", "Göteborg C", "SE", GOTEBORG.0, GOTEBORG.1),
            ("Kh", "Karlshamn", "SE", KARLSHAMN.0, KARLSHAMN.1),
            ("Dk.kh", "Köpenhamn H", "DK", 55.672, 12.565),
        ],
        vec![
            TvRun {
                ident: "1060",
                product: "Öresundståg",
                traffic: "Tåg",
                stops: vec![("Kh", "11:10", "11:12"), ("Dk.kh", "13:00", "")],
            },
            TvRun {
                ident: "1062",
                product: "Öresundståg",
                traffic: "Tåg",
                stops: vec![("Kh", "", "11:45"), ("Dk.kh", "13:30", "")],
            },
        ],
    );
    let url = crate::testkit::serve_trafikverket(&world).await;
    let tv = crate::trafikverket::Trafikverket::new(&url, "key", "umstieg-test").unwrap();
    let mut stations = Stations::default();
    let origin = stations.intern(Sighting { name: "Göteborg C", position: Some(GOTEBORG), ..Sighting::default() });
    let destination = stations.intern(Sighting { name: "Karlshamn", position: Some(KARLSHAMN), ..Sighting::default() });
    // Karlshamn's board from 06:00 to 11:30 lists Öresundståg 1060 at 11:10,
    // so it covers hour 11: 1062 at 11:45 must be on it too.
    let corridor = HashMap::from([(origin, (at("06:00"), at("07:00"))), (destination, (at("06:30"), at("11:00")))]);
    let (mut discovered, mut warnings) = (Vec::new(), Vec::new());
    let found =
        sweden(&tv, &unused_motis(), &mut stations, &corridor, (origin, destination), &mut discovered, &mut warnings)
            .await;
    assert!(warnings.is_empty(), "{warnings:?}");

    // Transitous's copy of 1062 keeps its stop at Karlshamn.
    let copenhagen = index_of(&stations, "Köpenhamn H");
    let boards: Boards =
        found.coverage.into_iter().map(|(idx, coverage)| (idx, Board { coverage, ..Board::default() })).collect();
    let motis =
        motis_trip("Öresundståg 1062", Some(Regional), &[(destination.0, "", "11:45"), (copenhagen.0, "13:30", "")]);
    let trips = merge(&stations.list, &boards, raw(vec![("m", motis)]), found.trips, false);
    let calls: Vec<usize> = trips.iter().filter(|t| t.label == "Öresundståg 1062").map(|t| calls_of(t).len()).collect();
    assert_eq!(calls, [2]);
}

// Origin: bug — coverage keyed by Berlin-local slot spanned two UTC hours on the DST fall-back night, 9e67512 (PR #125, Flourish finding 8933); data invented
#[tokio::test]
async fn boards_cover_utc_hours_on_the_night_clocks_go_back() {
    use crate::testkit::{TvRun, TvWorld};
    // On 2026-10-25 both 00:xx and 01:xx UTC are 02:xx in Berlin.
    let world = TvWorld::new(
        vec![
            ("G", "Göteborg C", "SE", GOTEBORG.0, GOTEBORG.1),
            ("Kh", "Karlshamn", "SE", KARLSHAMN.0, KARLSHAMN.1),
            ("Dk.kh", "Köpenhamn H", "DK", 55.672, 12.565),
        ],
        vec![
            TvRun {
                ident: "1060",
                product: "Öresundståg",
                traffic: "Tåg",
                stops: vec![("Kh", "24:28", "24:30"), ("Dk.kh", "26:00", "")],
            },
            TvRun {
                ident: "1062",
                product: "Öresundståg",
                traffic: "Tåg",
                stops: vec![("Kh", "", "25:30"), ("Dk.kh", "27:30", "")],
            },
        ],
    );
    let url = crate::testkit::serve_trafikverket(&world).await;
    let tv = crate::trafikverket::Trafikverket::new(&url, "key", "umstieg-test").unwrap();
    let mut stations = Stations::default();
    let origin = stations.intern(Sighting { name: "Göteborg C", position: Some(GOTEBORG), ..Sighting::default() });
    let destination = stations.intern(Sighting { name: "Karlshamn", position: Some(KARLSHAMN), ..Sighting::default() });
    // Karlshamn's board until 01:00 UTC lists 1060 at 00:30 UTC: it covers
    // that hour, not 01:00 to 02:00 UTC, which it was never asked about.
    let corridor = HashMap::from([(origin, (at("23:00"), at("24:00"))), (destination, (at("23:30"), at("24:15")))]);
    let (mut discovered, mut warnings) = (Vec::new(), Vec::new());
    let found =
        sweden(&tv, &unused_motis(), &mut stations, &corridor, (origin, destination), &mut discovered, &mut warnings)
            .await;
    assert!(warnings.is_empty(), "{warnings:?}");

    // Transitous's copy of 1062 keeps its stop at Karlshamn at 01:30 UTC.
    let copenhagen = index_of(&stations, "Köpenhamn H");
    let boards: Boards =
        found.coverage.into_iter().map(|(idx, coverage)| (idx, Board { coverage, ..Board::default() })).collect();
    let motis =
        motis_trip("Öresundståg 1062", Some(Regional), &[(destination.0, "", "25:30"), (copenhagen.0, "27:30", "")]);
    let trips = merge(&stations.list, &boards, raw(vec![("m", motis)]), found.trips, false);
    let calls: Vec<usize> = trips.iter().filter(|t| t.label == "Öresundståg 1062").map(|t| calls_of(t).len()).collect();
    assert_eq!(calls, [2]);
}

/// SJ Regional 319 of `tv_world`, Göteborg → Nybro, as a planner's train
/// between stops of these names and positions.
fn sj_319(from: (&str, (f64, f64)), to: (&str, (f64, f64))) -> Leg {
    let mut leg = ride("sj319", vec![stop(from.0, "", "06:04"), stop(to.0, "09:44", "")]);
    (leg.from.lat, leg.from.lon) = (Some(from.1.0), Some(from.1.1));
    (leg.to.lat, leg.to.lon) = (Some(to.1.0), Some(to.1.1));
    leg.trip_short_name = Some("319".to_owned());
    leg
}

// Origin: review — Trafikverket identified the search's ends by position whatever stops there, so a bus stop within 600 m of a station became the station and the planner's walk between them was dropped, since 36b9bd0 (hunter); data invented: `tv_world`, bus stops put 450 m from its Göteborg C and Nybro
#[tokio::test]
async fn bus_stops_near_swedish_stations_as_ends_keep_the_walks_to_and_from_the_trains() {
    let tv = crate::testkit::serve_trafikverket(&tv_world()).await;
    let tv = crate::trafikverket::Trafikverket::new(&tv, "key", "umstieg-test").unwrap();
    let motis = unused_motis();
    let nybro = (56.744, 15.906);
    let bus_stop = |name: &str, station| Stop { position: Some(north(station, 450.0)), ..end(name) };
    let (from, to) = (bus_stop("Hållplats A", GOTEBORG), bus_stop("Hållplats B", nybro));
    let foot = |s: &Stop| {
        let mut p = stop(&s.name, "", "");
        (p.lat, p.lon) = (s.position.map(|p| p.0), s.position.map(|p| p.1));
        p
    };
    let train = sj_319(("Göteborg Centralstation", GOTEBORG), ("Nybro station", nybro));
    let access = walk(foot(&from), train.from.clone(), "05:58", "06:04");
    let egress = walk(train.to.clone(), foot(&to), "09:44", "09:51");
    let itineraries = [Itinerary { legs: vec![access, train, egress] }];
    let built = build(&motis, Swedish::new(&tv, &motis).boarders(), &itineraries, &from, &to, false).await;

    assert!(built.boarded_by.contains(crate::trafikverket::SOURCE), "{:?}", built.warnings);
    let tt = &built.timetable;
    let train = tt.trips.iter().find(|t| t.numbers.contains(&319)).unwrap();
    let (first, last) = (train.calls[0].station, train.calls.last().unwrap().station);
    let name = |i: StationIdx| tt.stations[i.0].name.as_str();
    assert_eq!([name(tt.origin), name(first)], ["Hållplats A", "Göteborg C"]);
    assert_eq!([name(last), name(tt.destination)], ["Nybro", "Hållplats B"]);
    let walks: Vec<_> = tt.footpaths.iter().map(|f| (f.from, f.to, f.duration)).collect();
    assert_eq!(walks, [(tt.origin, first, minutes(6)), (last, tt.destination, minutes(7))]);
}

// Origin: review — the other side of the test above: an end the planners' trains stop at is still Trafikverket's station by position (hunter's finding on 36b9bd0); data invented: `tv_world`, its Göteborg C and Nybro named otherwise and put 450 m off
#[tokio::test]
async fn ends_the_planners_trains_stop_at_are_trafikverkets_stations_by_position() {
    let tv = crate::testkit::serve_trafikverket(&tv_world()).await;
    let tv = crate::trafikverket::Trafikverket::new(&tv, "key", "umstieg-test").unwrap();
    let motis = unused_motis();
    let (g, ny) = (north(GOTEBORG, 450.0), north((56.744, 15.906), 450.0));
    let itineraries = [Itinerary { legs: vec![sj_319(("Västsverige", g), ("Resecentrum", ny))] }];
    let (from, to) =
        (Stop { position: Some(g), ..end("Västsverige") }, Stop { position: Some(ny), ..end("Resecentrum") });
    let built = build(&motis, Swedish::new(&tv, &motis).boarders(), &itineraries, &from, &to, false).await;

    let tt = &built.timetable;
    let signature = |i: StationIdx| tt.stations[i.0].id(crate::trafikverket::SOURCE);
    assert_eq!([signature(tt.origin), signature(tt.destination)], [Some("G"), Some("Ny")], "{:?}", built.warnings);
}

// Origin: feature — Trafikverket is asked only with Swedish stations, 8148ecc (direct commit, no PR); data invented
#[tokio::test]
async fn trafikverket_is_not_asked_without_swedish_stations() {
    let world = tv_world();
    let url = crate::testkit::serve_trafikverket(&world).await;
    let tv = crate::trafikverket::Trafikverket::new(&url, "key", "umstieg-test").unwrap();
    let mut stations = Stations::default();
    let mannheim =
        stations.intern(Sighting { name: "Mannheim Hbf", position: Some((49.479, 8.469)), ..Sighting::default() });
    let corridor = HashMap::from([(mannheim, (at("06:00"), at("07:00")))]);
    let (mut discovered, mut warnings) = (Vec::new(), Vec::new());
    let found =
        sweden(&tv, &unused_motis(), &mut stations, &corridor, (mannheim, mannheim), &mut discovered, &mut warnings)
            .await;
    assert!(found.trips.is_empty() && found.coverage.is_empty() && warnings.is_empty());
    assert_eq!(world.log(), ["stations"], "the cached list, nothing else");

    let empty = sweden(
        &tv,
        &unused_motis(),
        &mut stations,
        &HashMap::new(),
        (mannheim, mannheim),
        &mut discovered,
        &mut warnings,
    )
    .await;
    assert!(empty.trips.is_empty());
    assert_eq!(world.log(), ["stations"], "no corridor, no request");
}

// Origin: feature — Trafikverket failures are warnings, 8148ecc (direct commit, no PR); data invented
#[tokio::test]
async fn trafikverket_failures_are_warnings() {
    let world = tv_world();
    let url = crate::testkit::serve_trafikverket(&world).await;
    let tv = crate::trafikverket::Trafikverket::new(&url, "wrong", "umstieg-test").unwrap();
    let mut stations = Stations::default();
    let g = stations.intern(Sighting { name: "Göteborg C", position: Some(GOTEBORG), ..Sighting::default() });
    let corridor = HashMap::from([(g, (at("06:00"), at("07:00")))]);
    let (mut discovered, mut warnings) = (Vec::new(), Vec::new());
    let found = sweden(&tv, &unused_motis(), &mut stations, &corridor, (g, g), &mut discovered, &mut warnings).await;
    assert!(found.trips.is_empty());
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("Invalid authentication"), "{warnings:?}");
}

// Origin: feature — different Trafikverket signatures stay apart, 8148ecc (direct commit, no PR); data invented
#[test]
fn stations_with_different_trafikverket_signatures_stay_apart() {
    let mut stations = Stations::default();
    let a = stations.intern(Sighting {
        name: "Stockholm C",
        idents: &[tv_id("Cst")],
        position: Some((59.330, 18.058)),
        ..Sighting::default()
    });
    let b = stations.intern(Sighting {
        name: "Stockholm City",
        idents: &[tv_id("Sci")],
        position: Some(north((59.330, 18.058), 200.0)),
        ..Sighting::default()
    });
    // MOTIS's stop near both, without a signature, is the nearer one; the signature finds it again.
    let c = stations.intern(Sighting {
        name: "Stockholm Centralstation",
        position: Some(north((59.330, 18.058), 20.0)),
        ..Sighting::default()
    });
    let d = stations.intern(Sighting { name: "Cst", idents: &[tv_id("Cst")], ..Sighting::default() });
    assert_eq!((a == b, c, d), (false, a, a));
    assert_eq!(stations.list[a.0].id(crate::trafikverket::SOURCE), Some("Cst"));
}

// Origin: mutant — cargo-mutants on PR #188 (run_trip's stops interned without their signature, or without their position, survived); data invented: Stockholm C and City as in `stations_with_different_trafikverket_signatures_stay_apart` (City placed 200 m north), a feed's "Stockholm C, Arlanda Express" at Stockholm C without a signature (named so that no name joins it), and a run from Stockholm C to City. Point: a run's stop is the station at its position though named otherwise, and a stop of another signature next to it stays a station of its own.
#[test]
fn a_runs_stops_are_stations_by_position_and_signature() {
    let (cst, sci) = ((59.330, 18.058), north((59.330, 18.058), 200.0));
    let tv = |sig: &str, name: &str, position| crate::trafikverket::Station {
        signature: sig.to_owned(),
        name: name.to_owned(),
        country: "SE".to_owned(),
        position: Some(position),
    };
    let list = [tv("Cst", "Stockholm C", cst), tv("Sci", "Stockholm City", sci)];
    let by_sig = list.iter().map(|s| (s.signature.as_str(), s)).collect();
    let mut stations = Stations::default();
    let feed =
        stations.intern(Sighting { name: "Stockholm C, Arlanda Express", position: Some(cst), ..Sighting::default() });
    let run = tv_run("2412", SBahn, &["Cst", "Sci"]).timetable_run(&by_sig);
    let (trip, ..) = run_trip(&run, &mut stations);
    let at: Vec<StationIdx> = trip.calls.iter().map(|c| c.station).collect();
    assert_eq!(at[0], feed, "Stockholm C is the feed's station there");
    assert_ne!(at[1], feed, "Stockholm City, 200 m off, is another");
    assert_eq!(stations.list[at[1].0].name, "Stockholm City");
}

// Origin: bug — a Trafikverket stop cancelled only one way was a cancelled stop, 39ac4dd (PR #32, Flourish finding 6251); data invented
#[test]
fn a_train_turned_short_can_be_left_at_its_new_end_and_boarded_at_its_new_start() {
    let stations = tv_stations(&[("A", (57.0, 15.0)), ("B", (56.8, 15.0)), ("C", (56.6, 15.0)), ("D", (56.4, 15.0))]);
    let by_sig = stations.iter().map(|s| (s.signature.as_str(), s)).collect();
    let mut run = tv_run("1", Regional, &["A", "B", "C", "D"]);
    let cancel = |m: &mut Option<crate::timetable::Moment>| m.as_mut().unwrap().cancelled = true;
    // Trafikverket's short turn: B's arrival runs, its departure is cancelled;
    // the train starts again at C, whose arrival is cancelled.
    cancel(&mut run.stops[1].departure);
    cancel(&mut run.stops[2].arrival);
    let mut interned = Stations::default();
    let (trip, ..) = run_trip(&run.timetable_run(&by_sig), &mut interned);
    let calls: Vec<_> = trip.calls.iter().map(|c| (c.cancelled, c.arrival_time(), c.departure_time())).collect();
    assert_eq!(
        calls[1..3],
        [(false, Some(at("08:10")), None), (false, Some(at("08:20")), Some(at("08:20")))],
        "B: arrives, doesn't leave; C: leaves, isn't arrived at"
    );
    assert_eq!(trip.calls[2].arrival, None);

    let mut both = tv_run("2", Regional, &["A", "B", "C"]);
    cancel(&mut both.stops[1].arrival);
    cancel(&mut both.stops[1].departure);
    let (trip, ..) = run_trip(&both.timetable_run(&by_sig), &mut interned);
    assert!(
        trip.calls[1].cancelled && trip.calls[1].departure.is_some(),
        "a stop cancelled both ways is ridden through"
    );
}

/// The journeys from A to B, to C and to D on Trafikverket's train `run` along
/// A–B–X–C–D, with a bus B–C.
fn tv_journeys(run: &crate::trafikverket::Run) -> [Vec<String>; 3] {
    let stations = tv_stations(&[
        ("A", (57.0, 15.0)),
        ("B", (56.8, 15.0)),
        ("X", (56.7, 15.0)),
        ("C", (56.6, 15.0)),
        ("D", (56.4, 15.0)),
    ]);
    let by_sig = stations.iter().map(|s| (s.signature.as_str(), s)).collect();
    let mut interned = Stations::default();
    let fed = run_trip(&run.timetable_run(&by_sig), &mut interned);
    let mut b = Builder::new();
    b.stations = interned.list;
    b.trips = merge(&b.stations, &Boards::new(), HashMap::new(), vec![fed], false);
    b.trip("Bus 1", &[("B", "", "08:15"), ("C", "08:25", "")]);
    let mut tt = b.build("A", "D");
    [1, 3, 4].map(|destination| {
        tt.destination = StationIdx(destination);
        crate::testkit::ridden(&tt, "08:00")
    })
}

// Origin: bug — a Trafikverket run cancelled over a middle section stayed one trip, 389e104 (PR #48, Flourish finding 6348); data invented
#[test]
fn a_train_turned_short_isnt_ridden_across_the_stretch_it_doesnt_run() {
    type Moment = Option<crate::timetable::Moment>;
    type Shape = fn(&mut Moment, &mut Moment);
    let cancel = |m: &mut Moment| m.as_mut().unwrap().cancelled = true;
    // Turned at B, X not served, started again at C. A stop has only the
    // events Trafikverket announces: X or C may have no arrival.
    let cases: [(&str, Shape); 3] = [
        ("C's arrival cancelled", |_, c| c.as_mut().unwrap().cancelled = true),
        ("C without an arrival", |_, c| *c = None),
        ("X without an arrival", |x, c| {
            *x = None;
            c.as_mut().unwrap().cancelled = true;
        }),
    ];
    for (case, shape) in cases {
        let mut run = tv_run("1", Regional, &["A", "B", "X", "C", "D"]);
        cancel(&mut run.stops[1].departure);
        cancel(&mut run.stops[2].arrival);
        cancel(&mut run.stops[2].departure);
        let (x, c) = run.stops.split_at_mut(3);
        shape(&mut x[2].arrival, &mut c[0].arrival);
        let label = run.label();
        let [b, c, d] = tv_journeys(&run);
        assert_eq!(b, [format!("{label} A-B")], "{case}: B, where it ends, is reached on it");
        let sorted = |mut drawn: Vec<String>| {
            drawn.sort();
            drawn
        };
        let bus = "Bus 1 B-C".to_owned();
        assert_eq!(c, sorted(vec![bus.clone(), format!("{label} A-B")]), "{case}: C, where it starts again, isn't");
        assert_eq!(
            d,
            sorted(vec![bus, format!("{label} A-B"), format!("{label} C-D")]),
            "{case}: nor D, past the stretch it doesn't run"
        );
    }
}

// Origin: bug — a Trafikverket train only cut short got no gap, 6c36b4c (PR #67, Flourish finding 6468); data invented
#[test]
fn a_train_only_cut_short_runs_nowhere_past_its_new_end() {
    let stations = tv_stations(&[("A", (57.0, 15.0)), ("B", (56.8, 15.0)), ("C", (56.6, 15.0))]);
    let by_sig = stations.iter().map(|s| (s.signature.as_str(), s)).collect();
    let cancel = |m: &mut Option<crate::timetable::Moment>| m.as_mut().unwrap().cancelled = true;
    // Turned at B, C cancelled both ways: no new start, it ends at B.
    let mut run = tv_run("1", Regional, &["A", "B", "C"]);
    cancel(&mut run.stops[1].departure);
    cancel(&mut run.stops[2].arrival);
    cancel(&mut run.stops[2].departure);
    let (.., gaps, _) = run_trip(&run.timetable_run(&by_sig), &mut Stations::default());
    assert_eq!(gaps, [(Some(at("08:10")), Timestamp::MAX, None)], "nothing after B");
    // Turned at B, C's arrival announced and running: it starts again at C.
    let mut run = tv_run("1", Regional, &["A", "B", "C"]);
    cancel(&mut run.stops[1].departure);
    let (trip, .., gaps, _) = run_trip(&run.timetable_run(&by_sig), &mut Stations::default());
    assert_eq!(gaps, [(Some(at("08:10")), at("08:20"), None)], "not B to C");
    // C, where it starts again, is where its run starts (review of PR #174).
    assert_eq!(trip.calls.iter().map(|c| c.starts == Some(true)).collect::<Vec<_>>(), [false, false, true]);
}

// Origin: bug — a Trafikverket train skipping a stop must still be ridden through it (companion to the turned-short fix), d123739 (PR #48, Flourish finding 6348); data invented
#[test]
fn a_train_skipping_a_stop_is_ridden_through_it() {
    // X cancelled both ways, B's departure and C's arrival not: the train
    // runs on through X, whether or not C has an arrival announced.
    for (case, c_arrival) in [("C's arrival announced", true), ("C without an arrival", false)] {
        let mut run = tv_run("1", Regional, &["A", "B", "X", "C", "D"]);
        run.stops[2].arrival.as_mut().unwrap().cancelled = true;
        run.stops[2].departure.as_mut().unwrap().cancelled = true;
        if !c_arrival {
            run.stops[3].arrival = None;
        }
        let label = run.label();
        let [_, c, d] = tv_journeys(&run);
        // The bus gets there earlier, with a change, and on with the train again.
        let bus = "Bus 1 B-C".to_owned();
        let mut c_drawn = vec![bus.clone(), format!("{label} A-C")];
        c_drawn.sort();
        assert_eq!(c, c_drawn, "{case}: C is reached on it");
        let mut d_drawn = vec![bus, format!("{label} A-D")];
        d_drawn.sort();
        assert_eq!(d, d_drawn, "{case}: so is D");
    }
}

// Origin: feature — Transitous copies merge into Trafikverket runs whatever their class, 8148ecc (direct commit, no PR); data invented
#[test]
fn transitous_copies_merge_into_trafikverket_runs_whatever_their_class() {
    // Trafikverket's Öresundståg 1036 (regional) Lund–Karlshamn; Transitous
    // calls it long-distance, adds a stop it doesn't know between (a stop
    // under another name) and one after its last Swedish stop.
    let stations = vec![
        station("Lund", Some("Lund C")),
        station("Hässleholm", Some("Hässleholm C")),
        station("Karlshamn", Some("Karlshamn")),
        station("Hassleholm (other feed)", None),
        station("Ronneby", None),
    ];
    let tv = Trip {
        label: "Öresundståg 1036".to_owned(),
        numbers: vec![1036],
        class: Some(Regional),
        headsign: Some("Karlshamn".to_owned()),
        calls: vec![call(0, true, "", "09:41"), call(1, true, "10:14", "10:16"), call(2, true, "11:21", "")],
        from_planner: false,
    };
    let route = HashSet::from(["Lund C", "Hässleholm C", "Karlshamn"].map(str::to_owned));
    let motis = motis_trip(
        "1036",
        Some(LongDistance),
        &[(0, "", "09:41"), (3, "10:14", "10:16"), (2, "11:21", "11:22"), (4, "11:48", "")],
    );
    // Karlshamn its end (no departure there): the route is known throughout.
    let fed = vec![(tv, route, (None, None), Vec::new(), Vec::new(), Default::default())];
    let trips = merge(&stations, &Boards::new(), raw(vec![("m", motis)]), fed, false);
    assert_eq!(labels(&trips), ["Öresundståg 1036"]);
    assert_eq!(calls_of(&trips[0]), [(0, true), (1, true), (2, true), (4, false)]);
    assert!(trips[0].from_planner);
}

// Origin: feature — the build reports whether Trafikverket trains are in it, 8148ecc (direct commit, no PR); data invented
#[tokio::test]
async fn the_build_says_whether_trafikverket_trains_are_in_it() {
    let world = tv_world();
    let url = crate::testkit::serve_trafikverket(&world).await;
    let tv = crate::trafikverket::Trafikverket::new(&url, "key", "umstieg-test").unwrap();
    let motis = unused_motis();
    let located = |name: &str, position: (f64, f64), arrival: &str, departure: &str| {
        let mut p = stop(name, arrival, departure);
        (p.lat, p.lon) = (Some(position.0), Some(position.1));
        p
    };
    let end = |name: &str, position: (f64, f64)| Stop {
        id: name.to_owned(),
        name: name.to_owned(),
        position: Some(position),
    };
    // Through Sweden: Göteborg → Karlshamn.
    let (g, kh) = (north(GOTEBORG, 50.0), north(KARLSHAMN, 50.0));
    let swedish = Itinerary {
        legs: vec![ride(
            "t",
            vec![located("Göteborg Centralstation", g, "", "06:55"), located("Karlshamn Resecentrum", kh, "11:21", "")],
        )],
    };
    let (from, to) = (end("Göteborg Centralstation", g), end("Karlshamn Resecentrum", kh));
    let built = build(&motis, Swedish::new(&tv, &motis).boarders(), &[swedish], &from, &to, false).await;
    assert!(built.boarded_by.contains(crate::trafikverket::SOURCE), "{:?}", built.warnings);
    assert!(built.timetable.trips.iter().any(|t| t.label == "Öresundståg 1060"), "at Karlshamn at 11:10");

    // Elsewhere: nothing from Trafikverket, the MOTIS trains as they are.
    let (a, b) = ((49.479, 8.469), (49.404, 8.676));
    let german = Itinerary {
        legs: vec![ride("t", vec![located("Mannheim Hbf", a, "", "08:00"), located("Heidelberg Hbf", b, "08:15", "")])],
    };
    let built = build(
        &motis,
        Swedish::new(&tv, &motis).boarders(),
        &[german],
        &end("Mannheim Hbf", a),
        &end("Heidelberg Hbf", b),
        false,
    )
    .await;
    assert!(built.boarded_by.is_empty());
    assert_eq!(built.timetable.trips.len(), 1);
}

/// Transitous's departures at a stop as `fetchStops` gives them: (trip id,
/// display name, train number, long name, mode, stops as (TV station, arrival, departure)).
type Departure<'a> = (&'a str, &'a str, &'a str, &'a str, &'a str, &'a [(&'a str, &'a str, &'a str)]);

/// Queries asked of a stand-in.
type Asked = std::sync::Arc<std::sync::Mutex<Vec<HashMap<String, String>>>>;

/// Trafikverket's stations in the horizon test, at (lat, lon).
fn horizon_stations() -> HashMap<&'static str, (f64, f64)> {
    HashMap::from([
        ("G", GOTEBORG),
        ("Lse", (56.751, 15.270)),
        ("Em", (56.630, 15.535)),
        ("Ny", (56.744, 15.906)),
        ("Cr", (56.166, 15.590)),
        ("Kh", KARLSHAMN),
    ])
}

/// A `stoptimes` answer with `departures`.
fn stop_times(departures: &[Departure<'_>]) -> serde_json::Value {
    use serde_json::json;
    let positions = horizon_stations();
    let place = |&(sig, arrival, departure): &(&str, &str, &str)| {
        let (lat, lon) = positions[sig];
        let iso = |hhmm: &str| time(hhmm).map(|t| t.planned.to_string());
        json!({ "name": sig, "stopId": format!("{sig}-quay"), "lat": lat, "lon": lon,
                "arrival": iso(arrival), "scheduledArrival": iso(arrival),
                "departure": iso(departure), "scheduledDeparture": iso(departure) })
    };
    let times: Vec<serde_json::Value> = departures
        .iter()
        .map(|&(trip, display, number, long, mode, stops)| {
            let (first, next) = stops.split_first().unwrap();
            json!({ "place": place(first), "mode": mode, "tripId": trip,
                    "displayName": display, "tripShortName": number, "routeShortName": "",
                    "routeLongName": long, "agencyName": "Op", "headsign": next.last().unwrap().0,
                    "nextStops": next.iter().map(place).collect::<Vec<_>>() })
        })
        .collect();
    json!({ "stopTimes": times })
}

/// Transitous answering departures at Göteborg (by id) and Nybro (by
/// position), and what it was asked.
async fn horizon_transitous() -> (crate::motis::Motis, Asked) {
    use axum::extract::{Query, State};
    // At Göteborg: SJ 319 to Nybro via Emmaboda, and Entur's copy of the
    // rough route's Öresundståg (no number, its long name for a name).
    let at_goteborg = stop_times(&[
        (
            "sj319",
            "SJ Regional",
            "319",
            "",
            "LONG_DISTANCE",
            &[("G", "", "06:04"), ("Lse", "08:50", "08:51"), ("Em", "09:27", "09:30"), ("Ny", "09:44", "")],
        ),
        (
            "entur",
            "Ø Göteborg-Karlshamn",
            "",
            "Ø Göteborg-Karlshamn",
            "REGIONAL_RAIL",
            &[("G", "", "06:55"), ("Em", "10:00", "10:01"), ("Kh", "11:21", "")],
        ),
    ]);
    // At Nybro, where SJ 319 ends: a train on to Karlskrona, and a commuter train.
    let at_nybro = stop_times(&[
        ("ny-cr", "Krösatåg", "7300", "", "REGIONAL_RAIL", &[("Ny", "", "10:00"), ("Cr", "10:40", "")]),
        ("pendel", "P", "8000", "", "SUBURBAN", &[("Ny", "", "10:05"), ("Em", "10:20", "")]),
    ]);
    let asked = Asked::default();
    let answers = std::sync::Arc::new((asked.clone(), at_goteborg, at_nybro));
    let stoptimes = |State(answers): State<std::sync::Arc<(Asked, serde_json::Value, serde_json::Value)>>,
                     Query(q): Query<HashMap<String, String>>| async move {
        answers.0.lock().unwrap().push(q.clone());
        let answer = match (q.get("stopId").map(String::as_str), q.get("center").map(String::as_str)) {
            (Some("Göteborg Centralstation"), _) => answers.1.clone(),
            (None, Some("56.744,15.906")) => answers.2.clone(),
            _ => serde_json::json!({ "stopTimes": [] }),
        };
        axum::Json(answer)
    };
    let router =
        axum::Router::new().route("/horizon/api/v5/stoptimes", axum::routing::get(stoptimes)).with_state(answers);
    let motis = crate::motis::Motis::new(&format!("{}/horizon", crate::testkit::serve(router).await), "t").unwrap();
    (motis, asked)
}

// Origin: feature — past Trafikverket's horizon Sweden comes from Transitous departures (Göteborg → Karlshamn on 29 Nov had 12 trains, seen in a search), 2ef255f (direct commit, no PR); data invented
#[tokio::test]
async fn past_trafikverkets_horizon_sweden_comes_from_transitous_departures() {
    // Trafikverket knows the stations, but no trains (past its horizon).
    let positions = horizon_stations();
    let world = crate::testkit::TvWorld::new(
        positions.iter().map(|(&sig, &(lat, lon))| (sig, sig, "SE", lat, lon)).collect(),
        Vec::new(),
    );
    let tv =
        crate::trafikverket::Trafikverket::new(&crate::testkit::serve_trafikverket(&world).await, "key", "t").unwrap();
    let (motis, asked) = horizon_transitous().await;

    let located = |name: &str, sig: &str, arrival: &str, departure: &str| {
        let mut p = stop(name, arrival, departure);
        (p.lat, p.lon) = (Some(positions[sig].0), Some(positions[sig].1));
        p
    };
    let mut rough = ride(
        "trafiklab",
        vec![located("Göteborg Centralstation", "G", "", "06:55"), located("Karlshamn Resecentrum", "Kh", "11:21", "")],
    );
    (rough.display_name, rough.trip_short_name) = (Some("Öresundståg".to_owned()), Some("1036".to_owned()));
    let end =
        |name: &str, sig: &str| Stop { id: name.to_owned(), name: name.to_owned(), position: Some(positions[sig]) };
    let (from, to) = (end("Göteborg Centralstation", "G"), end("Karlshamn Resecentrum", "Kh"));
    let built =
        build(&motis, Swedish::new(&tv, &motis).boarders(), &[Itinerary { legs: vec![rough] }], &from, &to, false)
            .await;

    assert_eq!(built.boarded_by, BTreeSet::from([crate::departures::SOURCE]), "{:?}", built.warnings);
    // Trafikverket hadn't published them: the search says so.
    assert_eq!(built.stood_in, BTreeSet::from([(crate::trafikverket::SOURCE, crate::departures::SOURCE)]));
    // Emmaboda, reached from four directions, and Nybro, where SJ 319 ends.
    assert_eq!(built.discovered, ["Em", "Ny"]);
    let mut trips: Vec<(&str, Vec<&str>)> = built
        .timetable
        .trips
        .iter()
        .map(|t| {
            let names = t.calls.iter().map(|c| built.timetable.stations[c.station.0].name.as_str()).collect();
            (t.label.as_str(), names)
        })
        .collect();
    trips.sort();
    // The two copies of the Öresundståg are one train, named with its number;
    // the commuter train at Nybro, off the change point's board, is left out.
    assert_eq!(
        trips,
        [
            ("Krösatåg (7300)", vec!["Ny", "Cr"]),
            ("SJ Regional (319)", vec!["Göteborg Centralstation", "Lse", "Em", "Ny"]),
            ("Öresundståg (1036)", vec!["Göteborg Centralstation", "Em", "Karlshamn Resecentrum"]),
        ]
    );
    // Göteborg by Transitous's id; Nybro, found on the way, by position.
    let asked = asked.lock().unwrap().clone();
    let goteborg = asked.iter().find(|q| q.get("stopId").is_some_and(|s| s == "Göteborg Centralstation")).unwrap();
    assert_eq!(goteborg["fetchStops"], "true");
    let nybro = asked.iter().find(|q| q.get("center").is_some_and(|c| c == "56.744,15.906")).unwrap();
    assert_eq!((nybro.get("stopId"), nybro["radius"].as_str()), (None, "200"));
}

// Origin: mutant — cargo-mutants on the fix for hunter's finding on ca1126c (Trafikverket's boards never settling copies survived); data invented: `tv_world`, and two copies of a train off its boards at the very times, one without a number, as Entur's and Trafiklab's of an Öresundståg. Point: copies join by their times once a board of Trafikverket's came, and stay apart without Trafikverket.
#[tokio::test]
async fn a_board_of_trafikverkets_lets_the_planners_copies_join_by_their_times() {
    let world = tv_world();
    let url = crate::testkit::serve_trafikverket(&world).await;
    let tv = crate::trafikverket::Trafikverket::new(&url, "key", "umstieg-test").unwrap();
    let motis = unused_motis();
    let copy = |id: &str| ride(id, vec![stop("Elsewhere", "", "07:00"), stop("Beyond", "08:00", "")]);
    let mut numbered = copy("trafiklab");
    (numbered.display_name, numbered.trip_short_name) = (Some("Öresundståg".to_owned()), Some("1036".to_owned()));
    let swedish = ride("sj", vec![stop("Göteborg C", "", "06:04"), stop("Nybro", "09:44", "")]);
    let itineraries = [swedish, numbered, copy("entur")].map(|leg| Itinerary { legs: vec![leg] });
    let (from, to) = (end("Göteborg C"), end("Nybro"));
    let sources = Swedish::new(&tv, &motis);
    let mut copies = Vec::new();
    for boarders in [super::Boarders::default(), sources.boarders()] {
        let built = build(&motis, boarders, &itineraries, &from, &to, false).await;
        let elsewhere = built.timetable.stations.iter().position(|s| s.name == "Elsewhere").map(StationIdx).unwrap();
        let there = built.timetable.trips.iter().filter(|t| t.call_at(elsewhere).is_some()).count();
        copies.push((built.boarded_by.contains(crate::trafikverket::SOURCE), there));
    }
    assert_eq!(copies, [(false, 2), (true, 1)], "(Trafikverket's board came, trains from Elsewhere)");
}

// Origin: review — hunter on PR #188: the note that Trafikverket announces trains only about two weeks ahead also came when its boards failed within that time and Transitous's departures stood in; data invented: `tv_world` as in `when_trafikverket_runs_fail_the_transitous_trains_in_sweden_stay`, Transitous answering no departures. Point: boards that failed are Transitous's departures' without the horizon being said; only unpublished ones are (`past_trafikverkets_horizon_sweden_comes_from_transitous_departures`).
#[tokio::test]
async fn boards_trafikverket_failed_are_transitous_departures_without_the_horizon_said() {
    let upstream = crate::testkit::serve_trafikverket(&tv_world()).await;
    let forward = move |body: String| {
        let upstream = upstream.clone();
        async move {
            if body.contains("name=\"AdvertisedTrainIdent\" value=") {
                return (axum::http::StatusCode::BAD_REQUEST, "runs failed".to_owned());
            }
            let answer = reqwest::Client::new().post(&upstream).body(body).send().await.unwrap();
            (axum::http::StatusCode::OK, answer.text().await.unwrap())
        }
    };
    let url = crate::testkit::serve(axum::Router::new().fallback(forward)).await;
    let tv = crate::trafikverket::Trafikverket::new(&url, "key", "umstieg-test").unwrap();
    let none = || async { axum::Json(serde_json::json!({ "stopTimes": [] })) };
    let motis =
        crate::motis::Motis::new(&crate::testkit::serve(axum::Router::new().fallback(none)).await, "t").unwrap();
    let located = |name: &str, position: (f64, f64), arrival: &str, departure: &str| {
        let mut p = stop(name, arrival, departure);
        (p.lat, p.lon) = (Some(position.0), Some(position.1));
        p
    };
    let end = |name: &str, position: (f64, f64)| Stop {
        id: name.to_owned(),
        name: name.to_owned(),
        position: Some(position),
    };
    let (g, kh) = (north(GOTEBORG, 50.0), north(KARLSHAMN, 50.0));
    let swedish = Itinerary {
        legs: vec![ride(
            "t",
            vec![located("Göteborg Centralstation", g, "", "06:55"), located("Karlshamn Resecentrum", kh, "11:21", "")],
        )],
    };
    let (from, to) = (end("Göteborg Centralstation", g), end("Karlshamn Resecentrum", kh));
    let built = build(&motis, Swedish::new(&tv, &motis).boarders(), &[swedish], &from, &to, false).await;
    assert!(built.warnings.iter().any(|w| w.starts_with("Trafikverket runs:")), "{:?}", built.warnings);
    assert_eq!(built.boarded_by, BTreeSet::from([crate::departures::SOURCE]), "{:?}", built.warnings);
    assert!(built.stood_in.is_empty(), "{:?}", built.stood_in);
}

// Origin: review — hunter on PR #188: with Trafikverket's station list failing, every planner stop asked for it again (a 12-stop German search: 12 requests, each up to 30 s with Trafikverket unreachable; 2 a search before); data invented: Trafikverket refusing everything (400, not retried), a German ride with four stops. Point: the list is asked once a search, its failure said once.
#[tokio::test]
async fn a_failing_station_list_is_asked_once_a_search_and_said_once() {
    let refusing = || async { (axum::http::StatusCode::BAD_REQUEST, "refused") };
    let url = crate::testkit::serve(axum::Router::new().fallback(refusing)).await;
    let tv = crate::trafikverket::Trafikverket::new(&url, "key", "umstieg-test").unwrap();
    let motis = unused_motis();
    let located = |name: &str, position: (f64, f64), arrival: &str, departure: &str| {
        let mut p = stop(name, arrival, departure);
        (p.lat, p.lon) = (Some(position.0), Some(position.1));
        p
    };
    let end = |name: &str, position: (f64, f64)| Stop {
        id: name.to_owned(),
        name: name.to_owned(),
        position: Some(position),
    };
    let (mannheim, karlsruhe) = ((49.479, 8.469), (48.994, 8.400));
    let german = Itinerary {
        legs: vec![ride(
            "t",
            vec![
                located("Mannheim Hbf", mannheim, "", "08:00"),
                located("Heidelberg Hbf", (49.404, 8.676), "08:15", "08:16"),
                located("Bruchsal", (49.124, 8.590), "08:40", "08:41"),
                located("Karlsruhe Hbf", karlsruhe, "09:00", ""),
            ],
        )],
    };
    let (from, to) = (end("Mannheim Hbf", mannheim), end("Karlsruhe Hbf", karlsruhe));
    let built = build(&motis, Swedish::new(&tv, &motis).boarders(), &[german], &from, &to, false).await;
    assert_eq!(tv.request_count(), 1);
    let said = built.warnings.iter().filter(|w| w.starts_with("Trafikverket stations:")).count();
    assert_eq!(said, 1, "{:?}", built.warnings);
    assert_eq!(built.timetable.trips.len(), 1, "the planner's train");
}

// Origin: mutant — cargo-mutants on PR #188 (a change point interned without its position survived: in the recorded and invented searches so far another stop of its name placed it); data invented: `horizon_stations`, Trafikverket past its horizon, Transitous naming Nybro "Nybro station" (its feeds add "station") on the departures of Göteborg C and of Nybro. Point: Nybro, a change point by Trafikverket's position, is the station Transitous's trains call at there, though no stop has its name.
#[tokio::test]
async fn a_change_point_is_the_station_at_its_position_whatever_the_stops_there_are_called() {
    use axum::extract::Query;
    fn renamed(value: &mut serde_json::Value, names: &[(&str, &str)]) {
        match value {
            serde_json::Value::Object(map) => {
                for (key, v) in map.iter_mut() {
                    match (key.as_str(), v.as_str().and_then(|n| names.iter().find(|(from, _)| *from == n))) {
                        ("name", Some((_, to))) => *v = serde_json::Value::from(*to),
                        _ => renamed(v, names),
                    }
                }
            }
            serde_json::Value::Array(items) => items.iter_mut().for_each(|v| renamed(v, names)),
            _ => {}
        }
    }
    let positions = horizon_stations();
    let world = crate::testkit::TvWorld::new(
        positions.iter().map(|(&sig, &(lat, lon))| (sig, sig, "SE", lat, lon)).collect(),
        Vec::new(),
    );
    let tv =
        crate::trafikverket::Trafikverket::new(&crate::testkit::serve_trafikverket(&world).await, "key", "t").unwrap();
    let names = [("Ny", "Nybro station"), ("Cr", "Karlskrona C station")];
    let mut at_goteborg = stop_times(&[(
        "sj319",
        "SJ Regional",
        "319",
        "",
        "LONG_DISTANCE",
        &[("G", "", "06:04"), ("Lse", "08:50", "08:51"), ("Em", "09:27", "09:30"), ("Ny", "09:44", "")],
    )]);
    let mut at_nybro =
        stop_times(&[("ny-cr", "Krösatåg", "7300", "", "REGIONAL_RAIL", &[("Ny", "", "10:00"), ("Cr", "10:40", "")])]);
    renamed(&mut at_goteborg, &names);
    renamed(&mut at_nybro, &names);
    let stoptimes = move |Query(q): Query<HashMap<String, String>>| {
        let answer = match (q.get("stopId").map(String::as_str), q.get("center").map(String::as_str)) {
            (Some("Göteborg Centralstation"), _) => at_goteborg.clone(),
            (None, Some("56.744,15.906")) => at_nybro.clone(),
            _ => serde_json::json!({ "stopTimes": [] }),
        };
        async move { axum::Json(answer) }
    };
    let router = axum::Router::new().route("/named/api/v5/stoptimes", axum::routing::get(stoptimes));
    let motis = crate::motis::Motis::new(&format!("{}/named", crate::testkit::serve(router).await), "t").unwrap();
    let located = |name: &str, sig: &str, arrival: &str, departure: &str| {
        let mut p = stop(name, arrival, departure);
        (p.lat, p.lon) = (Some(positions[sig].0), Some(positions[sig].1));
        p
    };
    let rough = ride(
        "trafiklab",
        vec![located("Göteborg Centralstation", "G", "", "06:55"), located("Karlshamn Resecentrum", "Kh", "11:21", "")],
    );
    let end =
        |name: &str, sig: &str| Stop { id: name.to_owned(), name: name.to_owned(), position: Some(positions[sig]) };
    let (from, to) = (end("Göteborg Centralstation", "G"), end("Karlshamn Resecentrum", "Kh"));
    let itineraries = [Itinerary { legs: vec![rough] }];
    let built = build(&motis, Swedish::new(&tv, &motis).boarders(), &itineraries, &from, &to, false).await;

    assert_eq!(built.discovered, ["Ny"], "{:?}", built.warnings);
    let tt = &built.timetable;
    let called = |number: u32| -> Vec<&str> {
        let trip = tt.trips.iter().find(|t| t.numbers.contains(&number)).unwrap();
        trip.calls.iter().map(|c| tt.stations[c.station.0].name.as_str()).collect()
    };
    assert_eq!(called(319).last(), Some(&"Ny"));
    assert_eq!(called(7300), ["Ny", "Karlskrona C station"]);
}

// Origin: recorded — Göteborg C → Bad Dürkheim, 21 Dec 2026 06:00 (searched 6 Dec 2026): Öresundståg 1043 drawn without Helsingborg C, Lund C and Malmö C, 1047 without Lund C and Malmö C. Trafikverket (queried 6 Dec) had published runs up to 20 Dec only; on 21 Dec its boards listed nothing but 20 Dec's trains past midnight (3905 at Hb 08:00, Lu 09:00, Mc 09:20), whose hours then dropped every other feed's stops. Recorded: those runs (whole) at the 1043's Swedish stations, Trafikverket's stations of West Sweden and Skåne (5 Dec), Transitous's plan Göteborg C → Malmö C at 06:00 (geometry left out).
#[tokio::test]
async fn a_day_trafikverket_has_not_published_comes_from_transitous_though_its_boards_list_the_night_before() {
    let tv = crate::testkit::serve_recorded_trafikverket(
        include_str!("../testdata/trafikverket/stations_west_sweden.json"),
        include_str!("../testdata/trafikverket/runs_20261220_at_west_coast_line.json"),
    )
    .await;
    let tv = crate::trafikverket::Trafikverket::new(&tv, "key", "umstieg-test").unwrap();
    // Transitous's departures at the boards add no train here.
    let none = || async { axum::Json(serde_json::json!({ "stopTimes": [] })) };
    let motis =
        crate::motis::Motis::new(&crate::testkit::serve(axum::Router::new().fallback(none)).await, "t").unwrap();
    let plan: serde_json::Value =
        serde_json::from_str(include_str!("../testdata/motis/plan_goteborg_malmo_20261221.json")).unwrap();
    let itineraries: Vec<Itinerary> = serde_json::from_value(plan["itineraries"].clone()).unwrap();
    let end = |p: &serde_json::Value| Stop {
        id: p["stopId"].as_str().unwrap().to_owned(),
        name: p["name"].as_str().unwrap().to_owned(),
        position: p["lat"].as_f64().zip(p["lon"].as_f64()),
    };
    let (from, to) = (end(&plan["from"]), end(&plan["to"]));
    let built = build(&motis, Swedish::new(&tv, &motis).boarders(), &itineraries, &from, &to, false).await;

    let tt = &built.timetable;
    let train = tt.trips.iter().find(|t| t.numbers.contains(&1047)).unwrap();
    let names: Vec<&str> = train.calls.iter().map(|c| tt.stations[c.station.0].name.as_str()).collect();
    // Malmö C by the search's name for it: its destination.
    assert_eq!(names[names.len() - 3..], ["Landskrona", "Lund C", "Malmö Centralstation"], "{names:?}");
    assert_eq!(built.boarded_by, BTreeSet::from([crate::departures::SOURCE]), "{:?}", built.warnings);
}

// Origin: review — legs were joined before the Swedish departures came in, so rough routes leaving a loop train at its first visit and boarding it at its second became one call there, and the departure listing the stops between lost the second visit; add_trip matched calls by station alone since aac781a (direct commit, no PR); data invented: Sweden's Transitous departures are read for rail only, and the only rail loops in the recorded answers (Transitous, 9 Jan 2027, queried 14 Dec 2026) are Pågatåg's rings round Malmö C, which can't give this shape: the 14x6 trains start at Malmö C (no arrival at the first visit, so no route ends there) and the 14x5 trains end there (no departure at the second visit, so no route boards there); recorded buses that loop (Viöl, Borås) never reach the departures. Made up: a Krösatåg G, Lessebo, Emmaboda, Lessebo, Nybro past Trafikverket's horizon; rough routes G → Lessebo (the first visit) and Lessebo (the second) → Nybro; the whole run in Göteborg's departures. Point: legs are joined once every leg is in, so both Lessebo visits keep their own times.
#[tokio::test]
async fn a_loop_trip_from_transitous_departures_keeps_both_visits_rough_routes_end_and_start_at() {
    use axum::extract::Query;
    // The train calls at Lessebo twice: out to Emmaboda and back. One rough
    // route leaves it at the first visit, another boards it at the second;
    // Transitous's departure at Göteborg shows the stops between.
    let positions = horizon_stations();
    let world = crate::testkit::TvWorld::new(
        positions.iter().map(|(&sig, &(lat, lon))| (sig, sig, "SE", lat, lon)).collect(),
        Vec::new(),
    );
    let tv =
        crate::trafikverket::Trafikverket::new(&crate::testkit::serve_trafikverket(&world).await, "key", "t").unwrap();
    let at_goteborg = stop_times(&[(
        "loop",
        "Krösatåg",
        "7300",
        "",
        "REGIONAL_RAIL",
        &[
            ("G", "", "06:00"),
            ("Lse", "06:30", "06:31"),
            ("Em", "07:00", "07:01"),
            ("Lse", "07:30", "07:31"),
            ("Ny", "08:00", ""),
        ],
    )]);
    let stoptimes = move |Query(q): Query<HashMap<String, String>>| {
        let answer = match q.get("stopId").map(String::as_str) {
            Some("Göteborg Centralstation") => at_goteborg.clone(),
            _ => serde_json::json!({ "stopTimes": [] }),
        };
        async move { axum::Json(answer) }
    };
    let router = axum::Router::new().route("/loop/api/v5/stoptimes", axum::routing::get(stoptimes));
    let motis = crate::motis::Motis::new(&format!("{}/loop", crate::testkit::serve(router).await), "t").unwrap();

    let located = |name: &str, sig: &str, arrival: &str, departure: &str| {
        let mut p = stop(name, arrival, departure);
        (p.lat, p.lon) = (Some(positions[sig].0), Some(positions[sig].1));
        p
    };
    let mut to_lessebo = ride(
        "loop",
        vec![located("Göteborg Centralstation", "G", "", "06:00"), located("Lessebo", "Lse", "06:30", "")],
    );
    let mut from_lessebo =
        ride("loop", vec![located("Lessebo", "Lse", "", "07:31"), located("Nybro", "Ny", "08:00", "")]);
    for leg in [&mut to_lessebo, &mut from_lessebo] {
        (leg.display_name, leg.trip_short_name) = (Some("Krösatåg".to_owned()), Some("7300".to_owned()));
    }
    let end =
        |name: &str, sig: &str| Stop { id: name.to_owned(), name: name.to_owned(), position: Some(positions[sig]) };
    let itineraries = [Itinerary { legs: vec![to_lessebo] }, Itinerary { legs: vec![from_lessebo] }];
    let (from, to) = (end("Göteborg Centralstation", "G"), end("Nybro", "Ny"));
    let built = build(&motis, Swedish::new(&tv, &motis).boarders(), &itineraries, &from, &to, false).await;

    assert!(built.boarded_by.contains(crate::departures::SOURCE), "{:?}", built.warnings);
    let tt = &built.timetable;
    let trips: Vec<Vec<_>> = tt
        .trips
        .iter()
        .map(|t| t.calls.iter().map(|c| (tt.stations[c.station.0].name.as_str(), c.arrival, c.departure)).collect())
        .collect();
    assert_eq!(
        trips,
        [[
            ("Göteborg Centralstation", None, time("06:00")),
            ("Lse", time("06:30"), time("06:31")),
            ("Em", time("07:00"), time("07:01")),
            ("Lse", time("07:30"), time("07:31")),
            ("Nybro", time("08:00"), None),
        ]]
    );
}

// Origin: recorded — Trafiklab's Pågatåg 1406 (Skånetrafiken), 9 Jan 2027: from Malmö C 06:19 local round the city tunnel ring (Östervärn, Rosengård, Persborg, Svågertorp, Hyllie, Triangeln) back through Malmö C and on to Kävlinge; Transitous departures at Malmö C, Malmö Östervärn, Malmö Svågertorp and Malmö Triangeln, queried 14 Dec 2026 (testdata/motis/stoptimes_malmo_pagatag_1406.json: the 1406's five entries, the fields a departure is read by); a train calling at a station twice lost its second visit, add_trip matching calls by station alone since aac781a (direct commit, no PR)
#[test]
fn a_ring_train_from_transitous_departures_keeps_both_its_calls_at_malmo_c() {
    // Malmö C's board lists the train twice: leaving at 05:19 (UTC) with its
    // stops up to Triangeln, and leaving again at 05:46. No entry lists both
    // visits; the boards' answers come in any order.
    let text = include_str!("../testdata/motis/stoptimes_malmo_pagatag_1406.json");
    let answer: serde_json::Value = serde_json::from_str(text).unwrap();
    let entries: Vec<crate::motis::StopTime> = serde_json::from_value(answer["stopTimes"].clone()).unwrap();
    assert_eq!(entries.len(), 5);
    // Malmö C's two entries, then Östervärn's, Svågertorp's and Triangeln's.
    let boards = [0..2, 2..3, 3..4, 4..5];
    let orders = (0..4)
        .flat_map(|a| (0..4).flat_map(move |b| (0..4).flat_map(move |c| (0..4).map(move |d| [a, b, c, d]))))
        .filter(|o| (0..4).all(|board| o.contains(&board)));
    let hm = |t: Option<Time>| t.map_or_else(|| "-".to_owned(), |t| t.planned.strftime("%H:%M").to_string());
    let want = [
        "Malmö Centralstation -/05:19",
        "Malmö Östervärn station 05:23/05:23",
        "Malmö Rosengård station 05:25/05:25",
        "Malmö Persborg station 05:27/05:27",
        "Malmö Svågertorp station 05:31/05:31",
        "Malmö Hyllie station 05:35/05:37",
        "Malmö Triangeln station 05:40/05:40",
        "Malmö Centralstation 05:44/05:46",
        "Lomma station 05:54/05:54",
        "Furulund station 06:07/06:07",
        "Kävlinge station 06:10/-",
    ];
    let mut wrong = Vec::new();
    for order in orders {
        let departures: Vec<Leg> = order
            .iter()
            .flat_map(|&board| entries[boards[board].clone()].iter().cloned())
            .filter_map(crate::motis::StopTime::onward)
            .collect();
        // As `build` has them: the legs joined once all are in, then merged.
        let (mut stations, mut rough) = rough(&[], false);
        add_departures(&mut rough, &departures, &HashMap::new(), &mut stations).unwrap();
        join_legs(&mut rough.trips);
        let trips = finish(merge(&stations.list, &Boards::new(), rough.trips, Vec::new(), false));
        let calls: Vec<Vec<String>> = trips
            .iter()
            .map(|t| {
                let call =
                    |c: &Call| format!("{} {}/{}", stations.list[c.station.0].name, hm(c.arrival), hm(c.departure));
                t.calls.iter().map(call).collect()
            })
            .collect();
        if calls != [want] {
            wrong.push(format!("{order:?}: {calls:#?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

// Origin: bug — Transitous trains in Sweden were dropped when Trafikverket runs failed, b85691d (PR #31, Flourish finding 6250); data invented
#[tokio::test]
async fn when_trafikverket_runs_fail_the_transitous_trains_in_sweden_stay() {
    // Trafikverket answers the boards but refuses every query for runs.
    let upstream = crate::testkit::serve_trafikverket(&tv_world()).await;
    let forward = move |body: String| {
        let upstream = upstream.clone();
        async move {
            if body.contains("name=\"AdvertisedTrainIdent\" value=") {
                return (axum::http::StatusCode::BAD_REQUEST, "runs failed".to_owned());
            }
            let answer = reqwest::Client::new().post(&upstream).body(body).send().await.unwrap();
            (axum::http::StatusCode::OK, answer.text().await.unwrap())
        }
    };
    let url = crate::testkit::serve(axum::Router::new().fallback(forward)).await;
    let tv = crate::trafikverket::Trafikverket::new(&url, "key", "umstieg-test").unwrap();
    let motis = unused_motis();
    let located = |name: &str, position: (f64, f64), arrival: &str, departure: &str| {
        let mut p = stop(name, arrival, departure);
        (p.lat, p.lon) = (Some(position.0), Some(position.1));
        p
    };
    let end = |name: &str, position: (f64, f64)| Stop {
        id: name.to_owned(),
        name: name.to_owned(),
        position: Some(position),
    };
    let (g, kh) = (north(GOTEBORG, 50.0), north(KARLSHAMN, 50.0));
    let swedish = Itinerary {
        legs: vec![ride(
            "t",
            vec![located("Göteborg Centralstation", g, "", "06:55"), located("Karlshamn Resecentrum", kh, "11:21", "")],
        )],
    };
    let (from, to) = (end("Göteborg Centralstation", g), end("Karlshamn Resecentrum", kh));
    let built = build(&motis, Swedish::new(&tv, &motis).boarders(), &[swedish], &from, &to, false).await;
    assert!(built.warnings.iter().any(|w| w.starts_with("Trafikverket runs:")), "{:?}", built.warnings);
    // Transitous's departures stand in for the failed boards; unreachable here, they fail too.
    assert!(built.warnings.iter().any(|w| w.starts_with("Transitous departures at G: ")), "{:?}", built.warnings);
    assert_eq!(built.timetable.trips.len(), 1, "the Transitous train, Karlshamn and all");
}

// Origin: review — a failed publication question in the change points' round threw away the first round's Trafikverket data (hunter on PR #160, the commit of the publication check); data invented: `tv_world` as in `sweden_comes_from_trafikverket_runs_and_junction_boards`, with Trafikverket made to refuse only the second publication question. Point: that failure loses only its own round, as a failure of its runs does.
#[tokio::test]
async fn a_failed_publication_question_for_the_change_points_keeps_the_first_round() {
    let upstream = crate::testkit::serve_trafikverket(&tv_world()).await;
    let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let forward = move |body: String| {
        let (upstream, asked) = (upstream.clone(), asked.clone());
        async move {
            let question = body.contains("limit=\"1\"");
            if question && asked.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 1 {
                return (axum::http::StatusCode::BAD_REQUEST, "flaky".to_owned());
            }
            let answer = reqwest::Client::new().post(&upstream).body(body).send().await.unwrap();
            (axum::http::StatusCode::OK, answer.text().await.unwrap())
        }
    };
    let url = crate::testkit::serve(axum::Router::new().fallback(forward)).await;
    let tv = crate::trafikverket::Trafikverket::new(&url, "key", "umstieg-test").unwrap();
    let mut stations = Stations::default();
    let origin = stations.intern(Sighting { name: "Göteborg C", position: Some(GOTEBORG), ..Sighting::default() });
    let destination = stations.intern(Sighting { name: "Karlshamn", position: Some(KARLSHAMN), ..Sighting::default() });
    let corridor = HashMap::from([(origin, (at("06:00"), at("07:00"))), (destination, (at("06:30"), at("11:00")))]);
    let (mut discovered, mut warnings) = (Vec::new(), Vec::new());
    let found =
        sweden(&tv, &unused_motis(), &mut stations, &corridor, (origin, destination), &mut discovered, &mut warnings)
            .await;

    let mut labels: Vec<&str> = found.trips.iter().map(|(t, ..)| t.label.as_str()).collect();
    labels.sort_unstable();
    // The corridor's boards' runs, without Emmaboda's own (7200).
    assert_eq!(labels, ["Krösatågen 7100", "SJ Regional 319", "Öresundståg 1060"]);
    let mut covered: Vec<&str> = found.coverage.iter().map(|(i, _)| stations.list[i.0].name.as_str()).collect();
    covered.sort_unstable();
    assert_eq!(covered, ["Göteborg C", "Karlshamn"]);
    assert!(!found.boarded_by.contains(crate::departures::SOURCE));
    assert!(found.stood_in.is_empty());
    assert!(warnings.iter().any(|w| w.starts_with("Trafikverket's horizon:")), "{warnings:?}");
}

// Origin: bug — without DB credentials EFA and Transitous copies of one train stayed two trips, 699f662 (PR #24, Flourish finding 6006); data invented
#[tokio::test]
async fn without_db_or_trafikverket_copies_of_a_train_from_two_feeds_become_one() {
    // Without boards, copies are matched by train number: the same number at
    // about the same time at a station both list.
    let motis = unused_motis();
    let re = |name, weinheim| -> Service {
        let stops = vec![("Mannheim Hbf", "", "08:00"), ("Weinheim", weinheim, weinheim), ("Frankfurt", "09:00", "")];
        (Mode::RegionalRail, name, Some("4711"), stops)
    };
    let delfi = "20261024_08:00_de-DELFI_3448990207";
    let flx = |name, number| -> Service {
        (Mode::LongDistance, name, number, vec![("Darmstadt Hbf", "", "11:40"), ("Frankfurt (Main) Süd", "11:55", "")])
    };
    // (what, one copy's trip id and service, the other's)
    let cases: [(&str, Ridden, Ridden); 5] = [
        ("EFA and Transitous", ("efa:ddb:RE60:20261024", re("RE 60", "08:15")), (delfi, re("RE60", "08:15"))),
        (
            "two of Transitous's feeds",
            ("20261024_08:00_de-VRN_60-1", re("RE 60", "08:15")),
            (delfi, re("RE60", "08:15")),
        ),
        // EFA dates its ids by the day boarded: one run ridden on either side
        // of midnight has two.
        (
            "one EFA run boarded on either side of midnight",
            ("efa:vrn:08004:s:H:j26:515:20261024", re("RE 60", "08:15")),
            ("efa:vrn:08004:s:H:j26:515:20261025", re("RE 60", "08:15")),
        ),
        (
            "copies disagreeing at a stop both list",
            ("efa:ddb:RE60:20261024", re("RE 60", "08:15")),
            (delfi, re("RE60", "08:25")),
        ),
        // Transitous gives FlixTrain's number only in its trip id.
        (
            "FlixTrain",
            ("efa:ddb:FLX10:H:j26:1240:20261102", flx("FLX 1240", Some("1240"))),
            ("20261102_07:44_eu-flixbus_FLX10-1240-0744112026-RB#HH-00", flx("FlixTrain FLX10", None)),
        ),
    ];
    let mut apart = Vec::new();
    for (what, (id_a, a), (id_b, b)) in cases {
        let itineraries = [
            Itinerary { legs: vec![service(id_a, a.0, a.1, a.2, &a.3)] },
            Itinerary { legs: vec![service(id_b, b.0, b.1, b.2, &b.3)] },
        ];
        let (from, to) = (end(a.3[0].0), end(a.3[a.3.len() - 1].0));
        let built = build(&motis, super::Boarders::default(), &itineraries, &from, &to, false).await;
        if built.timetable.trips.len() != 1 {
            apart.push(format!("{what}: {:?}", labels(&built.timetable.trips)));
        }
    }
    assert!(apart.is_empty(), "{apart:#?}");
}

// Origin: bug — without DB/Trafikverket, EFA and Transitous copies of an U-Bahn run stayed two trips, ea0de2d (PR #53, Flourish finding 6449); data invented
#[tokio::test]
async fn without_db_or_trafikverket_copies_of_an_u_bahn_run_from_two_feeds_become_one_and_its_next_run_stays_apart() {
    // EFA and Transitous both give an U-Bahn's run its line's number (U4:
    // "40004"), shared by every run of the line.
    let motis = unused_motis();
    let u4 = |departs, arrives| -> Service {
        (
            Mode::Subway,
            "U4",
            Some("40004"),
            vec![("Willy-Brandt-Platz", "", departs), ("Frankfurt (Main) Hbf", arrives, "")],
        )
    };
    // (what, Transitous' run, one trip expected)
    let cases = [("the same run", u4("12:56", "12:58"), true), ("the next run", u4("13:03", "13:05"), false)];
    let mut wrong = Vec::new();
    for (what, transitous, one) in cases {
        let rides: [(&str, Service); 2] =
            [("efa:rmv:21U4-:H:j26:1:20261103", u4("12:56", "12:58")), ("20261103_12:50_de-DELFI_1", transitous)];
        let itineraries = rides.map(|(id, s)| Itinerary { legs: vec![service(id, s.0, s.1, s.2, &s.3)] });
        let built = build(
            &motis,
            super::Boarders::default(),
            &itineraries,
            &end("Willy-Brandt-Platz"),
            &end("Frankfurt (Main) Hbf"),
            false,
        )
        .await;
        if built.timetable.trips.len() != if one { 1 } else { 2 } {
            wrong.push(format!("{what}: {:?}", labels(&built.timetable.trips)));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

// Origin: bug — without DB credentials EFA and Transitous copies of one train stayed two trips, 699f662 (PR #24, Flourish finding 6006); data invented
#[tokio::test]
async fn without_db_or_trafikverket_copies_merge_without_losing_a_stop_or_half_of_one() {
    // EFA is asked from the origin to a hub and on from there, so its rides
    // end or start at H where Transitous' copy of the train passes through.
    let motis = unused_motis();
    let re = |stops: &[(&'static str, &'static str, &'static str)]| -> Service {
        (Mode::RegionalRail, "RE 60", Some("4711"), stops.to_vec())
    };
    let through = [("O", "", "08:00"), ("H", "08:30", "08:32"), ("D", "09:00", "")];
    // (what, EFA's rides, Transitous' ride, one trip expected)
    let cases = [
        ("EFA's ride ends at the hub", vec![re(&[("O", "", "08:00"), ("H", "08:30", "")])], re(&through), true),
        ("EFA's ride starts at the hub", vec![re(&[("H", "", "08:32"), ("D", "09:00", "")])], re(&through), true),
        // 10 minutes off at the hub (ICE 273's Transitous copy was).
        (
            "the copies disagree where EFA's ride ends",
            vec![re(&[("O", "", "08:00"), ("H", "08:30", "")])],
            re(&[("O", "", "08:00"), ("H", "08:40", "08:42"), ("D", "09:10", "")]),
            false,
        ),
        // EFA's run ridden to one hub and on from another, with no stop
        // between them the copy could leave unanchored.
        (
            "the copies disagree where EFA's first ride ends, not where its second starts",
            vec![re(&[("O", "", "08:00"), ("H", "08:30", "")]), re(&[("K", "", "08:50"), ("D", "09:10", "")])],
            re(&[("O", "", "08:00"), ("H", "08:40", "08:42"), ("K", "08:48", "08:50"), ("D", "09:10", "")]),
            false,
        ),
    ];
    let mut lost = Vec::new();
    for (what, efa, transitous, one) in cases {
        let rides: Vec<(&str, &Service)> = efa
            .iter()
            .map(|s| ("efa:vrn:08004:s:H:j26:515:20261024", s))
            .chain([("20261024_08:00_de-DELFI_1", &transitous)])
            .collect();
        let itineraries: Vec<Itinerary> =
            rides.iter().map(|&(id, s)| Itinerary { legs: vec![service(id, s.0, s.1, s.2, &s.3)] }).collect();
        let built = build(&motis, super::Boarders::default(), &itineraries, &end("O"), &end("D"), false).await;
        let tt = &built.timetable;
        if one && tt.trips.len() != 1 {
            lost.push(format!("{what}: not merged, {:?}", labels(&tt.trips)));
        }
        // Every stop of each copy, with the halves it has at its times, is still in some trip.
        for (_, (.., stops)) in rides {
            for &(name, arrival, departure) in stops {
                let (arrival, departure) = (time(arrival).map(|t| t.planned), time(departure).map(|t| t.planned));
                let kept = tt.trips.iter().flat_map(|t| &t.calls).any(|c| {
                    tt.stations[c.station.0].name == name
                        && (arrival.is_none() || c.arrival.map(|t| t.planned) == arrival)
                        && (departure.is_none() || c.departure.map(|t| t.planned) == departure)
                });
                if !kept {
                    lost.push(format!("{what}: {name} (arrives {arrival:?}, departs {departure:?})"));
                }
            }
        }
    }
    assert!(lost.is_empty(), "{lost:#?}");
}

// Origin: mutant — kills cargo-mutants misses in one_run (ties, reversed pair, touching and joining copies), ad45b65 (PR #24); data invented
#[test]
fn copies_are_of_one_run_where_they_pass_two_stations_in_one_order_and_part_on_one_side_at_most() {
    type Stops = &'static [(usize, &'static str, &'static str)];
    // (what, one copy's calls, the other's, one run); stations 0..3.
    let cases: [(&str, Stops, Stops, bool); 8] = [
        (
            "in one order",
            &[(0, "", "10:00"), (1, "10:05", "10:06"), (2, "10:10", "")],
            &[(0, "", "10:00"), (1, "10:05", "10:06"), (2, "10:10", "")],
            true,
        ),
        // A feed giving two stops one minute: the third shows the order.
        (
            "the other passes two stations in one minute",
            &[(0, "", "10:00"), (1, "10:01", "10:01"), (2, "10:05", "")],
            &[(0, "", "10:00"), (1, "10:00", "10:00"), (2, "10:05", "")],
            true,
        ),
        (
            "the base passes two stations in one minute",
            &[(0, "", "10:00"), (1, "10:00", "10:00"), (2, "10:05", "")],
            &[(0, "", "10:00"), (1, "10:01", "10:01"), (2, "10:05", "")],
            true,
        ),
        // Nothing shows the order: runs passing in one minute look like this.
        (
            "only the base shows an order",
            &[(0, "", "10:00"), (1, "10:01", "")],
            &[(0, "", "10:00"), (1, "10:00", "")],
            false,
        ),
        (
            "only the other shows an order",
            &[(0, "", "10:00"), (1, "10:00", "")],
            &[(0, "", "10:00"), (1, "10:01", "")],
            false,
        ),
        (
            "one pair in order, another reversed",
            &[(0, "", "10:00"), (1, "10:05", "10:05"), (2, "10:10", "")],
            &[(0, "", "10:00"), (2, "10:05", "10:05"), (1, "10:10", "")],
            false,
        ),
        (
            "one ride ends where the other starts",
            &[(0, "", "10:00"), (1, "10:30", "")],
            &[(1, "", "10:32"), (2, "11:00", "")],
            false,
        ),
        // Portions joining: each comes from a station the other doesn't list.
        (
            "both come from their own stations",
            &[(0, "", "09:00"), (2, "10:00", "10:01"), (3, "10:30", "")],
            &[(1, "", "09:10"), (2, "10:00", "10:01"), (3, "10:30", "")],
            false,
        ),
    ];
    for (what, base, other, expected) in cases {
        let (base, other) = (motis_trip("RE 1", Some(Regional), base), motis_trip("RE 1", Some(Regional), other));
        assert_eq!(super::one_run(&base, &other), expected, "{what}");
    }
}

// Origin: bug — without DB credentials EFA and Transitous copies of one train stayed two trips, 699f662 (PR #24, Flourish finding 6006); data invented
#[tokio::test]
async fn a_trip_id_names_a_train_number_only_in_the_feeds_part_of_a_trains_id() {
    // Ids are full of digits that are no train numbers: EFA's line id, year
    // and tripCode, Transitous' date and time. Only a numberless train's own
    // trip in Transitous' id ("…_FLX10-1240-0744…") can name its number.
    let motis = unused_motis();
    let ice_515 = (
        "efa:ddb:98X42:W:H:j26:26:20261024",
        (
            Mode::LongDistance,
            "ICE 515",
            Some("515"),
            vec![("Frankfurt (Main) Hbf", "", "10:00"), ("Mannheim Hbf", "10:38", "")],
        ),
    );
    let re_10 = (
        "efa:ddb:R10:H:j26:4:20261024",
        (
            Mode::RegionalRail,
            "RE 10",
            Some("10"),
            vec![("Mainz Hbf", "", "09:30"), ("Mannheim Hbf", "10:00", "10:02"), ("Karlsruhe Hbf", "10:40", "")],
        ),
    );
    // An RE and a FlixBus at the very same stops and minutes.
    let along =
        vec![("Ludwigshafen", "", "09:50"), ("Mannheim Hbf", "10:00", "10:02"), ("Heidelberg Hbf", "10:20", "")];
    // (what, a numbered train, a numberless trip sharing a time with it at Mannheim Hbf)
    let cases: [(&str, Ridden, Ridden); 4] = [
        (
            "a tram whose EFA tripCode is the train's number",
            ice_515.clone(),
            (
                "efa:vrn:08004:s:H:j26:515:20261024",
                (
                    Mode::Tram,
                    "RNV 4",
                    None,
                    vec![
                        ("Mannheim, Kunsthalle", "", "10:33"),
                        ("Mannheim Hbf", "10:37", "10:38"),
                        ("Bad Dürkheim", "11:20", ""),
                    ],
                ),
            ),
        ),
        (
            "a coach whose trip id has the train's number",
            ice_515,
            (
                "20261024_10:00_eu-flixbus_515-12-1000102026-F#ZH-00",
                (
                    Mode::Bus,
                    "FlixBus 515",
                    None,
                    vec![
                        ("Ludwigshafen", "", "10:20"),
                        ("Mannheim Hbf", "10:38", "10:40"),
                        ("Heidelberg Hbf", "11:00", ""),
                    ],
                ),
            ),
        ),
        (
            "a train whose trip id's departure time has the other's number",
            re_10,
            (
                "20261024_10:00_de-DELFI_3448990207",
                (Mode::RegionalRail, "RB 44", None, vec![("Mannheim Hbf", "", "10:02"), ("Weinheim", "10:20", "")]),
            ),
        ),
        // Origin of this case: mutant — `&&` → `||` in `motis::identify`
        // survived cargo-mutants on PR #190. Invented (no recorded search
        // has such a pair): a FlixBus whose trip id has, where a FlixTrain's
        // has its number, the number of an RE at its very stops and minutes.
        // A coach's id numbers no train, however alike they run.
        (
            "a coach whose trip id has a train's number where a FlixTrain's has it",
            ("efa:ddb:R10:H:j26:7:20261024", (Mode::RegionalRail, "RE 10", Some("4711"), along.clone())),
            ("20261024_09:50_eu-flixbus_N10-4711-0950102026-F#ZH-00", (Mode::Coach, "FlixBus N10", None, along)),
        ),
    ];
    let mut merged = Vec::new();
    for (what, (id_a, a), (id_b, b)) in cases {
        let itineraries = [
            Itinerary { legs: vec![service(id_a, a.0, a.1, a.2, &a.3)] },
            Itinerary { legs: vec![service(id_b, b.0, b.1, b.2, &b.3)] },
        ];
        let built =
            build(&motis, super::Boarders::default(), &itineraries, &end(a.3[0].0), &end("Mannheim Hbf"), false).await;
        if built.timetable.trips.len() != 2 {
            merged.push(format!("{what}: {:?}", labels(&built.timetable.trips)));
        }
    }
    assert!(merged.is_empty(), "{merged:#?}");
}

// Origin: bug — without DB credentials EFA and Transitous copies of one train stayed two trips, 699f662 (PR #24, Flourish finding 6006); data invented
#[tokio::test]
async fn polish_trains_sharing_a_digit_of_their_numbers_stay_apart() {
    // pl-Polish-Trains numbers its trains in pairs ("RL 97114/5"), and
    // PKP Intercity's ids carry a date and a suffix
    // ("…_pl-PKP-Intercity_2026-11-02_17004-5"): neither names another train.
    let motis = unused_motis();
    let train = |mode, number, stops: &[(&'static str, &'static str, &'static str)]| -> Service {
        (mode, number, Some(number), stops.to_vec())
    };
    let (zach, cent, wsch) = ("Warszawa Zachodnia", "Warszawa Centralna", "Warszawa Wschodnia");
    let rl = [(zach, "", "07:00"), (cent, "07:04", "07:05"), (wsch, "07:12", "07:13"), ("Tłuszcz", "07:50", "")];
    let r2_early = [(zach, "", "07:01"), (cent, "07:05", "07:06"), (wsch, "07:13", "07:14"), ("Otwock", "07:45", "")];
    let s2 = [(cent, "", "08:00"), (zach, "08:02", "")];
    let r3 = [("Pruszków", "", "07:50"), (zach, "08:00", "08:00"), (cent, "08:02", "08:02"), (wsch, "08:08", "")];
    let eic = [("Poznań Główny", "", "06:00"), (zach, "08:40", "08:42"), (cent, "08:49", "")];
    let r2 = [(zach, "", "08:41"), (cent, "08:45", "08:46"), ("Otwock", "09:20", "")];
    // (what, one train, another, also through `merge` as with credentials but no DB data)
    let cases: [(&str, Ridden, Ridden, bool); 3] = [
        (
            "two lines on a trunk",
            ("20261102_07:00_pl-Polish-Trains_1", train(Mode::RegionalRail, "RL 97114/5", &rl)),
            ("20261102_07:01_pl-Polish-Trains_2", train(Mode::RegionalRail, "R2 93804/5", &r2_early)),
            false,
        ),
        (
            "two lines passing",
            ("20261102_08:00_pl-Polish-Trains_3", train(Mode::Suburban, "S2 97212/3", &s2)),
            ("20261102_07:50_pl-Polish-Trains_4", train(Mode::Suburban, "R3 21702/3", &r3)),
            false,
        ),
        (
            "an Intercity train and a regional one",
            (
                "20261102_08:49_pl-PKP-Intercity_2026-11-02_17004-5",
                (Mode::LongDistance, "EIC 48", Some("48 Berlin-Warszawa-Express"), eic.to_vec()),
            ),
            ("20261102_08:41_pl-Polish-Trains_5", train(Mode::RegionalRail, "R2 93804/5", &r2)),
            true,
        ),
    ];
    let mut merged = Vec::new();
    for (what, (id_a, a), (id_b, b), with_credentials) in cases {
        let itineraries = [
            Itinerary { legs: vec![service(id_a, a.0, a.1, a.2, &a.3)] },
            Itinerary { legs: vec![service(id_b, b.0, b.1, b.2, &b.3)] },
        ];
        let built =
            build(&motis, super::Boarders::default(), &itineraries, &end(a.3[0].0), &end(b.3[b.3.len() - 1].0), false)
                .await;
        if built.timetable.trips.len() != 2 {
            merged.push(format!("{what}, without credentials: {:?}", labels(&built.timetable.trips)));
        }
        if with_credentials {
            let (stations, rough) = rough(&itineraries, false);
            let trips = merge(&stations.list, &Boards::new(), rough.trips, Vec::new(), false);
            if trips.len() != 2 {
                merged.push(format!("{what}, with credentials: {:?}", labels(&trips)));
            }
        }
    }
    assert!(merged.is_empty(), "{merged:#?}");
}

/// Runs sharing a number: (what, one run, another). A number doesn't always
/// name one run: SL's pendeltåg carry their line as route name ("40", no trip
/// name), and GB's split portions share one.
fn runs_sharing_a_number() -> [(&'static str, Leg, Leg); 3] {
    let line_40 = |id, stops: &[(&str, &str, &str)]| {
        let mut leg = service(id, Mode::RegionalRail, "40", None, stops);
        (leg.route_short_name, leg.trip_short_name) = (Some("40".to_owned()), Some(String::new()));
        leg
    };
    let sn_2301 = |id, stops: &[(&str, &str, &str)]| service(id, Mode::RegionalRail, "SN", Some("SN2301"), stops);
    let north = [("Solna", "", "06:15"), ("Ulriksdal", "06:18", "06:18"), ("Uppsala C", "07:00", "")];
    let south = [("Solna", "", "06:15"), ("Karlberg", "06:17", "06:17"), ("Stockholm City", "06:21", "")];
    let up = [("X", "", "09:58"), ("A", "10:00", "10:00"), ("B", "10:02", "10:02"), ("Y", "10:04", "")];
    let down = [("Y", "", "09:58"), ("B", "10:00", "10:00"), ("A", "10:02", "10:02"), ("X", "10:04", "")];
    let (victoria, clapham) = (("London Victoria", "", "08:05"), ("Clapham Junction", "08:11", "08:12"));
    let bognor = [victoria, clapham, ("Horsham", "08:50", "08:52"), ("Bognor Regis", "09:40", "")];
    let portsmouth = [victoria, clapham, ("Horsham", "08:50", "08:53"), ("Portsmouth Harbour", "10:05", "")];
    [
        (
            "a line's runs leaving a station in opposite directions",
            line_40("20261102_06:15_se-Trafiklab_1", &north),
            line_40("20261102_06:15_se-Trafiklab_2", &south),
        ),
        (
            "a line's runs passing",
            line_40("20261102_09:58_se-Trafiklab_3", &up),
            line_40("20261102_09:58_se-Trafiklab_4", &down),
        ),
        (
            "a train's split portions",
            sn_2301("20261102_08:05_gb-rail_1", &bognor),
            sn_2301("20261102_08:05_gb-rail_2", &portsmouth),
        ),
    ]
}

// Origin: bug — without DB credentials EFA and Transitous copies of one train stayed two trips, 699f662 (PR #24, Flourish finding 6006); data invented
#[tokio::test]
async fn without_db_or_trafikverket_runs_sharing_a_number_stay_apart() {
    let motis = unused_motis();
    let mut merged = Vec::new();
    for (what, a, b) in runs_sharing_a_number() {
        let (from, to) = (end(&a.from.name), end(&b.to.name));
        let itineraries = [Itinerary { legs: vec![a] }, Itinerary { legs: vec![b] }];
        let built = build(&motis, super::Boarders::default(), &itineraries, &from, &to, false).await;
        if built.timetable.trips.len() != 2 {
            merged.push(format!("{what}: {:?}", labels(&built.timetable.trips)));
        }
    }
    assert!(merged.is_empty(), "{merged:#?}");
}

// Origin: bug — with credentials, same_run fused runs sharing a number (SL line 40, GB split portions), 4f745d0 (PR #66, Flourish finding 6463); data invented
#[test]
fn with_db_or_trafikverket_runs_sharing_a_number_stay_apart() {
    // DB or Trafikverket asked, but no board train: the planners' trips alone.
    let mut merged = Vec::new();
    for (what, a, b) in runs_sharing_a_number() {
        let itineraries = [Itinerary { legs: vec![a] }, Itinerary { legs: vec![b] }];
        let (stations, rough) = rough(&itineraries, false);
        let trips = merge(&stations.list, &Boards::new(), rough.trips, Vec::new(), false);
        if trips.len() != 2 {
            merged.push(format!("{what}: {:?}", labels(&trips)));
        }
    }
    assert!(merged.is_empty(), "{merged:#?}");
}

/// EFA's answer for one ICE 273 ride from O to H, named by category with no
/// trainNumber property, as VRN files ICEs.
async fn efa_ice_273() -> Vec<Itinerary> {
    let leg = serde_json::json!({
        "duration": 1800,
        "origin": { "name": "O", "departureTimePlanned": "2026-10-24T08:00:00Z" },
        "destination": { "name": "H", "arrivalTimePlanned": "2026-10-24T08:30:00Z" },
        "transportation": {
            "id": "ddb:98X82:A:R:j26", "name": "ICE 273 InterCityExpress", "number": "273",
            "product": { "class": 0 }, "properties": { "tripCode": 110 },
        },
    });
    let body = serde_json::json!({ "journeys": [{ "legs": [leg] }] }).to_string();
    let router = axum::Router::new().route("/XML_TRIP_REQUEST2", axum::routing::get(move || async move { body }));
    let efa = crate::efa::Efa::new(&crate::testkit::serve(router).await, "umstieg-test").unwrap();
    efa.trips("O", "H", at("08:00")).await.unwrap()
}

// Origin: bug — without DB credentials EFA and Transitous copies of one train stayed two trips, 699f662 (PR #24, Flourish finding 6006); data invented
#[tokio::test]
async fn efa_trains_named_by_category_match_by_that_number_only_without_db_or_trafikverket() {
    let motis = unused_motis();
    let transitous = |h: (&'static str, &'static str), d| {
        let stops = [("O", "", "08:00"), ("H", h.0, h.1), ("D", d, "")];
        Itinerary {
            legs: vec![service("20261024_08:00_de-DELFI_1", Mode::LongDistance, "ICE 273", Some("273"), &stops)],
        }
    };
    let mut wrong = Vec::new();
    // Without credentials the category's number is the train's: copies agreeing at the hub merge.
    let agreeing = [efa_ice_273().await, vec![transitous(("08:30", "08:32"), "09:00")]].concat();
    let built = build(&motis, super::Boarders::default(), &agreeing, &end("O"), &end("D"), false).await;
    if built.timetable.trips.len() != 1 {
        wrong.push(format!("without credentials, agreeing: {:?}", labels(&built.timetable.trips)));
    }
    // With credentials but no board data, `merge` matches as it always did:
    // by the same times at two stations, not by EFA's category number. The
    // copies disagree 10 minutes at the hub, so they stay two whole trips.
    let disagreeing = [efa_ice_273().await, vec![transitous(("08:40", "08:42"), "09:10")]].concat();
    let (stations, rough) = rough(&disagreeing, false);
    let trips = merge(&stations.list, &Boards::new(), rough.trips, Vec::new(), false);
    let kept = |name: &str, arrives: bool, departs: bool| {
        let at = stations.list.iter().position(|s| s.name == name).unwrap();
        trips
            .iter()
            .flat_map(|t| &t.calls)
            .any(|c| c.station.0 == at && (!arrives || c.arrival.is_some()) && (!departs || c.departure.is_some()))
    };
    if !(kept("H", true, true) && kept("D", true, false)) {
        let calls: Vec<Vec<(usize, bool, bool)>> = trips
            .iter()
            .map(|t| t.calls.iter().map(|c| (c.station.0, c.arrival.is_some(), c.departure.is_some())).collect())
            .collect();
        wrong.push(format!("with credentials, disagreeing at the hub: {calls:?}"));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

// Origin: review — hunter on #165: without DB or Trafikverket, DELFI's copy
// of a train ending before the Danish board (Flensburg → Padborg) stayed a
// second train beside Rejseplanen's copy that went into Kolding's board
// train. Times recorded (IC 5762 on Rejseplanen, Kolding, 6 Dec 2026:
// Flensburg 18:05, Padborg St. 18:15/18:21, Kolding St. 19:16/19:18; here
// in UTC, the stops between left out); DELFI's copy ending at Padborg is
// invented, as hunter's scratch test had it.
#[test]
fn without_db_a_copy_ending_before_the_board_joins_the_board_train() {
    let stations = vec![station("Flensburg", None), station("Padborg St.", None), station("Kolding St.", None)];
    let board = boards(run("rp", "IC 5762", Some(LongDistance), &[(2, "18:16", "18:18")]));
    let delfi = motis_trip("IC 5762", Some(LongDistance), &[(0, "", "17:05"), (1, "17:15", "")]);
    let rejseplanen =
        motis_trip("IC 5762", Some(LongDistance), &[(0, "", "17:05"), (1, "17:15", "17:21"), (2, "18:16", "18:18")]);
    let raw = raw(vec![("20261206_17:05_de-DELFI_1", delfi), ("20261206_17:05_dk-rejseplanen_1", rejseplanen)]);
    let trips = merge(&stations, &board, raw, Vec::new(), true);
    let mut calls: Vec<Vec<usize>> = trips.iter().map(|t| t.calls.iter().map(|c| c.station.0).collect()).collect();
    for c in &mut calls {
        c.sort_unstable();
    }
    assert_eq!(calls, [vec![0, 1, 2]], "one IC 5762");
}

// Origin: bug — without DB credentials EFA and Transitous copies of one train stayed two trips, 699f662 (PR #24, Flourish finding 6006); data invented
#[tokio::test]
async fn without_db_or_trafikverket_a_copy_merges_into_the_first_train_of_its_number_that_takes_it() {
    // EFA's ride ends at H, 10 minutes off Transitous' copies there, so it
    // can't take them; the copies from two of Transitous' feeds are one train.
    let motis = unused_motis();
    let through = [("O", "", "08:00"), ("H", "08:40", "08:42"), ("D", "09:10", "")];
    let itineraries = [
        ("efa:vrn:x:H:j26:515:20261024", "RE 60", &[("O", "", "08:00"), ("H", "08:30", "")][..]),
        ("20261024_08:00_de-DELFI_1", "RE60", &through[..]),
        ("20261024_08:00_de-VRN_60-1", "RE60", &through[..]),
    ]
    .map(|(id, name, stops)| Itinerary { legs: vec![service(id, Mode::RegionalRail, name, Some("4711"), stops)] });
    let built = build(&motis, super::Boarders::default(), &itineraries, &end("O"), &end("D"), false).await;
    assert_eq!(labels(&built.timetable.trips).len(), 2, "{:?}", labels(&built.timetable.trips));
    // Rejseplanen, asked without a key, gives no board away from Denmark:
    // still without board data. Nor does a Danish station's board change the
    // rules for the trains it doesn't list (hunter on #165, round 2). Invented:
    // an IC from D to Kolding St. and Rejseplanen's empty board there, so one
    // board is fetched; the RE's copies still match as above.
    let empty = crate::testkit::serve(axum::Router::new().fallback(|| async {
        r#"{"err":"OK","svcResL":[{"meth":"StationBoard","err":"OK","res":{"common":{},"jnyL":[]}}]}"#
    }))
    .await;
    for (base, onward) in [("http://127.0.0.1:9", false), (empty.as_str(), true)] {
        let rp = crate::rejseplanen::Rejseplanen::new(base, "t").unwrap();
        let boarders = super::Boarders::default().then(Some(&rp));
        let mut itineraries = itineraries.to_vec();
        if onward {
            let mut ic = ride(
                "20261024_09:20_dk-rejseplanen_1",
                vec![stop("D", "", "09:20"), place("Kolding St.", Some("dk-rejseplanen_000008600083"), "10:40", "")],
            );
            ic.mode = Mode::LongDistance;
            ic.display_name = Some("IC 1".to_owned());
            ic.trip_short_name = Some("1".to_owned());
            itineraries.push(Itinerary { legs: vec![ic] });
        }
        let built = build(&motis, boarders, &itineraries, &end("O"), &end("D"), false).await;
        let trips = labels(&built.timetable.trips);
        assert_eq!(trips.iter().filter(|l| l.starts_with("RE")).count(), 2, "with Rejseplanen: {trips:?}");
    }
}

// Origin: review — hunter on #180: Rejseplanen was asked about every Danish stop the planners' legs pass, three requests each when it is down, each with a warning; base asked about the corridor's stations only. Data: Rejseplanen's lookup of "Kolding st" recorded 6 Dec 2026 (testdata/rejseplanen/locmatch_kolding_st.json), Kolding st's position as a search had it (Odense St. → Kolding St., 6 Dec 2026). Invented: an IC 1 from D through Tinglev St. to Kolding st, both under DELFI ids carrying DB's numbers (as DELFI names Kolding st), and Rejseplanen's empty boards. Invented for cargo-mutants on #180, each a case no recorded search reaches: Kolding st under an id carrying no number, Danish by DB's EVA number alone (DB's lookup answering 8601318, DB's number for it), which Rejseplanen learns only once DB has answered, and which the station keeps; and Kolding st placed at Flensburg, where Rejseplanen's Kolding St. is too far away to be it.
#[tokio::test]
async fn rejseplanen_looks_up_the_corridors_danish_stations_not_every_stop_passed() {
    use std::sync::{Arc, Mutex};
    let found = include_str!("../testdata/rejseplanen/locmatch_kolding_st.json");
    let looked_up = Arc::new(Mutex::new(Vec::new()));
    // A gate of its own for each case: answers are cached by gate and request.
    let gate = || {
        let log = looked_up.clone();
        crate::testkit::serve(axum::Router::new().fallback(move |body: String| {
            let log = log.clone();
            async move {
                let body: serde_json::Value = serde_json::from_str(&body).unwrap();
                let (meth, req) = (&body["svcReqL"][0]["meth"], &body["svcReqL"][0]["req"]);
                if meth == "LocMatch" {
                    log.lock().unwrap().push(req["input"]["loc"]["name"].as_str().unwrap().to_owned());
                    found.to_owned()
                } else {
                    r#"{"err":"OK","svcResL":[{"meth":"StationBoard","err":"OK","res":{"common":{},"jnyL":[]}}]}"#
                        .to_owned()
                }
            }
        }))
    };
    let db_base = fake_db(&[("Kolding st", Some("8601318"))], Vec::new()).await;
    let db = crate::db::Db::new(
        &db_base,
        crate::db::Credentials { client_id: "id".to_owned(), api_key: "key".to_owned() },
        "t",
    )
    .unwrap();
    let (kolding_at, flensburg_at) = ((55.49084, 9.48153), (54.774, 9.437));
    // Kolding st's id and position, whether DB is asked too; Rejseplanen's
    // number for it and the warnings.
    let cases: [(_, _, _, _, &[&str]); 3] = [
        ("de-DELFI_000008601318", kolding_at, false, Some("8600083"), &[]),
        ("xx-Feed_kolding", kolding_at, true, Some("8600083"), &[]),
        ("de-DELFI_000008601318", flensburg_at, false, None, &["Rejseplanen has no rail station Kolding st there"]),
    ];
    for (id, (lat, lon), with_db, rejseplanens, said) in cases {
        looked_up.lock().unwrap().clear();
        let rp = crate::rejseplanen::Rejseplanen::new(&gate().await, "t").unwrap();
        let kolding = Place { lat: Some(lat), lon: Some(lon), ..place("Kolding st", Some(id), "10:40", "") };
        let mut ic = ride(
            "20261024_09:20_de-DELFI_1",
            vec![
                stop("D", "", "09:20"),
                place("Tinglev St.", Some("de-DELFI_000008600097"), "10:00", "10:01"),
                kolding,
            ],
        );
        ic.mode = Mode::LongDistance;
        ic.display_name = Some("IC 1".to_owned());
        let boarders = super::Boarders::default().then(Some(&rp)).then(with_db.then_some(&db));
        let itineraries = [Itinerary { legs: vec![ic] }];
        let built = build(&unused_motis(), boarders, &itineraries, &end("O"), &end("D"), false).await;
        assert_eq!(*looked_up.lock().unwrap(), ["Kolding st"], "{id}: {:?}", built.warnings);
        assert_eq!(built.warnings, said, "{id}");
        let kolding = built.timetable.stations.iter().find(|s| s.name == "Kolding st").unwrap();
        assert_eq!(kolding.id(crate::rejseplanen::SOURCE), rejseplanens, "{id}");
        assert_eq!(kolding.id(crate::db::SOURCE), with_db.then_some("8601318"), "{id}");
    }
}

// Origin: review — cargo-mutants on #180: the queried ends are identified by their ids and positions, as the planners' stops are. Recorded: Rejseplanen's number for Kolding St., 8600083, in Transitous's id from its Rejseplanen feed; Falkenberg station's id from Entur (no-Entur_NSR:Quay:109089), which names no country, as db.rs describes. Invented, as no recorded search has these ends: DB's lookups answering its Kolding St. (8601318) and, for "Falkenberg station", its only Falkenberg, Falkenberg(Elster) (8010103); Rejseplanen finding nothing by name. The point: Kolding St. is Rejseplanen's by its id and DB's by its lookup, both kept; Swedish Falkenberg, outside Germany by its position, isn't DB's German namesake.
#[tokio::test]
async fn the_ends_are_identified_by_their_ids_and_positions() {
    let rejseplanen = crate::testkit::serve(axum::Router::new().fallback(|body: String| async move {
        if body.contains("LocMatch") {
            r#"{"err":"OK","svcResL":[{"meth":"LocMatch","err":"OK","res":{"match":{"locL":[]}}}]}"#
        } else {
            r#"{"err":"OK","svcResL":[{"meth":"StationBoard","err":"OK","res":{"common":{},"jnyL":[]}}]}"#
        }
    }))
    .await;
    let rp = crate::rejseplanen::Rejseplanen::new(&rejseplanen, "t").unwrap();
    // DB's lookups by name: Kolding St.'s, and Falkenberg(Elster) for any
    // Falkenberg; boards empty.
    let db_base = crate::testkit::serve(axum::Router::new().fallback(|uri: axum::http::Uri| async move {
        let station = |name: &str, eva: &str| {
            format!(r#"<stations><station p="" meta="" name="{name}" eva="{eva}" ds100="X" db="true"/></stations>"#)
        };
        let path = uri.path().replace("%20", " ");
        match path.strip_prefix("/timetables/v1/station/") {
            Some("Kolding St.") => (axum::http::StatusCode::OK, station("Kolding St.", "8601318")),
            Some(name) if name.starts_with("Falkenberg") => {
                (axum::http::StatusCode::OK, station("Falkenberg(Elster)", "8010103"))
            }
            Some(_) => (axum::http::StatusCode::NOT_FOUND, String::new()),
            None if path.contains("departures") => {
                (axum::http::StatusCode::OK, openboards_answer("departures", &[], &[]))
            }
            None => (axum::http::StatusCode::OK, openboards_answer("arrivals", &[], &[])),
        }
    }))
    .await;
    let db = crate::db::Db::new(
        &db_base,
        crate::db::Credentials { client_id: "id".to_owned(), api_key: "key".to_owned() },
        "t",
    )
    .unwrap();
    let kolding = Stop {
        id: "dk-rejseplanen_000008600083".to_owned(),
        name: "Kolding St.".to_owned(),
        position: Some((55.49084, 9.48153)),
    };
    let falkenberg = Stop {
        id: "no-Entur_NSR:Quay:109089".to_owned(),
        name: "Falkenberg station".to_owned(),
        position: Some((56.9055, 12.5048)),
    };
    let boarders = super::Boarders::default().then(Some(&rp)).then(Some(&db));
    let built = build(&unused_motis(), boarders, &[], &kolding, &falkenberg, false).await;
    let station = |name| built.timetable.stations.iter().find(|s| s.name == name).unwrap();
    let kolding = station("Kolding St.");
    let ids = [crate::rejseplanen::SOURCE, crate::db::SOURCE].map(|source| kolding.id(source));
    assert_eq!(ids, [Some("8600083"), Some("8601318")], "{:?}", built.warnings);
    assert_eq!(station("Falkenberg station").id(crate::db::SOURCE), None);
}

// Origin: review — merge paired copies' calls by the first call at a station, so two feeds' copies of a train calling at a station twice, or a ride on it next to its whole run, stayed two trips; and a feed's answers left at the first M and boarding at the second joined there as one call (M 08:05/08:21), which, as merge's base, kept the second visit's departure at the first once the other feed's copy added the loop, so the train left M at 08:21 for L1 at 08:09 and ran 12 minutes late; data invented: the recorded loops come in one copy each (Pågatåg 1406 from Trafiklab, bus 150 from DELFI). Made up: an RE60 4711 S1, M, L1, L2, M, S2 from de-DELFI and de-VRN: whole runs, rides to the second M and from the first, a layover at the first M longer than the loop back, and rides S1 → first M and second M → S2, each copy as `merge`'s base. Point: the copies are one train, S1 M L1 L2 M S2 at the whole run's times, with and without DB or Trafikverket.
#[tokio::test]
async fn copies_of_a_train_calling_twice_at_a_station_are_one_train() {
    // The RE passes M, runs the loop L1, L2 and passes M again.
    let motis = unused_motis();
    let whole = [
        ("S1", "", "07:50"),
        ("M", "08:05", "08:06"),
        ("L1", "08:09", "08:10"),
        ("L2", "08:15", "08:16"),
        ("M", "08:20", "08:21"),
        ("S2", "08:30", ""),
    ];
    let to_m = [("L1", "", "08:10"), ("L2", "08:15", "08:16"), ("M", "08:20", "")];
    let from_m = [("M", "", "08:06"), ("L1", "08:09", "08:10"), ("L2", "08:15", "")];
    // A layover at the first M longer than the loop back to it.
    let layover = [
        ("S1", "", "07:50"),
        ("M", "08:00", "08:10"),
        ("L1", "08:12", "08:13"),
        ("L2", "08:15", "08:16"),
        ("M", "08:18", "08:19"),
        ("S2", "08:30", ""),
    ];
    let from_m_after_layover = [("M", "", "08:10"), ("L1", "08:12", "08:13"), ("L2", "08:15", "")];
    // A ride to the first M, and another from the second: two answers.
    let to_first_m = [("S1", "", "07:50"), ("M", "08:05", "")];
    let from_second_m = [("M", "", "08:21"), ("S2", "08:30", "")];
    let split: [&[_]; 2] = [&to_first_m, &from_second_m];
    let mut apart = Vec::new();
    // (what, each copy's legs, the train's times)
    let cases: [(_, &[&[_]], &[&[_]], &[_]); 8] = [
        ("two feeds' whole runs", &[&whole], &[&whole], &whole),
        ("the whole run, then a ride to the second M", &[&whole], &[&to_m], &whole),
        ("a ride to the second M, then the whole run", &[&to_m], &[&whole], &whole),
        ("a ride from the first M, then the whole run", &[&from_m], &[&whole], &whole),
        (
            "a ride from the first M after a layover, then the whole run",
            &[&from_m_after_layover],
            &[&layover],
            &layover,
        ),
        (
            "the whole run, then a ride from the first M after a layover",
            &[&layover],
            &[&from_m_after_layover],
            &layover,
        ),
        ("rides to the first M and from the second, then the whole run", &split, &[&whole], &whole),
        ("the whole run, then rides to the first M and from the second", &[&whole], &split, &whole),
    ];
    // The first copy is `merge`'s base: its id sorts first.
    for (what, first, second, want) in cases {
        let copy = |id, legs: &[&[_]]| {
            legs.iter()
                .map(|stops| Itinerary { legs: vec![service(id, Mode::RegionalRail, "RE60", Some("4711"), stops)] })
                .collect::<Vec<_>>()
        };
        let itineraries = [copy("20261024_07:50_de-DELFI_1", first), copy("20261024_07:50_de-VRN_1", second)].concat();
        let built = build(&motis, super::Boarders::default(), &itineraries, &end("L1"), &end("M"), false).await;
        let (stations, rough) = rough(&itineraries, false);
        let merged = merge(&stations.list, &Boards::new(), rough.trips, Vec::new(), false);
        let want: Vec<String> = want
            .iter()
            .map(|(s, a, d)| {
                format!("{s} {}/{}", if a.is_empty() { "-" } else { a }, if d.is_empty() { "-" } else { d })
            })
            .collect();
        for (how, trips, names) in [
            ("without DB or Trafikverket", built.timetable.trips, built.timetable.stations),
            ("with them", finish(merged), stations.list),
        ] {
            // Planned times, and "late" where a delay was made up.
            let hm = |t: Option<Time>| t.map_or_else(|| "-".to_owned(), |t| t.planned.strftime("%H:%M").to_string());
            let late = |c: &Call| [c.arrival, c.departure].into_iter().flatten().any(|t| t.actual != t.planned);
            let calls: Vec<Vec<String>> = trips
                .iter()
                .map(|t| {
                    let call = |c: &Call| {
                        let late = if late(c) { " late" } else { "" };
                        format!("{} {}/{}{late}", names[c.station.0].name, hm(c.arrival), hm(c.departure))
                    };
                    t.calls.iter().map(call).collect()
                })
                .collect();
            if calls != std::slice::from_ref(&want) {
                apart.push(format!("{what}, {how}: {calls:?}"));
            }
        }
    }
    assert!(apart.is_empty(), "{apart:#?}");
}

// Origin: mutant — kills split_visits' `v.station == c.station` → `!=` (cargo-mutants on this PR's diff); data invented: no recorded pair of copies has a stop longer than the hops either side of it. Made up: an RE60 4711 A, B, M, C, D from de-DELFI and de-VRN, standing 30 minutes at M, arriving 5 minutes after B's arrival and leaving 5 before C's departure. Point: a long stop is one visit; only the copy's calls at its station tell visits apart.
#[test]
fn copies_of_a_train_with_a_stop_longer_than_the_hops_beside_it_keep_it_one_call() {
    let stops = [
        ("A", "", "07:40"),
        ("B", "07:55", "07:56"),
        ("M", "08:00", "08:30"),
        ("C", "08:34", "08:35"),
        ("D", "08:50", ""),
    ];
    let itineraries = ["20261024_07:40_de-DELFI_1", "20261024_07:40_de-VRN_1"]
        .map(|id| Itinerary { legs: vec![service(id, Mode::RegionalRail, "RE60", Some("4711"), &stops)] });
    let (stations, rough) = rough(&itineraries, false);
    let trips = finish(merge(&stations.list, &Boards::new(), rough.trips, Vec::new(), false));
    let calls: Vec<Vec<_>> = trips
        .iter()
        .map(|t| t.calls.iter().map(|c| (stations.list[c.station.0].name.as_str(), c.arrival, c.departure)).collect())
        .collect();
    let want: Vec<_> = stops.iter().map(|&(s, a, d)| (s, time(a), time(d))).collect();
    assert_eq!(calls, [want]);
}

// Origin: mutant — kills split_visits' new call keeping the joined call's `access` or its `alight` (cargo-mutants deleting either field, on this PR's diff); data invented: the recorded loops come in one copy each (Pågatåg 1406 from Trafiklab, bus 150 from DELFI). Made up: the RE60 4711 loop S1, M, L1, L2, M, S2 of `copies_of_a_train_calling_twice_at_a_station_are_one_train`; de-DELFI's answers left at the first M (drop-off normal, as planner answers give it) and boarding at the second, de-VRN's whole run letting no one off at the second M. Point: the second visit split from the joined call takes the copy's drop-off rule there, not the first visit's.
#[test]
fn a_call_split_into_two_visits_takes_the_copy_s_rule_at_the_second() {
    use crate::plan::Rule;
    let mut to_first_m = service(
        "20261024_07:50_de-DELFI_1",
        Mode::RegionalRail,
        "RE60",
        Some("4711"),
        &[("S1", "", "07:50"), ("M", "08:05", "")],
    );
    to_first_m.to.dropoff_type = Some(Rule::Normal);
    let mut from_second_m = service(
        "20261024_07:50_de-DELFI_1",
        Mode::RegionalRail,
        "RE60",
        Some("4711"),
        &[("M", "", "08:21"), ("S2", "08:30", "")],
    );
    from_second_m.from.pickup_type = Some(Rule::Normal);
    let mut whole = service(
        "20261024_07:50_de-VRN_1",
        Mode::RegionalRail,
        "RE60",
        Some("4711"),
        &[
            ("S1", "", "07:50"),
            ("M", "08:05", "08:06"),
            ("L1", "08:09", "08:10"),
            ("L2", "08:15", "08:16"),
            ("M", "08:20", "08:21"),
            ("S2", "08:30", ""),
        ],
    );
    whole.intermediate_stops[3].dropoff_type = Some(Rule::NotAllowed);
    let itineraries = [to_first_m, from_second_m, whole].map(|leg| Itinerary { legs: vec![leg] });
    let (stations, rough) = rough(&itineraries, false);
    let trips = finish(merge(&stations.list, &Boards::new(), rough.trips, Vec::new(), false));
    let hm = |t: Option<Time>| t.map_or_else(|| "-".to_owned(), |t| t.planned.strftime("%H:%M").to_string());
    let calls: Vec<Vec<String>> = trips
        .iter()
        .map(|t| {
            let call = |c: &Call| {
                let shut = if c.access.may_alight() { "" } else { " no drop-off" };
                format!("{} {}/{}{shut}", stations.list[c.station.0].name, hm(c.arrival), hm(c.departure))
            };
            t.calls.iter().map(call).collect()
        })
        .collect();
    assert_eq!(
        calls,
        [[
            "S1 -/07:50",
            "M 08:05/08:06",
            "L1 08:09/08:10",
            "L2 08:15/08:16",
            "M 08:20/08:21 no drop-off",
            "S2 08:30/-"
        ]]
    );
}

/// A service under `id`: `mode`, named `name`, with train number `number`,
/// calling at (station, arrival, departure).
fn service(id: &str, mode: Mode, name: &str, number: Option<&str>, stops: &[(&str, &str, &str)]) -> Leg {
    let mut leg = ride(id, stops.iter().map(|&(s, a, d)| stop(s, a, d)).collect());
    leg.mode = mode;
    leg.display_name = Some(name.to_owned());
    leg.trip_short_name = number.map(str::to_owned);
    leg
}

/// A service's mode, name, train number and (station, arrival, departure) calls.
type Service = (Mode, &'static str, Option<&'static str>, Vec<(&'static str, &'static str, &'static str)>);
/// A service under its trip id.
type Ridden = (&'static str, Service);

/// Different services sharing times at stations: (what, one service, another).
fn services_sharing_times() -> [(&'static str, Service, Service); 19] {
    let line = |mode, name, stops: &[(&'static str, &'static str, &'static str)]| -> Service {
        (mode, name, None, stops.to_vec())
    };
    let ice = |name, number, last: [(&'static str, &'static str, &'static str); 3]| -> Service {
        let first = [("Berlin Hbf", "", "08:00"), ("Hannover Hbf", "09:30", "09:32")];
        (Mode::HighspeedRail, name, Some(number), first.into_iter().chain(last).collect())
    };
    let essen = [("Hamm", "11:00", "11:05"), ("Dortmund", "11:20", "11:22"), ("Essen", "11:45", "")];
    let wuppertal = [("Hamm", "11:00", "11:08"), ("Hagen", "11:30", "11:32"), ("Wuppertal", "11:50", "")];
    // The trunk O–P–Q: two lines out to R and S, and back in from them.
    let to_r = [("O", "", "10:00"), ("P", "10:01", "10:01"), ("Q", "10:02", "10:02"), ("R", "10:04", "")];
    let to_s = [("O", "", "10:02"), ("P", "10:03", "10:03"), ("Q", "10:04", "10:04"), ("S", "10:06", "")];
    let from_r = [("R", "", "09:58"), ("O", "10:00", "10:00"), ("P", "10:01", "10:01"), ("Q", "10:02", "")];
    let from_s = [("S", "", "10:00"), ("O", "10:02", "10:02"), ("P", "10:03", "10:03"), ("Q", "10:04", "")];
    let short = [("O", "", "10:00"), ("P", "10:01", "10:01"), ("Q", "10:02", "")];
    let early = [("O", "", "10:00"), ("P", "10:01", "10:01"), ("Q", "10:02", "10:02"), ("S", "10:04", "")];
    // Rough trips are rides, not whole runs: only from boarding to alighting.
    let tram_4_ride = [("O", "", "10:02"), ("P", "10:03", "")];
    let north_ride = [("A", "", "10:00"), ("B", "10:02", "")];
    // A line's runs both ways between X and Y, passing each other.
    let north = [("X", "", "09:58"), ("A", "10:00", "10:00"), ("B", "10:02", "10:02"), ("Y", "10:04", "")];
    let south = [("Y", "", "09:58"), ("B", "10:00", "10:00"), ("A", "10:02", "10:02"), ("X", "10:04", "")];
    // Minute-resolution times can put both passing stops in the same minute.
    let north_tie = [("X", "", "09:58"), ("A", "10:01", "10:01"), ("B", "10:01", "10:01"), ("Y", "10:04", "")];
    let south_tie = [("Y", "", "09:58"), ("B", "10:01", "10:01"), ("A", "10:01", "10:01"), ("X", "10:04", "")];
    let tie_ride = [("A", "", "10:01"), ("B", "10:01", "")];
    // Lines a minute apart on the trunk, ridden or run.
    let to_s_next = [("O", "", "10:01"), ("P", "10:02", "10:02"), ("Q", "10:03", "10:03"), ("S", "10:05", "")];
    let next_ride = [("O", "", "10:01"), ("P", "10:02", "")];
    [
        ("a split ICE's halves", ice("ICE 548", "548", essen), ice("ICE 558", "558", wuppertal)),
        ("tram lines on a common trunk", line(Mode::Tram, "Tram 1", &to_r), line(Mode::Tram, "Tram 4", &to_s)),
        ("tram lines joining a common trunk", line(Mode::Tram, "Tram 1", &from_r), line(Mode::Tram, "Tram 4", &from_s)),
        (
            "an S-Bahn's runs in opposite directions",
            line(Mode::Suburban, "S1", &north),
            line(Mode::Suburban, "S1", &south),
        ),
        ("a bus's runs in opposite directions", line(Mode::Bus, "Bus 12", &north), line(Mode::Bus, "Bus 12", &south)),
        ("a ride where a line's runs pass", line(Mode::Bus, "Bus 12", &south), line(Mode::Bus, "Bus 12", &north_ride)),
        (
            "a ride where a line's runs pass, first",
            line(Mode::Bus, "Bus 12", &north_ride),
            line(Mode::Bus, "Bus 12", &south),
        ),
        ("a ride on another line's trunk", line(Mode::Tram, "Tram 1", &to_r), line(Mode::Tram, "Tram 4", &tram_4_ride)),
        ("runs passing in one minute", line(Mode::Bus, "Bus 12", &north_tie), line(Mode::Bus, "Bus 12", &south)),
        (
            "S-Bahn runs passing in one minute",
            line(Mode::Suburban, "S1", &south),
            line(Mode::Suburban, "S1", &north_tie),
        ),
        (
            "runs both passing in one minute",
            line(Mode::Bus, "Bus 12", &north_tie),
            line(Mode::Bus, "Bus 12", &south_tie),
        ),
        ("a ride passing in one minute", line(Mode::Bus, "Bus 12", &tie_ride), line(Mode::Bus, "Bus 12", &south)),
        (
            "a short-turning tram ahead of another",
            line(Mode::Tram, "Tram 4", &short),
            line(Mode::Tram, "Tram 4", &to_s),
        ),
        ("a short-turning tram behind another", line(Mode::Tram, "Tram 4", &to_s), line(Mode::Tram, "Tram 4", &short)),
        ("a line's runs 2 minutes apart", line(Mode::Subway, "U4", &early), line(Mode::Subway, "U4", &to_s)),
        // Origin: guard — a tram numbered by its line must not take a train copy of another run; no feed sends a tram-train as a tram (Transitous/EFA/DB checked 2 and 5 Dec 2026), 1dd916f; data invented.
        (
            "a tram-train's runs 2 minutes apart, a tram in one feed",
            line(Mode::Tram, "S5", &early),
            line(Mode::Suburban, "S5", &to_s),
        ),
        (
            "a ride on the trunk a minute ahead of another line",
            line(Mode::Tram, "Tram 1", &short),
            line(Mode::Tram, "Tram 4", &to_s_next),
        ),
        (
            "a ride a minute behind another line on the trunk",
            line(Mode::Tram, "Tram 1", &to_r),
            line(Mode::Tram, "Tram 4", &next_ride),
        ),
        (
            "a ride a minute behind another line on the trunk, first",
            line(Mode::Tram, "Tram 4", &next_ride),
            line(Mode::Tram, "Tram 1", &to_r),
        ),
    ]
}

/// One feed, EFA and Transitous, two of Transitous's feeds.
const SERVICE_IDS: [(&str, &str); 3] = [
    ("20261024_10:00_de-DELFI_1", "20261024_10:02_de-DELFI_2"),
    ("efa:x:1:20261024", "20261024_10:02_de-DELFI_2"),
    ("20261024_10:00_de-VRN_1", "20261024_10:02_de-DELFI_2"),
];

// Origin: bug — without DB credentials EFA and Transitous copies of one train stayed two trips, 699f662 (PR #24, Flourish finding 6006); data invented
#[tokio::test]
async fn without_db_or_trafikverket_services_sharing_times_at_stations_stay_apart() {
    let motis = unused_motis();
    let mut merged = Vec::new();
    // Feeds number U-Bahn, tram and bus runs by their line ("40004" for every
    // U4), or not at all.
    for numbered in [false, true] {
        for (what, a, b) in &services_sharing_times() {
            let number = |s: &Service| if numbered { s.2.or(Some("40004")) } else { s.2 };
            for (id_a, id_b) in SERVICE_IDS {
                let itineraries = [
                    Itinerary { legs: vec![service(id_a, a.0, a.1, number(a), &a.3)] },
                    Itinerary { legs: vec![service(id_b, b.0, b.1, number(b), &b.3)] },
                ];
                let (from, to) = (end(a.3[0].0), end(a.3[a.3.len() - 1].0));
                let built = build(&motis, super::Boarders::default(), &itineraries, &from, &to, false).await;
                if built.timetable.trips.len() != 2 {
                    merged.push(format!("{what} ({id_a}, numbered: {numbered}): {:?}", labels(&built.timetable.trips)));
                }
            }
        }
    }
    assert!(merged.is_empty(), "{merged:#?}");
}

/// Mannheim's tram stops Universität and Schloss are one station for us, as
/// are Paradeplatz and Marktplatz (each pair under 300 m apart, the two pairs
/// further). A ride Schloss → Paradeplatz shares only those two stations with
/// a run passing all four stops, and there neither keeps the other's
/// minutes: nothing says they are one run.
#[tokio::test]
async fn without_db_or_trafikverket_runs_sharing_only_stations_of_several_stops_stay_apart() {
    // Origin: guard — copies sharing only stations of several stops must not merge runs minutes apart, 1dd916f; data invented.
    let positions = HashMap::from([
        ("Mannheim, Wasserturm", (49.484, 8.4757)),
        ("Mannheim, Universität", (49.482_918, 8.465_571)),
        ("Mannheim, Schloss", (49.485_092, 8.463_756)),
        ("Mannheim, Paradeplatz", (49.487_55, 8.466_029)),
        ("Mannheim, Marktplatz", (49.489_605, 8.467_987)),
    ]);
    let tram = |id: &str, stops: &[(&str, &str, &str)]| {
        let mut leg = service(id, Mode::Tram, "RNV 7", None, stops);
        for p in std::iter::once(&mut leg.from).chain(&mut leg.intermediate_stops).chain(std::iter::once(&mut leg.to)) {
            (p.lat, p.lon) =
                positions.get(p.name.as_str()).map(|&(lat, lon)| (Some(lat), Some(lon))).unwrap_or_default();
        }
        Itinerary { legs: vec![leg] }
    };
    let ride = [("Mannheim, Schloss", "", "10:06"), ("Mannheim, Paradeplatz", "10:08", "")];
    let passing = [
        ("Mannheim, Wasserturm", "", "10:03"),
        ("Mannheim, Universität", "10:06", "10:06"),
        ("Mannheim, Schloss", "10:07", "10:07"),
        ("Mannheim, Paradeplatz", "10:10", "10:10"),
        ("Mannheim, Marktplatz", "10:11", ""),
    ];
    let motis = unused_motis();
    let mut merged = Vec::new();
    for (ride_id, passing_id) in
        [("efa:vrn:1:20261024", "20261024_10:03_de-DELFI_2"), ("20261024_10:06_de-DELFI_1", "efa:vrn:2:20261024")]
    {
        let itineraries = [tram(ride_id, &ride), tram(passing_id, &passing)];
        let built =
            build(&motis, super::Boarders::default(), &itineraries, &end("Origin"), &end("Destination"), false).await;
        if built.timetable.trips.len() != 2 {
            merged.push(format!("ride {ride_id}: {:?}", labels(&built.timetable.trips)));
        }
    }
    assert!(merged.is_empty(), "{merged:#?}");
}

// Origin: bug — with credentials, the shared-times twin rule fused different services (tram lines on a trunk, a split ICE), 48a3a05 (PR #54, Flourish finding 6450); data invented
#[test]
fn with_db_or_trafikverket_services_sharing_times_at_stations_stay_apart() {
    // DB or Trafikverket asked, but no board train: the planners' trips alone.
    let mut merged = Vec::new();
    for numbered in [false, true] {
        for (what, a, b) in &services_sharing_times() {
            let number = |s: &Service| if numbered { s.2.or(Some("40004")) } else { s.2 };
            for (id_a, id_b) in SERVICE_IDS {
                let itineraries = [
                    Itinerary { legs: vec![service(id_a, a.0, a.1, number(a), &a.3)] },
                    Itinerary { legs: vec![service(id_b, b.0, b.1, number(b), &b.3)] },
                ];
                let (stations, rough) = rough(&itineraries, false);
                let trips = merge(&stations.list, &Boards::new(), rough.trips, Vec::new(), false);
                if trips.len() != 2 {
                    merged.push(format!("{what} ({id_a}, numbered: {numbered}): {:?}", labels(&trips)));
                }
            }
        }
    }
    assert!(merged.is_empty(), "{merged:#?}");
}

// Origin: bug — with credentials, the shared-times twin rule fused different services (tram lines on a trunk, a split ICE), 48a3a05 (PR #54, Flourish finding 6450); data invented
#[test]
fn with_db_or_trafikverket_rail_rides_on_another_lines_run_stay_apart() {
    // No board train: planners' rides on the common part of two trains.
    let line = |mode, name, number, stops: &[(&'static str, &'static str, &'static str)]| -> Service {
        (mode, name, number, stops.to_vec())
    };
    let to_hannover = [("Berlin Hbf", "", "08:00"), ("Hannover Hbf", "09:30", "")];
    let to_wuppertal = [
        ("Berlin Hbf", "", "08:00"),
        ("Hannover Hbf", "09:30", "09:32"),
        ("Hamm", "11:00", "11:08"),
        ("Hagen", "11:30", "11:32"),
        ("Wuppertal", "11:50", ""),
    ];
    let ride = [("O", "", "10:00"), ("P", "10:01", "")];
    let to_s = [("O", "", "10:02"), ("P", "10:03", "10:03"), ("Q", "10:04", "10:04"), ("S", "10:06", "")];
    let to_s_next = [("O", "", "10:01"), ("P", "10:02", "10:02"), ("Q", "10:03", "10:03"), ("S", "10:05", "")];
    let to_r = [("O", "", "10:00"), ("P", "10:01", "10:01"), ("Q", "10:02", "10:02"), ("R", "10:04", "")];
    let (ice, s, re) = (Mode::HighspeedRail, Mode::Suburban, Mode::RegionalRail);
    // (what, one service, another)
    let cases: [(&str, Service, Service); 9] = [
        (
            "a split ICE's half ridden to before the split",
            line(ice, "ICE 548", Some("548"), &to_hannover),
            line(ice, "ICE 558", Some("558"), &to_wuppertal),
        ),
        ("an S-Bahn ride on another line's trunk", line(s, "S1", None, &ride), line(s, "S2", None, &to_s)),
        ("an S-Bahn ride a minute ahead of another line", line(s, "S1", None, &ride), line(s, "S2", None, &to_s_next)),
        ("another line's run, then an S-Bahn ride", line(s, "S2", None, &to_s_next), line(s, "S1", None, &ride)),
        ("a regional ride on another line's trunk", line(re, "RE1", None, &ride), line(re, "RB2", None, &to_s)),
        // Trains numbered both ways, a minute apart: not coupled, another train.
        (
            "a numbered S-Bahn ride a minute ahead of another",
            line(s, "S1", Some("31000"), &ride),
            line(s, "S2", Some("32000"), &to_s_next),
        ),
        (
            "another numbered line's run, then an S-Bahn ride",
            line(s, "S2", Some("32000"), &to_s_next),
            line(s, "S1", Some("31000"), &ride),
        ),
        // A tram has no class: its very times don't make it the S-Bahn's copy.
        ("an S-Bahn ride at a tram's times", line(s, "S1", None, &ride), line(Mode::Tram, "Tram 1", None, &to_r)),
        (
            "a tram's run, then an S-Bahn ride at its times",
            line(Mode::Tram, "Tram 1", None, &to_r),
            line(s, "S1", None, &ride),
        ),
    ];
    let mut merged = Vec::new();
    for (what, a, b) in cases {
        for (id_a, id_b) in SERVICE_IDS {
            let itineraries = [
                Itinerary { legs: vec![service(id_a, a.0, a.1, a.2, &a.3)] },
                Itinerary { legs: vec![service(id_b, b.0, b.1, b.2, &b.3)] },
            ];
            let (stations, rough) = rough(&itineraries, false);
            let trips = merge(&stations.list, &Boards::new(), rough.trips, Vec::new(), false);
            if trips.len() != 2 {
                merged.push(format!("{what} ({id_a}): {:?}", labels(&trips)));
            }
        }
    }
    assert!(merged.is_empty(), "{merged:#?}");
}

// Origin: recorded — Göteborg C → Malmö C, 21 Dec 2026 (Transitous's plan,
// recorded 6 Dec 2026), and DB's answers to every station lookup a search of
// it makes (recorded 7 Dec 2026): of the Swedish stops Rejseplanen's and
// Trafiklab's feeds give the time zone Europe/Berlin, only Falkenberg
// (Rejseplanen's) matches a station of DB's, Falkenberg(Elster), 8010103. DB
// numbers its Swedish stations 74xxxxx, which aren't rail EVA numbers here.
#[tokio::test]
async fn no_swedish_stop_of_a_search_gets_a_german_station() {
    let plan: serde_json::Value =
        serde_json::from_str(include_str!("../testdata/motis/plan_goteborg_malmo_20261221.json")).unwrap();
    let itineraries: Vec<Itinerary> = serde_json::from_value(plan["itineraries"].clone()).unwrap();
    let end = |p: &serde_json::Value| Stop {
        id: p["stopId"].as_str().unwrap().to_owned(),
        name: p["name"].as_str().unwrap().to_owned(),
        position: None,
    };
    let (from, to) = (end(&plan["from"]), end(&plan["to"]));
    let answers: HashMap<String, String> =
        serde_json::from_str(include_str!("../testdata/db/stations_goteborg_malmo_20261221.json")).unwrap();
    let base =
        crate::testkit::serve(axum::Router::new().fallback(move |uri: axum::http::Uri| {
            let answer = answers.get(uri.path()).cloned();
            async move {
                answer.map_or((axum::http::StatusCode::NOT_FOUND, String::new()), |a| (axum::http::StatusCode::OK, a))
            }
        }))
        .await;
    let credentials = crate::db::Credentials { client_id: "id".to_owned(), api_key: "key".to_owned() };
    let db = crate::db::Db::new(&base, credentials, "t").unwrap();
    let places = places(&itineraries, &from, &to);
    assert!(places.iter().any(|p| (p.name, p.stop_id) == ("Falkenberg", Some("dk-rejseplanen_000007401579"))));
    let mut wrong = Vec::new();
    for place in places {
        if let super::Identified::Found(ident) = super::BoardSource::identify(&db, place).await {
            wrong.push(format!("{} ({:?}): {ident:?}", place.name, place.stop_id));
        }
    }
    assert_eq!(wrong, Vec::<String>::new());
}

// Origin: recorded — Bad Dürkheim → Mannheim Hbf, Transitous plan, 3 Dec 2026 (testdata/motis/plan_bad_duerkheim_mannheim.json); review of PR #174 (hunter): Transitous' legs say where their trip starts (`tripFrom`)
#[test]
fn a_transitous_leg_boarded_where_its_trip_starts_starts_there() {
    let plan: serde_json::Value =
        serde_json::from_str(include_str!("../testdata/motis/plan_bad_duerkheim_mannheim.json")).expect("parses");
    let itineraries: Vec<Itinerary> = serde_json::from_value(plan["itineraries"].clone()).expect("itineraries");
    let (_, rough) = rough(&itineraries, false);
    let first_starts = |label: &str| -> Vec<bool> {
        let mut starts: Vec<bool> = rough
            .trips
            .values()
            .map(|copy| &copy.trip)
            .filter(|t| t.label.starts_with(label))
            .filter_map(|t| t.calls.first().map(|c| c.starts == Some(true)))
            .collect();
        starts.dedup();
        starts
    };
    // RNV X and RNV 9 start at Bad Dürkheim, Bahnhof, where they are boarded; RNV 7 is boarded at
    // Mannheim, Universität, coming from Rheingönheim; RNV 4 at Ludwigshafen Hbf from Oggersheim.
    assert_eq!(
        [first_starts("RNV X"), first_starts("RNV 9"), first_starts("RNV 7"), first_starts("RNV 4")],
        [vec![true], vec![true], vec![false], vec![false]]
    );
}

// Origin: bug — merging dropped where a copy starts, since 3723270 (hunter finding 9536); data invented: copies disagreeing on whether a train starts at a stop (a feed knowing only its part of the run) aren't in a recorded search. Made up: RB 4711 from A, one copy saying it starts there, another coming from Z, or a board. Point: any copy's word that a train starts counts, unless a copy or a board has it come from elsewhere.
#[test]
fn a_train_starts_where_a_copy_says_so_unless_another_arrives_there() {
    let from_a = |starts: bool, from_board: bool| {
        let mut trip =
            motis_trip("RB 4711", Some(Regional), &[(1, "", "08:00"), (2, "08:10", "08:11"), (3, "08:20", "")]);
        trip.calls[0].starts = starts.then_some(true);
        trip.calls[0].from_board = from_board;
        trip
    };
    let passing = || {
        let stops = [(0, "07:50", "07:51"), (1, "07:59", "08:00"), (2, "08:10", "08:11"), (3, "08:20", "")];
        let mut trip = motis_trip("RB 4711", Some(Regional), &stops);
        trip.calls[1].starts = Some(false);
        trip
    };
    // (what, the copy merged into, the other, whether the train starts at A)
    let cases = [
        ("the other says so", from_a(false, false), from_a(true, false), true),
        ("the first says so", from_a(true, false), from_a(false, false), true),
        ("neither says so", from_a(false, false), from_a(false, false), false),
        ("the first passes A", passing(), from_a(true, false), false),
        ("the other passes A", from_a(true, false), passing(), false),
        ("a board doesn't say so", from_a(false, true), from_a(true, false), false),
    ];
    for (what, first, other, expected) in cases {
        let copies = raw(vec![("efa:x:1:20261024", first), ("20261024_08:00_de-DELFI_1", other)]);
        let trips = merge(&db_stations(&["Z", "A", "B", "C"]), &Boards::new(), copies, Vec::new(), true);
        assert_eq!(trips.len(), 1, "{what}: {:?}", labels(&trips));
        let starts: Vec<bool> =
            trips[0].calls.iter().filter(|c| c.station.0 == 1).map(|c| c.starts == Some(true)).collect();
        assert_eq!(starts, [expected], "{what}");
    }
}

// Origin: bug — joining a trip's legs dropped where one starts, since 3723270 (hunter finding 9536); data invented: which answer boards at which of a station's two stops, and a ring line's run boarded where it closes, can't be picked in a recorded search. Made up: a tram starting at Mannheim, Universität, boarded there or at Schloss (one station), and a ring line's run ending where it started. Point: a trip's leg boarded at its start says so for the trip, but not where another leg arrives.
#[test]
fn a_trip_starts_where_one_of_its_legs_does_unless_another_arrives_there() {
    let tram = |stops: &[(&str, f64, &str, &str)], departure: &str| {
        let places = stops.iter().map(|&(name, lat, arrival, departure)| Place {
            lat: Some(lat),
            lon: Some(8.46),
            ..stop(name, arrival, departure)
        });
        let start = stop("Mannheim, Universität", "", departure);
        let trip_from = Some(Place { lat: Some(49.483), lon: Some(8.46), ..start });
        Itinerary { legs: vec![Leg { trip_from, ..ride("t", places.collect()) }] }
    };
    let (university, castle) = ("Mannheim, Universität", "Mannheim, Schloss");
    let at_university = tram(
        &[(university, 49.483, "", "10:06"), (castle, 49.485, "10:07", "10:07"), ("B", 49.6, "10:20", "")],
        "10:06",
    );
    let at_castle = tram(&[(castle, 49.485, "", "10:07"), ("B", 49.6, "10:20", "")], "10:06");
    let closing = tram(&[("B", 49.6, "", "09:50"), (university, 49.483, "10:06", "")], "09:30");
    let again = tram(&[(university, 49.483, "", "10:06"), ("B", 49.6, "10:20", "")], "09:30");
    // (what, one leg, another, whether the trip starts there)
    let cases = [
        ("boarded at the second stop too", &at_university, &at_castle, true),
        ("boarded where another leg closes the ring", &closing, &again, false),
    ];
    for (what, a, b, expected) in cases {
        for (order, itineraries) in [("in order", [a.clone(), b.clone()]), ("reversed", [b.clone(), a.clone()])] {
            let (_, rough) = rough(&itineraries, false);
            let calls = &rough.trips["t"].trip.calls;
            let starts: Vec<bool> = calls
                .iter()
                .filter(|c| c.planned().is_some_and(|t| t >= at("10:06") && t < at("10:20")))
                .map(|c| c.starts == Some(true))
                .collect();
            assert_eq!(starts, [expected], "{what}, {order}");
        }
    }
}

/// The planned departures of the calls where the one train the legs, each
/// with its trip's `tripFrom` (stop, departure) if any, and `visits` make
/// starts, without and with DB's merge rules.
fn starts_of(legs: &[(Leg, Option<(&str, &str)>)], visits: &[(&str, Visit)]) -> [Vec<Option<Timestamp>>; 2] {
    let itineraries: Vec<Itinerary> = legs
        .iter()
        .map(|(leg, from)| Itinerary {
            legs: vec![Leg { trip_from: from.map(|(name, departure)| stop(name, "", departure)), ..leg.clone() }],
        })
        .collect();
    [true, false].map(|planners_only| {
        let (stations, rough) = rough(&itineraries, false);
        let mut list = stations.list;
        let visits = visits.iter().map(|(name, v)| {
            let known = list.iter().position(|s| s.name == *name);
            let at = known.unwrap_or_else(|| {
                list.push(station(name, Some(name)));
                list.len() - 1
            });
            (at, v.clone())
        });
        let boards = boards(visits.collect::<Vec<_>>());
        let trips = merge(&list, &boards, rough.trips, Vec::new(), planners_only);
        assert_eq!(trips.len(), 1, "{:?}", labels(&trips));
        trips[0].calls.iter().filter(|c| c.starts == Some(true)).map(|c| c.departure.map(|t| t.planned)).collect()
    })
}

// Origin: review — a copy knowing only its feed's part of a run made the train start where another copy's `tripFrom` says it passes (review of finding 9536); data invented: no recorded search has two of Transitous's copies of one train boarded where one's part begins. Made up after DELFI's IC 5762, known only Flensburg → Padborg: IC 5763 from Kolding, in DELFI from Padborg. Point: a copy knowing the train comes from elsewhere wins over one saying it starts there, whichever goes in first.
#[test]
fn a_copy_of_part_of_a_run_doesnt_make_the_train_start_where_the_part_does() {
    let copy = |id: &str| {
        let stops = [("Padborg St.", "", "18:21"), ("Flensburg", "18:30", "18:35"), ("Hamburg Hbf", "20:30", "")];
        service(id, Mode::LongDistance, "IC 5763", Some("5763"), &stops)
    };
    let (kolding, padborg) = (Some(("Kolding St.", "17:16")), Some(("Padborg St.", "18:21")));
    // (the whole run's id, the part's): the first by id goes in first.
    for (whole, part) in [
        ("20261024_17:16_dk-rejseplanen_1", "20261024_18:21_de-DELFI_1"),
        ("20261024_18:21_dk-rejseplanen_1", "20261024_17:16_de-DELFI_1"),
    ] {
        let legs = [(copy(whole), kolding), (copy(part), padborg)];
        assert_eq!(starts_of(&legs, &[]), [vec![], vec![]], "{whole}, {part}");
    }
    // EFA's copy says nothing: the other's word counts.
    let legs = [(copy("efa:x:1:20261024"), None), (copy("20261024_18:21_de-DELFI_1"), padborg)];
    assert_eq!(starts_of(&legs, &[]), [vec![Some(at("18:21"))], vec![Some(at("18:21"))]]);
}

// Origin: review — a planner's copy made a train start at a stop after one of its board's (review of finding 9536); data invented: no recorded search has it. Made up: RE 4711 on Z's and C's boards from 07:50, ridden from A at 08:00, where Transitous's copy says it starts. Point: a train running before a stop doesn't start there, unless what comes before is cancelled.
#[test]
fn a_train_a_board_has_running_before_a_stop_doesnt_start_there() {
    let copy = |id: &str| {
        let stops = [("A", "", "08:00"), ("B", "08:10", "08:11"), ("C", "08:20", "")];
        service(id, Mode::RegionalRail, "RE 4711", Some("4711"), &stops)
    };
    let legs = [(copy("efa:x:1:20261024"), None), (copy("20261024_08:00_de-DELFI_1"), Some(("A", "08:00")))];
    let mut z = visit("r", 1, "RE 4711", Some(Regional), "", "07:50");
    z.starts = true;
    z.departure.as_mut().expect("departs").planned_path = ["A", "B", "C"].map(str::to_owned).to_vec();
    let c = visit("r", 4, "RE 4711", Some(Regional), "08:20", "");
    let from_z = vec![Some(at("07:50"))];
    assert_eq!(starts_of(&legs, &[("Z", z.clone()), ("C", c.clone())]), [from_z.clone(), from_z]);
    z.departure.as_mut().expect("departs").cancelled = true;
    let from_a = vec![Some(at("08:00"))];
    assert_eq!(starts_of(&legs, &[("Z", z), ("C", c)]), [from_a.clone(), from_a]);
}

// Origin: review — a run passing its first stop again counted as starting there (review of finding 9536); data invented: no recorded leg is boarded at its run's second visit of its first stop. Made up: a town bus leaving the ZOB at 07:30, looping and leaving it again at 08:02. Point: a leg is boarded where its trip starts only at the start's time.
#[test]
fn a_bus_passing_its_first_stop_again_doesnt_start_there() {
    let copy = |id: &str| {
        let stops = [("ZOB", "", "08:02"), ("Y", "08:05", "08:05"), ("W", "08:09", "")];
        service(id, Mode::Bus, "Bus 1", None, &stops)
    };
    let (efa, transitous) = ("efa:x:1:20261024", "20261024_07:30_de-DELFI_1");
    let boarded = Some(at("08:02"));
    for (first, expected) in [("07:30", vec![]), ("08:02", vec![boarded])] {
        let legs = [(copy(efa), None), (copy(transitous), Some(("ZOB", first)))];
        assert_eq!(starts_of(&legs, &[]), [expected.clone(), expected], "starting at {first}");
    }
}

// Origin: bug — reported 31 Dec 2026: Bad Dürkheim → Göteborg C on 4 Jan 2027 missed RJ 384 across the border; recorded, but for the planner's copy (invented)
#[tokio::test]
async fn a_train_whose_start_the_sources_differ_on_runs_across_the_border() {
    // RJ 384 leaves Praha hl.n. 06:31 for DB (OpenBoards at Schleswig, 4 Jan
    // 2027 14:00 to 15:00, recorded 31 Dec 2026) and 06:28 for Rejseplanen
    // (Kolding St., 15:00 to 16:00, recorded then too, trimmed to this train).
    // As two trains, the copy went into one, and the Danish board covering its
    // hour kept Kolding St. off the other.
    #[derive(serde::Deserialize)]
    struct Recorded {
        boards: HashMap<String, String>,
        journeys: HashMap<String, String>,
    }
    let recorded: Recorded =
        serde_json::from_str(include_str!("../testdata/rejseplanen/kolding_270104_15_rj384.json")).unwrap();
    let recorded = std::sync::Arc::new(recorded);
    let nothing = r#"{"err":"OK","svcResL":[{"meth":"LocMatch","err":"OK","res":{"match":{"locL":[]}}}]}"#;
    let empty = r#"{"err":"OK","svcResL":[{"meth":"StationBoard","err":"OK","res":{"common":{},"jnyL":[]}}]}"#;
    let gate = move |body: String| {
        let recorded = recorded.clone();
        async move {
            let body: serde_json::Value = serde_json::from_str(&body).unwrap();
            let req = &body["svcReqL"][0]["req"];
            if let Some(jid) = req["jid"].as_str() {
                return recorded.journeys[jid].clone();
            }
            match (req["type"].as_str(), req["stbLoc"]["lid"].as_str()) {
                (Some(kind), Some("A=1@L=8600083@")) => recorded.boards[kind].clone(),
                (Some(_), _) => empty.to_owned(),
                _ => nothing.to_owned(),
            }
        }
    };
    let gate = crate::testkit::serve(axum::Router::new().fallback(gate)).await;
    let rp = crate::rejseplanen::Rejseplanen::new(&gate, "t").unwrap();
    let departures = include_str!("../testdata/openboards/departures_8005362_270104_14.json");
    let db_base = fake_db(&[], vec![("8005362", departures.to_owned())]).await;
    let credentials = crate::db::Credentials { client_id: "id".to_owned(), api_key: "key".to_owned() };
    let db = crate::db::Db::new(&db_base, credentials, "t").unwrap();
    let motis = crate::motis::Motis::new(&transitous_at_kolding().await, "t").unwrap();

    let mut stations = Stations::default();
    let schleswig = stations.intern(Sighting {
        name: "Schleswig",
        idents: &[db_id("8005362", Some("Schleswig"))],
        ..Sighting::default()
    });
    let kolding = stations.intern(Sighting {
        name: "Kolding St.",
        idents: &[rp_id("8600083", "Kolding St.")],
        motis_id: Some("dk-rejseplanen_000008600083"),
        ..Sighting::default()
    });
    let at = |s: &str| -> Timestamp { format!("2027-01-04T{s}:00+01:00").parse().unwrap() };
    let corridor = HashMap::from([(schleswig, (at("14:27"), at("14:27"))), (kolding, (at("15:47"), at("15:49")))]);
    let (boards, _) = super::all_boards(
        &motis,
        &super::Boarders::default().then(Some(&rp)).then(Some(&db)),
        &mut stations,
        &corridor,
        (schleswig, kolding),
        &mut Vec::new(),
        &mut Vec::new(),
    )
    .await;

    let mut copy = motis_trip("RJ 384", Some(LongDistance), &[(schleswig.0, "", ""), (kolding.0, "", "")]);
    copy.calls[0].departure = Time::new(Some(at("14:26")), None);
    copy.calls[1].arrival = Time::new(Some(at("15:47")), None);
    let trips = merge(&stations.list, &boards, raw(vec![("m", copy)]), Vec::new(), false);
    let trains: Vec<&Trip> = trips.iter().filter(|t| t.numbers.contains(&384)).collect();
    let [train] = trains.as_slice() else { panic!("one train: {trains:?}") };
    let calls: Vec<_> = train
        .calls
        .iter()
        .map(|c| (c.station, c.arrival.map(|t| t.planned), c.departure.map(|t| t.planned), c.from_board))
        .collect();
    assert_eq!(
        calls,
        [(schleswig, None, Some(at("14:27")), true), (kolding, Some(at("15:47")), Some(at("15:49")), true)]
    );
}

// Origin: feature — which runs of two sources are one (with the fix above); numbers, starts and routes as named below, the visits invented
#[test]
fn runs_of_one_number_are_one_by_day_and_route() {
    let stations = [
        station("Schleswig", Some("Schleswig")),
        Station { idents: vec![rp_id("8600083", "Kolding St.")], ..station("Kolding St.", None) },
        Station { idents: vec![rp_id("8600512", "Odense St.")], ..station("Odense St.", None) },
    ];
    let to = |trip: &str, number: &str, path: &[&str]| {
        let mut v = visit(trip, 1, number, Some(LongDistance), "", "10:00");
        v.departure.as_mut().unwrap().planned_path = path.iter().map(|&s| s.to_owned()).collect();
        v
    };
    let from = |trip: &str, number: &str, path: &[&str]| {
        let mut v = visit(trip, 9, number, Some(LongDistance), "12:00", "");
        v.arrival.as_mut().unwrap().planned_path = path.iter().map(|&s| s.to_owned()).collect();
        v
    };
    // DB's run at Schleswig and Rejseplanen's at `station`, by its id and
    // route: whether they are one.
    let dbs = "382@2701041031";
    let route = ["Kolding st", "Odense st", "Koebenhavn H"];
    let one = |db: &[&str], trip: &str, station: usize, path: &[&str]| {
        let boards = boards([(0, to(dbs, "RJ 382", db)), (station, from(trip, "RJ 382", path))]);
        let sources = HashMap::from([(StationIdx(0), 1), (StationIdx(1), 0), (StationIdx(2), 0)]);
        let shared = super::shared_runs(&boards, &stations, &sources);
        assert!(shared.is_empty() || shared == HashMap::from([(dbs.to_owned(), trip.to_owned())]), "{shared:?}");
        !shared.is_empty()
    };
    // Rejseplanen's real starts: Praha 10:28 (6 Jan 2027's run), and Dresden
    // 12:53, the train being cancelled up to there on 4 Jan.
    assert!(one(&route, "382@2701041028", 1, &["Dresden Hbf", "Schleswig"]));
    assert!(one(&route, "382@2701041253", 2, &["Dresden Hbf", "Schleswig"]));
    // The next and the last day's, a day off.
    assert!(!one(&route, "382@2701051028", 1, &["Dresden Hbf", "Schleswig"]));
    assert!(!one(&route, "382@2701031028", 1, &["Dresden Hbf", "Schleswig"]));
    // Invented starts, as no recorded ones are near the limit: within 12 hours
    // is one day's, 12 hours are not (kills `<` to `<=`).
    assert!(one(&route, "382@2701042230", 1, &["Dresden Hbf", "Schleswig"]));
    assert!(!one(&route, "382@2701042231", 1, &["Dresden Hbf", "Schleswig"]));
    // Another train of the number: it doesn't pass Schleswig, or DB's not Kolding.
    assert!(!one(&route, "382@2701041028", 1, &["Aarhus H", "Fredericia St."]));
    assert!(!one(&["Flensburg"], "382@2701041028", 1, &["Dresden Hbf", "Schleswig"]));
    // The same id: one already.
    assert!(!one(&route, dbs, 1, &["Dresden Hbf", "Schleswig"]));

    // One source's two runs of a number are two, and of two that fit, the
    // nearer in time is the other source's. Ids that aren't a number and start
    // tell nothing.
    let schleswig = ["Schleswig"];
    let cases = [
        ([(1, "382@2701041000"), (2, "382@2701041040")], Some("382@2701041040")),
        ([(1, "382@2701041028"), (2, "382@2701041200")], Some("382@2701041028")),
        ([(1, "rejseplanen:1"), (2, "rejseplanen:2")], None),
    ];
    for (rejseplanens, expected) in cases {
        let theirs = rejseplanens.map(|(i, trip)| (i, from(trip, "RJ 382", &schleswig)));
        let boards = boards(theirs.into_iter().chain([(0, to(dbs, "RJ 382", &route))]));
        let sources = HashMap::from([(StationIdx(0), 1), (StationIdx(1), 0), (StationIdx(2), 0)]);
        let shared = super::shared_runs(&boards, &stations, &sources);
        assert_eq!(shared, expected.map(|e| (dbs.to_owned(), e.to_owned())).into_iter().collect(), "{rejseplanens:?}");
    }
}

// Origin: bug — hunter on #215: two runs DB lists became one, taking the same run of Rejseplanen's; data invented, as no recorded board has two runs of a number a day: starts, routes and the third source
#[test]
fn runs_of_several_sources_are_paired_one_to_one() {
    let stations = [
        station("Schleswig", Some("Schleswig")),
        Station { idents: vec![rp_id("8600083", "Kolding St.")], ..station("Kolding St.", None) },
        Station { idents: vec![rp_id("8600512", "Odense St.")], ..station("Odense St.", None) },
    ];
    // Runs of RJ 382, each at a station, whose source is its place here.
    let sources = HashMap::from([(StationIdx(1), 0), (StationIdx(0), 1), (StationIdx(2), 2)]);
    let (schleswig, kolding, odense) = (0, 1, 2);
    let shared = |runs: &[(usize, &str)]| {
        let boards = boards(runs.iter().map(|&(at, trip)| {
            let mut v = visit(trip, 1, "RJ 382", Some(LongDistance), "", "10:00");
            v.departure.as_mut().unwrap().planned_path =
                ["Schleswig", "Kolding st", "Odense st"].map(str::to_owned).into();
            (at, v)
        }));
        super::shared_runs(&boards, &stations, &sources)
    };
    let to = |pairs: &[(&str, &str)]| -> HashMap<String, String> {
        pairs.iter().map(|&(id, first)| (id.to_owned(), first.to_owned())).collect()
    };
    // A cancelled run and the one restarted in Dresden: only the nearer is
    // Rejseplanen's, whichever that is.
    let (cancelled, restarted) = ((schleswig, "382@2701041031"), (schleswig, "382@2701041253"));
    let rejseplanens = "382@2701041028";
    assert_eq!(shared(&[cancelled, restarted, (kolding, rejseplanens)]), to(&[(cancelled.1, rejseplanens)]));
    let rejseplanens = "382@2701041250";
    assert_eq!(shared(&[cancelled, restarted, (kolding, rejseplanens)]), to(&[(restarted.1, rejseplanens)]));
    // One has the very id of Rejseplanen's: the other stays its own.
    assert_eq!(shared(&[cancelled, restarted, (kolding, cancelled.1)]), to(&[]));
    // Three sources' are all the first's, though the later two are nearer to
    // each other.
    assert_eq!(
        shared(&[(kolding, "382@2701041028"), cancelled, (odense, "382@2701041033")]),
        to(&[(cancelled.1, "382@2701041028"), ("382@2701041033", "382@2701041028")])
    );
}

// Origin: feature — stations between two sources' boards (with the fix above); data invented: ECE 396's starts are recorded (4 Jan 2027), its stops and times made up
#[tokio::test]
async fn stations_between_two_sources_boards_are_asked_until_the_train_arrives() {
    // DB has ECE 396 leaving Hamburg by "Zwischenhalt", Rejseplanen arriving
    // at København H four hours later, each with its own start: Zwischenhalt's
    // board is asked until then, not for the one hour taken where the next
    // station's board doesn't list the train.
    let mut leaving = visit("396@2701040903", 1, "ECE 396", Some(LongDistance), "", "10:00");
    leaving.departure.as_mut().unwrap().planned_path = ["Zwischenhalt", "København H"].map(str::to_owned).into();
    let mut arriving = visit("396@2701040855", 3, "ECE 396", Some(LongDistance), "14:00", "");
    arriving.arrival.as_mut().unwrap().planned_path = ["Hamburg Hbf", "Zwischenhalt"].map(str::to_owned).into();
    let asked = std::sync::Mutex::default;
    let rejseplanen =
        Listed { source: crate::rejseplanen::SOURCE, visits: HashMap::from([("8600626", arriving)]), asked: asked() };
    let db = Listed { source: crate::db::SOURCE, visits: HashMap::from([("8002549", leaving)]), asked: asked() };
    let motis = crate::motis::Motis::new(&transitous_at_kolding().await, "t").unwrap();
    let mut stations = Stations::default();
    let mut boarded =
        |name, ident| stations.intern(Sighting { name, idents: std::slice::from_ref(&ident), ..Sighting::default() });
    let hamburg = boarded("Hamburg Hbf", db_id("8002549", Some("Hamburg Hbf")));
    let copenhagen = boarded("København H", rp_id("8600626", "København H"));
    let corridor = [hamburg, copenhagen].map(|i| (i, (at("10:00"), at("14:00")))).into();
    let (mut discovered, mut warnings) = (Vec::new(), Vec::new());
    super::fetch_boards(
        &motis,
        &super::Boarders::default().then(Some(&rejseplanen)).then(Some(&db)),
        &mut stations,
        &corridor,
        &mut super::Taken::default(),
        &mut discovered,
        &mut warnings,
    )
    .await;
    assert_eq!(discovered, ["Zwischenhalt"], "{warnings:?}");
    // Rejseplanen's, as the fake one knows any station and goes first.
    let asked = rejseplanen.asked.into_inner().unwrap();
    let (_, hours) = asked.iter().find(|(id, _)| id == "Zwischenhalt").unwrap();
    assert_eq!((hours.first(), hours.last()), (Some(&at("09:00")), Some(&at("14:00"))));
}
