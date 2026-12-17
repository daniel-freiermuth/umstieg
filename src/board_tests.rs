use super::*;

// Origin: feature — label precedence, aac781a; data invented
#[test]
fn labels_prefer_line_then_category() {
    let visit = |line: Option<&str>, category: Option<&str>, number: Option<u32>| Visit {
        line: line.map(str::to_owned),
        category: category.map(str::to_owned),
        number,
        ..Visit::default()
    };
    let cases = [
        (visit(Some("RE7"), Some("RE"), Some(11166)), "RE7 (11166)"),
        (visit(None, Some("ICE"), Some(378)), "ICE 378"),
        (visit(None, None, Some(378)), "378"),
    ];
    for (visit, expected) in cases {
        assert_eq!(visit.label(), expected);
    }
}

// ---- station names ----

// Origin: feature — spelling folding, aac781a; data invented
#[test]
fn fold_makes_spellings_comparable() {
    let cases = [
        ("København H", "koebenhavn h"),
        ("Koebenhavn H", "koebenhavn h"),
        ("Göteborg C", "goeteborg c"),
        ("Malmö  C", "malmoe c"),
        ("Ærø", "aeroe"),
        ("Århus", "aarhus"),
        ("Straße", "strasse"),
        ("Frankfurt(Main)Süd", "frankfurt main sued"),
        ("Fulda-Horas", "fulda horas"),
        ("  Hamburg, Hbf. ", "hamburg hbf"),
        ("", ""),
    ];
    for (input, expected) in cases {
        assert_eq!(fold(input), expected, "{input:?}");
    }
}

// Origin: bug — one station, one name (Landskrona St./Landskrona station two rows; coach stop naming Malmö C), 1dbb6e3; data real (station names from Rejseplanen/Entur/SJ)
#[test]
fn station_keys_match_the_names_feeds_give_one_station() {
    let same = [
        ("Göteborg Central", "Göteborg C"),
        ("Malmö Centralstation", "Malmö C"),
        ("Oslo Sentralstasjon", "Oslo Sentralstasjon"),
        ("Emmaboda station", "Emmaboda"),
        ("Karlshamn Resecentrum", "Karlshamn"),
        ("Landskrona St.", "Landskrona"),
        ("Landskrona St.", "Landskrona station"),
        ("Alvesta stn", "Alvesta"),
        ("Drammen stasjon", "Drammen"),
        ("Stockholm Centralen", "Stockholm C"),
        (" Bergåsa ", "Bergåsa"),
    ];
    for (a, b) in same {
        assert_eq!(station_key(a), station_key(b), "{a} / {b}");
    }
    let different = [
        ("Malmö C Norra Vallgatan", "Malmö C"),
        ("Karlshamn centrum väst", "Karlshamn"),
        ("Hamburg Hbf", "Hamburg-Altona"),
        ("Lund C", "Lund"),
        // Only a whole last word counts.
        ("Ost", "O"),
        ("Bergåsa", "Bergå"),
    ];
    for (a, b) in different {
        assert_ne!(station_key(a), station_key(b), "{a} / {b}");
    }
}

// Origin: feature — same-place rule, aac781a; data invented
#[test]
fn same_place_needs_the_first_word() {
    let cases = [
        ("Frankfurt(M) Flughafen Fernbf", "Frankfurt (Main) Flughafen Fernbahnhof", true),
        ("Fulda-Horas", "Fulda", true),
        ("Hamburg Hbf", "Hamburg", true),
        ("Hamburg", "Hamburg-Altona", true),
        ("København H", "Koebenhavn H", true),
        // Either way round is enough.
        ("Bad Dürkheim", "Dürkheim", true),
        ("Dürkheim", "Bad Dürkheim", true),
        ("Mannheim Hbf", "Heidelberg Hbf", false),
        ("Neustadt(Weinstr)Hbf", "Bad Dürkheim", false),
        ("", "Fulda", false),
        ("Fulda", "", false),
        ("Fulda", "--", false),
    ];
    for (db, place, expected) in cases {
        assert_eq!(same_place(db, place), expected, "{db:?} vs {place:?}");
    }
}
