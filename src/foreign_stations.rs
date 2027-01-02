//! DB's own numbers of stations abroad, for links to bahn.de: in Denmark and
//! Sweden they are neither the railways' nor Rejseplanen's (København H is
//! 8601309, there 8600626), and another station may have the same number there
//! (7400003 is Göteborg Central at DB, Malmö C at Rejseplanen).

use std::sync::LazyLock;

use crate::db_stations::name_key;
use crate::timetable::meters;

/// `eva\tname\tlatitude\tlongitude` per line, by number. From Trainline's
/// station list (`ODbL`); `just foreign-stations` renews it. bahn.de's answer
/// for Mannheim Hbf → Göteborg Central (3 Jan 2027) has the same numbers for
/// its 36 Danish and Swedish stations listed here, and that for Frankfurt(Main)
/// Hbf → Interlaken Ost (1 Jan 2027) for its 8 Swiss ones;
/// that for Graz Hbf (1 Jan 2027) for 36 Austrian
/// ones; 11 more have no number here (`foreign_stations_tests.rs`).
const TABLE: &str = include_str!("foreign_stations.tsv");

/// How far off a station of another name may be the one meant: København H is
/// listed as "København", 60 m away; Stockholm City is 490 m from Stockholm
/// Central, a station of its own.
const SAME_STATION_METERS: f64 = 200.0;
/// Farther off it must be a station of the same name: Rejseplanen's feed has
/// Landskrona 2.1 km away, and the list Båstad's old station, 2.3 km from the
/// one that has its number now.
const SAME_NAME_METERS: f64 = 5000.0;

struct Station {
    eva: &'static str,
    /// Its name (`key_of`).
    key: String,
    position: (f64, f64),
}

static STATIONS: LazyLock<Vec<Station>> = LazyLock::new(|| {
    let station = |line: &'static str| {
        let mut fields = line.split('\t');
        let (eva, name) = (fields.next()?, fields.next()?);
        let position = (fields.next()?.parse().ok()?, fields.next()?.parse().ok()?);
        Some(Station { eva, key: key_of(name), position })
    };
    TABLE.lines().filter_map(station).collect()
});

/// A station's name as sources abroad agree on it: "Wien Meidling Bahnhof" is
/// "Wien Meidling", "Graz Hauptbahnhof" "Graz Hbf", "Bern Hbf" "Bern".
fn key_of(name: &str) -> String {
    let key = name_key(name);
    let bare = [" hbf", " bf"].iter().find_map(|word| key.strip_suffix(word));
    bare.map_or_else(|| key.clone(), str::to_owned)
}

/// DB's number of the station abroad called `name` at `position`: of the
/// nearest one of this name, else of the one there, if it is clearly the
/// nearest (names differ: København H is listed as "København"). A wrong
/// number would link to another station, none to a search or nothing.
pub fn eva(name: &str, position: (f64, f64)) -> Option<&'static str> {
    let key = key_of(name);
    let mut near: Vec<(&Station, f64)> = STATIONS
        .iter()
        .map(|s| (s, meters(position, s.position)))
        .filter(|&(s, away)| away <= SAME_STATION_METERS || (away <= SAME_NAME_METERS && s.key == key))
        .collect();
    near.sort_by(|a, b| (a.0.key != key).cmp(&(b.0.key != key)).then(a.1.total_cmp(&b.1)));
    let &(station, away) = near.first()?;
    let clear = station.key == key || near.get(1).is_none_or(|&(_, next)| next >= 2.0 * away);
    clear.then_some(station.eva)
}

/// Whether the station DB numbers `eva` is abroad, also where DB gives it a
/// number as German ones have, on its own lines: Thayngen is 8005856.
pub fn has(eva: &str) -> bool {
    STATIONS.binary_search_by_key(&eva, |s| s.eva).is_ok()
}

#[cfg(test)]
#[path = "foreign_stations_tests.rs"]
mod tests;
