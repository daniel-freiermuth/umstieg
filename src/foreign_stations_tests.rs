use super::eva;

// Origin: feature — bahn.de booking links abroad; recorded: names, numbers and
// positions as bahn.de's answer for Mannheim Hbf → Göteborg Central, 3 Jan
// 2027 (asked 1 Jan), gives them, Kastrup's and Ørestad's beside their metro
// stations. Invented: the point in the Kattegat, no station's.
#[test]
fn stations_abroad_have_dbs_numbers_by_their_position() {
    for (name, position, number) in [
        ("Koebenhavn H", (55.672_911, 12.565_472), "8601309"),
        ("Oerestad st", (55.628_441, 12.578_651), "8601560"),
        ("Koebenhavns Lufthavn st", (55.629_609, 12.649_378), "8601242"),
        ("Kolding st", (55.490_843, 9.481_525), "8601318"),
        ("Malmö Central", (55.609_231, 13.001_260), "7400004"),
        ("Lund Central", (55.705_523, 13.186_582), "7400115"),
        ("Göteborg Central", (57.709_309, 11.973_425), "7400003"),
    ] {
        assert_eq!(eva(name, position), Some(number), "{name}");
    }
    assert_eq!(eva("Göteborg C", (56.9, 11.5)), None);
}

// Origin: bug — in a live search Mannheim Hbf → Göteborg C, 3 Jan 2027 (1 Jan),
// Landskrona and Båstad had no number. Recorded: Landskrona where
// Rejseplanen's feed in Transitous has it; Båstad, 2.3 km from the listed one,
// and Svågertorp, 2 km from Malmö Hyllie and not listed, where Trafikverket's
// station list has them.
#[test]
fn a_station_listed_elsewhere_is_found_by_its_name_nearby_another_one_not() {
    assert_eq!(eva("Landskrona St.", (55.867_397, 12.831_25)), Some("7400311"));
    assert_eq!(eva("Båstad", (56.430_835, 12.905_213)), Some("7400041"));
    assert_eq!(eva("Svågertorp", (55.547_258, 12.993_273)), None);
}

// Origin: feature — bahn.de booking links abroad; recorded: numbers by bahn.de's
// answer for Frankfurt(Main)Hbf → Interlaken Ost, 1 Jan 2027; positions where
// Transitous has trains there (4 Jan 2027), beside bus stops and piers.
// Invented: the first point, nearer to Interlaken West (the name decides).
#[test]
fn swiss_stations_are_not_the_bus_stops_and_piers_beside_them() {
    for (name, position, number) in [
        ("Interlaken Ost", (46.683, 7.852), "8507492"),
        ("Interlaken Ost", (46.691_082, 7.8697), "8507492"),
        ("Spiez", (46.686_596, 7.679_778), "8507483"),
        ("Basel SBB", (47.548_237, 7.584_97), "8500010"),
    ] {
        assert_eq!(eva(name, position), Some(number), "{name}");
    }
}

// Origin: recorded — every Austrian and Swiss station of bahn.de's answers for
// Frankfurt(Main)Hbf → Graz Hbf and → Interlaken Ost, 1 Jan 2027, with the
// number and position they give it, except Graz Don Bosco, which they number
// by platform. The list lacks some: those get no number rather than one of a
// station nearby.
#[test]
fn austrian_and_swiss_stations_have_the_number_bahn_de_gives_them_or_none() {
    let mut missing = Vec::new();
    for line in include_str!("../testdata/bahn/stations_at_ch.tsv").lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        let [number, name, lat, lon] = fields[..] else { panic!("{line}") };
        match eva(name, (lat.parse().unwrap(), lon.parse().unwrap())) {
            Some(found) => assert_eq!(found, number, "{name}"),
            None => missing.push(name),
        }
    }
    let unlisted = [
        "Traun OÖ",
        "Neuhofen/Krems",
        "Kremsmünster",
        "Micheldorf",
        "Klaus an der Pyhrnbahn",
        "Roßleithen",
        "Ardning",
        "Frohnleiten",
        "St. Paul im Lavanttal",
        "Kühnsdorf-Klopeiner See",
        "Graz Puntigam",
    ];
    assert_eq!(missing, unlisted);
}

// Origin: bug — hunter's review of PR #220: the nearest entry was a bus stop,
// forecourt or other station's. Recorded: where Transitous has trains calling
// there (its review, 1 Jan 2027), names as Transitous gives them.
#[test]
fn big_stations_are_not_what_stands_beside_them() {
    assert_eq!(eva("Wien Meidling Bahnhof", (48.1746, 16.3337)), Some("8100514"));
    assert_eq!(eva("Graz Hauptbahnhof", (47.0724, 15.41652)), Some("8100173"));
    assert_eq!(eva("Genève", (46.21052, 6.14242)), Some("8501008"));
    assert_eq!(eva("Renens VD", (46.5369, 6.5786)), Some("8501118"));
}

// Origin: mutant — "clearly the nearest" went untested (cargo-mutants on PR
// #220); recorded: where Transitous has ATM's stop "GARIBALDI FS" in Milano (1
// Jan 2027), 99 m from Milano Porta Garibaldi's number and 148 m from its
// underground platforms'.
#[test]
fn a_place_about_as_near_to_two_stations_has_neithers_number() {
    assert_eq!(eva("GARIBALDI FS", (45.48364, 9.186_743)), None);
    assert_eq!(eva("Milano Porta Garibaldi", (45.48364, 9.186_743)), Some("8300047"));
}

// Origin: bug — hunter's reviews of PR #220 (1 Jan 2027): bus stops and
// neighbouring stations were taken for these, and Basel Bad Bf, DB's own, for
// a Swiss number. Recorded: DB's numbers by bahn.de's station search (its
// third review), Visp's bus stop (47 m from the station) where a search from
// there has the trains leave; Trafikverket's Stockholm City, unlisted, 490 m
// from Stockholm Central. Frick's and Visp's points are approximate.
#[test]
fn stations_have_neither_a_bus_stops_nor_a_neighbours_number() {
    assert_eq!(eva("Frick", (47.5069, 8.013)), Some("8500305"));
    assert_eq!(eva("Visp, Bahnhof Nord", (46.2944, 7.8815)), Some("8501605"));
    assert_eq!(eva("Basel Bad Bf", (47.56729, 7.6078)), Some("8000026"));
    assert_eq!(eva("Busto Arsizio", (45.6159, 8.86579)), Some("8300043"));
    assert_eq!(eva("Stockholm City", (59.332_371, 18.064_852)), None);
}

// Origin: bug — hunter's review of PR #220 (1 Jan 2027): these had the number
// of a whole city (Reims, Imperia, Oleśnica), of København (Sakskøbing), of a
// bus stop (Zürich Tiefenbrunnen) or an unknown one (Hirtshals). Recorded:
// bahn.de's numbers by its station search there, positions by Trainline's list.
#[test]
fn stations_have_no_citys_number() {
    assert_eq!(eva("Reims", (49.25898, 4.02444)), Some("8700081"));
    assert_eq!(eva("Zürich Tiefenbrunnen", (47.35012, 8.56137)), Some("8503004"));
    assert_eq!(eva("Sakskøbing St.", (54.79661, 11.63459)), None);
    assert_eq!(eva("Hirtshals St.", (57.5918, 9.96223)), None);
    assert_eq!(eva("Imperia", (43.89688, 8.03134)), None);
    assert_eq!(eva("Oleśnica", (51.20037, 17.38698)), None);
}

// Origin: bug — hunter's review of PR #220 (1 Jan 2027): Trainline's list has
// Vernayaz MC and Kadaň-Prunéřov as "Vernayaz" and "Kadaň", stations of their
// own 1.1 and 3.5 km off. Recorded: names and positions by Transitous there,
// Vernayaz MC's by the list.
#[test]
fn stations_have_no_number_of_one_listed_by_their_name() {
    assert_eq!(eva("Vernayaz", (46.1386, 7.0385)), None);
    assert_eq!(eva("Kadaň", (50.3819, 13.277)), None);
    assert_eq!(eva("Vernayaz MC", (46.13007, 7.04501)), Some("8501561"));
}

// Origin: bug — hunter's review of PR #220: second entries for Eurostar and
// Praha's metro stood nearer than the stations. Recorded: names and positions
// as Transitous has them (its review, 1 Jan 2027), DB's numbers by bahn.de's
// station search there; Wien Hbf, beside an entry for its platforms 1-2, at the
// list's own position, its number that of ICE 29's end in bahn.de's answer for
// Graz Hbf (1 Jan 2027).
#[test]
fn stations_have_no_number_of_a_second_entry_beside_them() {
    assert_eq!(eva("Paris-Nord", (48.880_947, 2.355_314)), Some("8700014"));
    assert_eq!(eva("Paris Nord", (48.88089, 2.354_931)), Some("8700014"));
    assert_eq!(eva("Praha-Smichov", (50.060_947, 14.408_153)), Some("5400204"));
    assert_eq!(eva("Wien Hbf", (48.18492, 16.37586)), Some("8103000"));
}

// Origin: bug — hunter's review of PR #220: a second entry at the very place
// of each left these without a number. Recorded: names and positions as
// Transitous has them (1 Jan 2027).
#[test]
fn big_stations_listed_twice_at_one_place_have_a_number() {
    assert_eq!(eva("Paris Gare de Lyon Hall 1 - 2", (48.844_945, 2.373_481)), Some("8700012"));
    assert_eq!(eva("Paris Montparnasse Hall 1 - 2", (48.841_172, 2.320_514)), Some("8700013"));
    assert_eq!(eva("Aéroport Charles-de-Gaulle TGV", (49.004_047, 2.571_131)), Some("8704997"));
    assert_eq!(eva("REGGIO EMILIA AV", (44.724_898, 10.653_037)), Some("8305254"));
}
