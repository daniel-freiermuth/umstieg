//! End-to-end: a whole search against local stand-ins for Transitous, EFA
//! and the DB API.
//!
//! The corridor, on Tuesday 2026-11-03 (Berlin times):
//!
//! ```text
//! Amsel ── S1 31101 08:10 → 08:40 ──────────────┐
//!       ── S1 31103 08:40 → 09:06 (live +8/+6) ─┤ Bergstadt Hbf ── ICE 101 09:10 → Kreuzhausen 09:40 → 10:30 ──┐
//!       ── STR 4 08:05 → Bergstadt Zentrum 08:41,│               ── IC 305  09:20 (departure cancelled) → 10:50 ┤ Zielhafen Hbf
//!          walk 8 min (EFA only) ───────────────┘               ── ICE 203 09:30 → Kreuzhausen → 10:45 (+4) ──┘
//! ```
//!
//! Transitous knows the S-Bahns and long-distance trains with planned times
//! only and routes the ICEs without their Kreuzhausen stop; the tram comes
//! from EFA alone; DB's boards add Kreuzhausen, the delays and the
//! cancellation. Some tests add RE 4711 (Bergstadt Hbf 09:15 → 11:10), whose
//! arrival only Transitous knows. Fictional names and EVA numbers keep the
//! per-process DB caches apart from other tests.

#![expect(clippy::arithmetic_side_effects, reason = "fixture times")]

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use clap::Parser;
use jiff::civil::{Date, Time, date};
use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};

use crate::db::Credentials;
use crate::keys::Keys;
use crate::search::{self, Endpoints, Event, PlotPage, SearchArgs};
use crate::sketch::Sketch;
use crate::testkit;

/// The tests share the process's DB caches (plans, `stations.tsv`), which are
/// written without locking; one search at a time keeps reads from seeing
/// half-written files.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const CLIENT_ID: &str = "e2e-client";
const API_KEY: &str = "e2e-key";

// ---------------------------------------------------------------------------
// The corridor

struct Station {
    name: &'static str,
    /// Transitous (DELFI) stop id; EFA addresses it by the DHID inside.
    id: &'static str,
    eva: &'static str,
    position: (f64, f64),
}

const AMSEL: Station = Station { name: "Amsel", id: "de-DELFI_de:09001:100_G", eva: "8099001", position: (50.0, 8.0) };
const BERGSTADT: Station =
    Station { name: "Bergstadt Hbf", id: "de-DELFI_de:09002:200_G", eva: "8099002", position: (50.1, 8.3) };
const KREUZHAUSEN: Station =
    Station { name: "Kreuzhausen", id: "de-DELFI_de:09003:300_G", eva: "8099003", position: (50.3, 8.7) };
const ZIELHAFEN: Station =
    Station { name: "Zielhafen Hbf", id: "de-DELFI_de:09004:400_G", eva: "8099004", position: (50.5, 9.0) };
/// Stations Transitous's geocoder knows.
const STATIONS: [&Station; 4] = [&AMSEL, &BERGSTADT, &KREUZHAUSEN, &ZIELHAFEN];
/// Only FLX 1236 stops here, and only Transitous' trip shows it.
const MITTELSTADT: Station =
    Station { name: "Mittelstadt", id: "de-DELFI_de:09005:500_G", eva: "8099005", position: (50.2, 8.5) };

/// A DB call; times "HH:MM" planned or "HH:MM+N" with a live delay of N minutes.
struct Call {
    at: &'static Station,
    arrival: &'static str,
    departure: &'static str,
    cancelled: bool,
    /// Listed on the station's board; otherwise only named in the train's path.
    on_board: bool,
}

const fn call(at: &'static Station, arrival: &'static str, departure: &'static str) -> Call {
    Call { at, arrival, departure, cancelled: false, on_board: true }
}

/// A train run as DB's boards show it.
struct Run {
    id: &'static str,
    category: &'static str,
    number: u32,
    class: char,
    line: Option<&'static str>,
    calls: &'static [Call],
}

const DB_RUNS: &[Run] = &[
    Run {
        id: "-90031101-2611030810",
        category: "S",
        number: 31101,
        class: 'S',
        line: Some("S1"),
        calls: &[call(&AMSEL, "", "08:10"), call(&BERGSTADT, "08:40", "")],
    },
    Run {
        id: "-90031103-2611030840",
        category: "S",
        number: 31103,
        class: 'S',
        line: Some("S1"),
        calls: &[call(&AMSEL, "", "08:40+8"), call(&BERGSTADT, "09:06+6", "")],
    },
    Run {
        id: "-90000101-2611030910",
        category: "ICE",
        number: 101,
        class: 'F',
        line: None,
        calls: &[call(&BERGSTADT, "", "09:10"), call(&KREUZHAUSEN, "09:40", "09:42"), call(&ZIELHAFEN, "10:30", "")],
    },
    Run {
        id: "-90000203-2611030930",
        category: "ICE",
        number: 203,
        class: 'F',
        line: None,
        calls: &[
            call(&BERGSTADT, "", "09:30"),
            call(&KREUZHAUSEN, "09:58+4", "10:00+4"),
            call(&ZIELHAFEN, "10:45+4", ""),
        ],
    },
    Run {
        id: "-90000305-2611030920",
        category: "IC",
        number: 305,
        class: 'F',
        line: None,
        calls: &[Call { cancelled: true, ..call(&BERGSTADT, "", "09:20") }, call(&ZIELHAFEN, "10:50", "")],
    },
    // On Bergstadt's board only: DB's board at Zielhafen doesn't list its
    // arrival. Without Transitous's RE 4711 ([`StandIn::with_regional`]) a
    // train seen at one station is useless; with it, the arrival comes from
    // Transitous (a "DB/T" ride).
    Run {
        id: "-90004711-2611030915",
        category: "RE",
        number: 4711,
        class: 'N',
        line: None,
        calls: &[call(&BERGSTADT, "", "09:15"), Call { on_board: false, ..call(&ZIELHAFEN, "11:10", "") }],
    },
];

/// A `FlixTrain` only DB's boards at Bergstadt and Zielhafen list, and no
/// Transitous answer rides ([`StandIn::with_flix`]): its stops in between come
/// from Transitous' departures at Bergstadt and the trip.
const FLX_1236_RUN: Run = Run {
    id: "-90001236-2611030855",
    category: "FLX",
    number: 1236,
    class: 'F',
    line: Some("10"),
    calls: &[
        call(&BERGSTADT, "", "08:55"),
        Call { on_board: false, ..call(&MITTELSTADT, "09:20", "09:22") },
        Call { on_board: false, ..call(&KREUZHAUSEN, "09:50", "09:52") },
        call(&ZIELHAFEN, "10:40", ""),
    ],
};

/// A train as Transitous knows it: planned times, its own idea of the route.
struct Train {
    name: &'static str,
    number: &'static str,
    mode: &'static str,
    trip: &'static str,
    stops: &'static [(&'static Station, &'static str, &'static str)],
}

const S1_31101: Train = Train {
    name: "S1",
    number: "31101",
    mode: "SUBURBAN",
    trip: "20261103_08:10_s1_31101",
    stops: &[(&AMSEL, "", "08:10"), (&BERGSTADT, "08:40", "")],
};
const S1_31103: Train = Train {
    name: "S1",
    number: "31103",
    mode: "SUBURBAN",
    trip: "20261103_08:40_s1_31103",
    stops: &[(&AMSEL, "", "08:40"), (&BERGSTADT, "09:06", "")],
};
const ICE_101: Train = Train {
    name: "ICE 101",
    number: "101",
    mode: "HIGHSPEED_RAIL",
    trip: "20261103_09:10_ice_101",
    stops: &[(&BERGSTADT, "", "09:10"), (&ZIELHAFEN, "10:30", "")],
};
const ICE_203: Train = Train {
    name: "ICE 203",
    number: "203",
    mode: "HIGHSPEED_RAIL",
    trip: "20261103_09:30_ice_203",
    stops: &[(&BERGSTADT, "", "09:30"), (&ZIELHAFEN, "10:45", "")],
};
const IC_305: Train = Train {
    name: "IC 305",
    number: "305",
    mode: "LONG_DISTANCE",
    trip: "20261103_09:20_ic_305",
    stops: &[(&BERGSTADT, "", "09:20"), (&ZIELHAFEN, "10:50", "")],
};

const RE_4711: Train = Train {
    name: "RE 4711",
    number: "4711",
    mode: "REGIONAL_RAIL",
    trip: "20261103_09:15_re_4711",
    stops: &[(&BERGSTADT, "", "09:15"), (&ZIELHAFEN, "11:10", "")],
};

const FLX_1236: Train = Train {
    name: "FlixTrain FLX10",
    number: "",
    mode: "LONG_DISTANCE",
    trip: "20261103_08:55_eu-flixbus_FLX10-1236-0855",
    stops: &[
        (&BERGSTADT, "", "08:55"),
        (&MITTELSTADT, "09:20", "09:22"),
        (&KREUZHAUSEN, "09:50", "09:52"),
        (&ZIELHAFEN, "10:40", ""),
    ],
};

/// Transitous's answers per (from, to): itineraries as trains ridden end to end.
fn motis_itineraries(from: &str, to: &str, regional: bool) -> Vec<Vec<&'static Train>> {
    let mut onward = vec![vec![&ICE_101], vec![&IC_305], vec![&ICE_203]];
    if regional {
        onward.push(vec![&RE_4711]);
    }
    let answers: [(&Station, &Station, Vec<Vec<&'static Train>>); 3] = [
        (&AMSEL, &ZIELHAFEN, vec![vec![&S1_31101, &ICE_101], vec![&S1_31103, &ICE_203]]),
        (&AMSEL, &BERGSTADT, vec![vec![&S1_31101], vec![&S1_31103]]),
        (&BERGSTADT, &ZIELHAFEN, onward),
    ];
    answers.into_iter().find(|(f, t, _)| f.id == from && t.id == to).map(|(_, _, i)| i).unwrap_or_default()
}

fn day() -> Date {
    date(2026, 11, 3)
}

/// 2026-11-03 at "HH:MM" Berlin time.
fn berlin(hhmm: &str) -> Timestamp {
    let time = Time::strptime("%H:%M", hhmm).unwrap();
    let local = crate::zone::berlin().to_ambiguous_timestamp(day().to_datetime(time));
    local.unambiguous().unwrap()
}

/// (planned, actual) of "HH:MM" or "HH:MM+N"; `None` for "".
fn planned_actual(s: &str) -> Option<(Timestamp, Timestamp)> {
    if s.is_empty() {
        return None;
    }
    let (planned, delay) = s.split_once('+').map_or((s, 0), |(p, d)| (p, d.parse().unwrap()));
    let planned = berlin(planned);
    Some((planned, planned + SignedDuration::from_mins(delay)))
}

fn iso(t: Timestamp) -> String {
    crate::zone::utc_seconds(t)
}

// ---------------------------------------------------------------------------
// Transitous (MOTIS)

fn motis_place(s: &Station, arrival: &str, departure: &str) -> Value {
    let mut place = json!({
        "name": s.name, "stopId": s.id, "tz": "Europe/Berlin", "lat": s.position.0, "lon": s.position.1,
        "vertexType": "TRANSIT", "cancelled": false,
    });
    if let Some((t, _)) = planned_actual(arrival) {
        place["arrival"] = json!(iso(t));
        place["scheduledArrival"] = json!(iso(t));
    }
    if let Some((t, _)) = planned_actual(departure) {
        place["departure"] = json!(iso(t));
        place["scheduledDeparture"] = json!(iso(t));
    }
    place
}

fn motis_leg(train: &Train) -> Value {
    let (first, last) = (train.stops[0], train.stops[train.stops.len() - 1]);
    let start = planned_actual(first.2).unwrap().0;
    let end = planned_actual(last.1).unwrap().0;
    let middle = &train.stops[1..train.stops.len() - 1];
    json!({
        "mode": train.mode,
        "from": motis_place(first.0, "", first.2),
        "to": motis_place(last.0, last.1, ""),
        "duration": (end - start).as_secs(),
        "startTime": iso(start), "endTime": iso(end),
        "scheduledStartTime": iso(start), "scheduledEndTime": iso(end),
        "realTime": false,
        "headsign": last.0.name,
        "agencyName": "DB",
        "tripId": train.trip,
        "routeShortName": train.name,
        "displayName": train.name,
        "tripShortName": train.number,
        "intermediateStops": middle.iter().map(|&(s, a, d)| motis_place(s, a, d)).collect::<Vec<_>>(),
    })
}

fn motis_itinerary(trains: &[&Train]) -> Value {
    let legs: Vec<Value> = trains.iter().map(|t| motis_leg(t)).collect();
    json!({
        "startTime": legs[0]["startTime"], "endTime": legs[legs.len() - 1]["endTime"],
        "transfers": legs.len() - 1, "legs": legs,
    })
}

fn first_departure(trains: &[&Train]) -> Timestamp {
    planned_actual(trains[0].stops[0].2).unwrap().0
}

fn last_arrival(trains: &[&Train]) -> Timestamp {
    let stops = trains[trains.len() - 1].stops;
    planned_actual(stops[stops.len() - 1].1).unwrap().0
}

// ---------------------------------------------------------------------------
// EFA

const EFA_ORIGIN: &str = "de:09001:100";
const EFA_HUB: &str = "de:09002:200";

fn efa_stop(name: &str, id: &str, coord: (f64, f64), arrival: &str, departure: &str) -> Value {
    let mut stop = json!({
        "name": name, "id": id, "type": "platform", "coord": [coord.0, coord.1], "properties": {"platform": "1"},
    });
    if !arrival.is_empty() {
        let t = iso(berlin(arrival));
        stop["arrivalTimePlanned"] = json!(t);
        stop["arrivalTimeEstimated"] = json!(t);
    }
    if !departure.is_empty() {
        let t = iso(berlin(departure));
        stop["departureTimePlanned"] = json!(t);
        stop["departureTimeEstimated"] = json!(t);
    }
    stop
}

/// STR 4 from the stop at Amsel station to Bergstadt Zentrum, then a walk to
/// Bergstadt Hbf (EFA names both stops differently from Transitous).
fn efa_tram_journey() -> Value {
    let origin = efa_stop("Amsel, Bahnhof", "de:09001:100:1", (50.0004, 8.0004), "", "08:05");
    let zentrum = efa_stop("Bergstadt Zentrum", "de:09002:210:1", (50.105, 8.3), "08:41", "");
    json!({"interchanges": 0, "legs": [
        {
            "duration": 2160,
            "origin": origin,
            "destination": zentrum,
            "transportation": {
                "id": "vrn:09004:4:H:j26", "name": "Straßenbahn 4", "number": "STR 4",
                "product": {"id": 3, "class": 4, "name": "Straßenbahn"},
                "destination": {"name": "Bergstadt Zentrum"},
                "properties": {"tripCode": 516},
            },
            "stopSequence": [origin, zentrum],
        },
        {
            "duration": 480,
            "origin": efa_stop("Bergstadt Zentrum", "de:09002:210:1", (50.105, 8.3), "", ""),
            "destination": efa_stop("Bergstadt, Hauptbahnhof", "de:09002:200", (50.1002, 8.3002), "", ""),
            "transportation": {"product": {"class": 100, "name": "Fußweg"}},
        },
    ]})
}

// ---------------------------------------------------------------------------
// DB Timetables API

fn db_time(t: Timestamp) -> String {
    crate::zone::berlin().to_datetime(t).strftime("%y%m%d%H%M").to_string()
}

fn slot(t: Timestamp) -> String {
    crate::zone::berlin().to_datetime(t).strftime("%y%m%d/%H").to_string()
}

/// The planned `<s>` of `run` at its `k`-th call.
fn planned_visit(run: &Run, k: usize) -> String {
    let c = &run.calls[k];
    let line = run.line.map(|l| format!(" l=\"{l}\"")).unwrap_or_default();
    let path = |calls: &[Call]| calls.iter().map(|c| c.at.name).collect::<Vec<_>>().join("|");
    let event = |tag: &str, time: &str, path: String| {
        planned_actual(time).map(|(t, _)| format!("<{tag} pt=\"{}\" pp=\"1\"{line} ppth=\"{path}\"/>", db_time(t)))
    };
    format!(
        "<s id=\"{}-{}\"><tl f=\"{}\" t=\"p\" o=\"80\" c=\"{}\" n=\"{}\"/>{}{}</s>",
        run.id,
        k + 1,
        run.class,
        run.category,
        run.number,
        event("ar", c.arrival, path(&run.calls[..k])).unwrap_or_default(),
        event("dp", c.departure, path(&run.calls[k + 1..])).unwrap_or_default(),
    )
}

/// The live changes of `run` at its `k`-th call, if any.
fn changed_visit(run: &Run, k: usize) -> Option<String> {
    let c = &run.calls[k];
    let event = |tag: &str, time: &str| {
        let (planned, actual) = planned_actual(time)?;
        let ct = if actual == planned { String::new() } else { format!(" ct=\"{}\"", db_time(actual)) };
        let cs = if c.cancelled { " cs=\"c\"" } else { "" };
        (!ct.is_empty() || !cs.is_empty()).then(|| format!("<{tag}{ct}{cs}/>"))
    };
    let events: String = [event("ar", c.arrival), event("dp", c.departure)].into_iter().flatten().collect();
    (!events.is_empty()).then(|| format!("<s id=\"{}-{}\" eva=\"{}\">{events}</s>", run.id, k + 1, c.at.eva))
}

/// Board entries at `eva`: (run, index of the call).
fn calls_at(eva: &str, flix: bool) -> impl Iterator<Item = (&'static Run, usize)> + '_ {
    let extra: &[Run] = if flix { std::slice::from_ref(&FLX_1236_RUN) } else { &[] };
    DB_RUNS
        .iter()
        .chain(extra)
        .flat_map(|run| (0..run.calls.len()).map(move |k| (run, k)))
        .filter(move |(r, k)| r.calls[*k].at.eva == eva && r.calls[*k].on_board)
}

// ---------------------------------------------------------------------------
// The stand-in servers

#[derive(Clone, Copy, PartialEq, Eq)]
enum Efa {
    Working,
    /// Answers 200 with an HTML maintenance page.
    Broken,
    /// Not configured (`--efa ''`).
    Off,
}

struct World {
    efa: Efa,
    /// Serve RE 4711 too.
    regional: bool,
    /// Serve FLX 1236 too.
    flix: bool,
    /// Requests received, as "motis …", "efa …" and "db …" lines.
    log: Mutex<Vec<String>>,
}

impl World {
    fn note(&self, line: String) {
        self.log.lock().unwrap().push(line);
    }
}

struct StandIn {
    base: String,
    world: Arc<World>,
}

impl StandIn {
    async fn start(efa: Efa) -> Self {
        Self::launch(efa, false, false).await
    }

    /// The corridor plus RE 4711.
    async fn with_regional() -> Self {
        Self::launch(Efa::Working, true, false).await
    }

    /// The corridor plus FLX 1236.
    async fn with_flix() -> Self {
        Self::launch(Efa::Working, false, true).await
    }

    /// Every stand-in gets its own path prefix: the MOTIS and EFA disk caches
    /// are keyed by URL, and ports get reused. The DB plan cache is keyed by
    /// EVA and hour alone, and boards differ between worlds (FLX 1236), so
    /// the corridor's cached plans go.
    async fn launch(efa: Efa, regional: bool, flix: bool) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        if let Some(Ok(plans)) = crate::cache::root().map(|root| std::fs::read_dir(root.join("db-plan"))) {
            let corridor = [&AMSEL, &BERGSTADT, &KREUZHAUSEN, &ZIELHAFEN, &MITTELSTADT].map(|s| format!("{}_", s.eva));
            for file in plans.flatten() {
                if corridor.iter().any(|eva| file.file_name().to_string_lossy().starts_with(eva.as_str())) {
                    std::fs::remove_file(file.path()).ok();
                }
            }
        }
        let world = Arc::new(World { efa, regional, flix, log: Mutex::new(Vec::new()) });
        let router = Router::new()
            .route("/{scope}/api/v1/geocode", get(geocode))
            .route("/{scope}/api/v5/plan", get(plan))
            .route("/{scope}/api/v5/stoptimes", get(stoptimes))
            .route("/{scope}/api/v5/trip", get(trip))
            .route("/{scope}/XML_TRIP_REQUEST2", get(efa_trips))
            .route("/{scope}/db/station/{pattern}", get(db_station))
            .route("/{scope}/db/plan/{eva}/{date}/{hour}", get(db_plan))
            .route("/{scope}/db/fchg/{eva}", get(db_changes))
            .with_state(world.clone());
        let url = testkit::serve(router).await;
        Self { base: format!("{url}/e2e{}", NEXT.fetch_add(1, Ordering::Relaxed)), world }
    }

    fn endpoints(&self) -> Endpoints {
        Endpoints {
            efa: if self.world.efa == Efa::Off { String::new() } else { self.base.clone() },
            api: self.base.clone(),
            db_api: format!("{}/db", self.base),
            // The stand-in answers Timetables' boards: German stations ask it too.
            openboards_api: String::new(),
            trafikverket_api: format!("{}/trafikverket", self.base),
            // Not asked: no Swedish stops here (a request would 404 and warn).
            sj: format!("{}/sj", self.base),
            // Not asked: the stand-in has no Danish stations.
            rejseplanen: String::new(),
            contact: "e2e@example.org".to_owned(),
        }
    }

    fn requests(&self, service: &str) -> Vec<String> {
        let prefix = format!("{service} ");
        self.world.log.lock().unwrap().iter().filter(|l| l.starts_with(&prefix)).cloned().collect()
    }
}

type Params = Query<HashMap<String, String>>;

async fn geocode(State(world): State<Arc<World>>, Query(q): Params) -> Response {
    let text = q.get("text").cloned().unwrap_or_default().to_lowercase();
    world.note(format!("motis geocode {text}"));
    let words: Vec<&str> =
        text.split_whitespace().filter(|w| !["hbf", "bahnhof", "hauptbahnhof"].contains(w)).collect();
    let matches: Vec<Value> = STATIONS
        .iter()
        .filter(|s| !words.is_empty() && words.iter().all(|w| s.name.to_lowercase().contains(w)))
        .map(|s| json!({"type": "STOP", "name": s.name, "id": s.id, "lat": s.position.0, "lon": s.position.1}))
        .collect();
    axum::Json(matches).into_response()
}

/// Itineraries whose first train leaves in `[time, time + searchWindow]`, or
/// with `arriveBy` whose last one arrives in `[time − searchWindow, time]`.
async fn plan(State(world): State<Arc<World>>, Query(q): Params) -> Response {
    let (from, to) = (&q["fromPlace"], &q["toPlace"]);
    let time: Timestamp = q["time"].parse().unwrap();
    let window = SignedDuration::from_secs(q["searchWindow"].parse().unwrap());
    let arrive_by = q.get("arriveBy").is_some_and(|a| a == "true");
    let by = if arrive_by { " arriving" } else { "" };
    world.note(format!("motis plan{by} {from} {to} {} {}", q["time"], q["searchWindow"]));
    let itineraries: Vec<Value> = motis_itineraries(from, to, world.regional)
        .iter()
        .filter(|trains| {
            if arrive_by {
                (time - window..=time).contains(&last_arrival(trains))
            } else {
                (time..=time + window).contains(&first_departure(trains))
            }
        })
        .map(|trains| motis_itinerary(trains))
        .collect();
    axum::Json(json!({"itineraries": itineraries})).into_response()
}

/// Departures at a stop: FLX 1236 at Bergstadt, and the ICE 101 next to it.
async fn stoptimes(State(world): State<Arc<World>>, Query(q): Params) -> Response {
    world.note(format!("motis stoptimes {} {}", q["stopId"], q["time"]));
    let at_bergstadt = |train: &Train| {
        let leg = motis_leg(train);
        json!({ "place": leg["from"], "mode": train.mode, "tripId": train.trip,
                "displayName": train.name, "tripShortName": train.number })
    };
    let stop_times = if world.flix && q["stopId"] == BERGSTADT.id {
        vec![at_bergstadt(&FLX_1236), at_bergstadt(&ICE_101)]
    } else {
        Vec::new()
    };
    axum::Json(json!({ "stopTimes": stop_times })).into_response()
}

async fn trip(State(world): State<Arc<World>>, Query(q): Params) -> Response {
    world.note(format!("motis trip {}", q["tripId"]));
    [&FLX_1236, &ICE_101].into_iter().find(|t| t.trip == q["tripId"]).map_or_else(
        || StatusCode::NOT_FOUND.into_response(),
        |train| axum::Json(json!({ "legs": [motis_leg(train)] })).into_response(),
    )
}

async fn efa_trips(State(world): State<Arc<World>>, Query(q): Params) -> Response {
    let (from, to) = (&q["name_origin"], &q["name_destination"]);
    world.note(format!("efa {from} {to} {} {}", q["itdDate"], q["itdTime"]));
    if world.efa == Efa::Broken {
        return "<html><body>Wartungsarbeiten</body></html>".into_response();
    }
    assert_eq!(q["outputFormat"], "rapidJSON");
    let asked = Time::strptime("%H%M", &q["itdTime"]).unwrap();
    let tram_runs = q["itdDate"] == day().strftime("%Y%m%d").to_string()
        && asked <= Time::constant(8, 5, 0, 0)
        && (from.as_str(), to.as_str()) == (EFA_ORIGIN, EFA_HUB);
    let journeys = if tram_runs { vec![efa_tram_journey()] } else { Vec::new() };
    axum::Json(json!({"version": "10.6", "journeys": journeys})).into_response()
}

fn xml(body: String) -> Response {
    ([(header::CONTENT_TYPE, "application/xml")], body).into_response()
}

fn authorized(headers: &HeaderMap) -> bool {
    headers.get("DB-Client-Id").is_some_and(|v| v == CLIENT_ID)
        && headers.get("DB-Api-Key").is_some_and(|v| v == API_KEY)
}

async fn db_station(
    State(world): State<Arc<World>>,
    headers: HeaderMap,
    Path((_, pattern)): Path<(String, String)>,
) -> Response {
    world.note(format!("db station {pattern}"));
    if !authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let extra: &[Run] = if world.flix { std::slice::from_ref(&FLX_1236_RUN) } else { &[] };
    let found: String = DB_RUNS
        .iter()
        .chain(extra)
        .flat_map(|r| r.calls.iter().map(|c| c.at))
        .filter(|s| s.name.to_lowercase().contains(&pattern.to_lowercase()) || s.eva == pattern)
        .map(|s| format!("<station name=\"{}\" eva=\"{}\" ds100=\"X{}\"/>", s.name, s.eva, s.eva))
        .fold(Vec::<String>::new(), |mut all, s| {
            if !all.contains(&s) {
                all.push(s);
            }
            all
        })
        .concat();
    xml(format!("<?xml version='1.0' encoding='UTF-8'?><stations>{found}</stations>"))
}

/// Visits planned in the hour, by departure (arrival at the last stop).
async fn db_plan(
    State(world): State<Arc<World>>,
    headers: HeaderMap,
    Path((_, eva, date, hour)): Path<(String, String, String, String)>,
) -> Response {
    world.note(format!("db plan {eva} {date}/{hour}"));
    if !authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let wanted = format!("{date}/{hour}");
    let visits: String = calls_at(&eva, world.flix)
        .filter(|(run, k)| {
            let c = &run.calls[*k];
            let t = planned_actual(c.departure).or_else(|| planned_actual(c.arrival)).unwrap().0;
            slot(t) == wanted
        })
        .map(|(run, k)| planned_visit(run, k))
        .collect();
    xml(format!("<?xml version='1.0' encoding='UTF-8'?><timetable station='{eva}'>{visits}</timetable>"))
}

async fn db_changes(
    State(world): State<Arc<World>>,
    headers: HeaderMap,
    Path((_, eva)): Path<(String, String)>,
) -> Response {
    world.note(format!("db fchg {eva}"));
    if !authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let changes: String = calls_at(&eva, world.flix).filter_map(|(run, k)| changed_visit(run, k)).collect();
    xml(format!("<?xml version='1.0' encoding='UTF-8'?><timetable station='{eva}'>{changes}</timetable>"))
}

// ---------------------------------------------------------------------------
// Running searches

#[derive(Parser)]
struct Cli {
    #[command(flatten)]
    args: SearchArgs,
}

/// The searches' start, 08:00 Berlin, as "--at".
fn start_at() -> String {
    at("08:00")
}

/// "--at" for `hhmm` Berlin, the searches' --time-zone.
fn at(hhmm: &str) -> String {
    format!("{} {hhmm}", day())
}

/// Amsel → Zielhafen Hbf leaving from 08:00 Berlin time, arriving up to an
/// hour after the earliest arrival, unless `extra` says otherwise.
fn args(extra: &[&str]) -> SearchArgs {
    let start = start_at();
    let mut argv = vec!["umstieg", "Amsel", "Zielhafen Hbf"];
    let defaults = [("--at", start.as_str()), ("--time-zone", "Europe/Berlin"), ("--extra-hours", "1")];
    for (option, default) in defaults {
        if !extra.contains(&option) {
            argv.extend([option, default]);
        }
    }
    argv.extend(extra);
    Cli::try_parse_from(argv).unwrap().args
}

fn credentials() -> Credentials {
    Credentials { client_id: CLIENT_ID.to_owned(), api_key: API_KEY.to_owned() }
}

/// DB's credentials only: the stand-in world is German.
fn keys(with_credentials: bool) -> Keys {
    Keys { db: with_credentials.then(credentials), trafikverket: None }
}

#[expect(clippy::unnecessary_wraps, reason = "the signature serve expects of a key loader")]
fn fake_keys() -> anyhow::Result<Keys> {
    Ok(keys(true))
}

/// A search's outcome as the page shows it.
struct Searched {
    /// The plot's data; null if no connection was found.
    data: Value,
    /// Title and subtitle, then what the search did and where the data comes
    /// from, line by line; without a plot, the report of no connection found.
    text: String,
    warnings: Vec<String>,
}

impl Searched {
    /// The drawn network's pieces: their kind, info and warning flag.
    fn network(&self) -> Vec<(&str, &str, bool)> {
        let pieces = self.data["pieces"].as_array().unwrap_or_else(|| panic!("no plot:\n{}", self.text));
        self.data["network"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| &pieces[usize::try_from(i.as_u64().unwrap()).unwrap()])
            .map(|p| (p["kind"].as_str().unwrap(), p["info"].as_str().unwrap(), p["warn"].as_bool().unwrap()))
            .collect()
    }

    /// The infos of the network's rides: "ICE 101 · 09:10 CET Bergstadt Hbf → 10:30 CET Zielhafen Hbf".
    fn rides(&self) -> Vec<&str> {
        self.network().into_iter().filter(|&(kind, _, _)| kind == "ride").map(|(_, info, _)| info).collect()
    }

    /// Whether a ride in the network has an info containing `part`.
    fn rides_with(&self, part: &str) -> bool {
        self.rides().iter().any(|info| info.contains(part))
    }

    /// The infos of every piece in the network, one per line, for messages.
    fn drawn(&self) -> String {
        self.network().iter().map(|(kind, info, _)| format!("{kind} {info}")).collect::<Vec<_>>().join("\n")
    }
}

fn plot_page(sketch: Sketch) -> PlotPage {
    PlotPage { back: None, sketch }
}

async fn search(stand_in: &StandIn, extra: &[&str], with_credentials: bool) -> anyhow::Result<Searched> {
    let warnings = Mutex::new(Vec::new());
    let events = |event: Event<'_>| {
        if let Event::Warning(w) = event {
            warnings.lock().unwrap().push(w.to_owned());
        }
    };
    let outcome =
        search::run(&args(extra), &stand_in.endpoints(), keys(with_credentials), plot_page(Sketch::default()), &events)
            .await?;
    Ok(searched(outcome, warnings.into_inner().unwrap()))
}

/// `outcome` as the page shows it.
fn searched(outcome: search::Outcome, warnings: Vec<String>) -> Searched {
    match outcome {
        search::Outcome::Plot(html) => {
            let data = testkit::embedded_json(&html, "data");
            let about: Vec<&str> = data["about"].as_array().unwrap().iter().map(|l| l.as_str().unwrap()).collect();
            let (title, subtitle) = (data["title"].as_str().unwrap(), data["subtitle"].as_str().unwrap());
            let text = format!("{title}, {subtitle}\n{}\n", about.join("\n"));
            Searched { data, text, warnings }
        }
        search::Outcome::NoConnection { report } => Searched { data: Value::Null, text: report, warnings },
    }
}

/// What the box is built on: "earliest arrival 10:49 CET · up to 1h00 later".
fn summary(text: &str) -> &str {
    let first = text.lines().next().unwrap_or_default();
    let at = first.find("earliest arrival ").or_else(|| first.find("latest departure "));
    at.and_then(|at| first.get(at..)).unwrap_or_else(|| panic!("no summary in\n{text}"))
}

// ---------------------------------------------------------------------------
// Searches through search::run

// Origin: feature — live search draws every ridden train with DB delays, 4d9e0c0 (PR #142); data invented
#[tokio::test(flavor = "multi_thread")]
async fn live_search_draws_every_train_ridden_with_its_delays() {
    let _serial = SERIAL.lock().await;
    let stand_in = StandIn::start(Efa::Working).await;
    let found = search(&stand_in, &[], true).await.unwrap();
    let text = &found.text;

    assert!(found.warnings.is_empty(), "{:?}", found.warnings);
    assert!(text.starts_with("Amsel → Zielhafen Hbf, departing "), "{text}");
    assert!(text.contains("rough routes via Bergstadt Hbf ·"), "{text}");
    assert!(text.contains("\nstations found along trains' routes: Kreuzhausen\n"), "{text}");
    assert_eq!(summary(text), "earliest arrival 10:30 CET · up to 1h00 later");
    // Every train some connection rides, with live times: ICE 203 reaches
    // Zielhafen 4 minutes late, S1 31103 leaves 8 minutes late.
    let mut rides = found.rides();
    rides.sort_unstable();
    assert_eq!(
        rides,
        [
            "ICE 101 → Zielhafen Hbf · 09:10 CET Bergstadt Hbf → 10:30 CET Zielhafen Hbf",
            "ICE 203 → Zielhafen Hbf · 09:30 CET Bergstadt Hbf → 10:49 CET (+4) Zielhafen Hbf",
            "S1 (31101) → Bergstadt Hbf · 08:10 CET Amsel → 08:40 CET Bergstadt Hbf",
            "S1 (31103) → Bergstadt Hbf · 08:48 CET (+8) Amsel → 09:12 CET (+6) Bergstadt Hbf",
            "STR 4 → Bergstadt Zentrum · 08:05 CET Amsel → 08:41 CET Bergstadt Zentrum",
        ],
        "{}",
        found.drawn()
    );
    // The tram's stop is a walk from the station.
    assert!(found.network().contains(&("walk", "walk 8m to Bergstadt Hbf", false)), "{}", found.drawn());
    assert!(text.ends_with("\nData: Transitous, https://transitous.org/sources/ — live data where available.\nDeutsche Bahn Timetables API.\n"), "{text}");
}

// Origin: feature — stops of DB-only trains from Transitous, 221767b (no PR); data invented
#[tokio::test(flavor = "multi_thread")]
async fn trains_only_db_boards_know_get_their_stops_from_transitous() {
    let _serial = SERIAL.lock().await;
    let stand_in = StandIn::with_flix().await;
    let found = search(&stand_in, &[], true).await.unwrap();
    assert!(found.warnings.is_empty(), "{:?}", found.warnings);
    let flx = "FLX 1236 → Zielhafen Hbf · 08:55 CET Bergstadt Hbf → 10:40 CET Zielhafen Hbf";
    assert!(found.rides().contains(&flx), "{}", found.drawn());
    // In the plot the ride passes the stops only Transitous' trip has.
    let data = &found.data;
    let names = data["names"].as_array().unwrap();
    let ride = data["pieces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["info"].as_str().unwrap().starts_with("FLX 1236"))
        .unwrap();
    let stops: Vec<&str> = ride["pts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| names[usize::try_from(p[1].as_u64().unwrap()).unwrap()].as_str().unwrap())
        .collect();
    assert_eq!(stops, ["Bergstadt Hbf", "Mittelstadt", "Mittelstadt", "Kreuzhausen", "Kreuzhausen", "Zielhafen Hbf"]);
    // Two requests: the departures at Bergstadt, then the trip.
    let asked: Vec<String> = stand_in
        .requests("motis")
        .into_iter()
        .filter(|r| r.starts_with("motis stoptimes") || r.starts_with("motis trip"))
        .collect();
    assert_eq!(
        asked,
        [format!("motis stoptimes {} {}", BERGSTADT.id, iso(berlin("08:53"))), format!("motis trip {}", FLX_1236.trip)]
    );
}

/// Whether sketch item kinds come in the drawing's order: the ends once and
/// first, then answers (stations asked, trains), at most one timetable, and
/// after it only trains asked about and their Transitous trips.
fn in_order(kinds: &[&str]) -> bool {
    let timetable = kinds.iter().position(|&k| k == "timetable").unwrap_or(kinds.len());
    let (before, after) = kinds.split_at(timetable);
    kinds.first() == Some(&"ends")
        && before.iter().skip(1).all(|&k| k == "asked" || k == "train")
        && after.iter().skip(1).all(|&k| k == "asked_train" || k == "train")
}

// Origin: feature — progress sketch order (ends, answers, timetable, asked trains), d6caa8b (PR #115); data invented
#[tokio::test(flavor = "multi_thread")]
async fn a_search_draws_its_ends_answers_timetable_and_the_trains_it_asks_about_in_turn() {
    use crate::sketch::{Item, Place};
    let _serial = SERIAL.lock().await;
    let stand_in = StandIn::with_flix().await;
    let (sketch, drawn) = testkit::recording();
    search::run(&args(&[]), &stand_in.endpoints(), keys(true), plot_page(sketch), &|_| {}).await.unwrap();
    let drawn = testkit::taken(&drawn);
    let kinds: Vec<&str> = drawn
        .iter()
        .map(|i| match i {
            Item::Ends { .. } => "ends",
            Item::Asked { .. } => "asked",
            Item::Train { .. } => "train",
            Item::Timetable { .. } => "timetable",
            Item::AskedTrain { .. } => "asked_train",
        })
        .collect();
    assert!(in_order(&kinds), "{kinds:?}");

    let place = |s: &Station| Place { name: s.name.to_owned(), at: s.position };
    let ends = Item::Ends {
        from: place(&AMSEL),
        to: place(&ZIELHAFEN),
        depart_from: berlin("08:00").as_second(),
        depart_until: berlin("08:00").as_second(),
    };
    assert_eq!(drawn[0], ends);
    let timetable = kinds.iter().position(|&k| k == "timetable").unwrap();
    let (answers, after) = (&drawn[1..timetable], &drawn[timetable + 1..]);
    assert!(answers.iter().any(|i| matches!(i, Item::Train { id, .. } if id == ICE_101.trip)), "{answers:?}");
    let db_seen = |i: &Item| matches!(i, Item::Asked { seen, .. } if seen.iter().any(|s| s.0.starts_with("db:")));
    assert!(answers.iter().any(db_seen), "DB boards: {answers:?}");

    let Item::Timetable { stations, trains } = &drawn[timetable] else { panic!("{timetable} isn't the timetable") };
    let index = |name: &str| stations.iter().position(|s| s.name == name).unwrap();
    assert_eq!(stations[index("Zielhafen Hbf")].height, Some(0));
    assert!(stations[index("Amsel")].height.is_some_and(|h| h > 0), "{stations:?}");
    // FLX 1236, known only from DB's boards, is asked about: its Transitous trip, then the train.
    assert!(matches!(after.first(), Some(Item::Train { id, .. }) if id == FLX_1236.trip), "{after:?}");
    let bergstadt = index("Bergstadt Hbf");
    let leaves_at_0855 =
        |t: usize| trains[t].iter().any(|c| c.0 == bergstadt && c.2 == Some(berlin("08:55").as_second()));
    assert!(matches!(after.get(1), Some(&Item::AskedTrain { trip }) if leaves_at_0855(trip)), "{after:?} {trains:?}");
}

// Origin: feature — progress page fetches the sketch in pieces, d6caa8b (PR #115); data invented
#[tokio::test(flavor = "multi_thread")]
async fn the_progress_page_gets_the_sketch_in_pieces_until_the_search_is_done() {
    let _serial = SERIAL.lock().await;
    let stand_in = StandIn::with_flix().await;
    let router = crate::serve::test_router(1, stand_in.endpoints(), fake_keys).unwrap();
    let site = testkit::serve(router).await;
    let http = reqwest::Client::new();
    let at = format!("{}T08:00", day());
    let form = [
        ("from", "Amsel"),
        ("to", "Zielhafen Hbf"),
        ("at", at.as_str()),
        ("time_zone", "Europe/Berlin"),
        ("extra_hours", "1"),
    ];
    let Started { status: status_url, .. } = start_search(&http, &site, &form).await;

    // As the page does: each poll asks for what it hasn't got yet; the one
    // saying the search is done brings the rest.
    let mut items: Vec<Value> = Vec::new();
    let poll = async {
        loop {
            let url = format!("{status_url}?sketch={}", items.len());
            let status: Value = http.get(url).send().await.unwrap().json().await.unwrap();
            items.extend(status["sketch"].as_array().unwrap().iter().cloned());
            if status["done"] == true {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    };
    let done = tokio::time::timeout(Duration::from_secs(10), poll).await.unwrap();
    assert_eq!(done["error"], Value::Null, "{done}");
    let kinds: Vec<&str> = items.iter().map(|i| i["kind"].as_str().unwrap()).collect();
    assert!(in_order(&kinds), "{kinds:?}");
    for kind in ["train", "asked", "timetable", "asked_train"] {
        assert!(kinds.contains(&kind), "{kind} missing: {kinds:?}");
    }
    assert_eq!(items[0]["from"], json!({"name": "Amsel", "at": [50.0, 8.0]}));
    // Handed out: the sketch is gone.
    let status: Value = http.get(format!("{status_url}?sketch=0")).send().await.unwrap().json().await.unwrap();
    assert_eq!(status["sketch"], json!([]));
}

/// No detour rule: ICE 101 to Kreuzhausen, there ICE 203 on, is drawn,
/// though ICE 203 could have been boarded at Bergstadt.
/// Origin: feature — no detour rule in reachability, 30421c0 (PR #144); data invented
#[tokio::test(flavor = "multi_thread")]
async fn detours_are_drawn() {
    let _serial = SERIAL.lock().await;
    let stand_in = StandIn::start(Efa::Working).await;
    let found = search(&stand_in, &[], true).await.unwrap();
    assert!(found.network().contains(&("wait", "at Kreuzhausen", false)), "{}", found.drawn());
}

/// S1 31103 reaches Bergstadt at 09:12, ICE 101 leaves at 09:10: the
/// network holds both trains and the wait between them whatever
/// `--missed-by` (other connections use them), and the page finds that
/// change itself as far as `--missed-by` allows.
/// Origin: feature — --missed-by handed to the page, 30421c0 (PR #144); data invented
#[tokio::test(flavor = "multi_thread")]
async fn missed_by_goes_to_the_page() {
    let _serial = SERIAL.lock().await;
    let stand_in = StandIn::start(Efa::Working).await;
    let mut drawn = Vec::new();
    for missed_by in [0, 2, 5] {
        let found = search(&stand_in, &["--missed-by", &missed_by.to_string()], true).await.unwrap();
        let text = &found.text;
        assert_eq!(summary(text), "earliest arrival 10:30 CET · up to 1h00 later", "--missed-by {missed_by}");
        assert_eq!(found.data["limits"]["missed_by"], missed_by, "--missed-by {missed_by}");
        drawn.push((found.data["network"].clone(), found.data["pieces"].clone()));
    }
    assert!(drawn.windows(2).all(|w| w[0] == w[1]));
}

// Origin: feature — planned mode ignores delays, keeps cancellations, aac781a (exhaustive tests commit, no PR); data invented
#[tokio::test(flavor = "multi_thread")]
async fn planned_ignores_delays_but_keeps_cancellations() {
    let _serial = SERIAL.lock().await;
    let stand_in = StandIn::start(Efa::Working).await;
    let found = search(&stand_in, &["--planned"], true).await.unwrap();
    let text = &found.text;
    assert!(text.lines().next().unwrap().contains(" · planned times, delays ignored · "), "{text}");
    assert!(summary(text).starts_with("earliest arrival 10:30 CET · "), "{text}");
    let rides = found.rides();
    for ride in [
        "S1 (31103) → Bergstadt Hbf · 08:40 CET Amsel → 09:06 CET Bergstadt Hbf",
        "ICE 203 → Zielhafen Hbf · 09:30 CET Bergstadt Hbf → 10:45 CET Zielhafen Hbf",
    ] {
        assert!(rides.contains(&ride), "{ride} missing:\n{}", found.drawn());
    }
    let drawn = found.drawn();
    assert!(!drawn.contains("(+"), "delays shown:\n{drawn}");
    assert!(!drawn.contains("IC 305"), "cancelled departure used:\n{drawn}");
    assert!(text.contains("Data: Transitous, https://transitous.org/sources/ — planned times."), "{text}");
}

// Origin: feature — without DB keys only Transitous and EFA trains count, aac781a (exhaustive tests commit, no PR); data invented
#[tokio::test(flavor = "multi_thread")]
async fn without_db_only_transitous_and_efa_trains_count() {
    let _serial = SERIAL.lock().await;
    // `--no-db` with credentials, and no credentials at all: the same search.
    let mut reports = Vec::new();
    for (extra, with_credentials) in [(&["--no-db"][..], true), (&[][..], false)] {
        let stand_in = StandIn::start(Efa::Working).await;
        let found = search(&stand_in, extra, with_credentials).await.unwrap();
        assert!(stand_in.requests("db").is_empty(), "{:?}", stand_in.requests("db"));
        let warned = found.warnings.iter().any(|w| w.starts_with("no DB_CLIENT_ID/DB_API_KEY"));
        assert_eq!(warned, !with_credentials, "{:?}", found.warnings);
        reports.push((found.text.clone(), found.drawn()));
    }
    let (text, drawn) = &reports[0];
    assert_eq!(&reports[1], &reports[0]);
    // Transitous doesn't know the cancellation, the delays or the Kreuzhausen stop.
    assert!(
        drawn.contains("ride IC 305 → Zielhafen Hbf · 09:20 CET Bergstadt Hbf → 10:50 CET Zielhafen Hbf"),
        "{drawn}"
    );
    assert!(drawn.contains("ride STR 4 → Bergstadt Zentrum"), "EFA's tram missing:\n{drawn}");
    assert!(!drawn.contains("Kreuzhausen") && !drawn.contains("(+"), "{drawn}");
    assert!(!text.contains("Kreuzhausen"), "{text}");
    assert!(!text.contains("DB requests") && !text.contains("Deutsche Bahn"), "{text}");
}

// Origin: feature — EFA failure costs only its trams, aac781a (exhaustive tests commit, no PR); data invented
#[tokio::test(flavor = "multi_thread")]
async fn efa_trouble_costs_its_trams_but_not_the_search() {
    let _serial = SERIAL.lock().await;
    for efa in [Efa::Broken, Efa::Off] {
        let stand_in = StandIn::start(efa).await;
        let found = search(&stand_in, &[], true).await.unwrap();
        let text = &found.text;
        let drawn = found.drawn();
        assert!(!drawn.contains("STR 4") && !drawn.contains("Bergstadt Zentrum"), "{drawn}");
        assert!(summary(text).starts_with("earliest arrival 10:30 CET · "), "{text}");
        assert!(found.rides_with("S1 (31103) → Bergstadt Hbf · 08:48 CET (+8) Amsel"), "{drawn}");
        assert!(found.rides_with("ICE 203 → Zielhafen Hbf · 09:30 CET Bergstadt Hbf"), "{drawn}");
        let efa_warnings: Vec<&String> = found.warnings.iter().filter(|w| w.starts_with("EFA ")).collect();
        if efa == Efa::Broken {
            assert!(
                efa_warnings.iter().any(|w| w.starts_with(&format!("EFA {EFA_ORIGIN} → {EFA_HUB}: decoding"))),
                "{:?}",
                found.warnings
            );
            assert!(text.contains(" EFA requests"), "{text}");
        } else {
            assert!(efa_warnings.is_empty(), "{:?}", found.warnings);
            assert_eq!(stand_in.requests("efa"), Vec::<String>::new());
            assert!(!text.contains("EFA requests"), "{text}");
        }
    }
}

// Origin: feature — Transitous asked in slices over the time box, 027e6bb (PR #148); data invented
#[tokio::test(flavor = "multi_thread")]
async fn transitous_is_asked_for_the_departures_the_box_can_hold_in_slices() {
    let _serial = SERIAL.lock().await;
    let stand_in = StandIn::start(Efa::Working).await;
    // Fresh: no cached answer hides a request asked twice (hunter review on PR #148).
    search(&stand_in, &["--extra-hours", "0", "--fresh"], true).await.unwrap();
    let plans = stand_in.requests("motis plan");
    // Sent in parallel: in any order; each once.
    let asked = |from: &str, to: &str| -> Vec<String> {
        let prefix = format!("motis plan {from} {to} ");
        let mut asked: Vec<String> = plans.iter().filter_map(|p| p.strip_prefix(&prefix)).map(str::to_owned).collect();
        asked.sort();
        asked
    };
    let slices = |hours: &[&str]| -> Vec<String> { hours.iter().map(|h| format!("{} 3600", iso(berlin(h)))).collect() };
    // The planner's earliest arrival is 10:30, its shortest trip 2h05: with
    // no tolerance and the hour's margin, nothing leaving after 09:25 can be
    // in the box. Asked an hour per request: each slice keeps its own best departures.
    assert_eq!(asked(AMSEL.id, ZIELHAFEN.id), slices(&["08:00", "09:00"]), "{plans:#?}");
    // Onward from the hub: from 08:00 (two hours before the earliest arrival
    // there, 08:40, but not before the search) to three hours after the latest
    // (09:06 → 12:06).
    assert_eq!(asked(BERGSTADT.id, ZIELHAFEN.id), slices(&["08:00", "09:00", "10:00", "11:00", "12:00"]), "{plans:#?}");
}

/// Arriving by a time, the planner is asked for what arrives by then; the
/// departures searched run from its latest departure (08:40 for 10:45) less
/// the tolerance and the hour's margin until the time less its shortest trip.
/// That first answer is another question (`arriveBy`) than the slices: each
/// is asked once, fresh too (hunter review on PR #148).
/// Origin: feature — arrive-by mode asks Transitous what arrives by then, 027e6bb (PR #148); data invented
#[tokio::test(flavor = "multi_thread")]
async fn arriving_by_a_time_transitous_is_asked_what_arrives_by_then() {
    let _serial = SERIAL.lock().await;
    let stand_in = StandIn::start(Efa::Working).await;
    let by = at("10:50");
    let args = ["--at", &by, "--arrive-by", "--extra-hours", "0", "--fresh"];
    let found = search(&stand_in, &args, true).await.unwrap();
    let plans = stand_in.requests("motis plan");
    let arriving = format!("motis plan arriving {} {} {} 3600", AMSEL.id, ZIELHAFEN.id, iso(berlin("10:50")));
    assert_eq!(plans.iter().filter(|p| **p == arriving).count(), 1, "{plans:#?}");
    let prefix = format!("motis plan {} {} ", AMSEL.id, ZIELHAFEN.id);
    let mut slices: Vec<&str> = plans.iter().filter_map(|p| p.strip_prefix(&prefix)).collect();
    slices.sort_unstable();
    let expected: Vec<String> = ["07:40", "08:40"].iter().map(|h| format!("{} 3600", iso(berlin(h)))).collect();
    assert_eq!(slices, expected, "{plans:#?}");
    // S1 31103 leaves 8 minutes late and still makes ICE 203, arriving 10:49.
    assert!(
        found.text.contains("arriving by Tue 3 Nov 2026, 10:50 CET · latest departure 08:48 CET"),
        "{}",
        found.text
    );
}

// Origin: feature — unknown station fails the search, aac781a (exhaustive tests commit, no PR); data invented
#[tokio::test(flavor = "multi_thread")]
async fn unknown_station_fails_the_search() {
    let _serial = SERIAL.lock().await;
    let stand_in = StandIn::start(Efa::Working).await;
    let mut args = args(&[]);
    args.to = "Atlantis".to_owned();
    let error = search::run(&args, &stand_in.endpoints(), keys(true), plot_page(Sketch::default()), &|_| {})
        .await
        .err()
        .expect("no such station");
    assert!(format!("{error:#}").starts_with("no stop named like \"Atlantis\" found"), "{error:#}");
}

// Origin: feature — search runs on a current-thread runtime (no panic paths), e51b80d (no PR); data invented
#[tokio::test(flavor = "current_thread")]
async fn search_runs_on_a_current_thread_runtime() {
    let _serial = SERIAL.lock().await;
    let stand_in = StandIn::start(Efa::Working).await;
    let stages = Mutex::new(Vec::new());
    let events = |event: Event<'_>| {
        if let Event::Stage(s) = event {
            stages.lock().unwrap().push(s.to_owned());
        }
    };
    let outcome = search::run(&args(&[]), &stand_in.endpoints(), keys(true), plot_page(Sketch::default()), &events)
        .await
        .unwrap();
    assert!(matches!(outcome, search::Outcome::Plot(_)), "no plot");
    let stages = stages.into_inner().unwrap();
    assert_eq!(
        stages.iter().rev().take(2).collect::<Vec<_>>(),
        ["Drawing the plot", "Finding what the connections use"]
    );
}

// Origin: feature — out-of-range limits fail before asking (no panic paths), e51b80d (no PR); data invented
#[tokio::test(flavor = "multi_thread")]
async fn out_of_range_limits_set_in_code_fail_the_search_before_asking() {
    let _serial = SERIAL.lock().await;
    let stand_in = StandIn::start(Efa::Working).await;
    let mut missed = args(&[]);
    missed.missed_by = i64::MAX;
    let mut extra = args(&[]);
    extra.extra_hours = f64::INFINITY;
    for (args, option) in [(missed, "--missed-by"), (extra, "--extra-hours")] {
        let error = search::run(&args, &stand_in.endpoints(), keys(false), plot_page(Sketch::default()), &|_| {})
            .await
            .err()
            .expect("out of range");
        assert!(format!("{error:#}").starts_with(option), "{error:#}");
    }
}

// Origin: feature — plot draws the trains as they ride, 4d9e0c0 (PR #142); data invented
#[tokio::test(flavor = "multi_thread")]
async fn the_plot_draws_the_trains_as_they_ride() {
    let _serial = SERIAL.lock().await;
    let stand_in = StandIn::start(Efa::Working).await;
    let found = search(&stand_in, &[], true).await.unwrap();
    let data = &found.data;
    assert_eq!(data["title"], "Amsel → Zielhafen Hbf");

    let names: Vec<&str> = data["names"].as_array().unwrap().iter().map(|n| n.as_str().unwrap()).collect();
    let trips: Vec<&str> = data["trips"].as_array().unwrap().iter().map(|t| t.as_str().unwrap()).collect();
    let pieces: Vec<&Value> = data["network"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| &data["pieces"][usize::try_from(i.as_u64().unwrap()).unwrap()])
        .collect();
    let minute = |hhmm: &str| json!(berlin(hhmm).as_second().div_euclid(60));
    let point = |p: &Value| (p[0].clone(), names[usize::try_from(p[1].as_u64().unwrap()).unwrap()]);
    let points = |p: &Value| p["pts"].as_array().unwrap().iter().map(point).collect::<Vec<_>>();

    // The walk runs from the tram stop to the station in 8 minutes, from the tram's arrival.
    let walks: Vec<_> = pieces.iter().filter(|p| p["kind"] == "walk").map(|p| points(p)).collect();
    let from_tram = [(minute("08:41"), "Bergstadt Zentrum"), (minute("08:49"), "Bergstadt Hbf")];
    assert!(walks.iter().any(|w| *w == from_tram), "{walks:?}");
    for ride in pieces.iter().filter(|p| p["kind"] == "ride") {
        let label = trips[usize::try_from(ride["trip"].as_u64().unwrap()).unwrap()];
        assert!(ride["info"].as_str().unwrap().starts_with(label), "{ride} vs {label}");
    }

    // Live times in the drawing: ICE 203 reaches Zielhafen at 10:49, not 10:45.
    let ice = pieces.iter().find(|p| p["info"].as_str().unwrap().starts_with("ICE 203")).unwrap();
    let ice = points(ice);
    assert_eq!(ice.first(), Some(&(minute("09:30"), "Bergstadt Hbf")));
    assert_eq!(ice.last(), Some(&(minute("10:49"), "Zielhafen Hbf")));
}

// ---------------------------------------------------------------------------
// The web front end

/// The finished job's status. Searches here take about a second; giving up
/// after 10 s fails a job that never finishes well within the mutation tests'
/// 20 s timeout.
async fn wait_until_done(http: &reqwest::Client, status_url: &str) -> Value {
    let poll = async {
        loop {
            let status: Value = http.get(status_url).send().await.unwrap().json().await.unwrap();
            if status["done"] == true {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), poll)
        .await
        .unwrap_or_else(|_| panic!("search behind {status_url} didn't finish"))
}

/// A search started from form values: its link (the page showing it), where
/// its status is polled, and the raw query.
struct Started {
    link: String,
    status: String,
    query: String,
}

/// Starts a search from form values by opening its link, which shows its progress.
async fn start_search(http: &reqwest::Client, site: &str, form: &[(&str, &str)]) -> Started {
    let mut url = reqwest::Url::parse(&format!("{site}/search")).unwrap();
    url.query_pairs_mut().extend_pairs(form);
    let query = url.query().unwrap().to_owned();
    let response = http.get(url.clone()).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::OK, "{form:?}");
    let data = testkit::embedded_json(&response.text().await.unwrap(), "data");
    let status = data["status"].as_str().unwrap_or_else(|| panic!("no progress page: {data}"));
    Started { link: url.to_string(), status: format!("{site}{status}"), query }
}

// Origin: feature — web front end runs a search to its plot, aac781a (exhaustive tests commit, no PR); data invented
#[tokio::test(flavor = "multi_thread")]
async fn web_front_end_runs_a_search_to_its_plot() {
    let _serial = SERIAL.lock().await;
    let stand_in = StandIn::start(Efa::Working).await;
    let router = crate::serve::test_router(1, stand_in.endpoints(), fake_keys).unwrap();
    let site = testkit::serve(router).await;
    let http = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap();

    let form = http.get(format!("{site}/")).send().await.unwrap().text().await.unwrap();
    let spec = testkit::embedded_json(&form, "spec");
    assert_eq!(spec["error"], Value::Null);
    // The user's zone, not the server's or the stations': 08:00 in Berlin is 02:00 in New York.
    let Started { link, status: status_url, query } = start_search(
        &http,
        &site,
        &[
            ("from", "Amsel"),
            ("to", "Zielhafen Hbf"),
            ("at", &format!("{}T02:00", day())),
            ("time_zone", "America/New_York"),
            ("extra_hours", "1"),
        ],
    )
    .await;

    let status = wait_until_done(&http, &status_url).await;
    assert_eq!(status["error"], Value::Null, "{status}");
    let back = format!("/?{query}");
    assert_eq!(status["back"], back.as_str());
    let log: Vec<&str> = status["log"].as_array().unwrap().iter().map(|l| l.as_str().unwrap()).collect();
    for stage in ["Finding stations", "Finding what the connections use", "Drawing the plot", "Done"] {
        assert!(log.iter().any(|l| l.ends_with(stage)), "{stage} missing in {log:#?}");
    }
    // The server's credentials were used: DB's live data is in the plot.
    assert!(!log.iter().any(|l| l.contains("warning")), "{log:#?}");
    // The job ran on a runtime worker, yet cached in this test's directory,
    // where StandIn clears the corridor's DB plans.
    let mine = crate::cache::root().unwrap();
    assert!(mine.join("db-plan").is_dir(), "nothing cached under {}", mine.display());

    // The same link, now that the search is done: its plot.
    let plot = http.get(&link).send().await.unwrap();
    assert_eq!(plot.status(), StatusCode::OK);
    let data = testkit::embedded_json(&plot.text().await.unwrap(), "data");
    assert_eq!(data["back"], back.as_str());
    assert_eq!(data["tz"], "America/New_York", "the plot's time axis");
    let subtitle = data["subtitle"].as_str().unwrap();
    assert!(subtitle.starts_with("departing after Tue 3 Nov 2026, 02:00 EST · "), "{data}");
    assert!(subtitle.ends_with(" · earliest arrival 04:30 EST · up to 1h00 later"), "{subtitle}");
    // Times in the user's zone: ICE 203 at 10:49 in Berlin.
    let pieces = data["pieces"].as_array().unwrap();
    assert!(pieces.iter().any(|p| p["info"].as_str().unwrap().ends_with("04:49 EST (+4) Zielhafen Hbf")), "{data}");
    // The back link brings the form up with the same values.
    let again = http.get(format!("{site}{back}")).send().await.unwrap().text().await.unwrap();
    let values = &testkit::embedded_json(&again, "spec")["values"];
    assert_eq!((values["from"].as_str(), values["to"].as_str()), (Some("Amsel"), Some("Zielhafen Hbf")));
    assert_eq!(values["time_zone"], "America/New_York");
}

// Origin: feature — web front end reports bad input, aac781a (exhaustive tests commit, no PR); data invented
#[tokio::test(flavor = "multi_thread")]
async fn web_front_end_reports_bad_input() {
    let _serial = SERIAL.lock().await;
    let stand_in = StandIn::start(Efa::Working).await;
    let router = crate::serve::test_router(1, stand_in.endpoints(), fake_keys).unwrap();
    let site = testkit::serve(router).await;
    let http = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap();

    // Invalid options: the form again, with the error naming the field and the values entered.
    let mut url = reqwest::Url::parse(&format!("{site}/search")).unwrap();
    url.query_pairs_mut().extend_pairs([("from", "Amsel"), ("to", "Zielhafen Hbf"), ("extra_hours", "soon")]);
    let response = http.get(url).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let spec = testkit::embedded_json(&response.text().await.unwrap(), "spec");
    let error = spec["error"].as_str().unwrap_or_else(|| panic!("no error in {spec}"));
    assert!(error.contains("'soon'") && error.contains("\"Extra hours\""), "{error}");
    assert_eq!(spec["values"]["extra_hours"], "soon");

    // An unknown station fails the search; the status says why and there is no plot.
    let start = start_at();
    let started = start_search(
        &http,
        &site,
        &[("from", "Atlantis"), ("to", "Zielhafen Hbf"), ("at", &start), ("time_zone", "Europe/Berlin")],
    )
    .await;
    let status = wait_until_done(&http, &started.status).await;
    let error = status["error"].as_str().unwrap_or_else(|| panic!("no error in {status}"));
    assert!(error.starts_with("no stop named like \"Atlantis\""), "{error}");
    assert!(status["log"].as_array().unwrap().iter().any(|l| l.as_str().unwrap().ends_with("Failed")), "{status}");
    let again = testkit::embedded_json(&http.get(&started.link).send().await.unwrap().text().await.unwrap(), "data");
    assert!(again["status"].is_string(), "the failed search runs again: {again}");
    wait_until_done(&http, &format!("{site}{}", again["status"].as_str().unwrap())).await;

    // Nothing runs: no plot, and the status carries the report saying so.
    let afternoon = at("14:00");
    let started = start_search(
        &http,
        &site,
        &[("from", "Amsel"), ("to", "Zielhafen Hbf"), ("at", &afternoon), ("time_zone", "Europe/Berlin")],
    )
    .await;
    let status = wait_until_done(&http, &started.status).await;
    assert_eq!(status["error"], Value::Null, "{status}");
    let report = status["no_connection"].as_str().unwrap_or_else(|| panic!("no report in {status}"));
    assert!(report.ends_with("\nNo connection found.\n"), "{report}");
}

// ---------------------------------------------------------------------------
// Fallbacks, nothing found, and the search's own remarks

// Origin: feature — fallbacks of missed changes drawn in the network, 4d9e0c0 (PR #142); data invented
#[tokio::test(flavor = "multi_thread")]
async fn the_fallbacks_of_missed_changes_are_drawn() {
    let _serial = SERIAL.lock().await;
    let stand_in = StandIn::with_regional().await;
    // Half an hour: S1 31101 or S1 31103 (missing it by 2) to ICE 101 (10:30), or to ICE 203 (10:49).
    let found = search(&stand_in, &["--extra-hours", "0.5"], true).await.unwrap();
    assert_eq!(summary(&found.text), "earliest arrival 10:30 CET · up to 30m later", "{}", found.text);
    // RE 4711 arrives too late for any connection (11:10), but is what is
    // left at Bergstadt once ICE 101 is missed, within half an hour of ICE 203
    // from there: drawn for the page to offer it.
    assert!(
        found.rides().contains(&"RE 4711 → Zielhafen Hbf · 09:15 CET Bergstadt Hbf → 11:10 CET Zielhafen Hbf"),
        "{}",
        found.drawn()
    );
    // Without the regional train, nothing else is drawn.
    let without = StandIn::start(Efa::Working).await;
    let found = search(&without, &["--extra-hours", "0.5"], true).await.unwrap();
    let mut rides = found.rides();
    rides.sort_unstable();
    assert_eq!(
        rides,
        [
            "ICE 101 → Zielhafen Hbf · 09:10 CET Bergstadt Hbf → 10:30 CET Zielhafen Hbf",
            "ICE 203 → Zielhafen Hbf · 09:30 CET Bergstadt Hbf → 10:49 CET (+4) Zielhafen Hbf",
            "S1 (31101) → Bergstadt Hbf · 08:10 CET Amsel → 08:40 CET Bergstadt Hbf",
            "S1 (31103) → Bergstadt Hbf · 08:48 CET (+8) Amsel → 09:12 CET (+6) Bergstadt Hbf",
            "STR 4 → Bergstadt Zentrum · 08:05 CET Amsel → 08:41 CET Bergstadt Zentrum",
        ]
    );
}

// Origin: feature — nothing running is reported without a plot, aac781a (exhaustive tests commit, no PR); data invented
#[tokio::test(flavor = "multi_thread")]
async fn nothing_running_is_reported_without_a_plot() {
    let _serial = SERIAL.lock().await;
    let stand_in = StandIn::start(Efa::Working).await;
    let afternoon = at("14:00");
    let found = search(&stand_in, &["--at", &afternoon], true).await.unwrap();
    let text = &found.text;
    assert!(found.data.is_null(), "plot of nothing");
    // The time given is printed in --time-zone.
    assert!(text.starts_with("Amsel → Zielhafen Hbf, departing after Tue 3 Nov 2026, 14:00 CET\n"), "{text}");
    assert!(text.ends_with("\n\nNo connection found.\n"), "{text}");
    assert!(!text.contains("earliest arrival") && !text.contains("Data:"), "{text}");
}

// Origin: feature — Trafikverket asked only for searches through Sweden, 8148ecc (no PR); data invented
#[tokio::test(flavor = "multi_thread")]
async fn trafikverket_only_looks_whether_a_search_passes_through_sweden() {
    let _serial = SERIAL.lock().await;
    let stand_in = StandIn::start(Efa::Working).await;
    let sweden = testkit::TvWorld::new(vec![("G", "Göteborg C", "SE", 57.709, 11.974)], Vec::new());
    let endpoints = Endpoints { trafikverket_api: testkit::serve_trafikverket(&sweden).await, ..stand_in.endpoints() };
    let with_key = || Keys { db: Some(credentials()), trafikverket: Some("key".to_owned()) };
    let found = searched(
        search::run(&args(&[]), &endpoints, with_key(), plot_page(Sketch::default()), &|_| {}).await.unwrap(),
        Vec::new(),
    );
    // The station list (cached from now on) says this German search doesn't: no board asked, no credit.
    assert_eq!(sweden.log(), ["stations"]);
    assert!(found.text.contains(", 1 Trafikverket requests"), "{}", found.text);
    assert!(!found.text.contains("Trafikverket open data"), "{}", found.text);

    let without = args(&["--no-trafikverket"]);
    let outcome = search::run(&without, &endpoints, with_key(), plot_page(Sketch::default()), &|_| {});
    let found = searched(outcome.await.unwrap(), Vec::new());
    assert!(!found.text.contains("Trafikverket"), "{}", found.text);
    assert_eq!(sweden.log(), ["stations"]);
}
