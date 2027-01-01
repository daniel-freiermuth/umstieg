use super::{Asked, Train, name, name_abroad, out, undecided};
use crate::db;
use crate::testkit::{Builder, at};
use crate::timetable::{Ident, ProductClass, StationIdx, Trip};
use ProductClass::{LongDistance, Regional, SBahn};

fn train(label: &str, number: u32, class: Option<ProductClass>) -> Trip {
    Trip {
        label: label.to_owned(),
        numbers: vec![number],
        class,
        is_train: class.is_some(),
        operators: Vec::new(),
        headsign: None,
        calls: Vec::new(),
        from_planner: false,
    }
}

// Origin: feature — bahn.de booking links; data recorded: bahn.de's contexts
// for Frankfurt(Main)Hbf → München Hbf and Mannheim Hbf → Heidelberg Hbf, 22
// Dec 2026, searched 21 Dec 2026 ("ECE           151", "               S3",
// "             4658" for RE60 4658, "            15309" for RB68 15309),
// labels as OpenBoards' boards give them (testdata/openboards).
#[test]
fn trains_are_named_as_bahn_de_names_them() {
    assert_eq!(name(&train("ECE 151", 151, Some(LongDistance))).as_deref(), Some("ECE           151"));
    assert_eq!(name(&train("ICE 1173", 1173, Some(LongDistance))).as_deref(), Some("ICE          1173"));
    assert_eq!(name(&train("S3 (38309)", 38309, Some(SBahn))).as_deref(), Some("               S3"));
    assert_eq!(name(&train("RE60 (4658)", 4658, Some(Regional))).as_deref(), Some("             4658"));
    assert_eq!(name(&train("RB68 (15309)", 15309, Some(Regional))).as_deref(), Some("            15309"));
}

// Origin: feature — bahn.de booking links; data invented: DB doesn't sell
// FlixTrain tickets (FLX 1236 is the label Visit::label gives FlixTrain's
// line 10), and a tram (Transitous's "Tram 1 (40004)", no class) isn't a
// train DB's contexts name. Recorded: WESTbahn's WB 963, category "WB" on
// OpenBoards' München Hbf board (testdata/openboards/
// departures_8000261_261216_09.json, a long-distance train by its type),
// which bahn.de listed without a price (22 Dec 2026, asked 21 Dec; review
// of PR #193).
#[test]
fn trains_db_does_not_sell_have_no_name() {
    assert_eq!(name(&train("FLX 1236", 1236, Some(LongDistance))), None);
    assert_eq!(name(&train("WB 963", 963, Some(LongDistance))), None);
    // Transitous's Austrian feed calls it regional (hunter's review of PR #220).
    assert_eq!(name(&train("WB 11961", 11961, Some(Regional))), None);
    assert_eq!(name(&train("DRF (964)", 964, Some(Regional))), None);
    // By bahn.de's board of München Hbf, 11 Jan 2027 (hunter's review of PR #220).
    assert_eq!(name(&train("EN 40406", 40406, Some(LongDistance))).as_deref(), Some("EN          40406"));
    // By bahn.de's board of Köln Hbf, 4 Jan 2027; "EST" is Transitous's (hunter's review of PR #220).
    for label in ["EUR 9450", "EST 9450"] {
        assert_eq!(name(&train(label, 9450, Some(LongDistance))).as_deref(), Some("EUR          9450"));
    }
    // Its operator, not its category (hunter's review of PR #220).
    assert_eq!(name(&train("Snälltåget AB 083 (306)", 306, Some(LongDistance))), None);
    assert_eq!(name(&train("Tram 1 (40004)", 40004, None)), None);
}

// Origin: feature — bahn.de booking links; recorded: OpenBoards' board of
// München Hbf's area, 16 Dec 2026 (testdata/openboards/
// departures_8000261_261216_08.json), lists the S3 at 8098263, München Hbf
// (tief), and bahn.de (in Firefox, 21 Dec 2026) found ICE 983 + S3 6337 from
// München Hbf only by that number: a link giving 8000261 failed. Invented:
// ICE 513 late (bahn.de finds trains by their planned times), the S3's
// times here, a train not drawn.
#[test]
fn drawn_trains_db_sells_come_with_their_planned_times_and_own_stops() {
    let mut b = Builder::new();
    let ice = b.trip("ICE 513", &[("Mannheim Hbf", "", "09:33+4"), ("München Hbf", "12:29+6", "")]);
    let other = b.trip("ICE 913", &[("Mannheim Hbf", "", "08:56"), ("München Hbf", "11:40", "")]);
    let tram = b.trip("Tram 1", &[("Mannheim Hbf", "", "09:00"), ("Paradeplatz", "09:05", "")]);
    let s3 = b.trip("S3 (6337)", &[("München Hbf", "", "12:39"), ("Holzkirchen", "13:26", "")]);
    for t in [ice, other] {
        b.trips[t.0].class = Some(LongDistance);
    }
    b.trips[s3.0].class = Some(SBahn);
    b.trips[tram.0].is_train = false;
    for (k, eva) in [(0, "8000244"), (1, "8000261")] {
        b.stations[k].idents.push(Ident { source: db::SOURCE, id: eva.to_owned(), name: None });
    }
    // OpenBoards names each stop of an area: the ICE's own, the S-Bahn's below.
    b.trips[ice.0].calls[1].stop = Some("8000261".to_owned());
    b.trips[s3.0].calls[0].stop = Some("8098263".to_owned());
    let tt = b.build("Mannheim Hbf", "Holzkirchen");
    let o = out(&tt, [ice, tram, s3]).unwrap();
    let stations: Vec<Option<String>> = o.stations.into_iter().collect();
    assert_eq!(stations, [Some("8000244".to_owned()), Some("8000261".to_owned()), None, None]);
    let minute = |hhmm: &str| at(hhmm).as_second().div_euclid(60);
    let trains: Vec<Option<Train>> = o.trains.into_iter().collect();
    assert_eq!(
        trains[ice.0],
        Some(Train {
            name: Some("ICE           513".to_owned()),
            calls: vec![
                (StationIdx(0), None, Some(minute("09:33")), None),
                (StationIdx(1), Some(minute("12:29")), None, None)
            ],
        })
    );
    assert_eq!(
        trains[s3.0],
        Some(Train {
            name: Some("               S3".to_owned()),
            calls: vec![
                (StationIdx(1), None, Some(minute("12:39")), Some("8098263".to_owned())),
                (StationIdx(3), Some(minute("13:26")), None, None)
            ],
        })
    );
    assert_eq!(trains[other.0], None, "not drawn");
    assert_eq!(trains[tram.0], None, "not sold");
    assert_eq!(trains.len(), 4);
}

// Origin: bug — hunter's review of PR #223: trains lacking a number or class
// were sent as not sold, like trams, and left out of the link. Recorded:
// Entur's Öresundståg has no number (testdata/motis/plan_neustadt_goeteborg.json),
// HLB's trains no class on Timetables' boards. Invented: the times and DB's
// numbers of their stations.
#[test]
fn a_train_lacking_a_number_or_class_may_be_sold_but_has_no_name() {
    let mut b = Builder::new();
    let oresundstag = b.trip("Öresundståg", &[("CPH Lufthavn", "", "18:45"), ("Halmstad C", "20:47", "")]);
    b.trips[oresundstag.0].class = Some(Regional);
    let hlb = b.trip("HLB (24975)", &[("Gießen", "", "08:00"), ("Fulda", "09:50", "")]);
    // Across the border, where who runs a train is asked.
    for (s, eva) in b.stations.iter_mut().zip(["8500010", "8000073", "8500010", "8000073"]) {
        s.dhid_eva = Some(eva);
    }
    // By Transitous's label (hunter's next review).
    let flix = b.trip("FlixTrain FLX10", &[("Gießen", "", "08:00"), ("Fulda", "09:50", "")]);
    b.trips[flix.0].numbers.clear();
    b.trips[flix.0].class = Some(LongDistance);
    let tt = b.build("CPH Lufthavn", "Fulda");
    let trains: Vec<_> = out(&tt, [oresundstag, hlb, flix]).unwrap().trains.into_iter().collect();
    assert!(trains[..2].iter().all(|t| t.as_ref().is_some_and(|t| t.name.is_none())));
    assert_eq!(trains[flix.0], None, "not sold");
    assert_eq!(undecided(&tt, [oresundstag, hlb]).unwrap(), [], "asked about for a name they can't have");
}

// Origin: feature — bahn.de booking links abroad; recorded: bahn.de's contexts
// for Mannheim Hbf → Göteborg Central, 3 Jan 2027, and Frankfurt(Main)Hbf →
// Interlaken Ost and → Graz Hbf, 1 Jan 2027 (all asked 1 Jan). Labels as Trafikverket,
// Transitous, Rejseplanen and SJ give them, DB's station numbers those of the
// trains' ends there; the RE to Domodossola is Transitous's (Spiez, 4 Jan
// 2027), its number there invented, as are the numbers of the
// trains bahn.de never showed (Lyntog, SJ Regional, Pågatåg, IR): how
// bahn.de names those isn't known, so they get no name.
#[test]
fn trains_abroad_are_named_as_bahn_de_was_seen_to_name_them() {
    let (dk, se, ch, at) = ("8601899 8601318", "7400014 7400003", "8507483 8507492", "8100013 8100173");
    let trains = [
        ("Öresundståg 1114", 1114, Regional, "8601309 7400003", Some("R            1114")),
        ("Öresundståg (20150)", 20150, Regional, se, Some("R           20150")),
        ("RE 2957", 2957, Regional, dk, Some("R            2957")),
        ("IC 854", 854, LongDistance, dk, Some("IC            854")),
        ("RJ (384)", 384, LongDistance, dk, Some("RJ            384")),
        ("SJ Snabbtåg 494", 494, LongDistance, se, Some("X2            494")),
        ("IC61 (981)", 981, LongDistance, ch, Some("IC            981")),
        ("RE9 (4238)", 4238, Regional, ch, Some("RE           4238")),
        ("IR 801", 801, Regional, at, Some("IR            801")),
        ("RJ 653", 653, LongDistance, at, Some("RJ            653")),
        ("NJ 40294", 40294, LongDistance, at, Some("NJ          40294")),
        ("EC 213", 213, LongDistance, at, Some("EC            213")),
        ("RJX 63", 63, LongDistance, at, Some("RJX            63")),
        ("Öresundståg 1144", 1144, LongDistance, se, Some("R            1144")),
        ("Skånetrafiken 1050", 1050, Regional, "8601309 7400003", Some("R            1050")),
        ("Skånetrafiken 1050", 1050, Regional, se, None),
        ("SJ 486", 486, LongDistance, se, None),
        ("REX 1730", 1730, Regional, at, None),
        ("RE (409)", 409, Regional, "8200100 8200001", None),
        ("RJ 1033", 1033, LongDistance, "5400014 5400001", None),
        ("RJ 1033", 1033, LongDistance, "8103000 5400014", None),
        ("IC 1", 1, LongDistance, "", None),
        ("RE1 (4281)", 4281, Regional, "8507483 8300001", None),
        ("RE 1", 1, Regional, "", None),
        ("IR26 (2335)", 2335, Regional, ch, None),
        ("ICL 40", 40, LongDistance, dk, None),
        ("SJ Regional 319", 319, LongDistance, se, None),
        ("Krösatågen 7100", 7100, Regional, se, None),
        ("Pågatåg 1234", 1234, SBahn, se, None),
    ];
    for (label, number, class, evas, name) in trains {
        let evas: Vec<&str> = evas.split_whitespace().collect();
        assert_eq!(name_abroad(&train(label, number, Some(class)), &evas).as_deref(), name, "{label}");
    }
}

// Origin: bug — hunter's review of PR #220: "SBB 75 (2112)" Konstanz → Zürich
// HB was named "2112", bahn.de's board of Konstanz (5 Jan 2027) has "IR 2112".
// Recorded: that, and RE5 79049 München Hbf → Salzburg Hbf, named by number
// alone in bahn.de's answer for Graz Hbf (1 Jan 2027), and DB Regio's RE3 3048,
// with one call on each side in Transitous (5 Jan 2027). Invented: the times,
// the trains' calls cut to three, the number of IC 185 (that a long-distance
// train keeps its category, however few of its stops are in Germany).
#[test]
fn a_neighbours_regional_train_from_a_german_station_has_no_name() {
    let mut b = Builder::new();
    let ir = b.trip(
        "SBB 75 (2112)",
        &[("Konstanz", "", "08:03"), ("Weinfelden", "08:25", "08:27"), ("Zürich HB", "09:20", "")],
    );
    let re = b.trip(
        "RE5 (79049)",
        &[("München Hbf", "", "08:51"), ("Traunstein", "10:18", "10:20"), ("Salzburg Hbf", "10:47", "")],
    );
    let ic = b
        .trip("IC87 (185)", &[("Konstanz", "", "09:03"), ("Weinfelden", "09:25", "09:27"), ("Zürich HB", "10:20", "")]);
    let even = b.trip("RE3 (3048)", &[("Singen (Htw) Bahnhof", "", "08:20"), ("Schaffhausen", "08:33", "")]);
    for (t, number, class) in
        [(even, 3048, Regional), (ir, 2112, Regional), (re, 79049, Regional), (ic, 185, LongDistance)]
    {
        b.trips[t.0].numbers = vec![number];
        b.trips[t.0].class = Some(class);
    }
    for (k, eva) in [(0, "8003400"), (3, "8000261"), (4, "8000116"), (6, "8000073")] {
        b.stations[k].idents.push(Ident { source: db::SOURCE, id: eva.to_owned(), name: None });
    }
    // Without DB's keys the list alone numbers those abroad, by their position.
    for (k, position) in
        [(1, (47.56621, 9.10636)), (2, (47.37819, 8.53920)), (5, (47.81305, 13.04582)), (7, (47.69828, 8.63274))]
    {
        b.stations[k].position = Some(position);
    }
    let tt = b.build("Konstanz", "Zürich HB");
    let names: Vec<_> = out(&tt, [ir, re, ic, even]).unwrap().trains.into_iter().map(|t| t.unwrap().name).collect();
    assert_eq!(
        names,
        [
            None,
            Some("            79049".to_owned()),
            Some("IC            185".to_owned()),
            Some("             3048".to_owned())
        ]
    );
}

// Origin: feature — bahn.de booking links abroad; recorded: bahn.de's answer
// for Mannheim Hbf → Göteborg Central, 3 Jan 2027: RJ 384, R 1114 and X2 494, DB's
// numbers and the positions of their stations. Invented: the trains' calls cut
// to their ends, SJ Regional 319, and a German station without DB's number
// (known German by its DHID) standing at København's.
#[test]
fn trains_abroad_come_with_dbs_station_numbers_unnamed_if_bahn_des_name_is_unknown() {
    let mut b = Builder::new();
    let rj = b.trip("RJ 384", &[("Hamburg Hbf", "", "12:28"), ("København H", "17:47", "")]);
    let r = b.trip("Öresundståg 1114", &[("København H", "", "18:29"), ("Göteborg C", "22:05", "")]);
    let sj = b.trip("SJ Regional 319", &[("Göteborg C", "", "22:30"), ("Nowhere", "23:30", "")]);
    let re = b.trip("RE 7", &[("Hamburg Hbf", "", "10:00"), ("Husum", "12:00", "")]);
    let x2 = b.trip("SJ Snabbtåg 494", &[("Nowhere", "", "21:14"), ("Göteborg C", "23:20", "")]);
    b.trips[x2.0].class = Some(LongDistance);
    b.trips[rj.0].class = Some(LongDistance);
    b.trips[r.0].class = Some(Regional);
    b.trips[sj.0].class = Some(LongDistance);
    b.trips[re.0].class = Some(Regional);
    b.stations[0].idents.push(Ident { source: db::SOURCE, id: "8002549".to_owned(), name: None });
    b.stations[1].position = Some((55.672_911, 12.565_472));
    b.stations[1].idents.push(Ident { source: crate::rejseplanen::SOURCE, id: "8600626".to_owned(), name: None });
    b.stations[2].position = Some((57.709_309, 11.973_425));
    b.stations[4].position = b.stations[1].position;
    b.stations[4].dhid_eva = Some("8000181");
    let tt = b.build("Hamburg Hbf", "Göteborg C");
    let o = out(&tt, [rj, r, sj, re, x2]).unwrap();
    let stations: Vec<Option<String>> = o.stations.into_iter().collect();
    let stations: Vec<Option<&str>> = stations.iter().map(Option::as_deref).collect();
    assert_eq!(stations, [Some("8002549"), Some("8601309"), Some("7400003"), None, None]);
    let names: Vec<Option<String>> = o.trains.into_iter().map(|t| t.unwrap().name).collect();
    let names: Vec<Option<&str>> = names.iter().map(Option::as_deref).collect();
    assert_eq!(
        names,
        [
            Some("RJ            384"),
            Some("R            1114"),
            None,
            Some("                7"),
            Some("X2            494")
        ]
    );
}

// Origin: bug — hunter's review of PR #220: SBB's "S24 (20737)" Thayngen →
// Schaffhausen was named "S24" like a German S-Bahn, bahn.de's board (5 Jan
// 2027) has "S 24", and "S62" for SBB GmbH's from Singen. Recorded: those, DB's
// numbers. Invented: the times, S62's calls cut to four, ICE 7's to two in
// Basel (a long-distance train's name doesn't depend on its country).
#[test]
fn swiss_stations_on_dbs_lines_make_no_train_german() {
    let mut b = Builder::new();
    let s24 = b.trip(
        "S24 (20737)",
        &[("Thayngen", "", "07:55"), ("Herblingen", "08:00", "08:01"), ("Schaffhausen", "08:05", "")],
    );
    let s62 = b.trip(
        "S62 (19716)",
        &[
            ("Singen", "", "08:00"),
            ("Gottmadingen", "08:06", "08:07"),
            ("Thayngen", "08:12", "08:13"),
            ("Schaffhausen", "08:20", ""),
        ],
    );
    let ice = b.trip("ICE 7", &[("Basel Bad Bf", "", "19:12"), ("Basel SBB", "19:20", "")]);
    for (t, number, class) in [(s24, 20737, SBahn), (s62, 19716, SBahn), (ice, 7, LongDistance)] {
        b.trips[t.0].numbers = vec![number];
        b.trips[t.0].class = Some(class);
    }
    for (name, eva) in [
        ("Thayngen", "8005856"),
        ("Herblingen", "8002762"),
        ("Schaffhausen", "8503424"),
        ("Singen", "8000073"),
        ("Gottmadingen", "8002337"),
        ("Basel Bad Bf", "8000026"),
        ("Basel SBB", "8500010"),
    ] {
        let station = b.stations.iter_mut().find(|s| s.name == name).unwrap();
        station.idents.push(Ident { source: db::SOURCE, id: eva.to_owned(), name: None });
    }
    let tt = b.build("Thayngen", "Schaffhausen");
    let names: Vec<_> = out(&tt, [s24, s62, ice]).unwrap().trains.into_iter().map(|t| t.unwrap().name).collect();
    assert_eq!(names, [None, Some("              S62".to_owned()), Some("ICE             7".to_owned())]);
}

// Origin: bug — hunter's review of PR #220: DB Regio's RB60 5508 runs through
// Tirol, with 5 German and 12 Austrian stops, and lost its name, "5508" on
// bahn.de's board of Garmisch-Partenkirchen (11 Jan 2027). Recorded: that and
// DB's numbers. Invented: its calls cut to four, their times but the first,
// and a Luxembourg RB, which stays abroad, so without a name.
#[test]
fn an_rb_through_austria_is_named_as_a_german_one() {
    let mut b = Builder::new();
    let stops = [
        ("Garmisch-Partenkirchen", "", "08:04"),
        ("Ehrwald Zugspitzbahn", "08:30", "08:31"),
        ("Reutte in Tirol", "09:00", "09:01"),
        ("Pfronten-Steinach", "09:30", ""),
    ];
    let rb60 = b.trip("RB60 (5508)", &stops);
    let cfl = b.trip("RB (3400)", &[("Luxembourg", "", "08:00"), ("Ettelbruck", "08:25", "")]);
    for (t, number) in [(rb60, 5508), (cfl, 3400)] {
        b.trips[t.0].numbers = vec![number];
        b.trips[t.0].class = Some(Regional);
    }
    for (k, eva) in ["8002187", "8100089", "8100115", "8004807", "8200100"].into_iter().enumerate() {
        b.stations[k].idents.push(Ident { source: db::SOURCE, id: eva.to_owned(), name: None });
    }
    let tt = b.build("Garmisch-Partenkirchen", "Pfronten-Steinach");
    let names: Vec<_> = out(&tt, [rb60, cfl]).unwrap().trains.into_iter().map(|t| t.unwrap().name).collect();
    assert_eq!(names, [Some("             5508".to_owned()), None]);
}

// Origin: bug — hunter's review of PR #220: the trains were told apart by the
// calls a search came by. Recorded: bahn.de's boards have RE5 79009 at
// Freilassing and RE19 20180 at Emmerich by number alone, "REX 25886" at
// Lindau-Insel (12 Jan 2027), "RE 5216" and "S 14" at Konstanz (5 Jan 2027);
// ÖBB's S1 at Lindau is Transitous's. Invented: the times, RE19's stations (RE5's), the
// trains' calls cut to these.
#[test]
fn regional_trains_across_the_border_are_told_apart_by_their_label() {
    let (freilassing, salzburg) = (("Freilassing", "", "09:00"), ("Salzburg Hbf", "09:08", ""));
    let lindau = [("Lindau-Insel", "", "11:46"), ("Lindau-Reutin", "11:50", "11:51"), ("Bregenz", "12:00", "")];
    let cases = [
        ("RE5 (79009)", 79009, Regional, &[freilassing, salzburg][..], Some("            79009")),
        ("RE19 (20180)", 20180, Regional, &[freilassing, salzburg][..], Some("            20180")),
        ("REX 25886", 25886, Regional, &lindau[..], None),
        ("S1", 25810, SBahn, &lindau[..], None),
        ("RE (5216)", 5216, Regional, &[("Konstanz", "", "09:03"), ("Herisau", "10:00", "")][..], None),
        ("S14 (23831)", 23831, SBahn, &[("Konstanz", "", "09:10"), ("Weinfelden", "09:40", "")][..], None),
    ];
    for (label, number, class, calls, expected) in cases {
        let mut b = Builder::new();
        let t = b.trip(label, calls);
        b.trips[t.0].numbers = vec![number];
        b.trips[t.0].class = Some(class);
        for s in &mut b.stations {
            let eva = match s.name.as_str() {
                "Freilassing" => "8000108",
                "Salzburg Hbf" => "8100002",
                "Lindau-Insel" => "8000230",
                "Lindau-Reutin" => "8003693",
                "Bregenz" => "8100090",
                "Konstanz" => "8003400",
                "Herisau" => "8506290",
                _ => "8506105",
            };
            s.idents.push(Ident { source: db::SOURCE, id: eva.to_owned(), name: None });
        }
        let tt = b.build(calls[0].0, calls[calls.len() - 1].0);
        let train = out(&tt, [t]).unwrap().trains.into_iter().next().flatten().unwrap();
        assert_eq!(train.name.as_deref(), expected, "{label}");
    }
}

// Origin: bug — hunter's reviews of PR #220: labels, the calls a search came by
// and the first feed's operator don't tell who runs a train. Recorded: labels,
// operators and DB's numbers from Transitous (12 Jan 2027); "S 24" on bahn.de's
// board of Thayngen (5 Jan 2027). Invented: the times, the trains' calls cut to
// their ends.
#[test]
fn regional_trains_across_the_border_are_told_apart_by_their_operators() {
    let basel = ["8000026", "8500010"];
    let cases: [(u32, _, &[(&str, &str)], _, _); 12] = [
        (5335, Regional, &[("DB Regio AG Baden-Württemberg", "RE7 (5335)")], basel, Some("             5335")),
        (87833, SBahn, &[("SBB GmbH", "S6 (87833)")], basel, Some("               S6")),
        (87662, SBahn, &[("SBB", "S6 (87662)")], ["8001790", "8003400"], Some("               S6")),
        (20737, SBahn, &[("Schweizerische Bundesbahnen SBB", "S24 (20737)")], ["8005856", "8503424"], None),
        (2142, Regional, &[("THURBO", "RE75 (2142)")], ["8003400", "8503000"], None),
        (2110, Regional, &[("SBB", "SBB 75 (2110)")], ["8003400", "8505000"], None),
        (20739, SBahn, &[("SBB", "SBB 27 (20739)")], ["8006167", "8500329"], None),
        (79427, SBahn, &[("Bayerische Regiobahn", "S4 (79427)")], ["8000108", "8100002"], Some("               S4")),
        // A neighbour's copy merged before DELFI's.
        (
            5335,
            Regional,
            &[("Schweizerische Bundesbahnen SBB", "RE7 (5335)"), ("DB Regio AG Baden-Württemberg", "RE7 (5335)")],
            basel,
            Some("             5335"),
        ),
        (
            5614,
            Regional,
            &[("Koleje Dolnośląskie", "D14 (5614)"), ("DB Regio AG Nordost", "RB93 (5614)")],
            ["8010111", "8010073"],
            Some("             5614"),
        ),
        (
            5111,
            Regional,
            &[("Chemins de Fer Luxembourgeois", "RE (5111)"), ("CFL1", "RE11 (5111)")],
            ["8200100", "8000134"],
            Some("             5111"),
        ),
        (
            87418,
            Regional,
            &[("SNCF VOYAGEURS", "TER 87418"), ("Südwestdeutsche Verkehrs-AG", "RS4 (87418)")],
            ["8003218", "8700023"],
            Some("            87418"),
        ),
    ];
    for (number, class, copies, ends, expected) in cases {
        let mut b = Builder::new();
        let t = b.trip(copies[0].1, &[("A", "", "08:00"), ("B", "08:10", "")]);
        b.trips[t.0].numbers = vec![number];
        b.trips[t.0].class = Some(class);
        b.trips[t.0].operators = copies.iter().map(|&(o, l)| (o.to_owned(), l.to_owned())).collect();
        for (s, eva) in b.stations.iter_mut().zip(ends) {
            s.idents.push(Ident { source: db::SOURCE, id: eva.to_owned(), name: None });
        }
        let tt = b.build("A", "B");
        let train = out(&tt, [t]).unwrap().trains.into_iter().next().flatten().unwrap();
        assert_eq!(train.name.as_deref(), expected, "{copies:?}");
    }
    // Basel Bad Bf tells nothing, yet no operator known, a line is German.
    let mut b = Builder::new();
    let t = b.trip("RE7 (5335)", &[("A", "", "08:00"), ("B", "08:10", "")]);
    b.trips[t.0].numbers = vec![5335];
    b.trips[t.0].class = Some(Regional);
    for (s, eva) in b.stations.iter_mut().zip(basel) {
        s.idents.push(Ident { source: db::SOURCE, id: eva.to_owned(), name: None });
    }
    let train = out(&b.build("A", "B"), [t]).unwrap().trains.into_iter().next().flatten().unwrap();
    assert_eq!(train.name.as_deref(), Some("             5335"));
}

// Origin: bug — hunter's review of PR #220: Transitous's planner gives only one
// feed's copy of a train, a neighbour's for RB93 and RE7. Recorded: labels,
// operators and DB's numbers (12 Jan 2027). Invented: the times, and which
// stations the trains share.
#[test]
fn trains_only_neighbours_list_are_asked_about_at_the_fewest_stations_on_dbs_lines() {
    let mut b = Builder::new();
    let mut train = |label: &str, class, operator: Option<&str>, calls: &[(&str, &str, &str)]| {
        let t = b.trip(label, calls);
        b.trips[t.0].class = Some(class);
        b.trips[t.0].operators = operator.map(|o| (o.to_owned(), label.to_owned())).into_iter().collect();
        t
    };
    let (kd, thurbo) = (Some("Koleje Dolnośląskie"), Some("THURBO"));
    let first =
        train("5614", Regional, kd, &[("Zary", "", "07:00"), ("Forst", "07:30", "07:33"), ("Cottbus", "07:51", "")]);
    let second = train("5616", Regional, kd, &[("Forst", "", "09:33"), ("Cottbus", "09:51", "")]);
    let ends = train("5618", Regional, kd, &[("Zary", "", "10:00"), ("Forst", "10:30", "")]);
    let konstanz = train("2142", SBahn, thurbo, &[("Konstanz", "", "22:09"), ("Zary", "23:00", "")]);
    let known = [
        train(
            "68877",
            Regional,
            Some("Ostdeutsche Eisenbahn GmbH"),
            &[("Forst", "", "08:33"), ("Cottbus", "08:51", "")],
        ),
        train("5335", Regional, None, &[("Forst", "", "08:33"), ("Cottbus", "08:51", "")]),
        train("71", LongDistance, kd, &[("Forst", "", "08:33"), ("Cottbus", "08:51", "")]),
        train("3510", Regional, kd, &[("Zary", "", "08:33"), ("Zagan", "08:51", "")]),
    ];
    for s in &mut b.stations {
        s.dhid_eva = match s.name.as_str() {
            "Forst" => Some("8010111"),
            "Cottbus" => Some("8010073"),
            "Konstanz" => Some("8003400"),
            _ => None,
        };
    }
    let (in_forst, in_konstanz) = (b.station("Forst"), b.station("Konstanz"));
    let tt = b.build("Zary", "Cottbus");
    let trips = [second, first, first, ends, konstanz].into_iter().chain(known);
    assert_eq!(
        undecided(&tt, trips).unwrap(),
        [
            Asked { station: in_forst, arriving: false, trips: vec![(first, at("07:33")), (second, at("09:33"))] },
            Asked { station: in_forst, arriving: true, trips: vec![(ends, at("10:30"))] },
            Asked { station: in_konstanz, arriving: false, trips: vec![(konstanz, at("22:09"))] },
        ]
    );
}

// Origin: bug — hunter's review of PR #220: DB's boards don't say who runs a
// train, so most S62 Singen → Schaffhausen and S6 Basel Bad Bf → Basel SBB had
// no name. Recorded: labels and DB's numbers (2 Jan 2027). Invented: the
// times, the S6 coming from Singen, and a train to a station in Poland without
// a number.
#[test]
fn trains_only_boards_know_are_asked_about_if_they_cross_the_border() {
    let cases: [(&str, [Option<&str>; 2], bool); 4] = [
        ("S62 (19724)", [Some("8000073"), Some("8503424")], true),
        // To Basel Bad Bf, abroad on DB's lines.
        ("S6 (87833)", [Some("8000073"), Some("8000026")], true),
        ("RB91 (5801)", [Some("8000073"), None], true),
        ("S6 (87662)", [Some("8000073"), Some("8003400")], false),
    ];
    for (label, ends, expected) in cases {
        let mut b = Builder::new();
        let t = b.trip(label, &[("A", "", "08:00"), ("B", "08:10", "")]);
        b.trips[t.0].class = Some(SBahn);
        for (s, eva) in b.stations.iter_mut().zip(ends) {
            match eva {
                Some(eva) => s.idents.push(Ident { source: db::SOURCE, id: eva.to_owned(), name: None }),
                // In Poland.
                None => s.position = Some((52.3, 16.9)),
            }
        }
        let asked = undecided(&b.build("A", "B"), [t]).unwrap();
        assert_eq!(asked.iter().any(|a| a.trips.iter().any(|&(i, _)| i == t)), expected, "{label}");
    }
}

// Origin: feature — who runs a train is asked at few stations (PR #220); data invented: six stations with a train each.
#[test]
fn who_runs_trains_is_asked_at_five_stations_at_most() {
    let mut b = Builder::new();
    let trips: Vec<_> = ["A", "B", "C", "D", "E", "F"]
        .into_iter()
        .map(|from| {
            let t = b.trip("D14 5614", &[(from, "", "08:00"), ("Z", "09:00", "")]);
            b.trips[t.0].class = Some(Regional);
            b.trips[t.0].operators = vec![("Koleje Dolnośląskie".to_owned(), "D14 5614".to_owned())];
            t
        })
        .collect();
    for s in b.stations.iter_mut().filter(|s| s.name != "Z") {
        s.dhid_eva = Some("8010111");
    }
    assert_eq!(undecided(&b.build("A", "Z"), trips).unwrap().len(), 5);
}
