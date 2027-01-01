//! Test fixtures: timetables written as small tables of stops and times.
//!
//! ```text
//! let mut b = Builder::new();
//! let ice = b.trip("ICE 1", &[("A", "", "08:00"), ("B", "09:00", "09:02+5"), ("C", "10:00+4", "")]);
//! let tt = b.build("A", "C");
//! ```
//! Times are on 2026-10-24 in UTC; "09:02+5" is planned 09:02, actual 09:07.

#![expect(clippy::arithmetic_side_effects, reason = "fixture times")]

use std::collections::HashSet;

use jiff::{SignedDuration, Timestamp};
use proptest::prelude::*;

use crate::timetable::{Access, Call, CallIdx, Footpath, Station, StationIdx, Time, Timetable, Trip, TripIdx};

/// 2026-10-24 at "HH:MM" UTC.
pub fn at(hhmm: &str) -> Timestamp {
    let (h, m) = hhmm.split_once(':').unwrap_or_else(|| panic!("bad time {hhmm:?}"));
    let (h, m): (i64, i64) = (
        h.parse().unwrap_or_else(|_| panic!("bad hour in {hhmm:?}")),
        m.parse().unwrap_or_else(|_| panic!("bad minute in {hhmm:?}")),
    );
    "2026-10-24T00:00:00Z".parse::<Timestamp>().unwrap_or_else(|_| panic!("fixed date"))
        + SignedDuration::from_mins(h * 60 + m)
}

/// "HH:MM" (on time) or "HH:MM+N" / "HH:MM-N" (N minutes late / early); "" is none.
pub fn time(s: &str) -> Option<Time> {
    if s.is_empty() {
        return None;
    }
    let (planned, delay) = s.find(['+', '-']).map_or((s, 0), |i| {
        let (planned, delay) = s.split_at(i);
        (planned, delay.parse::<i64>().unwrap_or_else(|_| panic!("bad delay in {s:?}")))
    });
    let planned = at(planned);
    Some(Time { planned, actual: planned + SignedDuration::from_mins(delay) })
}

#[derive(Default)]
pub struct Builder {
    pub stations: Vec<Station>,
    pub trips: Vec<Trip>,
    pub footpaths: Vec<Footpath>,
}

impl Builder {
    pub fn new() -> Self {
        Self::default()
    }

    /// The station named `name`, added on first use.
    pub fn station(&mut self, name: &str) -> StationIdx {
        if let Some(i) = self.stations.iter().position(|s| s.name == name) {
            return StationIdx(i);
        }
        self.stations.push(Station {
            name: name.to_owned(),
            idents: Vec::new(),
            dhid_eva: None,
            position: None,
            stops: Vec::new(),
        });
        StationIdx(self.stations.len() - 1)
    }

    /// A train calling at `stops` as (station, arrival, departure); returns its index.
    /// Train numbers are the digits of the label ("ICE 774" → 774).
    pub fn trip(&mut self, label: &str, stops: &[(&str, &str, &str)]) -> TripIdx {
        let calls = stops
            .iter()
            .map(|&(name, arrival, departure)| Call {
                starts: None,
                station: self.station(name),
                arrival: time(arrival),
                departure: time(departure),
                cancelled: false,
                from_board: true,
                several_stops: false,
                stop: None,
                access: Access::UNKNOWN,
            })
            .collect();
        let digits: String = label.chars().filter(char::is_ascii_digit).collect();
        self.trips.push(Trip {
            label: label.to_owned(),
            numbers: digits.parse().into_iter().collect(),
            class: None,
            is_train: true,
            operators: Vec::new(),
            headsign: None,
            calls,
            from_planner: false,
        });
        TripIdx(self.trips.len() - 1)
    }

    /// Cancels `trip`'s stop at `station`.
    pub fn cancel(&mut self, trip: TripIdx, station: &str) {
        let s = self.station(station);
        for call in self.trips[trip.0].calls.iter_mut().filter(|c| c.station == s) {
            call.cancelled = true;
        }
    }

    /// Sets what passengers may do at `trip`'s stop at `station`.
    pub fn access(&mut self, trip: TripIdx, station: &str, access: Access) {
        let s = self.station(station);
        for call in self.trips[trip.0].calls.iter_mut().filter(|c| c.station == s) {
            call.access = access;
        }
    }

    /// A walk of `minutes` from `from` to `to` (one way).
    pub fn walk(&mut self, from: &str, to: &str, minutes: i64) {
        let (from, to) = (self.station(from), self.station(to));
        self.footpaths.push(Footpath { from, to, duration: SignedDuration::from_mins(minutes) });
    }

    pub fn build(mut self, origin: &str, destination: &str) -> Timetable {
        let (origin, destination) = (self.station(origin), self.station(destination));
        Timetable {
            stations: self.stations,
            trips: self.trips,
            footpaths: self.footpaths,
            origin,
            destination,
            delays_ignored: false,
        }
    }
}

/// The JSON in `<script id="{id}" type="application/json">` of a rendered page.
pub fn embedded_json(html: &str, id: &str) -> serde_json::Value {
    let open = format!("<script id=\"{id}\" type=\"application/json\">");
    let (_, rest) = html.split_once(&open).unwrap_or_else(|| panic!("no {open} in page"));
    let (json, _) = rest.split_once("</script>").unwrap_or_else(|| panic!("unclosed {open}"));
    serde_json::from_str(json.trim()).unwrap_or_else(|e| panic!("embedded JSON in {open}: {e}"))
}

/// What a sketch drew, in order.
pub type Drawn = std::sync::Arc<std::sync::Mutex<Vec<crate::sketch::Item>>>;

/// A sketch keeping what is drawn on it.
pub fn recording() -> (crate::sketch::Sketch, Drawn) {
    let drawn = Drawn::default();
    let sink = drawn.clone();
    (crate::sketch::Sketch::new(move |item| sink.lock().unwrap().push(item)), drawn)
}

/// Takes what was drawn so far.
pub fn taken(drawn: &Drawn) -> Vec<crate::sketch::Item> {
    std::mem::take(&mut *drawn.lock().unwrap())
}

/// Serves `router` on a free local port; returns its base URL ("http://127.0.0.1:port").
pub async fn serve(router: axum::Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    format!("http://{addr}")
}

/// How [`serve_faulty`] fails the first connections.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// Closed without an answer.
    Drop,
    /// Answered with a body one byte shorter than announced, then closed.
    Truncate,
}

/// A server that closes the first `drops` connections without answering
/// (transport errors), then answers every request with `status` ("200 OK") and
/// `body`. Returns its base URL and the number of connections accepted so far.
pub async fn serve_dropping(
    drops: usize,
    status: &'static str,
    body: &'static str,
) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    serve_faulty(Fault::Drop, drops, status, body).await
}

/// A server that fails the first `faults` connections with `fault`, then
/// answers every request with `status` ("200 OK") and `body`. Returns its base
/// URL and the number of connections accepted so far.
pub async fn serve_faulty(
    fault: Fault,
    faults: usize,
    status: &'static str,
    body: &'static str,
) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    use std::sync::atomic::Ordering;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let accepted = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = accepted.clone();
    tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let failing = counter.fetch_add(1, Ordering::SeqCst) < faults;
            if failing && fault == Fault::Drop {
                drop(socket);
                continue;
            }
            let missing = usize::from(failing);
            tokio::spawn(async move {
                let mut request = Vec::new();
                let mut buf = [0u8; 1024];
                while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                    match socket.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => request.extend_from_slice(&buf[..n]),
                    }
                }
                let length = body.len() + missing;
                let response =
                    format!("HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}");
                socket.write_all(response.as_bytes()).await.ok();
            });
        }
    });
    (format!("http://{addr}"), accepted)
}

/// What `usable` draws, sorted: "RE 1 A-C" per run of a train (labels and
/// station names), "walk C-D 08:40" per walk (when it starts), "wait B
/// 08:30-08:40" per wait.
pub fn drawn(tt: &Timetable, usable: &crate::usable::Usable) -> Vec<String> {
    let name = |s: StationIdx| tt.stations[s.0].name.as_str();
    let hm = |t: Timestamp| t.strftime("%H:%M").to_string();
    let mut out: Vec<String> = usable
        .rides
        .iter()
        .map(|r| {
            let t = &tt.trips[r.trip.0];
            format!("{} {}-{}", t.label, name(t.calls[r.from.0].station), name(t.calls[r.to.0].station))
        })
        .collect();
    out.extend(usable.walks.iter().map(|w| {
        let fp = &tt.footpaths[w.footpath.0];
        format!("walk {}-{} {}", name(fp.from), name(fp.to), hm(w.start))
    }));
    out.extend(usable.waits.iter().map(|w| format!("wait {} {}-{}", name(w.station), hm(w.from), hm(w.to))));
    out.sort();
    out
}

/// The trains every connection leaving at `after` or later rides, within a
/// generous box (arriving up to twelve hours after the earliest arrival), as
/// "RE 1 A-C" per run.
pub fn ridden(tt: &Timetable, after: &str) -> Vec<String> {
    use crate::reach::{At, Limits, Network, connections};
    let limits =
        Limits { at: At::Departure(at(after)), extra: SignedDuration::from_hours(12), missed_by: SignedDuration::ZERO };
    let Some(found) = connections(&Network::new(tt).unwrap(), &limits).unwrap() else { return Vec::new() };
    drawn(tt, &found.pieces.usable())
        .into_iter()
        .filter(|d| !d.starts_with("walk ") && !d.starts_with("wait "))
        .collect()
}

/// Transitous's ident for a station, by its stop id.
pub fn transitous_id(id: &str) -> crate::timetable::Ident {
    crate::timetable::Ident { source: crate::motis::SOURCE, id: id.to_owned(), name: None }
}

/// FLX 1236 as DB boards know it: Frankfurt Süd and Hamburg Hbf only;
/// Transitous knows Frankfurt Süd.
pub fn flx_1236() -> Timetable {
    let mut b = Builder::new();
    b.trip("FLX 1236", &[("Frankfurt Süd", "06:55", "06:58"), ("Hamburg Hbf", "13:21", "")]);
    b.trip("ICE 76", &[("Frankfurt Süd", "", "06:54"), ("Hamburg Hbf", "10:31", "")]);
    let mut tt = b.build("Frankfurt Süd", "Hamburg Hbf");
    tt.stations[0].idents.push(transitous_id("de-DELFI_de:06412:912_G"));
    tt
}

/// The train labelled `label` ridden from station `from` to station `to`.
pub fn run(tt: &Timetable, label: &str, from: &str, to: &str) -> crate::usable::RideRun {
    let trip = tt.trips.iter().position(|t| t.label == label).unwrap_or_else(|| panic!("no trip {label}"));
    let call = |name: &str| {
        let k = tt.trips[trip]
            .calls
            .iter()
            .position(|c| tt.stations[c.station.0].name == name)
            .unwrap_or_else(|| panic!("{label} doesn't call at {name}"));
        CallIdx(k)
    };
    crate::usable::RideRun { trip: TripIdx(trip), from: call(from), to: call(to) }
}

/// Set in the child process of [`rerun_with_env`].
const CHILD: &str = "UMSTIEG_TEST_CHILD";

/// Whether this is the child process of [`rerun_with_env`]: the test then checks
/// what depends on the environment.
pub fn in_child() -> bool {
    std::env::var_os(CHILD).is_some()
}

/// Runs the test `path` (e.g. `db::tests::name`) alone in a child process with
/// a clean environment plus `env`, in an empty working directory, and fails
/// unless it ran and passed. Tests can't set variables themselves: they share
/// the process, and `unsafe_code` is forbidden.
pub fn rerun_with_env(path: &str, env: &[(&str, &std::ffi::OsStr)]) {
    let exe = std::env::current_exe().unwrap_or_else(|e| panic!("test binary: {e}"));
    let cwd = tempfile::tempdir().unwrap_or_else(|e| panic!("temporary directory: {e}"));
    let output = std::process::Command::new(exe)
        .args([path, "--exact", "--test-threads=1"])
        .env_clear()
        .env(CHILD, "1")
        .envs(env.iter().copied())
        .current_dir(cwd.path())
        .output()
        .unwrap_or_else(|e| panic!("running {path}: {e}"));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{path} failed in the child:\n{stdout}\n{stderr}");
    assert!(stdout.contains("1 passed"), "{path} didn't run in the child:\n{stdout}");
}

// ---- random small timetables, for property tests ----

#[derive(Debug, Clone)]
pub struct StopSpec {
    station: usize,
    /// Minutes to the next stop.
    run: i64,
    dwell: i64,
    delay: i64,
    cancelled: bool,
    /// 0: no arrival time, 1: no departure time (stops in the middle only).
    missing: u8,
}

#[derive(Debug, Clone)]
pub struct Spec {
    pub stations: usize,
    pub trips: Vec<(i64, Vec<StopSpec>)>,
    pub walks: Vec<(usize, usize, i64)>,
}

/// 3–5 stations, origin `S0`, destination the last; 2–14 trains of 2–5 stops
/// with delays (catching up too, but never running backwards) and up to 4
/// walks. `gaps`: stops may be cancelled or lack a time; `origin_mid_trip`:
/// trains may call at the origin after their first stop.
pub fn spec(gaps: bool, origin_mid_trip: bool) -> impl Strategy<Value = Spec> {
    (3usize..=5)
        .prop_flat_map(move |n| {
            let stop = (0..n, 0i64..=30, 0i64..=4, -5i64..=15, prop::bool::weighted(0.12), 0u8..10).prop_map(
                move |(station, run, dwell, delay, cancelled, missing)| StopSpec {
                    station,
                    run,
                    dwell,
                    delay,
                    cancelled: cancelled && gaps,
                    missing: if gaps { missing } else { u8::MAX },
                },
            );
            let trip = (0i64..=90, prop::collection::vec(stop, 2..=5));
            (Just(n), prop::collection::vec(trip, 2..=14), prop::collection::vec((0..n, 0..n, 1i64..=15), 0..=4))
        })
        .prop_map(move |(stations, trips, walks)| {
            let trips = trips
                .into_iter()
                .map(|(start, stops)| {
                    let mut seen = HashSet::new();
                    let stops: Vec<StopSpec> = stops
                        .into_iter()
                        .enumerate()
                        .filter(|(i, s)| origin_mid_trip || *i == 0 || s.station != 0)
                        .map(|(_, s)| s)
                        .filter(|s| seen.insert(s.station))
                        .collect();
                    (start, stops)
                })
                .filter(|(_, stops)| stops.len() >= 2)
                .collect();
            Spec { stations, trips, walks: walks.into_iter().filter(|&(a, b, _)| a != b).collect() }
        })
}

pub fn timetable(spec: &Spec) -> Timetable {
    let mut b = Builder::new();
    for s in 0..spec.stations {
        b.station(&format!("S{s}"));
    }
    for (k, (start, stops)) in spec.trips.iter().enumerate() {
        let mut planned = at("08:00") + SignedDuration::from_mins(*start);
        let mut live = planned;
        let last = stops.len() - 1;
        let mut calls = Vec::new();
        for (i, stop) in stops.iter().enumerate() {
            let mut time = |planned: Timestamp| {
                live = live.max(planned + SignedDuration::from_mins(stop.delay));
                Time { planned, actual: live }
            };
            let arrival = (i > 0).then(|| time(planned));
            planned += SignedDuration::from_mins(stop.dwell);
            let departure = (i < last).then(|| time(planned));
            planned += SignedDuration::from_mins(stop.run);
            let middle = i > 0 && i < last;
            calls.push(Call {
                starts: None,
                station: StationIdx(stop.station),
                arrival: arrival.filter(|_| !(middle && stop.missing == 0)),
                departure: departure.filter(|_| !(middle && stop.missing == 1)),
                cancelled: stop.cancelled,
                from_board: true,
                several_stops: false,
                stop: None,
                access: Access::UNKNOWN,
            });
        }
        b.trips.push(Trip {
            label: format!("T{k}"),
            numbers: Vec::new(),
            class: None,
            is_train: true,
            operators: Vec::new(),
            headsign: None,
            calls,
            from_planner: false,
        });
    }
    for &(from, to, minutes) in &spec.walks {
        b.footpaths.push(Footpath {
            from: StationIdx(from),
            to: StationIdx(to),
            duration: SignedDuration::from_mins(minutes),
        });
    }
    let destination = format!("S{}", spec.stations - 1);
    b.build("S0", &destination)
}

// ---------------------------------------------------------------- Trafikverket stand-in

/// A station of the Trafikverket stand-in: (signature, name, country, lat, lon).
pub type TvStation = (&'static str, &'static str, &'static str, f64, f64);

/// A train run of the Trafikverket stand-in: number, product ("" none),
/// traffic ("Tåg", "Pendeltåg", "Buss") and stops (signature, arrival,
/// departure) in testkit times ("09:02+5"; "" none).
pub struct TvRun {
    pub ident: &'static str,
    pub product: &'static str,
    pub traffic: &'static str,
    pub stops: Vec<(&'static str, &'static str, &'static str)>,
}

/// The day every stand-in run starts, as Trafikverket writes it.
pub const TV_DATE: &str = "2026-10-24T00:00:00.000+02:00";

/// What the Trafikverket stand-in knows, and the requests it answered
/// ("stations", "published 2026-10-24", "board G", "runs 319,1036").
pub struct TvWorld {
    pub stations: Vec<TvStation>,
    pub runs: Vec<TvRun>,
    /// The last day published ("2026-10-24"); `None`: every day, if any run.
    pub last_published: Option<&'static str>,
    pub log: std::sync::Mutex<Vec<String>>,
}

impl TvWorld {
    pub fn new(stations: Vec<TvStation>, runs: Vec<TvRun>) -> std::sync::Arc<Self> {
        Self::published_until(stations, runs, None)
    }

    /// A world whose runs are published up to `last` ("2026-10-24") only.
    pub fn published_until(
        stations: Vec<TvStation>,
        runs: Vec<TvRun>,
        last: Option<&'static str>,
    ) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self { stations, runs, last_published: last, log: std::sync::Mutex::new(Vec::new()) })
    }

    pub fn log(&self) -> Vec<String> {
        self.log.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    fn announcements(&self) -> Vec<(&TvRun, &'static str, &'static str, Time)> {
        self.runs
            .iter()
            .flat_map(|run| {
                run.stops.iter().flat_map(move |&(sig, arr, dep)| {
                    [("Ankomst", arr), ("Avgang", dep)]
                        .into_iter()
                        .filter_map(move |(activity, t)| Some((run, sig, activity, time(t)?)))
                })
            })
            .collect()
    }
}

/// Every `value="…"` following `name="<name>"` in a request body.
fn tv_values(body: &str, name: &str) -> Vec<String> {
    let marker = format!("name=\"{name}\" value=\"");
    body.match_indices(&marker)
        .filter_map(|(i, _)| {
            let rest = body.get(i + marker.len()..)?;
            Some(rest.split('"').next()?.to_owned())
        })
        .collect()
}

async fn tv_answer(axum::extract::State(world): axum::extract::State<std::sync::Arc<TvWorld>>, body: String) -> String {
    let note = |line: String| world.log.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(line);
    if !body.contains("authenticationkey=\"key\"") {
        return r#"{"RESPONSE":{"RESULT":[{"ERROR":{"SOURCE":"Security","MESSAGE":"Invalid authentication"}}]}}"#
            .to_owned();
    }
    if body.contains("objecttype=\"TrainStation\"") {
        note("stations".to_owned());
        let stations: Vec<serde_json::Value> = world
            .stations
            .iter()
            .map(|&(sig, name, country, lat, lon)| {
                serde_json::json!({
                    "LocationSignature": sig, "AdvertisedLocationName": name, "CountryCode": country,
                    "Geometry": { "WGS84": format!("POINT ({lon} {lat})") },
                })
            })
            .collect();
        return serde_json::json!({ "RESPONSE": { "RESULT": [{ "TrainStation": stations }] } }).to_string();
    }
    let idents = tv_values(&body, "AdvertisedTrainIdent");
    let signature = tv_values(&body, "LocationSignature").into_iter().next();
    // A board's span: from the first time given, until the second.
    let span = tv_values(&body, "AdvertisedTimeAtLocation");
    let parse = |k: usize| span.get(k).and_then(|t| t.parse::<Timestamp>().ok());
    let (from, until) = (parse(0), parse(1));
    // Whether a day is published (runs starting on it, none asked by
    // number): a world with runs has published every day up to its last.
    let published = tv_values(&body, "ScheduledDepartureDateTime").into_iter().next().filter(|_| idents.is_empty());
    if let Some(day) = &published {
        note(format!("published {}", day.get(..10).unwrap_or_default()));
    } else if idents.is_empty() {
        note(format!("board {}", signature.clone().unwrap_or_default()));
    } else {
        note(format!("runs {}", idents.join(",")));
    }
    let announcements: Vec<serde_json::Value> = world
        .announcements()
        .into_iter()
        .filter(|(run, sig, _, t)| match &published {
            Some(day) => world.last_published.is_none_or(|last| day.get(..10).is_some_and(|d| d <= last)),
            None if idents.is_empty() => {
                signature.as_deref() == Some(*sig)
                    && from.is_none_or(|f| t.planned >= f)
                    && until.is_none_or(|u| t.planned < u)
            }
            None => idents.iter().any(|i| i == run.ident),
        })
        .map(|(run, sig, activity, t)| {
            let mut a = serde_json::json!({
                "AdvertisedTrainIdent": run.ident, "ScheduledDepartureDateTime": TV_DATE,
                "LocationSignature": sig, "ActivityType": activity,
                "AdvertisedTimeAtLocation": t.planned.to_string(),
                "Canceled": false,
                "TypeOfTraffic": [{ "Code": "x", "Description": run.traffic }],
            });
            if !run.product.is_empty() {
                a["ProductInformation"] = serde_json::json!([{ "Code": "p", "Description": run.product }]);
            }
            if t.actual != t.planned {
                a["EstimatedTimeAtLocation"] = serde_json::json!(t.actual.to_string());
            }
            a
        })
        .collect();
    serde_json::json!({ "RESPONSE": { "RESULT": [{ "TrainAnnouncement": announcements }] } }).to_string()
}

/// Serves `world` as Trafikverket's API; returns its URL. The key is "key".
pub async fn serve_trafikverket(world: &std::sync::Arc<TvWorld>) -> String {
    serve(axum::Router::new().fallback(tv_answer).with_state(world.clone())).await
}

/// Serves recorded answers of Trafikverket's API: the station list as it
/// came, and `announcements` (an answer's) for every board, run and
/// publication query, filtered as the API would. Returns its URL.
pub async fn serve_recorded_trafikverket(stations: &'static str, announcements: &str) -> String {
    let answer: serde_json::Value = serde_json::from_str(announcements).unwrap_or_else(|e| panic!("recording: {e}"));
    let all = answer["RESPONSE"]["RESULT"][0]["TrainAnnouncement"].as_array().cloned().unwrap_or_default();
    let all = std::sync::Arc::new(all);
    let respond = move |body: String| {
        let all = all.clone();
        async move {
            if body.contains("objecttype=\"TrainStation\"") {
                return stations.to_owned();
            }
            let field = |a: &serde_json::Value, name: &str| a[name].as_str().unwrap_or_default().to_owned();
            let instant = |s: &str| s.parse::<Timestamp>().ok();
            let idents = tv_values(&body, "AdvertisedTrainIdent");
            let dates = tv_values(&body, "ScheduledDepartureDateTime");
            let signature = tv_values(&body, "LocationSignature").into_iter().next();
            let span: Vec<Option<Timestamp>> =
                tv_values(&body, "AdvertisedTimeAtLocation").iter().map(|t| instant(t)).collect();
            let (from, until) = (span.first().copied().flatten(), span.get(1).copied().flatten());
            let mut found: Vec<serde_json::Value> = all
                .iter()
                .filter(|a| {
                    let at = instant(&field(a, "AdvertisedTimeAtLocation"));
                    if !idents.is_empty() {
                        let run = (field(a, "AdvertisedTrainIdent"), field(a, "ScheduledDepartureDateTime"));
                        idents.iter().zip(&dates).any(|(i, d)| (i, d) == (&run.0, &run.1))
                    } else if let Some(sig) = &signature {
                        field(a, "LocationSignature") == *sig
                            && from.is_none_or(|f| at.is_some_and(|t| t >= f))
                            && until.is_none_or(|u| at.is_some_and(|t| t < u))
                    } else {
                        dates.iter().any(|d| field(a, "ScheduledDepartureDateTime").get(..10) == d.get(..10))
                    }
                })
                .cloned()
                .collect();
            if body.contains("limit=\"1\"") {
                found.truncate(1);
            }
            serde_json::json!({ "RESPONSE": { "RESULT": [{ "TrainAnnouncement": found }] } }).to_string()
        }
    };
    serve(axum::Router::new().fallback(respond)).await
}

/// A Trafikverket run `ident` of `class` calling at `stops` (signatures)
/// every ten minutes from 08:00, arriving and departing at once.
pub fn tv_run(ident: &str, class: crate::timetable::ProductClass, stops: &[&str]) -> crate::trafikverket::Run {
    let moment = |minute: usize| {
        let planned = at("08:00") + SignedDuration::from_mins(i64::try_from(minute).unwrap() * 10);
        Some(crate::timetable::Moment { planned, live: None, cancelled: false })
    };
    crate::trafikverket::Run {
        key: crate::trafikverket::RunKey { ident: ident.to_owned(), date: String::new() },
        product: None,
        class,
        stops: stops
            .iter()
            .enumerate()
            .map(|(k, sig)| crate::trafikverket::Stop {
                signature: (*sig).to_owned(),
                arrival: moment(k),
                departure: moment(k),
            })
            .collect(),
    }
}

/// Trafikverket stations named by signature, at (lat, lon).
pub fn tv_stations(list: &[(&str, (f64, f64))]) -> Vec<crate::trafikverket::Station> {
    list.iter()
        .map(|&(sig, position)| crate::trafikverket::Station {
            signature: sig.to_owned(),
            name: sig.to_owned(),
            country: "SE".to_owned(),
            position: Some(position),
        })
        .collect()
}
