//! What bahn.de needs to show a connection the page found, priced and ready
//! to book (`web/booking.ts` builds the link): DB's EVA number of each
//! station, and for each train DB sells, its name as bahn.de writes it and
//! its planned times.
//!
//! bahn.de's search opens a connection given as its "reconstruction
//! context" (`ctxRecon`): per train, both ends by EVA number, the planned
//! departure and arrival, and the train's name. Probed 21 Dec 2026: a
//! context joining ECE 151 Frankfurt → Mannheim with ICE 513 on to München,
//! a change DB doesn't offer itself (it pairs ECE 151 with ICE 913), was
//! priced (Super Sparpreis €89.99, Flexpreis €140.10) and opened for
//! booking; stations given by their EVA number alone did. A context without
//! train names was refused (500).

use serde::Serialize;

use crate::db;
use crate::timetable::{PerStation, PerTrip, ProductClass, StationIdx, Timetable, Trip, TripIdx};

/// Long-distance trains bahn.de lists but doesn't sell: `FlixTrain`, and
/// `WESTbahn`, whose WB 963 Augsburg Hbf → München-Pasing bahn.de's search
/// listed without a price beside priced DB trains (22 Dec 2026, asked 21 Dec).
const NOT_SOLD: [&str; 2] = ["FLX", "WB"];

/// A train as bahn.de knows it.
#[derive(Serialize, Debug, PartialEq, Eq)]
pub struct Train {
    /// bahn.de's name for it, laid out as its contexts are: the category in
    /// 8 columns, the number or line right-aligned in 9.
    pub name: String,
    pub calls: Vec<Call>,
}

/// A call: station, planned arrival and departure in unix minutes, and DB's
/// EVA number of the stop where it isn't the station's (`Call::stop`).
pub type Call = (StationIdx, Option<i64>, Option<i64>, Option<String>);

/// What the page needs to send a connection to bahn.de.
#[derive(Serialize)]
pub struct Out {
    /// DB's EVA number of each station, null where DB doesn't know it.
    pub stations: PerStation<Option<String>>,
    /// Each train in `trips` that DB sells, by trip; null for the others.
    pub trains: PerTrip<Option<Train>>,
}

/// bahn.de's name for a train: as its contexts give them (probed 21 Dec
/// 2026, Mannheim Hbf → Heidelberg Hbf and Frankfurt → München), a
/// long-distance train by category and number ("ECE 151", "ICE 1173"), an
/// S-Bahn by its line ("S3"), any other regional train by its number alone
/// ("4658" for RE60 4658, "15309" for RB68 15309). None for what DB doesn't
/// sell: trains without a class (trams, buses) or number, and `FlixTrain`.
pub fn name(trip: &Trip) -> Option<String> {
    let label = crate::timetable::name(&trip.label);
    let number = trip.numbers.first()?.to_string();
    let (category, id) = match trip.class? {
        ProductClass::LongDistance => {
            let category = label.split_whitespace().next()?;
            if NOT_SOLD.contains(&category) {
                return None;
            }
            (category, number)
        }
        ProductClass::Regional => ("", number),
        ProductClass::SBahn => {
            let line: String = label.split_whitespace().collect();
            ("", line)
        }
    };
    Some(format!("{category:<8}{id:>9}"))
}

/// The EVA numbers of all stations, and the trains DB sells among `trips`.
pub fn out(tt: &Timetable, trips: impl IntoIterator<Item = TripIdx>) -> anyhow::Result<Out> {
    let stations: PerStation<Option<String>> =
        tt.stations.iter().map(|s| s.id(db::SOURCE).map(str::to_owned)).collect();
    let mut trains: PerTrip<Option<Train>> = std::iter::repeat_with(|| None).take(tt.trips.len()).collect();
    let minute = |t: crate::timetable::Time| t.planned.as_second().div_euclid(60);
    for i in trips {
        let trip = tt.trip(i)?;
        let Some(name) = name(trip) else { continue };
        let mut calls = Vec::with_capacity(trip.calls.len());
        for c in &trip.calls {
            let own = stations.get(c.station)?.as_ref();
            let stop = c.stop.clone().filter(|s| own != Some(s));
            calls.push((c.station, c.arrival.map(minute), c.departure.map(minute), stop));
        }
        *trains.get_mut(i)? = Some(Train { name, calls });
    }
    Ok(Out { stations, trains })
}

#[cfg(test)]
#[path = "bahn_tests.rs"]
mod tests;
