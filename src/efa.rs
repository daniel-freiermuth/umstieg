//! EFA (Mentz) journey planners of German transit associations, e.g. the VRN.
//! They know local trams and buses that Transitous can miss (RNV 4 Bad
//! Dürkheim → Mannheim on Saturdays). Answers are turned into MOTIS
//! itineraries, so the timetable treats them like any other rough route.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use futures::future::{BoxFuture, join_all};
use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;

use crate::cache::DiskCache;
use crate::checked;
use crate::plan::{Answer, Itinerary, Leg, Mode, Place, Planner, PlannerId, Rule, Stop};
use crate::sketch::{self, Sketch};
use crate::zone;

/// Trips asked for per request; EFA answers with about this many departures.
const TRIPS_PER_REQUEST: &str = "6";
const CACHE_TTL: Duration = Duration::from_mins(10);
const ATTEMPTS: u32 = 3;
/// First retry delay, doubled per attempt; tests don't wait seconds.
const BACKOFF: Duration = if cfg!(test) { Duration::from_millis(1) } else { Duration::from_secs(1) };
/// A request still unanswered after this is given up on.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
/// EFA answers with several trips per request; ask it this often across the departures.
const STEP: SignedDuration = SignedDuration::from_hours(1);
/// Trip ids of EFA runs start with this.
const TRIP_PREFIX: &str = "efa:";

#[derive(Deserialize)]
struct TripResponse {
    #[serde(default)]
    journeys: Vec<Journey>,
}

#[derive(Deserialize)]
struct Journey {
    #[serde(default)]
    legs: Vec<EfaLeg>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EfaLeg {
    duration: Option<i64>,
    origin: EfaStop,
    destination: EfaStop,
    transportation: Option<Transportation>,
    #[serde(default)]
    stop_sequence: Vec<EfaStop>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EfaStop {
    name: Option<String>,
    id: Option<String>,
    /// `[lat, lon]` with `coordOutputFormat=WGS84[dd.ddddd]`.
    coord: Option<Vec<f64>>,
    arrival_time_planned: Option<Timestamp>,
    arrival_time_estimated: Option<Timestamp>,
    departure_time_planned: Option<Timestamp>,
    departure_time_estimated: Option<Timestamp>,
    properties: Option<StopProperties>,
}

/// What EFA says about a stop of a ride: `callType` `NOBOARDING` or
/// `NOALIGHTING` where passengers may not board or alight (VRN EFA: ICE 886
/// northwards at Hamburg-Harburg, `NOBOARDING`).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StopProperties {
    #[serde(default)]
    call_type: Vec<String>,
}

impl EfaStop {
    /// Whether the stop has `call_type` among its properties.
    fn says(&self, call_type: &str) -> bool {
        self.properties.as_ref().is_some_and(|p| p.call_type.iter().any(|c| c == call_type))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Transportation {
    id: Option<String>,
    /// `ICE 273 InterCityExpress`, `R-Bahn RE2`.
    name: Option<String>,
    number: Option<String>,
    product: Option<Product>,
    destination: Option<Named>,
    properties: Option<TransportProperties>,
}

#[derive(Deserialize)]
struct Product {
    class: Option<i64>,
}

#[derive(Deserialize)]
struct Named {
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransportProperties {
    train_number: Option<String>,
    trip_code: Option<i64>,
}

pub struct Efa {
    http: reqwest::Client,
    base: String,
    disk: DiskCache,
    requests: AtomicUsize,
    sketch: Sketch,
}

/// EFA addresses German stops by their DHID ("de:07332:116"), which DELFI
/// stop ids in Transitous carry ("de-DELFI_de:07332:116_G").
fn dhid(stop_id: &str) -> Option<String> {
    let id = stop_id.strip_prefix("de-DELFI_")?;
    let id = id.strip_suffix("_G").unwrap_or(id);
    id.starts_with("de:").then(|| id.to_owned())
}

impl Efa {
    pub fn new(base: &str, user_agent: &str) -> Result<Self> {
        Ok(Self {
            http: crate::http::client(user_agent, REQUEST_TIMEOUT)?,
            base: base.trim_end_matches('/').to_owned(),
            disk: DiskCache::new("efa", CACHE_TTL),
            requests: AtomicUsize::new(0),
            sketch: Sketch::default(),
        })
    }

    /// This client, drawing the trains of its answers on `sketch`.
    pub fn sketching(self, sketch: Sketch) -> Self {
        Self { sketch, ..self }
    }

    /// This client, asking again instead of reusing recent answers if `refresh`.
    pub fn refreshing(self, refresh: bool) -> Self {
        Self { disk: self.disk.refreshing(refresh), ..self }
    }

    pub fn request_count(&self) -> usize {
        self.requests.load(Ordering::Relaxed)
    }

    /// Journeys from `from` to `to` (DHIDs) departing from `time` on; their trains are drawn.
    pub async fn trips(&self, from: &str, to: &str, time: Timestamp) -> Result<Vec<Itinerary>> {
        let local = zone::berlin().to_datetime(time);
        let query = [
            ("outputFormat", "rapidJSON".to_owned()),
            ("coordOutputFormat", "WGS84[dd.ddddd]".to_owned()),
            ("type_origin", "any".to_owned()),
            ("name_origin", from.to_owned()),
            ("type_destination", "any".to_owned()),
            ("name_destination", to.to_owned()),
            ("itdDate", local.strftime("%Y%m%d").to_string()),
            ("itdTime", local.strftime("%H%M").to_string()),
            ("itdTripDateTimeDepArr", "dep".to_owned()),
            ("calcNumberOfTrips", TRIPS_PER_REQUEST.to_owned()),
            ("useRealtime", "1".to_owned()),
        ];
        let url = format!("{}/XML_TRIP_REQUEST2", self.base);
        let itineraries = self
            .disk
            .get_or_fetch(&format!("{url}{query:?}"), self.get(&url, &query), |text| {
                parse(text).with_context(|| format!("decoding {url}"))
            })
            .await?;
        self.sketch.draw_all(|| sketch::itineraries(&itineraries));
        Ok(itineraries)
    }

    async fn get(&self, url: &str, query: &[(&str, String)]) -> Result<String> {
        for attempt in 1..=ATTEMPTS {
            self.requests.fetch_add(1, Ordering::Relaxed);
            let sent_at = std::time::Instant::now();
            let result = async {
                let resp = self.http.get(url).query(query).send().await?.error_for_status()?;
                resp.text().await
            }
            .await;
            tracing::debug!(url, ?query, ok = result.is_ok(), attempt, elapsed = ?sent_at.elapsed(), "EFA");
            match result {
                Ok(text) => return Ok(text),
                Err(e) if attempt < ATTEMPTS => {
                    let wait = BACKOFF.saturating_mul(2_u32.saturating_pow(attempt));
                    tracing::warn!(url, attempt, "EFA: {e}; retrying in {wait:?}");
                    tokio::time::sleep(wait).await;
                }
                Err(e) => return Err(e).with_context(|| format!("GET {url}")),
            }
        }
        bail!("GET {url}: no attempts left")
    }
}

/// EFA as a planner, between German stops (by DHID). Asked every `STEP`
/// across the window, without skipping empty hours as Transitous's slices
/// do: EFA answers journeys whose first train leaves before the time asked
/// (RNV 4 at 04:13 for 05:00), so the time it answers from is not the first
/// departure, and its first departure doesn't show that the hours before it
/// are empty. Failures only cost coverage: each is a note.
impl Planner for Efa {
    fn id(&self) -> PlannerId {
        PlannerId::Efa
    }

    fn plan<'a>(
        &'a self,
        from: &'a Stop,
        to: &'a Stop,
        time: Timestamp,
        window: SignedDuration,
        _known: Option<Vec<Itinerary>>,
    ) -> Option<BoxFuture<'a, Answer>> {
        let (from, to) = (dhid(&from.id)?, dhid(&to.id)?);
        Some(Box::pin(async move {
            let (mut found, mut notes) = (Vec::new(), Vec::new());
            for result in join_all(starts(time, window).into_iter().map(|t| self.trips(&from, &to, t))).await {
                match result {
                    Ok(trips) => found.extend(trips),
                    Err(e) => notes.push(format!("EFA {from} → {to}: {e:#}")),
                }
            }
            Answer { found: Ok(found), notes }
        }))
    }
}

/// Request times `STEP` apart across the window, the first at its start even
/// when it is empty. Its end saturates: a window reaching past representable
/// time just ends there.
fn starts(time: Timestamp, window: SignedDuration) -> Vec<Timestamp> {
    let end = checked::later_or_max(time, window);
    let mut starts = Vec::new();
    let mut t = Some(time);
    while let Some(at) = t.filter(|&at| at == time || at < end) {
        starts.push(at);
        t = at.checked_add(STEP).ok();
    }
    starts
}

/// MOTIS mode for an EFA product class; `None` for what is no ride and has
/// no line or run of its own: walks, staying aboard while the vehicle becomes
/// another run (97, "nicht umsteigen": Freiburg's bus 17 at Laßbergstraße)
/// and guaranteed connections (98, "Gesicherter Anschluss", known only from
/// <https://efa-docs.norlon.de/producttypes-672307d0>).
const fn mode(class: i64) -> Option<Mode> {
    Some(match class {
        0 | 13 => Mode::RegionalRail,
        14..=16 => Mode::HighspeedRail,
        1 => Mode::Suburban,
        2 => Mode::Subway,
        3 | 4 => Mode::Tram,
        9 => Mode::Ferry,
        97..=100 | 105..=107 => return None,
        _ => Mode::Bus,
    })
}

fn place(s: &EfaStop) -> Place {
    let coord = s.coord.as_deref().filter(|c| c.len() == 2);
    Place {
        name: s.name.clone().unwrap_or_default(),
        stop_id: s.id.clone(),
        parent_id: None,
        tz: None,
        lat: coord.and_then(|c| c.first().copied()),
        lon: coord.and_then(|c| c.get(1).copied()),
        arrival: s.arrival_time_estimated.or(s.arrival_time_planned),
        departure: s.departure_time_estimated.or(s.departure_time_planned),
        scheduled_arrival: s.arrival_time_planned,
        scheduled_departure: s.departure_time_planned,
        cancelled: false,
        // EFA names the restricted calls only: the others allow.
        pickup_type: Some(if s.says("NOBOARDING") { Rule::NotAllowed } else { Rule::Normal }),
        dropoff_type: Some(if s.says("NOALIGHTING") { Rule::NotAllowed } else { Rule::Normal }),
    }
}

/// The journeys of a trip request's answer (`rapidJSON`).
pub fn parse(text: &str) -> Result<Vec<Itinerary>> {
    let response: TripResponse = serde_json::from_str(text)?;
    Ok(response.journeys.iter().filter_map(itinerary).collect())
}

/// `journey` as an itinerary; none where it has no ride or can't be used: a
/// time is missing, or what a leg is (its product class) or which run it
/// rides (line id and trip code). A guess at the latter would make one train
/// of different runs.
fn itinerary(journey: &Journey) -> Option<Itinerary> {
    let mut legs = Vec::new();
    let mut clock: Option<Timestamp> = None;
    for leg in &journey.legs {
        let (from, to) = (place(&leg.origin), place(&leg.destination));
        let Some((transport, class)) = leg.transportation.as_ref().and_then(|t| Some((t, t.product.as_ref()?.class?)))
        else {
            tracing::warn!(from = from.name, to = to.name, "EFA: journey dropped: a leg without product class");
            return None;
        };
        let Some(mode) = mode(class) else {
            // No ride: EFA gives its duration, times follow from the legs around it.
            // A duration beyond representable time makes the journey unusable.
            let start = from.departure.or(clock)?;
            let end = start.checked_add(SignedDuration::from_secs(leg.duration.unwrap_or(0))).ok()?;
            legs.push(walk(from, to, start, end));
            clock = Some(end);
            continue;
        };
        let category = category(transport);
        let mode = if category.is_some_and(crate::timetable::is_long_distance) { Mode::LongDistance } else { mode };
        let name = match (category, transport.number.as_deref()) {
            (Some(category), Some(number)) => Some(format!("{category} {number}")),
            _ => transport.number.clone(),
        };
        let start = from.departure?;
        let end = to.arrival?;
        let properties = transport.properties.as_ref();
        let train_number = properties.and_then(|p| p.train_number.clone());
        // One id per run, shared by every journey using it, so the timetable
        // merges them: the line's id and the trip code, the same on either
        // side of midnight, then the day. Trip code 0 is EFA's for no run (its
        // walks have it).
        let code = properties.and_then(|p| p.trip_code).filter(|&code| code != 0);
        let (Some(line), Some(code)) = (transport.id.as_deref(), code) else {
            tracing::warn!(
                from = from.name,
                to = to.name,
                %start,
                name,
                "EFA: journey dropped: a ride without line id or trip code"
            );
            return None;
        };
        let run = format!("{line}:{code}");
        let day = zone::berlin().to_datetime(from.scheduled_departure.unwrap_or(start)).strftime("%Y%m%d");
        let stops = &leg.stop_sequence;
        let inner = stops.get(1..stops.len().saturating_sub(1)).unwrap_or_default();
        let intermediate = inner.iter().map(place).collect();
        let mut ride = Leg {
            trip_from: None,
            mode,
            from,
            to,
            start_time: start,
            end_time: end,
            display_name: name.clone(),
            route_short_name: name,
            route_long_name: None,
            trip_id: Some(format!("{TRIP_PREFIX}{run}:{day}")),
            trip_short_name: train_number,
            headsign: transport.destination.as_ref().and_then(|d| d.name.clone()),
            agency_name: None,
            intermediate_stops: intermediate,
            planner: Some(PlannerId::Efa),
            run: None,
            named_number: None,
        };
        identify(&mut ride, run);
        legs.push(ride);
        clock = Some(end);
    }
    legs.iter().any(Leg::is_transit).then_some(Itinerary { legs })
}

/// `ride` as EFA's: its planner; its `run` ("ddb:920S5:D:R:j26:1454", the
/// line's id and the trip code) with the data EFA has the line from, which
/// lists each run once (DB's "ddb"; it carries Karlsruhe's S-lines from KVV's
/// data as well); and, a rail train without `trainNumber`, the number its
/// name has after the category ("ICE 273", "Zug 4711").
pub fn identify(ride: &mut Leg, run: String) {
    ride.planner = Some(PlannerId::Efa);
    let data = run.split(':').next().unwrap_or_default();
    ride.run = Some((format!("{TRIP_PREFIX}{data}"), run));
    if ride.train_number().is_none() && ride.class().is_some() {
        ride.named_number = ride.label().split_once(' ').and_then(|(_, n)| n.parse().ok()).filter(|&n| n > 0);
    }
}

/// The category in front of the number in EFA's name: "ICE" for
/// `ICE 273 InterCityExpress` with number 273, where the number alone says
/// less. A number like "RE2" names the line already.
fn category(transport: &Transportation) -> Option<&str> {
    let number = transport.number.as_deref().filter(|n| n.chars().all(|c| c.is_ascii_digit()))?;
    let mut words = transport.name.as_deref()?.split_whitespace();
    let category = words.next()?;
    (words.next() == Some(number)).then_some(category)
}

const fn walk(from: Place, to: Place, start: Timestamp, end: Timestamp) -> Leg {
    Leg {
        trip_from: None,
        mode: Mode::Walk,
        from,
        to,
        start_time: start,
        end_time: end,
        display_name: None,
        route_short_name: None,
        route_long_name: None,
        trip_id: None,
        trip_short_name: None,
        headsign: None,
        agency_name: None,
        intermediate_stops: Vec::new(),
        planner: Some(PlannerId::Efa),
        run: None,
        named_number: None,
    }
}

#[cfg(test)]
#[path = "efa_tests.rs"]
mod tests;
