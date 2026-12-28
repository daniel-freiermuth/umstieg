//! DB OpenBoards API (DB API Marketplace): departures and arrivals of German
//! stations, planned and live data in one answer. It replaces the Timetables
//! API, which DB switches off around mid-2027; `Db` asks it for German
//! stations, and Timetables for foreign ones, which OpenBoards refuses.

use std::collections::HashMap;

use anyhow::{Context, Result};
use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;

use crate::board::{Event, Visit, trip_key};
use crate::db_stations;
use crate::timetable::{ProductClass, is_long_distance};
use crate::zone;

/// Stops a board lists before (arrivals) or after (departures) the station:
/// all of them, as Timetables' paths have; the API lists 3 unless asked.
const MAX_VIA_STOPS: u32 = 100;
/// The API's maximum; a board cut there says so (`truncatedTransportTypes`).
const MAX_ENTRIES_PER_TYPE: u32 = 50;

#[derive(Debug, Clone, Copy)]
pub enum Board {
    Departures,
    Arrivals,
}

impl Board {
    pub const fn path(self) -> &'static str {
        match self {
            Self::Departures => "/departures",
            Self::Arrivals => "/arrivals",
        }
    }
}

/// The request for `[start, end)` at `eva` and the other train stations of
/// its interchange area, which DB gives EVA numbers of their own: München
/// Hbf's regional trains to Tutzing leave from "München Hbf Gl.27-36"
/// (8098261), its S-Bahn from "München Hbf (tief)" (8098263). Names in German
/// only, as Timetables gives them ("Frankfurt(Main)Süd").
pub fn request(eva: &str, start: Timestamp, end: Timestamp) -> String {
    let local = |t: Timestamp| t.to_zoned_datetime(zone::berlin()).strftime("%Y-%m-%dT%H:%M:%S%:z").to_string();
    serde_json::json!({
        "stopPlaceOrStation": { "evaNumbers": [eva] },
        "timeWindow": { "timeStart": local(start), "timeEnd": local(end) },
        "maxViaStops": MAX_VIA_STOPS,
        "maxEntriesPerTransportType": MAX_ENTRIES_PER_TYPE,
        "languages": ["deu"],
    })
    .to_string()
}

/// The hour from `hour`, the window a station's board is asked for.
pub fn hour_window(hour: Timestamp) -> Result<(Timestamp, Timestamp)> {
    Ok((hour, hour.checked_add(SignedDuration::from_hours(1)).context("an hour past representable time")?))
}

/// One board's trains of a window.
pub struct Answer {
    /// Each train's arrival or departure planned within the window; `pair` joins them.
    pub visits: Vec<Visit>,
    /// Classes the board has, or may have, more trains of than it lists.
    pub cut: Vec<ProductClass>,
    /// The stations on its trains' routes the station table (`db_stations`)
    /// lacks: their names, as the visits' paths have them, and EVA numbers.
    pub stations: Vec<(String, String)>,
}

/// The arrivals or departures (`board`) planned within `[start, end)`.
/// The API's window also holds trains planned earlier that run late into it.
/// Replacement buses aren't trains (Timetables doesn't list them).
pub fn parse(json: &str, board: Board, (start, end): (Timestamp, Timestamp)) -> Result<Answer> {
    let answer: Json = serde_json::from_str(json).context("parsing OpenBoards JSON")?;
    let names: HashMap<&str, &str> =
        answer.stop_places.iter().filter_map(|s| Some((s.eva_number.as_str(), s.name()?))).collect();
    let entries = match board {
        Board::Departures => &answer.departures,
        Board::Arrivals => &answer.arrivals,
    };
    let mut visits = Vec::new();
    for entry in entries {
        let real_type = entry.transport.replacement.as_ref().and_then(|r| r.real_type.as_deref());
        if real_type == Some("BUS") {
            continue;
        }
        let planned: Timestamp = entry.time_schedule.parse().with_context(|| entry.time_schedule.clone())?;
        if (start..end).contains(&planned) {
            visits.push(visit(entry, board, planned, &names)?);
        }
    }
    let mut cut = Vec::new();
    for kind in &answer.meta.truncated_transport_types {
        match kind.class() {
            Ok(class) => cut.push(class),
            Err(unknown) => {
                // The trains left out may be of any class.
                tracing::warn!("OpenBoards: board cut in unknown transport type {unknown:?}: no class is complete");
                cut.extend(ProductClass::ALL);
            }
        }
    }
    let stations = names
        .iter()
        .filter(|(eva, _)| db_stations::by_eva(eva).is_none())
        .map(|(&eva, &name)| (name.to_owned(), eva.to_owned()))
        .collect();
    Ok(Answer { visits, cut, stations })
}

/// Joins each train's arrival and departure at the station into one visit.
/// A train with more halves (calling twice) keeps them apart: nothing says
/// which arrival goes with which departure.
pub fn pair(halves: Vec<Visit>) -> Vec<Visit> {
    let mut by_trip: HashMap<String, Vec<Visit>> = HashMap::new();
    for half in halves {
        by_trip.entry(half.trip.clone()).or_default().push(half);
    }
    let mut out = Vec::new();
    for mut visits in by_trip.into_values() {
        if let [a, b] = visits.as_mut_slice() {
            let (arrival, departure) = if a.arrival.is_some() { (a, b) } else { (b, a) };
            let time = |e: &Option<Event>| e.as_ref().and_then(|e| e.planned);
            if let (Some(arrives), Some(departs)) = (time(&arrival.arrival), time(&departure.departure))
                && departs >= arrives
            {
                arrival.departure = departure.departure.take();
                // A train now starting here (ICE 1655 at Frankfurt Hbf) still lists its
                // cancelled arrival: the departure says it starts.
                arrival.starts |= departure.starts;
            }
        }
        visits.retain(|v| v.arrival.is_some() || v.departure.is_some());
        out.extend(visits);
    }
    out
}

fn visit(entry: &Entry, board: Board, planned: Timestamp, names: &HashMap<&str, &str>) -> Result<Visit> {
    let info = &entry.journey_info;
    let transport = &entry.transport;
    let start: Timestamp = info.scheduled_start_time.parse().with_context(|| info.scheduled_start_time.clone())?;
    let start = zone::berlin().to_datetime(start).strftime("%y%m%d%H%M").to_string();

    // Arrivals list the stops before the station nearest first.
    let vias: Vec<&Via> = match board {
        Board::Departures => transport.via.iter().collect(),
        Board::Arrivals => transport.via.iter().rev().collect(),
    };
    let planned_vias: Vec<&str> = vias.iter().filter(|v| !v.additional).map(|v| v.eva_number.as_str()).collect();
    let running: Vec<&str> = vias.iter().filter(|v| !v.cancelled).map(|v| v.eva_number.as_str()).collect();
    let changed = vias.iter().any(|v| v.cancelled || v.additional)
        || info.differing_origin.is_some()
        || info.differing_destination.is_some();
    // Names in travel order; the station itself isn't on its paths (a train
    // now starting here has it as `differingOrigin`).
    let names_of = |evas: Vec<&str>| -> Vec<String> {
        evas.into_iter()
            .filter(|&e| e != entry.eva_number)
            .filter_map(|e| names.get(e).map(|&n| n.to_owned()))
            .collect()
    };
    let (planned_path, changed_path) = match board {
        Board::Departures => {
            let end = info.differing_destination.as_ref().unwrap_or(&info.destination).eva_number.as_str();
            let mut now = running;
            if let Some(i) = now.iter().position(|&e| e == end) {
                now.truncate(i);
            }
            now.push(end);
            let mut then = planned_vias;
            then.push(&info.destination.eva_number);
            (names_of(then), changed.then(|| names_of(now)))
        }
        Board::Arrivals => {
            let start = info.differing_origin.as_ref().unwrap_or(&info.origin).eva_number.as_str();
            let skip = running.iter().position(|&e| e == start).map_or(0, |i| i.saturating_add(1));
            let now = std::iter::once(start).chain(running.into_iter().skip(skip)).collect();
            let then = std::iter::once(info.origin.eva_number.as_str()).chain(planned_vias).collect();
            (names_of(then), changed.then(|| names_of(now)))
        }
    };

    let changed_time = if entry.time_type == "SCHEDULE" {
        None
    } else {
        Some(entry.time.parse().with_context(|| entry.time.clone())?)
    };
    let seq = match board {
        Board::Arrivals => u32::try_from(planned_path.len()).unwrap_or(u32::MAX),
        Board::Departures => 0,
    };
    let event = Some(Event {
        planned: Some(planned),
        changed: changed_time,
        cancelled: entry.cancelled,
        planned_path,
        changed_path,
        ..Event::default()
    });
    let (arrival, departure) = match board {
        Board::Departures => (None, event),
        Board::Arrivals => (event, None),
    };
    Ok(Visit {
        trip: trip_key(transport.journey_number, &start),
        seq,
        number: Some(transport.journey_number),
        class: transport.kind.class().map_or_else(
            |unknown| {
                tracing::debug!("OpenBoards: unknown transport type {unknown:?}");
                is_long_distance(&transport.category).then_some(ProductClass::LongDistance)
            },
            Some,
        ),
        category: Some(transport.category.clone()),
        line: transport.line.as_ref().map(|l| l.name.clone()),
        arrival,
        departure,
        // Its (changed) origin is this station: it starts here.
        starts: matches!(board, Board::Departures)
            && info.differing_origin.as_ref().unwrap_or(&info.origin).eva_number == entry.eva_number,
        stop: Some(entry.eva_number.clone()),
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Json {
    #[serde(default)]
    departures: Vec<Entry>,
    #[serde(default)]
    arrivals: Vec<Entry>,
    #[serde(default)]
    stop_places: Vec<StopPlace>,
    #[serde(default)]
    meta: Meta,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Meta {
    #[serde(default)]
    truncated_transport_types: Vec<TransportType>,
}

#[derive(Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum TransportType {
    HighSpeedTrain,
    IntercityTrain,
    InterRegionalTrain,
    RegionalTrain,
    CityTrain,
    /// Any other, by the API's name for it.
    #[serde(untagged)]
    Other(String),
}

impl TransportType {
    /// Its product class; the API's name for a type not known.
    fn class(&self) -> Result<ProductClass, &str> {
        match self {
            Self::HighSpeedTrain | Self::IntercityTrain | Self::InterRegionalTrain => Ok(ProductClass::LongDistance),
            Self::RegionalTrain => Ok(ProductClass::Regional),
            Self::CityTrain => Ok(ProductClass::SBahn),
            Self::Other(name) => Err(name),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StopPlace {
    eva_number: String,
    #[serde(default)]
    localized_names: Vec<LocalizedName>,
}

impl StopPlace {
    /// Its name (`db_stations::name_of`); asked in German only (`request`).
    fn name(&self) -> Option<&str> {
        self.localized_names.first().map(|n| db_stations::name_of(&self.eva_number, &n.name))
    }
}

#[derive(Deserialize)]
struct LocalizedName {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    eva_number: String,
    time_schedule: String,
    time: String,
    time_type: String,
    #[serde(default)]
    cancelled: bool,
    journey_info: JourneyInfo,
    transport: Transport,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct JourneyInfo {
    origin: Stop,
    destination: Stop,
    differing_origin: Option<Stop>,
    differing_destination: Option<Stop>,
    scheduled_start_time: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stop {
    eva_number: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Transport {
    #[serde(rename = "type")]
    kind: TransportType,
    category: String,
    journey_number: u32,
    line: Option<Line>,
    #[serde(default)]
    via: Vec<Via>,
    #[serde(rename = "replacementTransport")]
    replacement: Option<Replacement>,
}

#[derive(Deserialize)]
struct Line {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Via {
    eva_number: String,
    #[serde(default)]
    cancelled: bool,
    #[serde(default)]
    additional: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Replacement {
    real_type: Option<String>,
}

#[cfg(test)]
#[path = "openboards_tests.rs"]
mod tests;
