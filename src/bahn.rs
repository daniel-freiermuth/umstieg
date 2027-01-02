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

use std::cmp::Reverse;
use std::collections::BTreeMap;

use jiff::Timestamp;
use serde::Serialize;

use crate::db;
use crate::foreign_stations;
use crate::timetable::{PerStation, PerTrip, ProductClass, Station, StationIdx, Timetable, Trip, TripIdx};

/// Trains bahn.de lists but doesn't sell: `FlixTrain`, and
/// `WESTbahn`, whose WB 963 Augsburg Hbf → München-Pasing bahn.de's search
/// listed without a price beside priced DB trains (22 Dec 2026, asked 21 Dec).
/// DELFI calls `WESTbahn`'s trains "DRF (964)", bahn.de's category for it and
/// `RegioJet`; Transitous labels `FlixTrain`'s by name and line, without a number.
const NOT_SOLD: [&str; 4] = ["FLX", "FlixTrain", "WB", "DRF"];

/// Long-distance categories bahn.de's contexts were seen to name trains by, in
/// Germany ICE, ECE and abroad RJ 384, ECE 392 and DSB's IC 854 in bahn.de's answer for
/// Mannheim Hbf → Göteborg Central (3 Jan 2027), SBB's IC 981 in that for
/// Frankfurt(Main)Hbf → Interlaken Ost, RJ 653, EC 213 and NJ 40294 in that for
/// Graz Hbf (both 1 Jan 2027), TGV 2350 Strasbourg → Paris Est in DB
/// Navigator's (Jan 2025, db-vendo-client). RJX wasn't seen there, but is the
/// category on DB's own boards (RJX 63 at München Hbf), as the others are; so is
/// EN (EN 40406 there, 11 Jan 2027) and EUR, Eurostar's (EUR 9450 on bahn.de's
/// board of Köln Hbf, 4 Jan 2027), both from hunter's reviews of PR #220.
/// Only in those answers' countries (`SEEN`): in Czechia `RegioJet`'s trains
/// are "RJ" too, which bahn.de calls "IC 1033" and doesn't sell (hunter's
/// review of PR #220).
const LONG_DISTANCE: [&str; 10] = ["ICE", "ECE", "EC", "RJ", "RJX", "IC", "TGV", "NJ", "EN", "EUR"];

/// Transitous calls Eurostar's trains "EST 9450".
fn long_distance(category: &str) -> Option<&'static str> {
    let category = if category == "EST" { "EUR" } else { category };
    LONG_DISTANCE.into_iter().find(|&c| c == category)
}

/// How DB's station numbers start in the countries where regional trains' names were seen.
const DENMARK: &str = "86";
const SWEDEN: &str = "74";
const SWITZERLAND: &str = "85";
const AUSTRIA: &str = "81";
const FRANCE: &str = "87";
const SEEN: [&str; 4] = [DENMARK, SWITZERLAND, AUSTRIA, FRANCE];

/// A train as bahn.de knows it.
#[derive(Serialize, Debug, PartialEq, Eq)]
pub struct Train {
    /// bahn.de's name for it, laid out as its contexts are: the category in
    /// 8 columns, the number or line right-aligned in 9. None where bahn.de's
    /// name for such a train wasn't seen: it may sell it, but only its search
    /// finds it.
    pub name: Option<String>,
    pub calls: Vec<Call>,
}

/// A call: station, planned arrival and departure in unix minutes, and DB's
/// EVA number of the stop where it isn't the station's (`Call::stop`).
pub type Call = (StationIdx, Option<i64>, Option<i64>, Option<String>);

/// What the page needs to send a connection to bahn.de.
#[derive(Serialize)]
pub struct Out {
    /// DB's EVA number of each station, null where none is known.
    pub stations: PerStation<Option<String>>,
    /// Each train in `trips` that DB may sell, by trip; null for the others.
    pub trains: PerTrip<Option<Train>>,
}

/// bahn.de's name for a train: as its contexts give them (probed 21 Dec
/// 2026, Mannheim Hbf → Heidelberg Hbf and Frankfurt → München), a
/// long-distance train by category and number ("ECE 151", "ICE 1173"), an
/// S-Bahn by its line ("S3"), any other regional train by its number alone
/// ("4658" for RE60 4658, "15309" for RB68 15309). None for what DB doesn't
/// sell (`sold`), and for a long-distance train labelled by something else
/// than its category ("Snälltåget AB 083").
fn name(trip: &Trip) -> Option<String> {
    if !sold(trip) {
        return None;
    }
    let label = crate::timetable::name(&trip.label);
    let number = trip.numbers.first()?.to_string();
    let (kind, id) = match trip.class? {
        ProductClass::LongDistance => (long_distance(category(label)?)?, number),
        ProductClass::Regional => ("", number),
        ProductClass::SBahn => {
            let line: String = label.split_whitespace().collect();
            ("", line)
        }
    };
    Some(laid_out(kind, &id))
}

/// bahn.de's name for a train running only abroad, where it was seen (its
/// answer for Mannheim Hbf → Göteborg Central, 3 Jan 2027): Öresundståg and
/// DSB's regional trains are "R" ("R 1114", "R 2957"), SJ's fast trains "X2"
/// ("X2 494"), the others of `LONG_DISTANCE` go by their own category. So do
/// Switzerland's REs (BLS's "RE 4238", Frankfurt(Main)Hbf → Interlaken Ost, 1
/// Jan 2027) and Austria's IRs ("IR 801", for Graz Hbf, 1 Jan 2027): an RE's
/// name depends on its country, so `evas`, DB's numbers of its stations, must
/// all be of one where it was seen. An Öresundståg is "Skånetrafiken 1050" in
/// Rejseplanen's feed, as Skåne's local trains may be, which stay in Sweden.
/// Trafiklab's "SJ 486" may be a Snabbtåg or another of SJ's trains: no name.
fn name_abroad(trip: &Trip, evas: &[&str]) -> Option<String> {
    let within =
        |countries: &[&str]| !evas.is_empty() && evas.iter().all(|eva| countries.iter().any(|c| eva.starts_with(c)));
    let label = crate::timetable::name(&trip.label);
    let category = category(label)?;
    let is_re = category.eq_ignore_ascii_case("RE");
    let in_denmark = || evas.iter().any(|eva| eva.starts_with(DENMARK));
    let is_oresundstag = category == "Öresundståg" || (category == "Skånetrafiken" && in_denmark());
    let category = match trip.class? {
        ProductClass::LongDistance | ProductClass::Regional if is_oresundstag => "R",
        ProductClass::LongDistance if label.starts_with("SJ Snabbtåg") => "X2",
        ProductClass::LongDistance if within(&SEEN) => long_distance(category)?,
        ProductClass::Regional if is_re && within(&[DENMARK, SWEDEN]) => "R",
        ProductClass::Regional if is_re && within(&[SWITZERLAND]) => "RE",
        ProductClass::Regional if category == "IR" && within(&[AUSTRIA]) => "IR",
        _ => return None,
    };
    Some(laid_out(category, &trip.numbers.first()?.to_string()))
}

/// A label's category; Swiss trains are labelled by line: "IC61 (981)".
fn category(label: &str) -> Option<&str> {
    Some(label.split_whitespace().next()?.trim_end_matches(|c: char| c.is_ascii_digit()))
}

fn laid_out(category: &str, id: &str) -> String {
    format!("{category:<8}{id:>9}")
}

/// Whether DB may sell `trip`: a train, also one whose class or number isn't
/// known (Entur's Öresundståg has none), but not `NOT_SOLD`, also where a feed
/// calls them regional (Transitous's Austrian one `WESTbahn`'s).
fn sold(trip: &Trip) -> bool {
    let category = trip.label.split_whitespace().next().unwrap_or_default();
    trip.is_train && !NOT_SOLD.contains(&category)
}

/// Operators of neighbours' regional trains, as their names begin in
/// Transitous's feeds (90 border stations, 12 Jan 2027).
const NEIGHBOURS: [&str; 18] = [
    "Schweizerische",
    "THURBO",
    "BLS",
    "Österreichische",
    "OEBB",
    "Salzburg AG",
    "SNCF",
    "Chemins de Fer Luxembourgeois",
    "NMBS",
    "NS",
    "Arriva",
    "DSB",
    "GoCollective",
    "PolRegio",
    "POLREGIO",
    "Koleje",
    "České dráhy",
    "GW Train",
];

/// What their trains are labelled by, where not by a line as German ones are.
const NEIGHBOURS_LABELS: [&str; 10] = ["SBB", "THURBO", "Österreichische", "REX", "CJX", "IR", "R", "TER", "REG", "D"];

/// Whether a planner's copy of `trip` is run by a German operator.
fn has_german_operator(trip: &Trip) -> bool {
    trip.operators
        .iter()
        .any(|(operator, label)| !NEIGHBOURS.iter().any(|n| operator.starts_with(n)) && !label.starts_with("SBB"))
}

/// Stations asked per search who runs their trains: one request each to
/// Transitous, which is volunteer-run.
const MAX_ASKED: usize = 5;

/// A station on DB's lines, to ask who runs `trips` calling there.
#[derive(Debug, PartialEq, Eq)]
pub struct Asked {
    pub station: StationIdx,
    /// Whether they are known to arrive there, and not to go on.
    pub arriving: bool,
    /// Each with its planned time there.
    pub trips: Vec<(TripIdx, Timestamp)>,
}

/// Where to ask who else lists the regional trains of `trips` that only
/// neighbours' feeds are known to, or, crossing the border, only DB's boards,
/// which don't say who runs them (S62 Singen → Schaffhausen): Transitous's
/// planner gives one feed's copy of a train (RB93 5614 Forst → Cottbus as
/// Koleje Dolnośląskie's "D14 5614"), its departures all. The stations with
/// the most of them first, at most `MAX_ASKED`.
pub fn undecided(tt: &Timetable, trips: impl IntoIterator<Item = TripIdx>) -> anyhow::Result<Vec<Asked>> {
    let mut trips: Vec<TripIdx> = trips.into_iter().collect();
    trips.sort_unstable();
    trips.dedup();
    let mut at: BTreeMap<(StationIdx, bool), Vec<(TripIdx, Timestamp)>> = BTreeMap::new();
    for i in trips {
        let trip = tt.trip(i)?;
        // Without a class or number it can't be named whoever runs it.
        let is_regional = matches!(trip.class, Some(ProductClass::Regional | ProductClass::SBahn));
        if !is_regional || trip.numbers.is_empty() || !sold(trip) || has_german_operator(trip) {
            continue;
        }
        let mut on_dbs_lines = Vec::new();
        let mut crosses = false;
        for c in &trip.calls {
            let station = tt.station(c.station)?;
            let number = eva(station).or(station.dhid_eva);
            let dbs = db::is_german(number, station.position);
            crosses |= dbs == Some(false) || number.is_some_and(foreign_stations::has);
            let Some(time) = c.departure.or(c.arrival) else { continue };
            if dbs == Some(true) {
                on_dbs_lines.push(((c.station, c.departure.is_none()), time.planned));
            }
        }
        if trip.operators.is_empty() && !crosses {
            continue;
        }
        for (station, time) in on_dbs_lines {
            at.entry(station).or_default().push((i, time));
        }
    }
    let mut asked = Vec::new();
    while asked.len() < MAX_ASKED {
        let most = at.iter().max_by_key(|&(&key, trips)| (trips.len(), Reverse(key))).map(|(&key, _)| key);
        let Some(((station, arriving), trips)) = most.and_then(|key| at.remove_entry(&key)) else { break };
        at.retain(|_, others| {
            others.retain(|(i, _)| !trips.iter().any(|(j, _)| i == j));
            !others.is_empty()
        });
        asked.push(Asked { station, arriving, trips });
    }
    Ok(asked)
}

/// Whether a regional train calling on DB's lines is a German one, named by
/// bahn.de as such: if any planner's copy says so, as neighbours' feeds list
/// German trains as their own (RB93 Forst → Cottbus as Koleje Dolnośląskie's
/// "D14"). DELFI's "SBB" runs S-Bahns in Germany ("S6" Engen → Konstanz) and
/// Swiss trains, which DELFI gives a bare line ("27" from Waldshut, labelled
/// "SBB 27"). Where neither a planner nor Transitous's departures say who (a
/// train only DB's boards know), its label tells: RE and RB with a line ("RE5 (79009)") are German, THURBO's
/// "RE (5216)" from Konstanz has none; for others, whether it calls at more
/// stations in Germany (`german`) than `abroad`, but for an S-Bahn in Austria,
/// which may be ÖBB's.
fn is_german_line(trip: &Trip, german: usize, abroad: usize, in_austria: bool) -> bool {
    if !trip.operators.is_empty() {
        return has_german_operator(trip);
    }
    let label = trip.label.split_whitespace().next().unwrap_or_default();
    let category = category(label).unwrap_or_default();
    let has_line = label != category;
    let by_calls = german > abroad && !(in_austria && trip.class == Some(ProductClass::SBahn));
    !NEIGHBOURS_LABELS.contains(&category) && (by_calls || (has_line && ["RE", "RB"].contains(&category)))
}

/// DB's number of a station: as its boards gave it, or abroad by where it is.
fn eva(station: &Station) -> Option<&str> {
    let abroad = || {
        let position = station.position.filter(|_| station.is_german() != Some(true))?;
        foreign_stations::eva(&station.name, position)
    };
    station.id(db::SOURCE).or_else(abroad)
}

/// The EVA numbers of all stations, and the trains DB sells among `trips`.
pub fn out(tt: &Timetable, trips: impl IntoIterator<Item = TripIdx>) -> anyhow::Result<Out> {
    let stations: PerStation<Option<String>> = tt.stations.iter().map(|s| eva(s).map(str::to_owned)).collect();
    let mut trains: PerTrip<Option<Train>> = std::iter::repeat_with(|| None).take(tt.trips.len()).collect();
    let minute = |t: crate::timetable::Time| t.planned.as_second().div_euclid(60);
    for i in trips {
        let trip = tt.trip(i)?;
        if !sold(trip) {
            continue;
        }
        let mut calls = Vec::with_capacity(trip.calls.len());
        let mut in_germany = Vec::with_capacity(trip.calls.len());
        let mut on_dbs_lines = false;
        let mut in_austria = false;
        for c in &trip.calls {
            let station = tt.station(c.station)?;
            let own = stations.get(c.station)?.as_ref();
            // The list has numbers near the border that DB's boards didn't give.
            let number = own.map(String::as_str).or(station.dhid_eva);
            let dbs = db::is_german(number, station.position);
            on_dbs_lines |= dbs == Some(true);
            in_austria |= number.is_some_and(|n| n.starts_with(AUSTRIA));
            // Swiss stations on DB's lines have its numbers: its S62 and SBB's
            // S24 call at Thayngen, so they tell nothing.
            in_germany.extend(dbs.filter(|&dbs| !(dbs && number.is_some_and(foreign_stations::has))));
            let stop = c.stop.clone().filter(|s| own != Some(s));
            calls.push((c.station, c.arrival.map(minute), c.departure.map(minute), stop));
        }
        let german = in_germany.iter().filter(|&&german| german).count();
        let abroad = in_germany.iter().filter(|&&german| !german).count();
        let is_long_distance = trip.class == Some(ProductClass::LongDistance);
        let name = if on_dbs_lines && (is_long_distance || is_german_line(trip, german, abroad, in_austria)) {
            name(trip)
        } else if german > 0 {
            // A neighbour's regional train, which bahn.de doesn't name as it does
            // German ones: SBB's from Konstanz is "IR 2112", not "2112".
            None
        } else {
            let evas: Vec<&str> = trip.calls.iter().filter_map(|c| stations.get(c.station).ok()?.as_deref()).collect();
            name_abroad(trip, &evas)
        };
        *trains.get_mut(i)? = Some(Train { name, calls });
    }
    Ok(Out { stations, trains })
}

#[cfg(test)]
#[path = "bahn_tests.rs"]
mod tests;
