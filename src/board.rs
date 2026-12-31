//! Source-neutral station boards: the trains calling at a station, which hours
//! and classes a fetched board covers, and how feeds' station names compare.
//! Every board source (DB, Rejseplanen, Trafikverket, Transitous departures)
//! speaks these.

use jiff::Timestamp;
use jiff::civil::DateTime;

use crate::timetable::ProductClass;

/// Last words of station names meaning "station", folded; "St." folds to "st".
pub const STATION_WORDS: [&str; 5] = ["station", "stasjon", "resecentrum", "stn", "st"];

/// Arrival or departure of a train at a station.
#[derive(Debug, Clone, Default)]
pub struct Event {
    pub planned: Option<Timestamp>,
    pub changed: Option<Timestamp>,
    pub cancelled: bool,
    /// Hidden from travellers ("hi"): they may not board (a departure) or
    /// alight (an arrival) here, though the train stops. `None`: the API
    /// doesn't say (OpenBoards), so other feeds' rules decide.
    pub hidden: Option<bool>,
    /// Stations before (arrival) or after (departure) this one.
    pub planned_path: Vec<String>,
    pub changed_path: Option<Vec<String>>,
}

impl Event {
    pub fn merge(&mut self, change: &Self) {
        self.planned = self.planned.or(change.planned);
        self.changed = change.changed.or(self.changed);
        self.cancelled |= change.cancelled;
        // As a cancellation: a change only ever says "hi" where it applies
        // (ICE 1022 leaving Hamburg Hbf, 6 Dec 2026, in the plan and the change).
        self.hidden = match (self.hidden, change.hidden) {
            (Some(a), Some(b)) => Some(a || b),
            (a, b) => a.or(b),
        };
        if self.planned_path.is_empty() {
            self.planned_path.clone_from(&change.planned_path);
        }
        if change.changed_path.is_some() {
            self.changed_path.clone_from(&change.changed_path);
        }
    }

    pub fn path(&self) -> &[String] {
        self.changed_path.as_deref().unwrap_or(&self.planned_path)
    }
}

/// One train calling at one station.
#[derive(Debug, Clone, Default)]
pub struct Visit {
    /// Identifies the train run across stations.
    pub trip: String,
    /// Position of this station in the run.
    pub seq: u32,
    pub number: Option<u32>,
    /// Product class. Foreign trains may lack it.
    pub class: Option<ProductClass>,
    pub category: Option<String>,
    pub line: Option<String>,
    pub arrival: Option<Event>,
    pub departure: Option<Event>,
    /// The board says the train starts its run here. A change document's
    /// visit amends the plan's and never sets it (`merge`).
    pub starts: bool,
    /// The EVA number of the DB station it calls at, where a board lists
    /// several: OpenBoards' are of an interchange area (`openboards::request`).
    pub stop: Option<String>,
}

impl Visit {
    pub fn merge(&mut self, change: &Self) {
        self.number = self.number.or(change.number);
        self.class = self.class.or(change.class);
        if self.category.is_none() {
            self.category.clone_from(&change.category);
        }
        if self.line.is_none() {
            self.line.clone_from(&change.line);
        }
        for (mine, theirs) in [(&mut self.arrival, &change.arrival), (&mut self.departure, &change.departure)] {
            if let Some(theirs) = theirs {
                mine.get_or_insert_with(Event::default).merge(theirs);
            }
        }
    }

    /// "ICE 378", "RE7 (11166)".
    pub fn label(&self) -> String {
        let number = self.number.map(|n| n.to_string()).unwrap_or_default();
        match (&self.line, &self.category) {
            // FlixTrain gives its line as "10": "FLX 1236", like "ICE 273". S-Bahn lines
            // come as bare numbers too ("1" for S1) and keep them.
            (Some(line), Some(category))
                if self.number.is_some()
                    && line.chars().all(|c| c.is_ascii_digit())
                    && crate::timetable::is_long_distance(category) =>
            {
                format!("{category} {number}")
            }
            (Some(line), _) => format!("{line} ({number})"),
            (None, Some(category)) => format!("{category} {number}"),
            (None, None) => number,
        }
    }
}

/// (UTC hour, class) pairs a fetched board contains: if a board lists trains of
/// a class for an hour, a train of that class missing from it does not call there.
/// Not keyed by `slot`: the night clocks go back, one slot spans two UTC hours.
#[derive(Debug, Clone, Default)]
pub struct Coverage(Vec<(i64, ProductClass)>);

impl Coverage {
    pub fn covers(&self, at: Timestamp, class: ProductClass) -> bool {
        let hour = utc_hour(at);
        self.0.iter().any(|&(h, c)| h == hour && c == class)
    }

    /// Coverage of the given (UTC hour, class) pairs, each kept once.
    pub fn hours(mut listed: Vec<(i64, ProductClass)>) -> Self {
        listed.sort();
        listed.dedup();
        Self(listed)
    }

    /// Coverage of the given (time, class) pairs: a board's trains.
    pub fn of(entries: &[(Timestamp, ProductClass)]) -> Self {
        Self(entries.iter().map(|&(t, c)| (utc_hour(t), c)).collect())
    }

    /// Without the classes by the hour that only the `moved` trains showed,
    /// as they went to another board: those `kept` still cover theirs.
    pub fn drop_moved(&mut self, moved: &[Visit], kept: &[Visit]) {
        let listed = |visits: &[Visit]| -> Vec<(i64, ProductClass)> {
            let mut out = Vec::new();
            for v in visits {
                let Some(class) = v.class else { continue };
                let hours = [&v.arrival, &v.departure].into_iter().flatten().filter_map(|e| e.planned.map(utc_hour));
                out.extend(hours.map(|h| (h, class)));
            }
            out
        };
        let (moved, kept) = (listed(moved), listed(kept));
        self.0.retain(|entry| !moved.contains(entry) || kept.contains(entry));
    }
}

/// Hours since the epoch, the UTC hour `t` falls in.
pub fn utc_hour(t: Timestamp) -> i64 {
    t.as_second().div_euclid(3600)
}

/// A train run as DB's APIs name it, and Rejseplanen's boards to join them: its number and the planned start of the
/// run (`YYMMDDHHmm`, German local time). Timetables' run ids differ from
/// OpenBoards' journey ids, so a train boarded through both (Flensburg on
/// OpenBoards, Kolding on Timetables) is one run only by this.
pub fn trip_key(number: u32, start: &str) -> String {
    format!("{number}@{start}")
}

/// The planned start in a `trip_key`, German local time; none in another
/// trip id (a train without a number).
pub fn trip_start(trip: &str) -> Option<DateTime> {
    DateTime::strptime("%y%m%d%H%M", trip.split_once('@')?.1).ok()
}

/// Lowercase ASCII-ish form so that "Koebenhavn H" and "København H" compare equal.
pub fn fold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars().flat_map(char::to_lowercase) {
        match c {
            'ä' | 'æ' => out.push_str("ae"),
            'ö' | 'ø' => out.push_str("oe"),
            'ü' => out.push_str("ue"),
            'å' => out.push_str("aa"),
            'ß' => out.push_str("ss"),
            c if c.is_alphanumeric() => out.push(c),
            _ => out.push(' '),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A station's name as feeds agree on it: folded, without words for
/// "station" ("Landskrona St.", "Emmaboda station", "Karlshamn Resecentrum")
/// and with the central station as "C" ("Malmö Centralstation", "Göteborg
/// Central").
pub fn station_key(name: &str) -> String {
    let folded = fold(name);
    let mut key = folded.as_str();
    for word in STATION_WORDS {
        key = key.strip_suffix(word).and_then(|k| k.strip_suffix(' ')).unwrap_or(key);
    }
    let central = [" centralstation", " centralen", " central"].iter().find_map(|s| key.strip_suffix(s));
    central.map_or_else(|| key.to_owned(), |base| format!("{base} c"))
}

/// Guards against wrong station guesses (an EVA number, a name match): the
/// source's name must contain the place's first word or vice versa.
pub fn same_place(db_name: &str, place_name: &str) -> bool {
    let (db, place) = (fold(db_name), fold(place_name));
    let first = |s: &str| s.split_whitespace().next().map(str::to_owned).unwrap_or_default();
    let (db_first, place_first) = (first(&db), first(&place));
    if db_first.is_empty() || place_first.is_empty() {
        return false;
    }
    db.contains(&place_first) || place.contains(&db_first)
}

#[cfg(test)]
#[path = "board_tests.rs"]
mod tests;
