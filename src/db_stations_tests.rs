use super::*;

// Origin: feature — DHIDs in planners' stop ids; ids real (Transitous, EFA; testdata) but the malformed ones
#[test]
fn a_stops_station_by_the_dhid_in_its_id() {
    let cases = [
        ("de-DELFI_de:08222:2417:1:1", Some("de:08222:2417")),
        ("de-DELFI_de:08222:2417", Some("de:08222:2417")),
        ("de-DELFI_de:06412:10_G", Some("de:06412:10")),
        ("de-KVV_Pde:08212:90", Some("de:08212:90")),
        ("at-Railway-Current-Reference-Data-2026_Pde:02000:80953", Some("de:02000:80953")),
        ("de:09162:100", Some("de:09162:100")),
        ("de-DELFI_449632", None),
        ("dk-rejseplanen_000008600626", None),
        ("no-Entur_NSR:Quay:109089", None),
        ("at-PTA-Styria-Flex-2026_at:46:3464:0:1", None),
        ("de:0916:100", None),
        ("de:09162", None),
        ("de:09162:", None),
        ("de:09162:x", None),
        ("", None),
    ];
    for (id, expected) in cases {
        assert_eq!(station_dhid(id), expected, "{id}");
    }
}

// Origin: feature — a renewed table whose rows don't parse would be skipped row by row, unseen
#[test]
fn every_row_of_the_table_is_a_station() {
    assert!(TABLE.lines().count() > 5_000, "the whole list");
    for line in TABLE.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        let [eva, name, id] = fields[..] else { panic!("{line}") };
        assert!(eva.len() == 7 && eva.starts_with("80") && eva.bytes().all(|b| b.is_ascii_digit()), "{line}");
        assert!(!name.is_empty() && (id.is_empty() || station_dhid(id) == Some(id)), "{line}");
    }
}

// Origin: feature — stations with several numbers; numbers real (Timetables' answers, stations-2.tsv)
#[test]
fn a_station_with_several_numbers_goes_by_its_own() {
    for (id, eva, name) in [
        ("de:09162:100", "8000261", "München Hbf"),
        ("de:06412:10", "8000105", "Frankfurt (Main) Hbf"),
        ("de:02000:10950", "8002549", "Hamburg Hbf"),
    ] {
        assert_eq!(by_stop_id(id), Some(Station { eva, name, dhid: id }));
        assert_eq!(by_name(name), Some(Station { eva, name, dhid: id }));
    }
    assert_eq!(by_eva("8098263").map(|s| (s.eva, s.name)), Some(("8098263", "München Hbf")), "its parts' are known");
}

// Origin: feature — OpenStation's names against OpenBoards' (testdata/openboards, RIS::Stations)
#[test]
fn stations_are_found_by_the_names_boards_spell() {
    for (name, eva) in [
        ("Berlin Hbf", "8011160"),
        ("Frankfurt(Main)Hbf", "8000105"),
        ("Frankfurt(M) Flughafen Fernbf", "8070003"),
        ("Frankfurt am Main - Stadion", "8002040"),
        ("Rostock Thierfelder Str.", "8079629"),
        ("Ludwigshafen(Rh)Hbf", "8000236"),
        ("Celle", "8000064"),
        ("Köln Messe/Deutz Gl.11-12", "8003368"),
        ("München Hbf Gl.27-36", "8000261"),
    ] {
        assert_eq!(by_name(name).map(|s| s.eva), Some(eva), "{name}");
    }
    assert_eq!(by_name("Kolding st"), None, "abroad");
}
