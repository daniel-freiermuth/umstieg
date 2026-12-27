//! Transitous's departures standing in for Trafikverket's boards where it
//! has not published its trains yet: it announces them about two weeks ahead.

use std::collections::HashSet;

use futures::future::BoxFuture;
use jiff::{SignedDuration, Timestamp};

use crate::checked;
use crate::motis::{self, Motis};
use crate::plan::Leg;
use crate::timetable::{self, Ask, Board, BoardSource, ChangePoint, Moment, ProductClass, Unboarded};
use crate::trafikverket::{self, Trafikverket};

/// Its name as a source.
pub const SOURCE: &str = "Transitous departures";

/// Trains in Sweden from Transitous's departures with their next stops, at
/// the stations whose boards Trafikverket hasn't published, in the two rounds
/// Trafikverket's are found in: the corridor's Swedish stations, then the
/// change points of the trains there (found as Trafikverket's would be, their
/// stops its stations by position). Without the stops before a board and
/// without arrivals, the boards cover no class: other feeds' trains all stay.
pub struct Departures<'a> {
    motis: &'a Motis,
    tv: &'a Trafikverket,
}

impl<'a> Departures<'a> {
    pub const fn new(motis: &'a Motis, tv: &'a Trafikverket) -> Self {
        Self { motis, tv }
    }
}

impl BoardSource for Departures<'_> {
    fn name(&self) -> &'static str {
        SOURCE
    }

    /// As the boards they stand in for: past Trafikverket's horizon, Entur's
    /// and Trafiklab's copies of an Öresundståg are one train by their times.
    fn settles_copies(&self) -> bool {
        true
    }

    /// Trafikverket's stations: their boards, where Trafikverket doesn't
    /// publish them.
    fn board_id<'b>(&self, station: &'b timetable::Station) -> Option<&'b str> {
        station.id(trafikverket::SOURCE)
    }

    /// The station's rail departures, each up to its last stop; at a
    /// discovered station not its commuter trains. Transitous's stop if
    /// known, else Trafikverket's station by position.
    fn board<'b>(&'b self, ask: &'b Ask<'b>) -> BoxFuture<'b, Result<Board, Unboarded>> {
        Box::pin(async move {
            let (Some(&from), Some(&last)) = (ask.hours.first(), ask.hours.last()) else {
                return Ok(Board::default());
            };
            let until = checked::later_or_max(last, SignedDuration::from_hours(1));
            let stations = self.tv.stations().await?;
            let center = stations.iter().find(|s| s.signature == ask.id).and_then(|s| s.position);
            let legs = self.motis.onward(ask.station.id(motis::SOURCE), center, from, until).await?;
            let keep = |leg: &Leg| leg.class().is_some_and(|class| !ask.discovered || class != ProductClass::SBahn);
            Ok(Board { legs: legs.into_iter().filter(keep).collect(), ..Board::default() })
        })
    }

    fn failure(&self, id: &str, e: &anyhow::Error) -> String {
        format!("Transitous departures at {id}: {e:#}")
    }

    /// Trafikverket's change points on its trains, their stops Trafikverket's
    /// stations nearby.
    fn change_points(
        &self,
        boards: &[(&timetable::Station, &Board)],
        line: Option<((f64, f64), (f64, f64))>,
    ) -> Vec<ChangePoint> {
        let Some(list) = self.tv.fetched_stations() else { return Vec::new() };
        let runs: Vec<trafikverket::Run> =
            boards.iter().flat_map(|(_, b)| &b.legs).map(|leg| onward_run(leg, &list)).collect();
        let boarded: HashSet<&str> = boards.iter().filter_map(|(s, _)| s.id(trafikverket::SOURCE)).collect();
        let spans = trafikverket::change_points(&runs, &trafikverket::by_signature(&list), line, &boarded);
        trafikverket::found_at(&list, spans)
    }
}

/// A Transitous ride as a Trafikverket run: its stops at Trafikverket's
/// stations nearby (any country; others left out, one per station).
fn onward_run(leg: &Leg, list: &[trafikverket::Station]) -> trafikverket::Run {
    let moment = |planned: Option<Timestamp>, live: Option<Timestamp>, cancelled: bool| {
        planned.or(live).map(|planned| Moment { planned, live, cancelled })
    };
    let mut stops: Vec<trafikverket::Stop> = Vec::new();
    for p in std::iter::once(&leg.from).chain(&leg.intermediate_stops).chain(std::iter::once(&leg.to)) {
        let Some(here) = p.lat.zip(p.lon) else { continue };
        let nearest = list
            .iter()
            .filter_map(|s| Some((s, timetable::meters(s.position?, here))))
            .filter(|&(_, m)| m <= trafikverket::SAME_STATION_METERS)
            .min_by(|a, b| a.1.total_cmp(&b.1));
        let Some((station, _)) = nearest else { continue };
        if stops.last().is_some_and(|s| s.signature == station.signature) {
            continue;
        }
        stops.push(trafikverket::Stop {
            signature: station.signature.clone(),
            arrival: moment(p.scheduled_arrival, p.arrival, p.cancelled),
            departure: moment(p.scheduled_departure, p.departure, p.cancelled),
        });
    }
    trafikverket::Run {
        key: trafikverket::RunKey { ident: leg.trip_id.clone().unwrap_or_default(), date: String::new() },
        product: None,
        class: leg.class().unwrap_or(ProductClass::Regional),
        stops,
    }
}
