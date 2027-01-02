//! Rejseplanen, Denmark's journey planner: the HAFAS backend its web app
//! (rejseplan.dk) asks, with the web app's own client id. Not an open API
//! (Rejseplanen's API 2.0 needs a key): Danish stations' boards, every Danish
//! operator's trains with live times, and each train's whole run. When it
//! fails, the search goes on without it.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use futures::future::BoxFuture;
use jiff::civil::{Date, DateTime, Time};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use serde::de::{DeserializeOwned, IgnoredAny};
use serde::{Deserialize, Serialize};
use tokio::sync::{OnceCell, Semaphore};

use crate::board::{Coverage, Event, Visit, trip_key, utc_hour};
use crate::cache::DiskCache;
use crate::plan::{Leg, Mode, Place, PlannerId, Rule};
use crate::timetable::{Ask, Board, BoardSource, Ident, Identified, ProductClass, Spot, Unboarded};
use crate::{db_stations, zone};

/// The web app's backend (`--rejseplanen` overrides it; empty: not asked).
pub const API: &str = "https://www.rejseplan.dk/gate";
/// Rejseplanen's name as a source: its `Ident`s', and in warnings.
pub const SOURCE: &str = "Rejseplanen";
/// How Transitous's ids for the stops of Rejseplanen's own feed begin; the
/// station's number follows, padded to 12 digits.
const FEED: &str = "dk-rejseplanen_";
/// The client id the web app sends.
const AID: &str = "nextgen";
/// The interface version the web app speaks.
const VERSION: &str = "1.96";
/// Live data: a search asked again soon reuses it, a later one doesn't.
const CACHE_TTL: Duration = Duration::from_mins(10);
/// A request still unanswered after this is given up on.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// Requests at once: the backend is the web app's, not ours.
const MAX_CONCURRENT_REQUESTS: usize = 4;
/// Attempts per request: a refusal is asked again.
const MAX_ATTEMPTS: u32 = 3;
/// The wait before the second attempt, growing with each; tests don't wait.
const BACKOFF: Duration = if cfg!(test) { Duration::from_millis(1) } else { Duration::from_secs(1) };
/// Product classes asked for: IC, IC Lyn, regional trains and bit 8: the
/// international trains (ECE, RJ, Snälltåget), but also the Lokaltog lines and
/// replacement buses (`class`). Not the S-tog (Transitous has it; at
/// København H it would be dozens of runs an hour, a request each), nor
/// buses, the metro or ferries.
const TRAINS: &str = "15";
/// More trains than any Danish station's board has in a search's hours.
const MAX_JOURNEYS: u32 = 1000;
/// A station found by name is the one asked about if it lies within this of
/// its position.
const SAME_STATION_METERS: f64 = 1000.0;

pub struct Rejseplanen {
    http: reqwest::Client,
    base: String,
    cache: DiskCache,
    permits: Semaphore,
    requests: AtomicUsize,
    /// Each run asked once per search: an IC calling at several Danish
    /// corridor stations is on each of their boards, all asked at once.
    runs: Mutex<HashMap<String, Arc<OnceCell<Arc<Run>>>>>,
}

impl Rejseplanen {
    pub fn new(base: &str, user_agent: &str) -> Result<Self> {
        Ok(Self {
            http: crate::http::client(user_agent, REQUEST_TIMEOUT)?,
            base: base.to_owned(),
            cache: DiskCache::new("rejseplanen", CACHE_TTL),
            permits: Semaphore::new(MAX_CONCURRENT_REQUESTS),
            requests: AtomicUsize::new(0),
            runs: Mutex::new(HashMap::new()),
        })
    }

    /// This client, asking again instead of reusing recent answers if `refresh`.
    pub fn refreshing(self, refresh: bool) -> Self {
        Self { cache: self.cache.refreshing(refresh), ..self }
    }

    pub fn request_count(&self) -> usize {
        self.requests.load(Ordering::Relaxed)
    }

    /// The whole run `jid`, asked once however many boards list it; a
    /// failure is not kept, so the next board asks again.
    async fn run(&self, jid: &str) -> Result<Arc<Run>> {
        let cell = {
            let mut runs = self.runs.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            runs.entry(jid.to_owned()).or_default().clone()
        };
        cell.get_or_try_init(|| async {
            let res: JourneyRes = self.ask(&serde_json::json!({ "jid": jid })).await?;
            parse_run(&res).map(Arc::new)
        })
        .await
        .cloned()
    }

    /// The answer to one request (`T`'s method with `req`), cached once it is
    /// a result. A failure is asked again, `MAX_ATTEMPTS` times in all: the
    /// backend once refused one of 41 requests with "HAMM" and answered it
    /// right after (Fredericia St., 6 Dec 2026).
    async fn ask<T: MethodRes>(&self, req: &(impl Serialize + Sync)) -> Result<T> {
        let meth = T::METH;
        let body = request(meth, req);
        let fetch = async {
            let _permit = self.permits.acquire().await?;
            let mut attempt: u32 = 0;
            loop {
                attempt = attempt.saturating_add(1);
                match self.send(&body, meth).await {
                    Ok(text) => return Ok(text),
                    Err(e) if attempt < MAX_ATTEMPTS => {
                        let wait = BACKOFF.saturating_mul(attempt);
                        tracing::warn!(meth, attempt, "Rejseplanen: {e:#}; asking again in {wait:?}");
                        tokio::time::sleep(wait).await;
                    }
                    Err(e) => return Err(e),
                }
            }
        };
        self.cache.get_or_fetch(&format!("{} {body}", self.base), fetch, |text| answer(text, meth)).await
    }

    /// One request; its answer if it is a result.
    async fn send(&self, body: &str, meth: &str) -> Result<String> {
        self.requests.fetch_add(1, Ordering::Relaxed);
        let resp = self
            .http
            .post(&self.base)
            .header("Content-Type", "application/json")
            .body(body.to_owned())
            .send()
            .await
            .context("Rejseplanen")?;
        let status = resp.status();
        let text = resp.text().await?;
        if !status.is_success() {
            bail!("Rejseplanen: {status} {}", text.chars().take(200).collect::<String>());
        }
        answer::<IgnoredAny>(&text, meth)?;
        Ok(text)
    }

    /// Trains at the station `id` (Rejseplanen's, "8600083" for Kolding St.)
    /// in the given hours: its boards' trains at it, from their whole runs.
    /// Also returns which product classes the board covers per hour: all it
    /// lists, as Rejseplanen has every Danish operator's trains. `seen` gets
    /// each hour's trains. Trains running on into Sweden (Øresundstog,
    /// Snälltåget) come as rides of their whole runs (`Board::legs`), which
    /// go into Trafikverket's trains by their number: it announces them only
    /// in Sweden, Öresundståg 1045 up to Hyllie. The hours they call in cover
    /// none of their class, so Transitous's copies stay too.
    pub async fn visits(
        &self,
        id: &str,
        hours: &[Timestamp],
        seen: &(dyn Fn(Timestamp, &[Visit]) + Sync),
    ) -> Result<Board> {
        let (Some(&from), Some(&last)) = (hours.first(), hours.last()) else {
            return Ok(Board::default());
        };
        let until = last.checked_add(SignedDuration::from_hours(1))?;
        let minutes = until.duration_since(from).as_mins();
        let local = from.to_zoned_datetime(copenhagen()).datetime();
        let board = |kind: &str| {
            serde_json::json!({
                "type": kind,
                "date": local.strftime("%Y%m%d").to_string(),
                "time": local.strftime("%H%M%S").to_string(),
                "stbLoc": { "lid": format!("A=1@L={id}@") },
                "dur": minutes,
                "maxJny": MAX_JOURNEYS,
                "jnyFltrL": [{ "type": "PROD", "mode": "INC", "value": TRAINS }],
            })
        };
        let (dep, arr) = (board("DEP"), board("ARR"));
        let (departures, arrivals) = futures::try_join!(self.ask::<BoardRes>(&dep), self.ask::<BoardRes>(&arr))?;
        let mut jids = Vec::new();
        let mut known = HashSet::new();
        for jny in departures.jny_l.into_iter().chain(arrivals.jny_l) {
            if known.insert(jny.jid.clone()) {
                jids.push(jny.jid);
            }
        }
        let runs = futures::future::try_join_all(jids.iter().map(|jid| self.run(jid))).await?;
        let wanted: HashSet<i64> = hours.iter().map(|&h| utc_hour(h)).collect();
        let mut visits = Vec::new();
        let mut swedish = Vec::new();
        let mut legs = Vec::new();
        for run in runs {
            let mut at = run.visits_at(id).into_iter().filter(|v| in_hours(v, &wanted).is_some()).peekable();
            if run.stops.iter().any(|s| s.id.as_deref().is_some_and(|id| id.starts_with("74"))) {
                // Transitous classes these trains (Øresundståg, Snälltåget,
                // RJ) as regional, Rejseplanen as long-distance: their hours
                // cover no train class of theirs.
                if at.peek().is_some() {
                    legs.extend(run.leg());
                }
                swedish.extend(
                    at.filter_map(|v| in_hours(&v, &wanted))
                        .flat_map(|t| [(t, ProductClass::LongDistance), (t, ProductClass::Regional)]),
                );
            } else {
                visits.extend(at);
            }
        }
        let uncovered = Coverage::of(&swedish);
        let entries: Vec<(Timestamp, ProductClass)> = visits
            .iter()
            .filter_map(|v| Some((in_hours(v, &wanted)?, v.class?)))
            .filter(|&(t, class)| !uncovered.covers(t, class))
            .collect();
        for &hour in hours {
            let of_hour: Vec<Visit> =
                visits.iter().filter(|v| in_hours(v, &wanted).map(utc_hour) == Some(utc_hour(hour))).cloned().collect();
            seen(hour, &of_hour);
        }
        Ok(Board { visits, legs, coverage: Coverage::of(&entries), ..Board::default() })
    }

    /// Rejseplanen's rail station named `name` (as another feed names it:
    /// DELFI's "Kolding st"), near `position` if known, else of the same
    /// place; if `exact`, by that very name, as a train's route names it
    /// ("Flensburg" isn't Rejseplanen's "Flensburg St."). Its number and
    /// Rejseplanen's name for it.
    pub async fn station(
        &self,
        name: &str,
        position: Option<(f64, f64)>,
        exact: bool,
    ) -> Result<Option<(String, String)>> {
        let req = serde_json::json!({ "input": { "loc": { "type": "S", "name": name }, "maxLoc": 10, "field": "S" } });
        let found: LocMatchRes = self.ask(&req).await?;
        Ok(found.r#match.loc_l.into_iter().find_map(|loc| {
            let id = rail_station(loc.ext_id.as_deref()?)?;
            let at = loc.crd.as_ref().map(Coordinate::position);
            let here = match (position, at) {
                _ if exact => crate::board::station_key(&loc.name) == crate::board::station_key(name),
                (Some(position), Some(at)) => crate::timetable::meters(position, at) <= SAME_STATION_METERS,
                _ => crate::board::same_place(&loc.name, name),
            };
            here.then_some((id, loc.name))
        }))
    }
}

/// Rejseplanen's boards: Danish stations, all of whose trains it has where
/// DB has only its own. Its routes name stations its own way ("Rødekro
/// St."), as Transitous does, but German ones as DB does (`route_name`).
impl BoardSource for Rejseplanen {
    fn name(&self) -> &'static str {
        SOURCE
    }

    /// Danish stations only: elsewhere it lists only the Danish operators'
    /// trains (its "Flensburg St.", 8600313, is DB's Flensburg, 8000103), and
    /// its own numbers don't tell (Flensburg St.'s starts with 860 too, and so
    /// does Transitous's id for it from Rejseplanen's feed). DB's EVA number
    /// decides where DB knows the station; else the planner's stop id
    /// (`danish`).
    fn board_id<'a>(&self, station: &'a crate::timetable::Station) -> Option<&'a str> {
        let danish = station
            .id(crate::db::SOURCE)
            .map_or_else(|| danish(None, station.id(crate::motis::SOURCE)), |eva| eva.starts_with("86"));
        station.id(SOURCE).filter(|_| danish)
    }

    /// A Danish station: by the number in its Transitous id or, under another
    /// feed's id (DELFI's "de-DELFI_000008601318", DB's number for Kolding
    /// st), found by name near it; or a name on a train's route, found by
    /// that very name. Looking it up by name only where its board is asked
    /// for: a request (three, Rejseplanen down) for each Danish stop a train
    /// passes would be many.
    fn identify<'a>(&'a self, place: Spot<'a>) -> BoxFuture<'a, Identified> {
        Box::pin(async move {
            if let Some(id) = place.station_id.and_then(station_id) {
                return Identified::Found(Ident { source: SOURCE, id, name: None });
            }
            let eva = place.idents.iter().find(|i| i.source == crate::db::SOURCE).map(|i| i.id.as_str());
            let exact = place.name_only();
            if !exact && !danish(eva, place.station_id) {
                return Identified::Not;
            }
            if !place.board {
                return Identified::Later;
            }
            match self.station(place.name, place.position, exact).await {
                Ok(Some((id, name))) => Identified::Found(Ident { source: SOURCE, id, name: Some(name) }),
                Ok(None) if exact => {
                    Identified::Missing(format!("Rejseplanen has no rail station named {}", place.name))
                }
                Ok(None) => Identified::Missing(format!("Rejseplanen has no rail station {} there", place.name)),
                Err(e) => Identified::Failed(format!("Rejseplanen station lookup for {}: {e:#}", place.name)),
            }
        })
    }

    fn board<'a>(&'a self, ask: &'a Ask<'a>) -> BoxFuture<'a, Result<Board, Unboarded>> {
        Box::pin(async move { Ok(self.visits(ask.id, ask.hours, ask.seen).await?) })
    }
}

/// Rejseplanen's station for a Transitous stop: "dk-rejseplanen_000008600083"
/// is Kolding St., 8600083.
fn station_id(stop_id: &str) -> Option<String> {
    rail_station(stop_id.strip_prefix(FEED)?.trim_start_matches('0'))
}

/// A Rejseplanen number that is a rail station's (860xxxx): not a bus
/// stop's, nor the rail replacement buses' stop's (Kolding St. (togbus), 8650083).
fn rail_station(number: &str) -> Option<String> {
    (number.len() == 7 && number.starts_with("860") && number.bytes().all(|b| b.is_ascii_digit()))
        .then(|| number.to_owned())
}

/// Whether a station is Danish by its ids: DB's EVA numbers and the numbers
/// in other feeds' ids for Danish stations start with 86 (Kolding St.: DB
/// 8601318, DELFI's "de-DELFI_000008601318", Trafiklab's "se-Trafiklab_860000083").
fn danish(eva: Option<&str>, stop_id: Option<&str>) -> bool {
    let number =
        stop_id.map(|id| id.rsplit(|c: char| !c.is_ascii_digit()).next().unwrap_or_default().trim_start_matches('0'));
    eva.is_some_and(|e| e.starts_with("86")) || number.is_some_and(|n| n.len() >= 7 && n.starts_with("86"))
}

/// Danish local time: Rejseplanen's dates and times are in it.
fn copenhagen() -> TimeZone {
    TimeZone::get("Europe/Copenhagen").unwrap_or_else(|_| jiff::tz::get!("Europe/Copenhagen"))
}

/// The request body for `meth` with `req`, as the web app sends it.
fn request(meth: &str, req: &impl Serialize) -> String {
    serde_json::json!({
        "id": "umstieg",
        "ver": VERSION,
        "lang": "en",
        "auth": { "type": "AID", "aid": AID },
        "client": { "id": "HAFAS", "type": "WEB", "name": "Rejseplan", "l": "vs_webapp" },
        "svcReqL": [{ "meth": meth, "req": req, "id": "0" }],
    })
    .to_string()
}

/// The result of the one request in an answer, or its error.
fn answer<T: DeserializeOwned>(text: &str, meth: &str) -> Result<T> {
    let envelope: Envelope<T> =
        serde_json::from_str(text).with_context(|| format!("parsing Rejseplanen's {meth} answer"))?;
    if envelope.err != "OK" {
        bail!("Rejseplanen {meth}: {} {}", envelope.err, envelope.err_txt.unwrap_or_default());
    }
    let Some(res) = envelope.svc_res_l.into_iter().next() else { bail!("Rejseplanen {meth}: no result") };
    if res.err != "OK" {
        bail!("Rejseplanen {meth}: {} {}", res.err, res.err_txt.unwrap_or_default());
    }
    res.res.with_context(|| format!("Rejseplanen {meth}: no result"))
}

/// The visit's planned arrival if it is in the `wanted` hours, else its
/// planned departure if that is: a train arriving 07:52 and leaving 08:00
/// (IC 814 at Odense St.) is on the 08:00 board.
fn in_hours(v: &Visit, wanted: &HashSet<i64>) -> Option<Timestamp> {
    let planned = |e: &Option<Event>| e.as_ref().and_then(|e| e.planned).filter(|&t| wanted.contains(&utc_hour(t)));
    planned(&v.arrival).or_else(|| planned(&v.departure))
}

/// The product class of a run of Rejseplanen's product class bit `cls`.
/// Bit 8 holds the international trains (ECE, RJ, Snälltåget), long-distance
/// as they leave Denmark, the Lokaltog lines (Hillerød's 920R–960R, 8 Dec
/// 2026), regional and staying in it, and the replacement buses ("Togbus"),
/// no train.
fn class(cls: u32, category: Option<&str>, stops: &[Stop]) -> Option<ProductClass> {
    let abroad = || stops.iter().any(|s| s.id.as_deref().is_some_and(|id| !id.starts_with("86")));
    match cls {
        8 if category == Some("Togbus") => None,
        1 | 2 => Some(ProductClass::LongDistance),
        8 if abroad() => Some(ProductClass::LongDistance),
        4 | 8 => Some(ProductClass::Regional),
        _ => None,
    }
}

/// A time of a run: "HHMMSS" on its date, or "DDHHMMSS" days later.
fn time(date: Date, s: &str) -> Result<Timestamp> {
    let (days, clock) = match s.len() {
        6 => (0, s),
        8 => (s.get(..2).context("day offset")?.parse::<i64>()?, s.get(2..).context("time")?),
        _ => bail!("Rejseplanen time {s:?}"),
    };
    let clock = Time::strptime("%H%M%S", clock).with_context(|| format!("Rejseplanen time {s:?}"))?;
    let day = date.checked_add(SignedDuration::from_hours(days.saturating_mul(24)))?;
    zone::earliest(&copenhagen(), DateTime::from_parts(day, clock)).with_context(|| format!("no such time: {day} {s}"))
}

/// One stop of a run.
struct Stop {
    name: String,
    id: Option<String>,
    /// Latitude, longitude.
    position: Option<(f64, f64)>,
    arrival: Option<Moment>,
    departure: Option<Moment>,
    /// Added to the plan: not on the planned path.
    additional: bool,
}

#[derive(Clone, Copy)]
struct Moment {
    planned: Timestamp,
    live: Option<Timestamp>,
    cancelled: bool,
    hidden: bool,
}

impl Stop {
    /// Cancelled both ways (or the one way it has): the train doesn't call.
    fn cancelled(&self) -> bool {
        let moments = || [self.arrival, self.departure].into_iter().flatten();
        moments().next().is_some() && moments().all(|m| m.cancelled)
    }

    /// The stop as Transitous has it from Rejseplanen's feed.
    fn place(&self) -> Place {
        let cancelled = self.cancelled();
        // Cancelled one way, it is called at the other.
        let runs = |m: Option<Moment>| m.filter(|m| cancelled || !m.cancelled);
        let (arrival, departure) = (runs(self.arrival), runs(self.departure));
        let rule = |m: Option<Moment>| m.map(|m| if m.hidden { Rule::NotAllowed } else { Rule::Normal });
        Place {
            name: self.name.clone(),
            stop_id: self.id.as_ref().map(|id| format!("{FEED}{id:0>12}")),
            parent_id: None,
            tz: None,
            lat: self.position.map(|(lat, _)| lat),
            lon: self.position.map(|(_, lon)| lon),
            arrival: arrival.and_then(|m| m.live),
            departure: departure.and_then(|m| m.live),
            scheduled_arrival: arrival.map(|m| m.planned),
            scheduled_departure: departure.map(|m| m.planned),
            cancelled,
            pickup_type: rule(departure),
            dropoff_type: rule(arrival),
        }
    }
}

/// A train's whole run as Rejseplanen has it.
struct Run {
    trip: String,
    number: Option<u32>,
    class: Option<ProductClass>,
    category: Option<String>,
    line: Option<String>,
    stops: Vec<Stop>,
}

impl Run {
    /// The whole run as one ride, like Transitous's of it; none for a
    /// replacement bus or a run of one stop.
    fn leg(&self) -> Option<Leg> {
        let mode = match self.class? {
            ProductClass::LongDistance => Mode::LongDistance,
            ProductClass::Regional => Mode::RegionalRail,
            ProductClass::SBahn => Mode::Suburban,
        };
        let [first, between @ .., last] = self.stops.as_slice() else { return None };
        let (from, to) = (first.place(), last.place());
        let name: Vec<String> = self.category.iter().cloned().chain(self.number.map(|n| n.to_string())).collect();
        Some(Leg {
            mode,
            start_time: from.departure.or(from.scheduled_departure)?,
            end_time: to.arrival.or(to.scheduled_arrival)?,
            display_name: Some(name.join(" ")),
            route_short_name: None,
            route_long_name: None,
            trip_id: Some(format!("{SOURCE}:{}", self.trip)),
            trip_short_name: self.number.map(|n| n.to_string()),
            headsign: Some(last.name.clone()),
            agency_name: None,
            intermediate_stops: between.iter().map(Stop::place).collect(),
            trip_from: Some(from.clone()),
            from,
            to,
            // Ranked as Transitous's copies, which are from Rejseplanen's feed too.
            planner: Some(PlannerId::Transitous),
            run: Some((SOURCE.to_owned(), self.trip.clone())),
            named_number: None,
        })
    }

    /// The train at the station `id`, once per call there.
    fn visits_at(&self, id: &str) -> Vec<Visit> {
        let changed = self.stops.iter().any(|s| s.additional || s.cancelled());
        let path = |stops: &[Stop], planned: bool| -> Vec<String> {
            stops
                .iter()
                .filter(|s| if planned { !s.additional } else { !s.cancelled() })
                .map(|s| s.name.clone())
                .collect()
        };
        let event = |m: Moment, planned_path: Vec<String>, changed_path: Option<Vec<String>>| Event {
            planned: Some(m.planned),
            changed: m.live,
            cancelled: m.cancelled,
            // Rejseplanen marks a way travellers may not take (aOutS, dInS
            // false); unmarked ones are open.
            hidden: Some(m.hidden),
            planned_path,
            changed_path,
        };
        let mut out = Vec::new();
        for (i, stop) in self.stops.iter().enumerate() {
            // A station's platforms of another operator have a sub-stop
            // number, the station's with two digits more: Lokaltog calls at
            // Hillerød St. (8600683) as 860068314 (8 Dec 2026).
            let at = stop.id.as_deref().is_some_and(|s| s.starts_with(id));
            if !at {
                continue;
            }
            let (before, after) =
                (self.stops.get(..i).unwrap_or_default(), self.stops.get(i.saturating_add(1)..).unwrap_or_default());
            out.push(Visit {
                trip: self.trip.clone(),
                seq: u32::try_from(i).unwrap_or(u32::MAX),
                number: self.number,
                class: self.class,
                category: self.category.clone(),
                line: self.line.clone(),
                arrival: stop.arrival.map(|m| event(m, path(before, true), changed.then(|| path(before, false)))),
                departure: stop.departure.map(|m| event(m, path(after, true), changed.then(|| path(after, false)))),
                // The whole run is known: its first stop is where it starts.
                starts: i == 0 && stop.departure.is_some(),
                stop: None,
            });
        }
        out
    }
}

/// The stop `name` with Rejseplanen's number `id` as routes name it: a German
/// one (80xxxxx) as DB's station table does, as its only `Ident` with a name
/// is DB's ("Berlin Hauptbahnhof", Rejseplanen's "Berlin Hbf"). By name:
/// Rejseplanen's German numbers aren't DB's (its Berlin Südkreuz, 8010101, is
/// Erfurt Hbf there). Others keep theirs: "Husum St." in Copenhagen isn't
/// DB's Husum.
fn route_name<'a>(name: &'a str, id: Option<&str>) -> &'a str {
    let german = id.is_some_and(|id| id.len() == 7 && id.starts_with("80"));
    let known = if german { db_stations::by_name(name) } else { None };
    known.map_or(name, |s| s.name)
}

/// A run from a `JourneyDetails` answer.
fn parse_run(res: &JourneyRes) -> Result<Run> {
    let journey = &res.journey;
    let date = Date::strptime("%Y%m%d", &journey.date).with_context(|| journey.date.clone())?;
    let product = res.common.prod_l.get(journey.prod_x).context("Rejseplanen's run: no product")?;
    let ctx = &product.prod_ctx;
    let number: Option<u32> = ctx.num.as_deref().and_then(|n| n.trim().parse().ok());
    let category = ctx.cat_out_l.as_deref().map(str::trim).filter(|c| !c.is_empty()).map(str::to_owned);
    // IC and regional trains carry their number as their line too.
    let line =
        ctx.line.as_deref().map(str::trim).filter(|l| !l.is_empty() && number.is_none_or(|n| *l != n.to_string()));
    let moment =
        |planned: &Option<String>, live: &Option<String>, cancelled: bool, hidden: bool| -> Result<Option<Moment>> {
            let Some(planned) = planned else { return Ok(None) };
            Ok(Some(Moment {
                planned: time(date, planned)?,
                live: live.as_deref().map(|t| time(date, t)).transpose()?,
                cancelled,
                hidden,
            }))
        };
    let mut stops = Vec::new();
    for s in &journey.stop_l {
        let loc = res.common.loc_l.get(s.loc_x).context("Rejseplanen's run: no stop")?;
        stops.push(Stop {
            name: route_name(&loc.name, loc.ext_id.as_deref()).to_owned(),
            id: loc.ext_id.clone(),
            position: loc.crd.as_ref().map(Coordinate::position),
            // aHide and dHide only hide a time shown twice (arrival at the
            // departure's minute), not a way off or on.
            arrival: moment(&s.a_time_s, &s.a_time_r, s.a_cncl, s.a_out_s == Some(false))?,
            departure: moment(&s.d_time_s, &s.d_time_r, s.d_cncl, s.d_in_s == Some(false))?,
            additional: s.is_add,
        });
    }
    // The planned start, as OpenBoards keys its copy: a stop added before the
    // planned origin (`isAdd`) doesn't move it. A train added as a whole
    // (every stop isAdd) starts at its first.
    let start = stops
        .iter()
        .find(|s| !s.additional)
        .or_else(|| stops.first())
        .and_then(|s| s.departure.or(s.arrival))
        .context("Rejseplanen's run: no stops")?;
    let start = start.planned.to_zoned_datetime(zone::berlin()).strftime("%y%m%d%H%M").to_string();
    let trip = number.map_or_else(|| format!("rejseplanen:{}", journey.jid), |n| trip_key(n, &start));
    let class = class(product.cls, ctx.cat_out.as_deref().map(str::trim), &stops);
    Ok(Run { trip, number, class, category, line: line.map(str::to_owned), stops })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Envelope<T> {
    err: String,
    err_txt: Option<String>,
    // Not plain `default`: that would ask for `T: Default`.
    #[serde(default = "Vec::new")]
    svc_res_l: Vec<SvcRes<T>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SvcRes<T> {
    err: String,
    err_txt: Option<String>,
    res: Option<T>,
}

/// A service method's result, which names the method it answers: a request
/// can't be decoded as another method's.
trait MethodRes: DeserializeOwned {
    const METH: &'static str;
}

impl MethodRes for BoardRes {
    const METH: &'static str = "StationBoard";
}

impl MethodRes for LocMatchRes {
    const METH: &'static str = "LocMatch";
}

impl MethodRes for JourneyRes {
    const METH: &'static str = "JourneyDetails";
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BoardRes {
    #[serde(default)]
    jny_l: Vec<BoardJourney>,
}

#[derive(Deserialize)]
struct BoardJourney {
    jid: String,
}

#[derive(Deserialize)]
struct LocMatchRes {
    r#match: LocMatchList,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LocMatchList {
    #[serde(default)]
    loc_l: Vec<Location>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Location {
    name: String,
    ext_id: Option<String>,
    crd: Option<Coordinate>,
}

/// Microdegrees.
#[derive(Deserialize)]
struct Coordinate {
    x: i32,
    y: i32,
}

impl Coordinate {
    /// Latitude, longitude.
    fn position(&self) -> (f64, f64) {
        (f64::from(self.y) / 1e6, f64::from(self.x) / 1e6)
    }
}

#[derive(Deserialize)]
struct JourneyRes {
    common: Common,
    journey: Journey,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Common {
    #[serde(default)]
    loc_l: Vec<Loc>,
    #[serde(default)]
    prod_l: Vec<Product>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Loc {
    name: String,
    ext_id: Option<String>,
    crd: Option<Coordinate>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Product {
    #[serde(default)]
    cls: u32,
    #[serde(default)]
    prod_ctx: ProductContext,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct ProductContext {
    num: Option<String>,
    line: Option<String>,
    cat_out_l: Option<String>,
    /// Rejseplanen's own category code: "Togbus" for a replacement bus.
    cat_out: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Journey {
    jid: String,
    date: String,
    prod_x: usize,
    #[serde(default)]
    stop_l: Vec<JourneyStop>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct JourneyStop {
    loc_x: usize,
    a_time_s: Option<String>,
    a_time_r: Option<String>,
    d_time_s: Option<String>,
    d_time_r: Option<String>,
    #[serde(default)]
    a_cncl: bool,
    #[serde(default)]
    d_cncl: bool,
    /// Whether travellers may alight: false at Södertälje Syd for
    /// Snälltåget 307 southbound (6 Dec 2026).
    a_out_s: Option<bool>,
    /// Whether travellers may board: false at Neumünster for Snälltåget 307.
    d_in_s: Option<bool>,
    #[serde(default)]
    is_add: bool,
}

#[cfg(test)]
#[path = "rejseplanen_tests.rs"]
mod tests;
