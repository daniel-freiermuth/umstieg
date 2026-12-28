//! Trafikverket's open API: announcements of every train at Swedish stations,
//! planned, forecast and actual. The source of truth for trains in Sweden, as
//! DB's boards are in Germany. A train's whole run comes in one request, so
//! its stops between the stations asked about are known too.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use futures::future::{BoxFuture, join_all};
use jiff::civil::Date;
use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;
use tokio::sync::{OnceCell, Semaphore};

use crate::board::Coverage;
use crate::cache::DiskCache;
use crate::checked;
use crate::sketch::{self, Sketch};
use crate::sync::lock;
use crate::timetable::{
    self, Ask, Board, BoardSource, ChangePoint, Ident, Identified, Moment, ProductClass, RunStop, Spot, Unboarded,
    meters,
};
use crate::zone;

/// The API (`--trafikverket-api` overrides it).
pub const API: &str = "https://api.trafikinfo.trafikverket.se/v2/data.json";
/// Trafikverket's name as a source: its `Ident`s'.
pub const SOURCE: &str = "Trafikverket";
/// No quota, but abuse gets keys revoked: a few requests at a time.
const MAX_CONCURRENT_REQUESTS: usize = 4;
/// Attempts per request on connection resets, 429 and 5xx.
const MAX_ATTEMPTS: u32 = 3;
/// First retry delay, doubled per attempt; tests don't wait seconds.
const BACKOFF: Duration = if cfg!(test) { Duration::from_millis(1) } else { Duration::from_secs(1) };
/// A request still unanswered after this is given up on.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// Train runs asked for in one request.
const RUNS_PER_REQUEST: usize = 40;
/// The station list hardly changes: kept a week.
const STATIONS_TTL: Duration = Duration::from_hours(168);
/// Countries whose stops its runs keep; German stops are DB's.
const COUNTRIES: [&str; 3] = ["SE", "DK", "NO"];
/// A stop of another feed this close to a Trafikverket station is that station.
pub const SAME_STATION_METERS: f64 = 600.0;
/// Stations Trafikverket's runs share (junctions such as Alvesta) whose boards
/// are fetched too, at most.
const MAX_DISCOVERED: usize = 12;
/// Termini of Trafikverket's runs whose boards are fetched too, at most.
const MAX_TERMINI: usize = 6;
/// A station trains reach from this many directions is a junction.
const JUNCTION_DIRECTIONS: usize = 3;
/// Neighbours whose bearings differ by at most this lie in one direction.
const SAME_DIRECTION_DEGREES: f64 = 60.0;
/// Discovered stations further off the line between origin and destination
/// than this detour (via it / straight) are left out.
const MAX_DETOUR: f64 = 1.5;
/// At a discovered station, onward trains are looked for this long after the
/// last train of a run found there.
const ONWARD: SignedDuration = SignedDuration::from_hours(2);
/// Products of long-distance trains; other trains are regional,
/// commuter trains ("Pendeltåg") S-Bahn.
const LONG_DISTANCE: [&str; 10] = [
    "SJ Snabbtåg",
    "SJ InterCity",
    "SJ Regional",
    "SJ Nattåg",
    "SJ",
    "VR Snabbtåg",
    "Vy Snabbtåg",
    "Snälltåget",
    "RDC EuroNight",
    "MTRX",
];

/// A station as Trafikverket knows it.
#[derive(Debug, Clone, PartialEq)]
pub struct Station {
    /// "G" for Göteborg C: what announcements name stations by.
    pub signature: String,
    pub name: String,
    /// "SE", "DK", …
    pub country: String,
    /// (lat, lon).
    pub position: Option<(f64, f64)>,
}

impl Station {
    /// What Trafikverket knows it as: its signature and name.
    pub fn ident(&self) -> Ident {
        Ident { source: SOURCE, id: self.signature.clone(), name: Some(self.name.clone()) }
    }
}

/// One run of a train: its number and the day its timetable starts.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RunKey {
    pub ident: String,
    /// As the API gives it ("2026-10-29T00:00:00.000+01:00"), to ask for the run again.
    pub date: String,
}

/// A train seen on a station's board: its earliest announcement there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    pub run: RunKey,
    pub planned: Timestamp,
    /// Actual time once passed, else the forecast, if there is one.
    pub live: Option<Timestamp>,
    /// A departure, else an arrival.
    pub departs: bool,
    pub class: ProductClass,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stop {
    pub signature: String,
    pub arrival: Option<Moment>,
    pub departure: Option<Moment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub key: RunKey,
    /// "SJ Regional", "Öresundståg".
    pub product: Option<String>,
    pub class: ProductClass,
    /// In time order.
    pub stops: Vec<Stop>,
}

impl Run {
    /// "SJ Regional 319", or the number alone.
    pub fn label(&self) -> String {
        self.product.as_ref().map_or_else(|| self.key.ident.clone(), |product| format!("{product} {}", self.key.ident))
    }

    pub fn number(&self) -> Option<u32> {
        self.key.ident.parse().ok()
    }

    /// As a timetable's run: its stops at the stations of `by_sig` in the
    /// countries other feeds' boards don't cover (Germany's are DB's),
    /// headed for its last stop's station.
    pub fn timetable_run(&self, by_sig: &HashMap<&str, &Station>) -> timetable::Run {
        let stops = self
            .stops
            .iter()
            .filter_map(|stop| {
                let station =
                    by_sig.get(stop.signature.as_str()).filter(|s| COUNTRIES.contains(&s.country.as_str()))?;
                Some(RunStop {
                    ident: station.ident(),
                    position: station.position,
                    arrival: stop.arrival,
                    departure: stop.departure,
                })
            })
            .collect();
        timetable::Run {
            label: self.label(),
            numbers: self.number().into_iter().collect(),
            class: Some(self.class),
            headsign: self.stops.last().and_then(|s| by_sig.get(s.signature.as_str())).map(|s| s.name.clone()),
            stops,
        }
    }
}

#[derive(Deserialize)]
struct Envelope {
    #[serde(rename = "RESPONSE")]
    response: Response,
}

#[derive(Deserialize)]
struct Response {
    #[serde(rename = "RESULT", default)]
    result: Vec<Answer>,
}

#[derive(Deserialize)]
struct Answer {
    #[serde(rename = "TrainAnnouncement", default)]
    announcements: Vec<Announcement>,
    #[serde(rename = "TrainStation", default)]
    stations: Vec<RawStation>,
    #[serde(rename = "ERROR")]
    error: Option<ApiError>,
}

#[derive(Deserialize)]
struct ApiError {
    #[serde(rename = "MESSAGE", default)]
    message: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RawStation {
    location_signature: String,
    advertised_location_name: String,
    #[serde(default)]
    country_code: String,
    geometry: Option<Geometry>,
}

#[derive(Deserialize)]
struct Geometry {
    #[serde(rename = "WGS84")]
    wgs84: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Described {
    #[serde(rename = "Description", default)]
    description: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Announcement {
    advertised_train_ident: String,
    scheduled_departure_date_time: String,
    location_signature: String,
    activity_type: String,
    advertised_time_at_location: Timestamp,
    estimated_time_at_location: Option<Timestamp>,
    time_at_location: Option<Timestamp>,
    #[serde(default)]
    canceled: bool,
    #[serde(default)]
    deleted: bool,
    #[serde(default)]
    product_information: Vec<Described>,
    #[serde(default)]
    type_of_traffic: Vec<Described>,
}

impl Announcement {
    /// Trains only: replacement buses are announced too.
    fn is_train(&self) -> bool {
        self.type_of_traffic.iter().all(|t| t.description != "Buss")
    }

    fn product(&self) -> Option<&str> {
        self.product_information.first().map(|p| p.description.as_str()).filter(|p| !p.is_empty())
    }

    fn class(&self) -> ProductClass {
        if self.type_of_traffic.iter().any(|t| t.description == "Pendeltåg") {
            ProductClass::SBahn
        } else if self.product().is_some_and(|p| LONG_DISTANCE.contains(&p)) {
            ProductClass::LongDistance
        } else {
            ProductClass::Regional
        }
    }

    fn run(&self) -> RunKey {
        RunKey { ident: self.advertised_train_ident.clone(), date: self.scheduled_departure_date_time.clone() }
    }

    fn moment(&self) -> Moment {
        Moment {
            planned: self.advertised_time_at_location,
            live: self.time_at_location.or(self.estimated_time_at_location),
            cancelled: self.canceled,
        }
    }
}

/// Fields asked for: everything announcements are turned into.
const ANNOUNCEMENT_FIELDS: [&str; 11] = [
    "AdvertisedTrainIdent",
    "ScheduledDepartureDateTime",
    "LocationSignature",
    "ActivityType",
    "AdvertisedTimeAtLocation",
    "EstimatedTimeAtLocation",
    "TimeAtLocation",
    "Canceled",
    "Deleted",
    "ProductInformation",
    "TypeOfTraffic",
];

pub struct Trafikverket {
    http: reqwest::Client,
    url: String,
    key: String,
    permits: Semaphore,
    requests: AtomicUsize,
    station_cache: DiskCache,
    stations: OnceCell<Arc<Vec<Station>>>,
}

impl Trafikverket {
    pub fn new(url: &str, key: &str, user_agent: &str) -> Result<Self> {
        Ok(Self {
            http: crate::http::client(user_agent, REQUEST_TIMEOUT)?,
            url: url.to_owned(),
            key: key.to_owned(),
            permits: Semaphore::new(MAX_CONCURRENT_REQUESTS),
            requests: AtomicUsize::new(0),
            station_cache: DiskCache::new("trafikverket", STATIONS_TTL),
            stations: OnceCell::new(),
        })
    }

    pub fn request_count(&self) -> usize {
        self.requests.load(Ordering::Relaxed)
    }

    /// The answer to one `<QUERY>`, as JSON text. Retries resets, 429 and 5xx.
    async fn post(&self, query: &str) -> Result<String> {
        let _permit = self.permits.acquire().await?;
        let body = format!("<REQUEST><LOGIN authenticationkey=\"{}\"/>{query}</REQUEST>", attribute(&self.key));
        let mut attempt: u32 = 0;
        loop {
            attempt = attempt.saturating_add(1);
            self.requests.fetch_add(1, Ordering::Relaxed);
            let sent = self.http.post(&self.url).header("Content-Type", "text/xml").body(body.clone()).send().await;
            let transient = match &sent {
                Ok(resp) => resp.status() == reqwest::StatusCode::TOO_MANY_REQUESTS || resp.status().is_server_error(),
                Err(e) => e.is_connect() || e.is_request() || e.is_timeout(),
            };
            if transient && attempt < MAX_ATTEMPTS {
                let wait = BACKOFF.saturating_mul(2_u32.saturating_pow(attempt));
                tracing::warn!(attempt, "Trafikverket: transient failure; retrying in {wait:?}");
                tokio::time::sleep(wait).await;
                continue;
            }
            let resp = sent.context("POST to Trafikverket")?;
            let status = resp.status();
            let text = resp.text().await?;
            if !status.is_success() {
                bail!("Trafikverket: {status} {}", text.chars().take(200).collect::<String>());
            }
            return Ok(text);
        }
    }

    /// The station list, if fetched (`stations`) by now.
    pub fn fetched_stations(&self) -> Option<Arc<Vec<Station>>> {
        self.stations.get().cloned()
    }

    /// Every station Trafikverket announces trains at, cached on disk for a week.
    pub async fn stations(&self) -> Result<Arc<Vec<Station>>> {
        self.stations
            .get_or_try_init(|| async {
                let query = "<QUERY objecttype=\"TrainStation\" namespace=\"rail.infrastructure\" schemaversion=\"1.5\">\
                     <FILTER><EQ name=\"Advertised\" value=\"true\"/></FILTER>\
                     <INCLUDE>LocationSignature</INCLUDE><INCLUDE>AdvertisedLocationName</INCLUDE>\
                     <INCLUDE>CountryCode</INCLUDE><INCLUDE>Geometry.WGS84</INCLUDE></QUERY>";
                let fetch = async {
                    let text = self.post(query).await?;
                    answer(&text)?;
                    Ok(text)
                };
                let text = self.station_cache.get_or_fetch(&format!("{}stations", self.url), fetch).await?;
                Ok(Arc::new(parse_stations(&text)?))
            })
            .await
            .cloned()
    }

    /// Trains (not replacement buses) at `signature` from `from` until `until`.
    pub async fn board(&self, signature: &str, from: Timestamp, until: Timestamp) -> Result<Vec<Seen>> {
        let filter = format!(
            "<EQ name=\"LocationSignature\" value=\"{}\"/><GTE name=\"AdvertisedTimeAtLocation\" value=\"{}\"/>\
             <LT name=\"AdvertisedTimeAtLocation\" value=\"{}\"/>",
            attribute(signature),
            zone::utc_seconds(from),
            zone::utc_seconds(until),
        );
        let announcements = parse_announcements(&self.post(&announcement_query(&filter, ORDERED)).await?)?;
        let mut seen: Vec<Seen> = announcements
            .iter()
            .filter(|a| a.is_train())
            .map(|a| Seen {
                run: a.run(),
                planned: a.advertised_time_at_location,
                live: a.moment().live,
                departs: a.activity_type == "Avgang",
                class: a.class(),
            })
            .collect();
        seen.sort_by(|a, b| a.run.cmp(&b.run).then(a.planned.cmp(&b.planned)).then(a.departs.cmp(&b.departs)));
        seen.dedup_by(|a, b| a.run == b.run);
        Ok(seen)
    }

    /// The whole runs of `keys`, every stop in time order.
    pub async fn runs(&self, keys: &[RunKey]) -> Result<Vec<Run>> {
        let requests = keys.chunks(RUNS_PER_REQUEST).map(|chunk| async move {
            let any = chunk.iter().fold(String::new(), |mut any, k| {
                let (ident, date) = (attribute(&k.ident), attribute(&k.date));
                // Writing to a String can't fail.
                write!(
                    any,
                    "<AND><EQ name=\"AdvertisedTrainIdent\" value=\"{ident}\"/>\
                     <EQ name=\"ScheduledDepartureDateTime\" value=\"{date}\"/></AND>"
                )
                .ok();
                any
            });
            parse_announcements(&self.post(&announcement_query(&format!("<OR>{any}</OR>"), ORDERED)).await?)
        });
        let mut runs = Vec::new();
        for answer in join_all(requests).await {
            runs.extend(group_runs(answer?));
        }
        Ok(runs)
    }

    /// Whether Trafikverket has published the runs starting on `day` (a
    /// Swedish date). It undocumentedly publishes a whole day about two weeks
    /// ahead each morning: on 6 Dec 2026 the newest was 20 Dec, loaded 05:15
    /// UTC. A board on a later day lists only the trains of the day before
    /// running past midnight. One announcement answers it in 0.1 s.
    pub async fn published(&self, day: Date) -> Result<bool> {
        let filter = format!("<EQ name=\"ScheduledDepartureDateTime\" value=\"{day}T00:00:00\"/>");
        // Any announcement says the day is loaded, a deleted one too: the
        // unordered first one may be.
        Ok(!answer(&self.post(&announcement_query(&filter, "limit=\"1\"")).await?)?.announcements.is_empty())
    }
}

/// Announcements ordered by time: boards and runs.
const ORDERED: &str = "orderby=\"AdvertisedTimeAtLocation\"";

/// Advertised announcements matching `filter`, with the fields used;
/// `attributes` of the query order or limit them.
fn announcement_query(filter: &str, attributes: &str) -> String {
    let fields = ANNOUNCEMENT_FIELDS.iter().fold(String::new(), |mut all, f| {
        write!(all, "<INCLUDE>{f}</INCLUDE>").ok();
        all
    });
    format!(
        "<QUERY objecttype=\"TrainAnnouncement\" schemaversion=\"1.9\" {attributes}>\
         <FILTER><AND><EQ name=\"Advertised\" value=\"true\"/>{filter}</AND></FILTER>{fields}</QUERY>"
    )
}

/// `text` for an XML attribute value.
fn attribute(text: &str) -> String {
    text.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;")
}

fn answer(text: &str) -> Result<Answer> {
    let envelope: Envelope = serde_json::from_str(text).context("Trafikverket's answer")?;
    let answer = envelope.response.result.into_iter().next().context("Trafikverket answered nothing")?;
    if let Some(error) = &answer.error {
        bail!("Trafikverket: {}", error.message);
    }
    Ok(answer)
}

fn parse_announcements(text: &str) -> Result<Vec<Announcement>> {
    Ok(answer(text)?.announcements.into_iter().filter(|a| !a.deleted).collect())
}

fn parse_stations(text: &str) -> Result<Vec<Station>> {
    Ok(answer(text)?
        .stations
        .into_iter()
        .map(|s| Station {
            position: s.geometry.and_then(|g| g.wgs84).as_deref().and_then(point),
            signature: s.location_signature,
            name: s.advertised_location_name,
            country: s.country_code,
        })
        .collect())
}

/// "POINT (14.866 56.177)" (lon lat) as (lat, lon).
fn point(wkt: &str) -> Option<(f64, f64)> {
    let inner = wkt.trim().strip_prefix("POINT")?.trim().strip_prefix('(')?.strip_suffix(')')?;
    let mut numbers = inner.split_whitespace().map(str::parse::<f64>);
    let (lon, lat) = (numbers.next()?.ok()?, numbers.next()?.ok()?);
    numbers.next().is_none().then_some((lat, lon))
}

/// Announcements grouped into runs: per station an arrival and a departure,
/// stations in time order (an arrival before the departure at the same time).
fn group_runs(announcements: Vec<Announcement>) -> Vec<Run> {
    let mut by_run: BTreeMap<RunKey, Vec<Announcement>> = BTreeMap::new();
    for a in announcements.into_iter().filter(Announcement::is_train) {
        by_run.entry(a.run()).or_default().push(a);
    }
    by_run
        .into_iter()
        .filter_map(|(key, mut list)| {
            list.sort_by(|a, b| {
                let departs = |a: &Announcement| a.activity_type == "Avgang";
                a.advertised_time_at_location.cmp(&b.advertised_time_at_location).then(departs(a).cmp(&departs(b)))
            });
            let first = list.first()?;
            let (product, class) = (first.product().map(str::to_owned), first.class());
            let mut stops: Vec<Stop> = Vec::new();
            for a in &list {
                let departs = a.activity_type == "Avgang";
                // A new stop unless this completes the last one: its departure after its arrival.
                let completes = stops
                    .last()
                    .is_some_and(|s| s.signature == a.location_signature && departs && s.departure.is_none());
                if !completes {
                    stops.push(Stop { signature: a.location_signature.clone(), arrival: None, departure: None });
                }
                let Some(stop) = stops.last_mut() else { continue };
                if departs {
                    stop.departure = Some(a.moment());
                } else {
                    stop.arrival = Some(a.moment());
                }
            }
            Some(Run { key, product, class, stops })
        })
        .collect()
}

/// Trafikverket's boards in one search, a `timetable::BoardSource`: trains in
/// Sweden from Trafikverket, the whole runs of every train at a board. The
/// change points (`BoardSource::change_points`) are the stations those runs
/// share (junctions such as Alvesta or Emmaboda, by how many long-distance
/// and regional runs call there, near the line between the ends) and their
/// termini, whose boards give the runs of their long-distance and regional
/// trains. A planner's answers name neither.
pub struct Boarding<'a> {
    tv: &'a Trafikverket,
    /// Where its boards and runs are drawn as they come.
    sketch: Sketch,
    /// Trafikverket's station list, or why it can't be had: asked once per
    /// search, not again for every place when it fails (each up to 30 s).
    stations: OnceCell<std::result::Result<Arc<Vec<Station>>, String>>,
    fetched: Mutex<Fetched>,
}

/// The runs a search fetched so far.
#[derive(Default)]
struct Fetched {
    /// Those asked for: a change point's board asks only for new ones.
    known: HashSet<RunKey>,
    /// As they came, for the change points on them.
    runs: Vec<Run>,
}

impl<'a> Boarding<'a> {
    pub fn new(tv: &'a Trafikverket, sketch: Sketch) -> Self {
        Self { tv, sketch, stations: OnceCell::new(), fetched: Mutex::new(Fetched::default()) }
    }

    /// Trafikverket's station list, else the warning why there is none.
    async fn stations(&self) -> std::result::Result<Arc<Vec<Station>>, &str> {
        let list = self
            .stations
            .get_or_init(|| async { self.tv.stations().await.map_err(|e| format!("Trafikverket stations: {e:#}")) });
        list.await.as_ref().map(Arc::clone).map_err(String::as_str)
    }

    /// The boards of `asks` (signatures) and the whole runs of their trains
    /// not fetched before, in one go. At a discovered station only its
    /// long-distance and regional trains' runs are asked for. A board whose
    /// runs are missing would cover hours no fed train fills: they fail
    /// together. One spanning a day past Trafikverket's horizon is not
    /// published: it would list only the trains of the day before running
    /// past midnight, yet cover its hours as if no other train called there.
    async fn fetch(&self, asks: &[Ask<'_>]) -> Vec<Result<Board, Unboarded>> {
        let all_fail = |said: &str| asks.iter().map(|_| Err(Unboarded::Failed(Said(said.to_owned()).into()))).collect();
        let list = match self.stations().await {
            Ok(list) => list,
            Err(said) => return all_fail(said),
        };
        let by_sig: HashMap<&str, &Station> = list.iter().map(|s| (s.signature.as_str(), s)).collect();
        // Whole hours, as asked: what a board lists covers its hours.
        let spans: Vec<Option<(Timestamp, Timestamp)>> = asks
            .iter()
            .map(|a| Some((*a.hours.first()?, checked::later_or_max(*a.hours.last()?, SignedDuration::from_hours(1)))))
            .collect();
        let unpublished = match self.first_unpublished(spans.iter().flatten()).await {
            Ok(day) => day,
            Err(e) => return all_fail(&format!("Trafikverket's horizon: {e:#}")),
        };
        let boards = asks.iter().zip(&spans).map(|(ask, &span)| {
            let by_sig = &by_sig;
            async move {
                let Some((from, until)) = span else { return Ok(Vec::new()) };
                if unpublished.is_some_and(|day| last_day(until) >= day) {
                    return Err(Unboarded::Unpublished);
                }
                let seen = self.tv.board(ask.id, from, until).await?;
                if let Some(station) = by_sig.get(ask.id) {
                    self.sketch.draw_all(|| sketch::tv_board(station, (from, until), &seen));
                }
                Ok(seen)
            }
        });
        let listed: Vec<Result<Vec<Seen>, Unboarded>> = join_all(boards).await;
        let mut keys: Vec<RunKey> = {
            let known = &lock(&self.fetched).known;
            let keep = |ask: &Ask<'_>, s: &Seen| !ask.discovered || s.class != ProductClass::SBahn;
            listed
                .iter()
                .zip(asks)
                .filter_map(|(seen, ask)| Some((seen.as_ref().ok()?, ask)))
                .flat_map(|(seen, ask)| seen.iter().filter(move |s| keep(ask, s)))
                .map(|s| s.run.clone())
                .filter(|key| !known.contains(key))
                .collect()
        };
        keys.sort();
        keys.dedup();
        let runs = match self.tv.runs(&keys).await {
            Ok(runs) => runs,
            Err(e) => {
                let failed = |seen: Result<Vec<Seen>, Unboarded>| {
                    seen.and_then(|_| Err(Unboarded::Failed(Said(format!("Trafikverket runs: {e:#}")).into())))
                };
                return listed.into_iter().map(failed).collect();
            }
        };
        self.sketch.draw_all(|| runs.iter().map(|run| sketch::tv_run(run, |sig| by_sig.get(sig)?.position)));
        let mut fetched = lock(&self.fetched);
        fetched.known.extend(keys);
        fetched.runs.extend(runs.iter().cloned());
        let known = &fetched.known;
        // Each run on the first board listing it.
        let mut runs: Vec<Option<Run>> = runs.into_iter().map(Some).collect();
        let boards = listed
            .into_iter()
            .map(|seen| {
                let seen = seen?;
                let listed = |run: &Option<Run>| run.as_ref().is_some_and(|r| seen.iter().any(|s| s.run == r.key));
                let mine = runs.iter_mut().filter(|r| listed(r)).filter_map(Option::take);
                let runs = mine.map(|run| run.timetable_run(&by_sig)).collect();
                // Trafikverket announces every train: an hour its board has any
                // covers all classes, whatever class another feed gives a train,
                // unless the board lists a train whose run was not fetched (a
                // junction's commuter trains): that hour covers none.
                let all = |s: &Seen| ProductClass::ALL.map(|class| (s.planned, class));
                let unfed: Vec<_> = seen.iter().filter(|s| !known.contains(&s.run)).flat_map(all).collect();
                let unfed = Coverage::of(&unfed);
                let entries: Vec<(Timestamp, ProductClass)> =
                    seen.iter().flat_map(all).filter(|&(t, class)| !unfed.covers(t, class)).collect();
                Ok(Board { runs, coverage: Coverage::of(&entries), ..Board::default() })
            })
            .collect();
        drop(fetched);
        boards
    }

    /// The first Swedish day of `spans` Trafikverket hasn't published, if
    /// any: it publishes day after day, so none after it is either.
    async fn first_unpublished(&self, spans: impl Iterator<Item = &(Timestamp, Timestamp)>) -> Result<Option<Date>> {
        let zone = zone::stockholm();
        let mut days = BTreeSet::new();
        for &(from, until) in spans {
            let (mut day, last) = (zone.to_datetime(from).date(), last_day(until));
            while day <= last {
                days.insert(day);
                day = day.tomorrow()?;
            }
        }
        for day in days {
            if !self.tv.published(day).await? {
                return Ok(Some(day));
            }
        }
        Ok(None)
    }
}

/// The Swedish day of a span ending at `until`: one until midnight touches no next day.
fn last_day(until: Timestamp) -> Date {
    zone::stockholm().to_datetime(checked::earlier_or_min(until, SignedDuration::from_secs(1))).date()
}

/// A failure of a step all of a round's boards need ("Trafikverket runs:
/// …"): said as it is, once.
#[derive(Debug)]
struct Said(String);

impl std::fmt::Display for Said {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Said {}

impl BoardSource for Boarding<'_> {
    fn name(&self) -> &'static str {
        SOURCE
    }

    /// Trafikverket announces every train in Sweden: its boards settle which
    /// of the planners' trains there are copies of one.
    fn settles_copies(&self) -> bool {
        true
    }

    /// A Swedish station (`station`), whatever the place's time zone:
    /// Transitous gives Göteborg the time zone Europe/Berlin, so only the
    /// station list tells (cached for a week). Without the list it boards
    /// nothing this search: unavailable, not failing, so it keeps no other
    /// source's station from its board (Rejseplanen's on its routes).
    fn identify<'b>(&'b self, place: Spot<'b>) -> BoxFuture<'b, Identified> {
        Box::pin(async move {
            match self.stations().await {
                Ok(list) => station(&list, &place).map_or(Identified::Not, |s| Identified::Found(s.ident())),
                Err(said) => Identified::Unavailable(said.to_owned()),
            }
        })
    }

    fn board<'b>(&'b self, ask: &'b Ask<'b>) -> BoxFuture<'b, Result<Board, Unboarded>> {
        Box::pin(async move {
            let mut boards = self.fetch(std::slice::from_ref(ask)).await;
            boards.pop().unwrap_or(Err(Unboarded::Unpublished))
        })
    }

    /// The boards together, their runs fetched in one go.
    fn boards<'b>(&'b self, asks: &'b [Ask<'b>]) -> BoxFuture<'b, Vec<Result<Board, Unboarded>>> {
        Box::pin(self.fetch(asks))
    }

    /// A failure of the whole round is said once, as it is.
    fn failure(&self, id: &str, e: &anyhow::Error) -> String {
        e.downcast_ref::<Said>().map_or_else(|| format!("{SOURCE} board {id}: {e:#}"), |said| said.0.clone())
    }

    /// The junctions and termini of the runs fetched so far.
    fn change_points(
        &self,
        boards: &[(&timetable::Station, &Board)],
        line: Option<((f64, f64), (f64, f64))>,
    ) -> Vec<ChangePoint> {
        let Some(list) = self.tv.fetched_stations() else { return Vec::new() };
        let fetched = lock(&self.fetched);
        let boarded: HashSet<&str> = boards.iter().filter_map(|(s, _)| s.id(SOURCE)).collect();
        found_at(&list, change_points(&fetched.runs, &by_signature(&list), line, &boarded))
    }

    /// Its names for train stations ("Malmö C", "Landskrona"), whatever a
    /// feed called them first ("Landskrona St.", "Malmö Centralstation").
    fn names_stations(&self) -> bool {
        true
    }
}

/// `list` by signature.
pub fn by_signature(list: &[Station]) -> HashMap<&str, &Station> {
    list.iter().map(|s| (s.signature.as_str(), s)).collect()
}

/// Change points (signature → span) as stations of `list` to board.
pub fn found_at(list: &[Station], spans: HashMap<String, (Timestamp, Timestamp)>) -> Vec<ChangePoint> {
    let by_sig = by_signature(list);
    let mut found: Vec<ChangePoint> = spans
        .into_iter()
        .filter_map(|(sig, span)| {
            let station = by_sig.get(sig.as_str())?;
            Some(ChangePoint { ident: station.ident(), position: station.position, span })
        })
        .collect();
    found.sort_by(|a, b| a.ident.id.cmp(&b.ident.id));
    found
}

/// How far a place may be from the Trafikverket station of its name. The
/// farthest seen: Transitous's Landskrona St. (Rejseplanen's stop), 2.1 km
/// from Trafikverket's Landskrona; Mölndal St., 0.8 km (recorded answers, Dec
/// 2026). Husum in Nordfriesland is 1100 km from Trafikverket's Husum (Hum).
const SAME_NAME_METERS: f64 = 5000.0;

/// The Trafikverket station at the place's position, if trains stop there (a
/// bus stop asked for as an end, 450 m from Göteborg C, is walked from, not
/// Göteborg C), else of its name near it (or anywhere, its position unknown);
/// Swedish only: Trafikverket's foreign stations list only Swedish trains. A
/// place DB numbers outside Sweden (Sweden's UIC code is 74; Husum in
/// Nordfriesland is 8000181) is none, its position known or not: a DB route's
/// Husum without a Transitous stop comes with DB's number alone
/// (`timetable::route_station`).
fn station<'a>(list: &'a [Station], place: &Spot<'_>) -> Option<&'a Station> {
    let abroad = place.idents.iter().any(|i| i.source == crate::db::SOURCE && !i.id.starts_with("74"));
    if abroad {
        return None;
    }
    let (position, name) = (place.position, place.name);
    let swedish = list.iter().filter(|s| s.country == "SE");
    let near = position.filter(|_| place.rail).and_then(|here| {
        swedish
            .clone()
            .filter_map(|s| Some((s, meters(s.position?, here))))
            .filter(|&(_, m)| m <= SAME_STATION_METERS)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(s, _)| s)
    });
    let key = crate::board::station_key(name);
    let nearby =
        |s: &Station| position.is_none_or(|here| s.position.is_some_and(|p| meters(p, here) <= SAME_NAME_METERS));
    near.or_else(|| swedish.clone().find(|s| crate::board::station_key(&s.name) == key && nearby(s)))
}

/// What long-distance and regional runs show of a station.
struct Sighted<'a> {
    /// The stations runs come from or go to.
    neighbours: HashSet<&'a str>,
    /// Some run starts or ends here.
    terminus: bool,
    first: Timestamp,
    last: Timestamp,
}

/// Change points on long-distance and regional `runs`, off the boards so far
/// (`boarded`) and near the `line` between the ends:
/// - junctions, where runs come from or go to in at least
///   `JUNCTION_DIRECTIONS` directions. A station on one line has two
///   however many trains stop (an express's neighbours lie further along the
///   same ones); Alvesta has four;
/// - termini, where runs start or end: other lines' trains go on from there.
///   Karlskrona, where the Öresundståg from Karlshamn ends, has the Krösatåg
///   from Emmaboda, which no other board lists.
///
/// Junctions with the most directions first, at most `MAX_DISCOVERED`, and
/// termini nearest the destination first, at most `MAX_TERMINI` (near the
/// origin, Transitous's answers and the boards there cover what goes on).
/// Each with the span to fetch its board for: from the first run there to
/// `ONWARD` after the last.
pub fn change_points(
    runs: &[Run],
    by_sig: &HashMap<&str, &Station>,
    line: Option<((f64, f64), (f64, f64))>,
    boarded: &HashSet<&str>,
) -> HashMap<String, (Timestamp, Timestamp)> {
    let mut seen: HashMap<&str, Sighted<'_>> = HashMap::new();
    for run in runs.iter().filter(|r| r.class != ProductClass::SBahn) {
        let last = run.stops.len().saturating_sub(1);
        for (k, stop) in run.stops.iter().enumerate() {
            let Some(t) = stop.arrival.or(stop.departure).map(|m| m.planned) else { continue };
            let Some(station) = by_sig.get(stop.signature.as_str()) else { continue };
            let near_line = match (line, station.position) {
                (Some((o, d)), Some(p)) => meters(o, p) + meters(p, d) <= MAX_DETOUR * meters(o, d),
                _ => true,
            };
            if station.country != "SE" || !near_line || boarded.contains(stop.signature.as_str()) {
                continue;
            }
            let entry = seen.entry(stop.signature.as_str()).or_insert_with(|| Sighted {
                neighbours: HashSet::new(),
                terminus: false,
                first: t,
                last: t,
            });
            let neighbours = [k.checked_sub(1), k.checked_add(1)].into_iter().flatten();
            entry.neighbours.extend(neighbours.filter_map(|n| run.stops.get(n)).map(|s| s.signature.as_str()));
            entry.terminus |= k == 0 || k == last;
            (entry.first, entry.last) = (entry.first.min(t), entry.last.max(t));
        }
    }
    let mut ranked: Vec<_> = seen
        .into_iter()
        .filter_map(|(sig, seen)| {
            let here = by_sig.get(sig)?.position?;
            let mut bearings: Vec<f64> =
                seen.neighbours.iter().filter_map(|n| Some(bearing(here, by_sig.get(n)?.position?))).collect();
            bearings.sort_by(f64::total_cmp);
            let mut directions: Vec<f64> = Vec::new();
            for b in bearings {
                if directions.iter().all(|&d| angle_between(b, d) > SAME_DIRECTION_DEGREES) {
                    directions.push(b);
                }
            }
            let to_go = line.map_or(0.0, |(_, d)| meters(here, d));
            Some((sig, directions.len(), seen.terminus, to_go, seen.first, seen.last))
        })
        .collect();
    let span = |(sig, _, _, _, lo, hi): (&str, usize, bool, f64, Timestamp, Timestamp)| {
        (sig.to_owned(), (lo, checked::later_or_max(hi, ONWARD)))
    };
    let mut junctions: Vec<_> = ranked.iter().copied().filter(|s| s.1 >= JUNCTION_DIRECTIONS).collect();
    junctions.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    junctions.truncate(MAX_DISCOVERED);
    ranked.retain(|s| s.1 < JUNCTION_DIRECTIONS && s.2);
    ranked.sort_by(|a, b| a.3.total_cmp(&b.3).then(a.0.cmp(b.0)));
    ranked.truncate(MAX_TERMINI);
    junctions.into_iter().chain(ranked).map(span).collect()
}

/// Compass bearing from `a` to `b` in degrees, 0 north, 90 east.
fn bearing(a: (f64, f64), b: (f64, f64)) -> f64 {
    let (la1, la2, dlo) = (a.0.to_radians(), b.0.to_radians(), (b.1 - a.1).to_radians());
    let y = dlo.sin() * la2.cos();
    let x = la1.cos().mul_add(la2.sin(), -(la1.sin() * la2.cos() * dlo.cos()));
    y.atan2(x).to_degrees().rem_euclid(360.0)
}

/// The smaller angle between two bearings, 0–180 degrees.
fn angle_between(a: f64, b: f64) -> f64 {
    let d = (a - b).rem_euclid(360.0);
    d.min(360.0 - d)
}

#[cfg(test)]
#[path = "trafikverket_tests.rs"]
mod tests;
