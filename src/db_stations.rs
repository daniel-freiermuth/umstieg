//! DB `InfraGO`'s train stations, known without asking: each with its EVA
//! number, its name and its DHID, the id Transitous's DELFI stops and EFA's
//! carry. Other operators' stations and those abroad aren't listed. OpenBoards is asked by EVA number and has no
//! station search; the Timetables API's goes with that API around mid-2027.

use std::collections::HashMap;
use std::sync::LazyLock;

use crate::board::station_key;

/// `eva\tname\tdhid` per line (empty dhid: none known), by number. From DB
/// `InfraGO`'s `OpenStation` (CC0); `just db-stations` renews it.
const TABLE: &str = include_str!("db_stations.tsv");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Station {
    pub eva: &'static str,
    pub name: &'static str,
    /// Empty: none known.
    pub dhid: &'static str,
}

impl Station {
    /// Whether the DHID in a planner's stop id, if it has one, is of this
    /// station's district: `OpenStation` calls Hamburg's S-Bahn station just
    /// "Königstraße", a tram stop's name elsewhere. Another country's station
    /// id is of none's.
    pub fn in_district_of(&self, stop_id: &str) -> bool {
        let district = |dhid: &str| dhid.split(':').nth(1).map(str::to_owned);
        foreign_country(stop_id).is_none()
            && station_dhid(stop_id).is_none_or(|dhid| district(dhid) == district(self.dhid))
    }
}

/// A station with several numbers (München Hbf: 8000261, and 8098261 to
/// 8098263 for its parts) goes by the lowest where its name or DHID is asked
/// for: that one's board is the whole interchange area's.
#[derive(Default)]
struct Stations {
    evas: HashMap<&'static str, Station>,
    /// By `name_key`.
    names: HashMap<String, Station>,
    dhids: HashMap<&'static str, Station>,
}

static STATIONS: LazyLock<Stations> = LazyLock::new(|| {
    let mut stations = Stations::default();
    for line in TABLE.lines() {
        let mut fields = line.split('\t');
        let (Some(eva), Some(name), Some(dhid)) = (fields.next(), fields.next(), fields.next()) else { continue };
        let station = Station { eva, name, dhid };
        stations.evas.insert(eva, station);
        stations.names.entry(name_key(name)).or_insert(station);
        if !dhid.is_empty() {
            stations.dhids.entry(dhid).or_insert(station);
        }
    }
    stations
});

pub fn by_eva(eva: &str) -> Option<Station> {
    STATIONS.evas.get(eva).copied()
}

/// The station named `name`, as DB's boards or planners spell it.
pub fn by_name(name: &str) -> Option<Station> {
    STATIONS.names.get(&name_key(name)).copied()
}

/// DB's station `eva` by the table's name, or, not in it, by `name`: what DB's
/// APIs call it. One name per station, so a train's route names it as its
/// `Ident` does: `OpenBoards` says "Hamburg Elbbrücken" and "Berlin Hbf", the
/// table "Elbbrücken" and "Berlin Hauptbahnhof". A number without a DHID may
/// be a second one of a station the table names otherwise under its first
/// (8098360 "Bürstadt (Ried)", which `OpenBoards` calls "Bürstadt" as 8000360):
/// stops are found there by name, so `name`'s station names it, if there is one.
pub fn name_of<'a>(eva: &str, name: &'a str) -> &'a str {
    let numbered = by_eva(eva);
    let named = if numbered.is_some_and(|s| s.dhid.is_empty()) { by_name(name) } else { None };
    named.or(numbered).map_or(name, |s| s.name)
}

/// `station_key`, and alike for the words `OpenStation` and `OpenBoards` spell
/// differently: "Berlin Hauptbahnhof" is "Berlin Hbf", "Frankfurt am Main
/// Flughafen Fernbahnhof" "Frankfurt(M) Flughafen Fernbf", "Rostock
/// Thierfelder Straße" "Rostock Thierfelder Str.", "Celle Pbf" "Celle",
/// "Ludwigshafen (Rhein) Hbf" "Ludwigshafen(Rh)Hbf". A part of a station
/// ("München Hbf Gl.27-36") is the station, as the table names it.
fn name_key(name: &str) -> String {
    let key = station_key(name);
    let is_track = |c: char| c.is_ascii_digit() || c == ' ';
    let station = key.rsplit_once(" gl ").filter(|(_, tracks)| tracks.chars().all(is_track)).map_or(&*key, |(s, _)| s);
    let words = station.split(' ').filter(|&word| !matches!(word, "am" | "pbf")).map(|word| match word {
        "m" => "main".to_owned(),
        "rh" => "rhein".to_owned(),
        "hauptbahnhof" => "hbf".to_owned(),
        _ => match (word.strip_suffix("bahnhof"), word.strip_suffix("strasse")) {
            (Some(stem), _) => format!("{stem}bf"),
            (_, Some(stem)) => format!("{stem}str"),
            _ => word.to_owned(),
        },
    });
    words.collect::<Vec<_>>().join(" ")
}

/// The station whose DHID a planner's stop id carries.
pub fn by_stop_id(stop_id: &str) -> Option<Station> {
    STATIONS.dhids.get(station_dhid(stop_id)?).copied()
}

/// The station's part of the German DHID in a stop id (country, district,
/// station): "de:08222:2417" in "de-DELFI_de:08222:2417:1:1" and in
/// "de-KVV_Pde:08222:2417".
pub fn station_dhid(stop_id: &str) -> Option<&str> {
    let id = stop_id.get(stop_id.find("de:")?..)?;
    let mut parts = id.splitn(3, ':').skip(1);
    let (district, rest) = (parts.next()?, parts.next()?);
    if district.len() != 5 || !district.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let station = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
    if station == 0 {
        return None;
    }
    id.get(..id.len().checked_sub(rest.len())?.checked_add(station)?)
}

/// The country, if not Germany, of a planner's stop id of the DHID's form
/// (country, district, station): "at" in
/// "at-Railway-Current-Reference-Data-2026_Pat:47:1165", the feed's name
/// before the "_". Not of Switzerland's own numbers, which German stops have
/// too: "ch:1:sloid:1101535" is Konstanz's.
pub fn foreign_country(stop_id: &str) -> Option<&str> {
    let id = stop_id.split_once('_').map_or(stop_id, |(_, id)| id);
    let mut parts = id.strip_prefix('P').unwrap_or(id).splitn(3, ':');
    let (country, district, station) = (parts.next()?, parts.next()?, parts.next()?);
    let is_country = country.len() == 2 && country.bytes().all(|b| b.is_ascii_lowercase());
    let is_number = |s: &str| s.starts_with(|c: char| c.is_ascii_digit());
    (is_country && country != "de" && is_number(district) && is_number(station)).then_some(country)
}

#[cfg(test)]
#[path = "db_stations_tests.rs"]
mod tests;
