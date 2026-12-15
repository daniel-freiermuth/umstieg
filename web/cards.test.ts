import { readFileSync } from "node:fs";
import { describe, expect, test } from "vitest";
import {
  type Card,
  type ChangeFallbacks,
  type Entry,
  type FallbackRow,
  type Segment,
  type Service,
  cardOf,
  fallbackRowsOf,
  fit,
  labelsOf,
  serviceOf,
  timelineOf,
  waitLabels,
} from "./cards";
import { route } from "./connections";
import { decodeData, load } from "./data";
import { Fallbacks, arrive } from "./fallback";
import { parseJson } from "./decode";
import { type Connection, type Need, type Step, alightAt, boardAt } from "./model";
import { connectionOdds } from "./odds";
import { bestConnections } from "./raptor";
import { clockIn } from "./search";

const M = 60e3;

// Origin: recorded — the plot page of Mannheim Hbf → Würzburg Hbf, Sun 6 Dec 2026 17:00
// Europe/Berlin (Transitous + EFA + DB, searched 5 Dec 2026): its data, the
// best connections the page finds on it, and those through a walk picked
// between two Frankfurt tram stops, as clicking the walk lists them. The
// recording predates the plots' boarding and alighting restrictions: its rides
// carry none (empty no_board and no_alight, as the page read every plot before).
const plot = load(
  decodeData(
    parseJson(readFileSync(new URL("../testdata/web/plot-mannheim-wuerzburg.json", import.meta.url), "utf8")),
    "data",
  ),
);
const clock = clockIn(plot.tz);
const station = (name: string): number => plot.names.indexOf(name);
/** The connection the page lists (through `needs`) whose route starts so. */
function found(start: string, needs: Need[] = []): Connection {
  const c = bestConnections(plot.pieces, plot.network, plot.limits, needs).find((c) =>
    route(c, plot.names, plot.trips, plot.limits.minTransfer, clock).startsWith(start),
  );
  if (!c) throw new Error(`no connection ${start}`);
  return c;
}
const walk = (from: string, to: string, at: string): Need => ({
  kind: "walk",
  from: station(`Frankfurt (Main) ${from}`),
  to: station(`Frankfurt (Main) ${to}`),
  at: Date.parse(`2026-12-06T${at}:00+01:00`),
});
const card = (c: Connection): Card => cardOf(c, plot.names, plot.trips, plot.limits.minTransfer, clock);

/** The stations and trains of the connections transcribed below. */
const names: string[] = [],
  trips: string[] = [];
const index = (list: string[], s: string): number => (list.includes(s) ? list.indexOf(s) : list.push(s) - 1);
/** Both searches' times are CET, as the page wrote them. */
const cet = clockIn("Europe/Berlin");

/** A connection as the page listed it elsewhere, transcribed: a ride's calls cut to boarding and alighting. */
function transcribed(
  day: string,
  slack: number | null,
  steps: (string | [walk: string, from: string, to: string, start: string, end: string])[],
): Connection {
  const at = (hhmm: string): number => Date.parse(`${day}T${hhmm}:00+01:00`);
  const out: Step[] = steps.map((s) => {
    if (Array.isArray(s)) {
      const [, from, to, start, end] = s;
      return { kind: "walk", from: index(names, from), to: index(names, to), start: at(start), end: at(end) };
    }
    // "06:39 Göteborg Centralstation | SJ 481 → Malmö Centralstation | 08:57 Malmö C"
    const [board = "", trip = "", alight = ""] = s.split(" | ");
    return {
      kind: "ride",
      trip: index(trips, trip),
      passes: [],
      setdowns: [],
      starts: false,
      calls: [
        { station: index(names, board.slice(6)), arr: null, dep: at(board.slice(0, 5)) },
        { station: index(names, alight.slice(6)), arr: at(alight.slice(0, 5)), dep: null },
      ],
    };
  });
  const edge = (s: Step | undefined, end: boolean): number => {
    if (s === undefined) throw new Error("no steps");
    if (s.kind === "walk") return end ? s.end : s.start;
    return end ? alightAt(s) : boardAt(s);
  };
  const rides = out.filter((s) => s.kind === "ride").length;
  return {
    steps: out,
    departure: edge(out[0], false),
    arrival: edge(out.at(-1), true),
    changes: rides - 1,
    slack,
    odds: connectionOdds({ steps: out }, 5 * M),
  };
}
const transcribedCard = (c: Connection): Card => cardOf(c, names, trips, 5 * M, cet);
const transcribedTimeline = (c: Connection): Entry[] => timelineOf(c, names, trips, 5 * M, cet);

// Origin: recorded — the page's list of Göteborg Centralstation → Freiburg Littenweiler
// Bahnhof, Sat 9 Jan 2027 06:30 Europe/Stockholm (searched 5 Dec 2026): the
// first connection (five changes, the tightest 1m at Hamburg Hbf) and the
// third (six, 8m at Malmö C and at Freiburg, then the Stadtbahn and a walk).
const north = [
  "06:39 Göteborg Centralstation | SJ 481 → Malmö Centralstation | 08:57 Malmö C",
  "09:05 Malmö C | Öresundståg 1041 → Köpenhamn Österport | 09:43 Koebenhavn H",
];
const fiveChanges = transcribed("2027-01-09", 1 * M, [
  ...north,
  "10:13 Koebenhavn H | Dänische Staatsbahnen 27 (385) → Praha hl.n. | 15:28 Hamburg Hbf",
  "15:29 Hamburg Hbf | ICE 1273 → Stuttgart Hauptbahnhof | 19:57 Mannheim, Hauptbahnhof",
  "20:37 Mannheim, Hauptbahnhof | ICE 203 → Basel SBB | 22:03 Freiburg Hauptbahnhof",
  "22:10 Freiburg Hauptbahnhof | S1 (9967) → Kirchzarten Bahnhof | 22:17 Freiburg Littenweiler Bahnhof",
]);
const sixChanges = transcribed("2027-01-09", 8 * M, [
  ...north,
  "10:13 Koebenhavn H | Dänische Staatsbahnen 27 (385) → Praha hl.n. | 14:48 Hamburg-Altona",
  "15:01 Hamburg-Altona | S1 (41147) → Hamburg Airport (Flughafen) | 15:13 Hamburg Hbf",
  "15:29 Hamburg Hbf | ICE 1273 → Stuttgart Hauptbahnhof | 19:57 Mannheim, Hauptbahnhof",
  "20:37 Mannheim, Hauptbahnhof | ICE 203 → Basel SBB | 22:03 Freiburg Hauptbahnhof",
  "22:11 Freiburg Hauptbahnhof | VAG - Stadtbahn 1 (880005) → Littenweiler | 22:29 Freiburg, Laßbergstraße",
  ["walk", "Freiburg, Laßbergstraße", "Freiburg Littenweiler Bahnhof", "22:29", "22:36"],
]);

// Origin: recorded — the page's list of Mannheim Hbf → Heidelberg Hbf, Sun 6 Dec 2026
// 08:00 Europe/Berlin (searched 5 Dec 2026): the IC 2348 direct, and two
// walks to the RNV 5 at Mannheim, Collini-Center.
const direct = transcribed("2026-12-06", null, ["09:23 Mannheim Hbf | IC 2348 → Hauptbahnhof | 09:34 Heidelberg Hbf"]);
const walkedTo = transcribed("2026-12-06", null, [
  ["walk", "Mannheim Hbf", "Mannheim, Kunsthalle", "10:00", "10:12"],
  ["walk", "Mannheim, Kunsthalle", "Mannheim, Collini-Center", "10:12", "10:26"],
  "10:26 Mannheim, Collini-Center | RNV 5 (1450460) → Heidelberg | 10:59 Heidelberg Hbf",
]);

/**
 * Bar pieces as [what, from, to] in minutes since the bar's start: a ride's name, "walk", or a
 * change's buffer and look (* the tightest); "(plan)" after one back on the plan.
 */
const pieces = (segments: readonly Segment[], span: number): [string, number, number][] =>
  segments.map((s) => [
    (s.kind === "ride"
      ? (s.labels[0] ?? "")
      : s.kind === "walk"
        ? "walk"
        : `${s.text} ${s.level}${s.tightest ? " *" : ""}`) + (s.plan ? " (plan)" : ""),
    Math.round(s.left * span),
    Math.round((s.left + s.width) * span),
  ]);
/** A card's bar so, in minutes since the departure. */
const bar = (cd: Card, span: number): [string, number, number][] => pieces(cd.bar, span);
/** A timeline in one line per entry, a time's zone after it where it has one. */
const lines = (entries: Entry[]): string[] => {
  const at = (t: { time: string; zone: string | null; station: string }): string =>
    `${t.time}${t.zone === null ? "" : ` ${t.zone}`} ${t.station}`;
  return entries.map((e) =>
    e.kind === "walk"
      ? e.text
      : e.kind === "change"
        ? `change ${String(e.k)}: ${e.chip} ${e.level}${e.tightest ? " *" : ""}${e.walk === null ? "" : `, ${e.walk}`}`
        : `${at(e.board)} | ${e.name} → ${e.towards} (${e.full}) ${e.service} ${e.takes} | ${at(e.alight)}`,
  );
};

// Origin: feature — the best connections as cards (this commit, PR #159); the
// names as the recorded answers above and at München Hbf name them.
describe("types of service", () => {
  test("by the train's name as real answers name them", () => {
    const seen: [string, Service][] = [
      // Göteborg → Freiburg Littenweiler, 9 Jan 2027 (the page's list).
      ["SJ 481", "long"],
      ["Öresundståg 1041", "regional"],
      ["Dänische Staatsbahnen 27 (385)", "long"],
      ["ICE 1273", "long"],
      ["S1 (9967)", "metro"],
      ["VAG - Stadtbahn 1 (880005)", "local"],
      ["Skånetrafiken 1055", "regional"],
      ["RE73 (15997)", "regional"],
      ["FlixBus N508", "local"],
      // Mannheim → Würzburg, 6 Dec 2026 (the page's list and picks).
      ["ECE 4", "long"],
      ["EC 150", "long"],
      ["RE70 (4576)", "regional"],
      ["MEX18 (19332)", "regional"],
      ["S9 (35957)", "metro"],
      ["U2 (20006)", "metro"],
      ["Stadtwerke Verkehrsgesellschaft Frankfurt 16 (160006)", "local"],
      // Mannheim → Heidelberg, 6 Dec 2026 (the page's list).
      ["IC 2348", "long"],
      ["RNV 5 (1450460)", "local"],
      // Worms → Heidelberg, 5 Dec 2026 (testdata/web/plot-worms-heidelberg.json):
      // the S3's rail replacement bus, its S-Bahn letter after "XEV", and a coupled ICE.
      ["XEVS3 (823106)", "local"],
      ["ICE 1557 + ICE 2502", "long"],
      // DSB's trains in testdata/motis/plan_neustadt_goeteborg.json, as motis.rs labels them.
      ["RJ (382)", "long"],
      ["ICL (66)", "long"],
      // Transitous stop times of 5 Dec 2026 18:00 CET: München Hbf, Berlin Hbf, as motis.rs labels them.
      ["EN 40416", "long"],
      ["NJ 457", "long"],
      ["EuroNight 40457", "long"],
      ["FLX30", "long"],
      ["FlixTrain FLX10", "long"],
      ["Straßenbahn München 17 (2100101)", "local"],
      ["Bus München 100 (1100066)", "local"],
      ["Berliner Verkehrsbetriebe 120", "local"],
      // Berlin's MetroBus M85: nothing in its name says bus.
      ["M85", "regional"],
      // Long-distance categories the server counts too (src/timetable.rs, LONG_DISTANCE; review of PR #159),
      // in Transitous stop times of 7 Dec 2026 as motis.rs labels them: München Hbf (09:13), Strasbourg
      // (05:41, DELFI), Rotterdam Centraal (06:11).
      ["RJX 63", "long"],
      ["TGV INOUI 2584", "long"],
      ["ICD 1821", "long"],
    ];
    expect(seen.map(([name]) => [name, serviceOf(name)])).toEqual(seen);
  });

  test("a block's labels, longest first: the name, then shorter names of the train", () => {
    expect(
      [
        "ICE 1273",
        "RE60 (4659)",
        "ICE 1557 + ICE 2502",
        "Dänische Staatsbahnen 27 (385)",
        "SJ 481",
        "VAG - Stadtbahn 1 (880005)",
        "FlixBus N161",
        // PKP's IC at München Hbf (Transitous, 5 Dec 2026): its train number isn't the name's end.
        "IC 406 Chopin",
        // Origin: mutant — kills dropping only a one-digit train number (this commit, PR #159): a name of two
        // words before its number, the TGV at Strasbourg above (Transitous, 7 Dec 2026), keeps both without it.
        "TGV INOUI 2584",
      ].map(labelsOf),
    ).toEqual([
      ["ICE 1273", "ICE"],
      ["RE60 (4659)", "RE60"],
      ["ICE 1557 + ICE 2502", "ICE 1557", "ICE"],
      ["Dänische Staatsbahnen 27 (385)", "DSB 27 (385)", "DSB 27", "DSB"],
      ["SJ 481", "SJ"],
      ["VAG - Stadtbahn 1 (880005)", "VAG - Stadtbahn 1", "VAG - Stadtbahn", "VAG"],
      ["FlixBus N161", "FlixBus"],
      ["IC 406 Chopin", "IC"],
      ["TGV INOUI 2584", "TGV INOUI", "TGV"],
    ]);
  });

  test("a block shows the longest label that fits it, by its characters", () => {
    // The Göteborg card's blocks on a 272 px bar (a 300 px panel), less their 2 px of gap.
    const blocks = transcribedCard(fiveChanges).bar.flatMap((s) =>
      s.kind === "ride" ? [fit(s.labels, s.width * 272 - 2)] : [],
    );
    expect(blocks).toEqual(["SJ", null, "DSB 27 (385)", "ICE 1273", null, null]);
    // Origin: mutant — kills fitting only labels narrower than the room (this commit, PR #159): one exactly as wide fits; widths invented.
    expect([fit(["ICE 1273", "ICE"], 60.8), fit(["ICE 1273", "ICE"], 60.7)]).toEqual(["ICE 1273", "ICE"]);
  });
});

// Origin: feature — the best connections as cards (this commit, PR #159), on
// the recorded connections above.
describe("a card", () => {
  test("its times, duration, changes, worst buffer, chance, change stations; the bar on the connection's time", () => {
    const cd = transcribedCard(fiveChanges);
    expect({ ...cd, bar: undefined }).toEqual({
      departure: { time: "06:39", zone: "CET" },
      arrival: { time: "22:17", zone: "CET" },
      duration: "15h38",
      changes: "5 changes",
      worst: { text: "min 1m ⚠", level: "tight" },
      // Five changes, the tightest of a minute, 5 needed to change.
      odds: "≈ 12 %",
      bar: undefined,
      via: ["Malmö C", "Koebenhavn H", "Hamburg Hbf", "Mannheim, Hauptbahnhof", "Freiburg Hauptbahnhof"],
    });
    expect(bar(cd, 938)).toEqual([
      ["SJ 481", 0, 138],
      ["8m ok", 138, 146],
      ["Öresundståg 1041", 146, 184],
      ["30m ok", 184, 214],
      ["Dänische Staatsbahnen 27 (385)", 214, 529],
      ["1m⚠ tight *", 529, 530],
      ["ICE 1273", 530, 798],
      ["40m ok", 798, 838],
      ["ICE 203", 838, 924],
      ["7m ok", 924, 931],
      ["S1 (9967)", 931, 938],
    ]);
    expect(cd.bar.flatMap((s) => (s.kind === "ride" ? [[s.service, s.trip]] : []))).toEqual([
      ["long", 0],
      ["regional", 1],
      ["long", 2],
      ["long", 3],
      ["long", 4],
      ["metro", 5],
    ]);
    expect(cd.bar[6]).toMatchObject({
      title: "ICE 1273 → Stuttgart Hauptbahnhof\n15:29 CET Hamburg Hbf → 19:57 CET Mannheim, Hauptbahnhof",
    });
  });

  test("of equally tight changes the first is the tightest; a walk at the end is the bar's end", () => {
    const cd = transcribedCard(sixChanges);
    expect(cd.worst).toEqual({ text: "min 8m", level: "ok" });
    expect(cd.changes).toBe("6 changes");
    expect(bar(cd, 957)).toEqual([
      ["SJ 481", 0, 138],
      ["8m ok *", 138, 146],
      ["Öresundståg 1041", 146, 184],
      ["30m ok", 184, 214],
      ["Dänische Staatsbahnen 27 (385)", 214, 489],
      ["13m ok", 489, 502],
      ["S1 (41147)", 502, 514],
      ["16m ok", 514, 530],
      ["ICE 1273", 530, 798],
      ["40m ok", 798, 838],
      ["ICE 203", 838, 924],
      ["8m ok", 924, 932],
      ["VAG - Stadtbahn 1 (880005)", 932, 950],
      ["walk", 950, 957],
    ]);
    expect(cd.bar[13]).toMatchObject({
      title: "walk 7m from Freiburg, Laßbergstraße to Freiburg Littenweiler Bahnhof\n22:29 CET → 22:36 CET",
    });
    expect(cd.via).toEqual([
      "Malmö C",
      "Koebenhavn H",
      "Hamburg-Altona",
      "Hamburg Hbf",
      "Mannheim, Hauptbahnhof",
      "Freiburg Hauptbahnhof",
    ]);
  });

  test("a missed change: the next train starts where the last one ended, the change has no width", () => {
    const cd = card(found("17:07 CET ICE 224"));
    expect([cd.changes, cd.worst, cd.via]).toEqual([
      "2 changes",
      { text: "missed 1m ✗", level: "missed" },
      ["Frankfurt Flughafen Fernb", "Frankfurt (Main) Hauptbahnhof"],
    ]);
    expect(bar(cd, 150)).toEqual([
      ["ICE 224", 0, 31],
      ["7m ok", 31, 38],
      ["S9 (35957)", 38, 51],
      ["missed 1m✗ missed *", 51, 51],
      ["ICE 725", 51, 150],
    ]);
  });

  test("a walk between trains: on the bar between them, its stations both change stations", () => {
    // The walk from Schweizer-/Gartenstraße to Otto-Hahn-Platz at 18:51 picked: to the tram 16 on the
    // other side, a minute to spare, which then misses the ICE 727 at the Hbf by 3 minutes.
    const cd = card(
      found("18:03 CET ICE 574 → 18:45 CET Frankfurt (Main) Südbahnhof ‖5m‖ 18:50 CET U2 (20006)", [
        walk("Schweizer-/Gartenstraße", "Otto-Hahn-Platz", "18:51"),
      ]),
    );
    expect(bar(cd, 154)).toEqual([
      ["ICE 574", 0, 42],
      // As long as the minimum change time: enough.
      ["5m ok", 42, 47],
      ["U2 (20006)", 47, 48],
      ["walk", 48, 53],
      ["1m⚠ tight", 53, 54],
      ["Stadtwerke Verkehrsgesellschaft Frankfurt 16 (160006)", 54, 58],
      ["missed 3m✗ missed *", 58, 58],
      ["ICE 727", 58, 154],
    ]);
    expect(cd.via).toEqual([
      "Frankfurt (Main) Südbahnhof",
      "Frankfurt (Main) Schweizer-/Gartenstraße",
      "Frankfurt (Main) Otto-Hahn-Platz",
      "Frankfurt (Main) Hauptbahnhof",
    ]);
  });

  test("a loop (off a tram, back on it a stop earlier): a train ending before the traveller gets there has no width", () => {
    // The walk from Otto-Hahn-Platz back to Schweizer-/Gartenstraße at 18:25 picked: the tram 16 left at 18:25 is
    // the one boarded there at 18:26, missed by 4 minutes after the walk; it reaches Südbahnhof at 18:28, before
    // the walk's end at 18:30, from which the RE50 at 18:31 is a minute's change.
    const cd = card(found("17:29 CET ICE 594", [walk("Otto-Hahn-Platz", "Schweizer-/Gartenstraße", "18:25")]));
    expect(bar(cd, 179)).toEqual([
      ["ICE 594", 0, 40],
      ["10m ok", 40, 50],
      ["Stadtwerke Verkehrsgesellschaft Frankfurt 16 (160008)", 50, 56],
      ["walk", 56, 61],
      ["missed 4m✗ missed *", 61, 61],
      ["Stadtwerke Verkehrsgesellschaft Frankfurt 16 (160008)", 61, 61],
      ["1m⚠ tight", 61, 62],
      ["RE50 (4532)", 62, 139],
      ["8m ok", 139, 147],
      ["ICE 683", 147, 179],
    ]);
  });

  test("a direct one, and one walking to its only train", () => {
    const walked = transcribedCard(walkedTo);
    expect(transcribedCard(direct)).toEqual({
      departure: { time: "09:23", zone: "CET" },
      arrival: { time: "09:34", zone: "CET" },
      duration: "11m",
      changes: "direct",
      worst: null,
      odds: null,
      bar: [expect.objectContaining({ kind: "ride", left: 0, width: 1, labels: ["IC 2348", "IC"] })],
      via: [],
    });
    expect([walked.changes, walked.worst, walked.via]).toEqual(["direct", null, []]);
    expect(bar(walked, 59)).toEqual([
      ["walk", 0, 12],
      ["walk", 12, 26],
      ["RNV 5 (1450460)", 26, 59],
    ]);
    // One change.
    expect(card(found("17:03 CET ECE 4 → 17:40 CET Frankfurt (Main) Hauptbahnhof ‖17m‖")).changes).toBe("1 change");
  });
});

// Origin: feature — the best connections as cards (this commit, PR #159), on
// the recorded connections above.
describe("the changes' minutes under the bar", () => {
  test("each under its change, the last kept inside the bar", () => {
    // On a 272 px bar: 8m under 138–146 of 938 minutes, …, 7m under 924–931, which would end past the bar.
    const x = waitLabels(transcribedCard(fiveChanges).bar, 272);
    expect(x.map((v) => (v === null ? null : Math.round(v * 10) / 10))).toEqual([
      null,
      41.2,
      null,
      57.7,
      null,
      153.5,
      null,
      237.2,
      null,
      265.6,
      null,
    ]);
  });

  test("the tightest change's first: a neighbour that would overlap it, on either side, is left out", () => {
    // "missed 1m✗" at 17:58 overlaps the 7m at Frankfurt Flughafen 20 minutes earlier on a 272 px bar.
    const x = waitLabels(card(found("17:07 CET ICE 224")).bar, 272);
    expect(x.map((v) => (v === null ? null : Math.round(v * 10) / 10))).toEqual([null, null, null, 92.5, null]);
    // Origin: mutant — kills checking only an overlap from the left (this commit, PR #159): on the
    // 19:07 ICE 912's card, "missed 2m✗" at Frankfurt Südbahnhof goes first; the 8m before it and the
    // 6m at Hanau after it, placed later, both overlap it on a 272 px bar.
    const y = waitLabels(card(found("19:07 CET ICE 912")).bar, 272);
    expect(y.map((v) => (v === null ? null : Math.round(v * 10) / 10))).toEqual([
      null,
      null,
      null,
      93.7,
      null,
      null,
      null,
    ]);
  });
});

// Origin: feature — a selection as a timeline (this commit, PR #159), on the
// recorded connections above.
describe("a selected connection's timeline", () => {
  test("its rides with times and stations, each change with its buffer, walks at the ends", () => {
    expect(lines(transcribedTimeline(sixChanges))).toEqual([
      "06:39 Göteborg Centralstation | SJ 481 → Malmö Centralstation (SJ 481 → Malmö Centralstation) long 2h18 | 08:57 Malmö C",
      "change 0: 8m ok *",
      "09:05 Malmö C | Öresundståg 1041 → Köpenhamn Österport (Öresundståg 1041 → Köpenhamn Österport) regional 38m | 09:43 Koebenhavn H",
      "change 1: 30m ok",
      "10:13 Koebenhavn H | Dänische Staatsbahnen 27 (385) → Praha hl.n. (Dänische Staatsbahnen 27 (385) → Praha hl.n.) long 4h35 | 14:48 Hamburg-Altona",
      "change 2: 13m ok",
      "15:01 Hamburg-Altona | S1 (41147) → Hamburg Airport (Flughafen) (S1 (41147) → Hamburg Airport (Flughafen)) metro 12m | 15:13 Hamburg Hbf",
      "change 3: 16m ok",
      "15:29 Hamburg Hbf | ICE 1273 → Stuttgart Hauptbahnhof (ICE 1273 → Stuttgart Hauptbahnhof) long 4h28 | 19:57 Mannheim, Hauptbahnhof",
      "change 4: 40m ok",
      "20:37 Mannheim, Hauptbahnhof | ICE 203 → Basel SBB (ICE 203 → Basel SBB) long 1h26 | 22:03 Freiburg Hauptbahnhof",
      "change 5: 8m ok",
      "22:11 Freiburg Hauptbahnhof | VAG - Stadtbahn 1 (880005) → Littenweiler (VAG - Stadtbahn 1 (880005) → Littenweiler) local 18m | 22:29 Freiburg, Laßbergstraße",
      "walk 7m to Freiburg Littenweiler Bahnhof",
    ]);
    expect(lines(transcribedTimeline(walkedTo))).toEqual([
      "walk 12m to Mannheim, Kunsthalle",
      "walk 14m to Mannheim, Collini-Center",
      "10:26 Mannheim, Collini-Center | RNV 5 (1450460) → Heidelberg (RNV 5 (1450460) → Heidelberg) local 33m | 10:59 Heidelberg Hbf",
    ]);
  });

  test("a walk between trains is its change's; a missed change says so", () => {
    const c = found("18:03 CET ICE 574 → 18:45 CET Frankfurt (Main) Südbahnhof ‖5m‖ 18:50 CET U2 (20006)", [
      walk("Schweizer-/Gartenstraße", "Otto-Hahn-Platz", "18:51"),
    ]);
    // Origin: mutant — kills giving a walk between trains its own line too (this commit, PR #159): the
    // whole timeline, not only its changes.
    expect(lines(timelineOf(c, plot.names, plot.trips, plot.limits.minTransfer, clock))).toEqual([
      "18:03 Mannheim Hbf | ICE 574 → Hamburg Hbf (ICE 574 → Hamburg Hbf) long 42m | 18:45 Frankfurt (Main) Südbahnhof",
      "change 0: 5m ok",
      "18:50 Frankfurt (Main) Südbahnhof | U2 (20006) → Frankfurt (Main) Nieder-Eschbach (U2 (20006) → Frankfurt (Main) Nieder-Eschbach) metro 1m | 18:51 Frankfurt (Main) Schweizer-/Gartenstraße",
      "change 1: 1m ⚠ tight, walk 5m to Frankfurt (Main) Otto-Hahn-Platz",
      "18:57 Frankfurt (Main) Otto-Hahn-Platz | Stadtwerke Verkehrsgesellschaft Frankfurt 16 (160006) → Frankfurt (Main) Ginnheim Mitte (Stadtwerke Verkehrsgesellschaft Frankfurt 16 (160006) → Frankfurt (Main) Ginnheim Mitte) local 4m | 19:01 Frankfurt (Main) Hauptbahnhof",
      "change 2: missed 3m ✗ missed *",
      "18:58 Frankfurt (Main) Hauptbahnhof | ICE 727 → Nürnberg Hbf (ICE 727 → Nürnberg Hbf) long 1h39 | 20:37 Würzburg Hbf",
    ]);
  });

  test("a time in another zone than the arrival's carries its zone, as the card's departure does", () => {
    // Origin: review — of PR #159, folded into this commit; recorded — NJ 403 Amsterdam Centraal → Zürich HB on the night the clocks
    // go back, Sat 30 Oct 2027 (Transitous api/v5 trip, OpenOV feed, fetched
    // 6 Dec 2026): Frankfurt (M) Hbf dep 00:45Z, 02:45 CEST; Mannheim Hbf arr
    // 01:29Z, 02:29 CET, 44 minutes later. Without the zone the ride read
    // backwards (review of #159).
    const at = (utc: string): number => Date.parse(`2027-10-31T${utc}:00Z`);
    const nj403: Connection = {
      steps: [
        {
          kind: "ride",
          trip: index(trips, "NJ 403 → Zürich HB"),
          passes: [],
          setdowns: [],
          starts: false,
          calls: [
            { station: index(names, "Frankfurt (M) Hbf"), arr: null, dep: at("00:45") },
            { station: index(names, "Mannheim Hbf"), arr: at("01:29"), dep: null },
          ],
        },
      ],
      departure: at("00:45"),
      arrival: at("01:29"),
      changes: 0,
      slack: null,
      odds: 1,
    };
    expect(lines(transcribedTimeline(nj403))).toEqual([
      "02:45 CEST Frankfurt (M) Hbf | NJ 403 → Zürich HB (NJ 403 → Zürich HB) long 44m | 02:29 Mannheim Hbf",
    ]);
  });
});

/** The fallbacks of change `change` of `plan` as the timeline shows them, found as the page's worker finds them. */
function fallbackRows(plan: Connection, change: number): ChangeFallbacks {
  const found = new Fallbacks({ ...plot, clock }).forChange(plan, change).map((a) => ({
    connection: a.connection,
    line: a.line,
    arrive: arrive(a.lands, plan.arrival, clock),
    missed: a.missed,
  }));
  return fallbackRowsOf(found, plan, plot.names, plot.trips, plot.limits.minTransfer, clock);
}
/** A row in a line: its place, arrival, delay and its look, "back" if back on the plan, and what is under its bar. */
const summary = (r: FallbackRow): string =>
  `${String(r.k)}: ${r.arrival} ${r.delay.text} ${r.delay.level}${r.back ? " back" : ""} | ${r.foot}`;

// Origin: feature — the fallbacks as small bars (this commit, PR #159); recorded — the
// Mannheim Hbf → Würzburg Hbf plot above (Transitous + EFA + DB, Sun 6 Dec 2026,
// searched 5 Dec 2026), the fallbacks as fallback.ts finds them on it.
describe("a change's fallbacks as rows", () => {
  test("on one time from the earliest departure to the latest arrival, each to its arrival, back on the plan faded", () => {
    // The IC 2048's change at Heidelberg missed: the S1 (38139) at 19:55 gets back on the
    // plan's RE8 (19084) at Osterburken with 4 minutes; the same S1 to the next RE8, or the
    // next S1 an hour later, land at 23:29. One time for all, 19:55 to 23:29 (214 minutes).
    const plan = found("19:23 CET IC 2048");
    const { fallbacks, missed } = fallbackRows(plan, 0);
    expect(missed).toEqual([]);
    expect(fallbacks.map((r) => pieces(r.bar, 214))).toEqual([
      [
        ["S1 (38139)", 0, 88],
        // The change onto the plan's train is the fallback's own.
        ["4m⚠ tight *", 88, 92],
        ["RE8 (19084) (plan)", 92, 145],
      ],
      [
        ["S1 (38139)", 0, 88],
        ["1h13 ok *", 88, 161],
        ["RE8 (19098)", 161, 214],
      ],
      // Leaving an hour later starts further right.
      [
        ["S1 (38141)", 60, 148],
        ["13m ok *", 148, 161],
        ["RE8 (19098)", 161, 214],
      ],
    ]);
    expect(fallbacks.map(summary)).toEqual([
      "0: 22:20 +0 ok back | S1 (38139) · RE8 (19084)",
      "1: 23:29 +1h09 very | via Osterburken, Bahnhof",
      "2: 23:29 +1h09 very | via Osterburken, Bahnhof",
    ]);
    expect(fallbacks[0]?.text).toBe(
      "19:55 CET S1 (38139) → 21:23 CET Osterburken, Bahnhof ‖4m⚠‖ 21:27 CET RE8 (19084) (back on plan) · arrive 22:20 CET (+0m) · ≈ 49 %",
    );
  });

  test("how late each lands: amber below an hour, red from an hour; those missing a change apart, their places kept", () => {
    // The ICE 9563's change at Frankfurt Hbf (3 minutes) missed, the plan landing at 21:28:
    // the ICE 729 7 minutes later, the RE50 and ICE 685 exactly an hour later. Missing a
    // change at Schweizer-/Gartenstraße, the U4, U3 and tram 16 are back on the plan's RE50.
    const plan = found("18:39 CET ICE 9563 → 19:21 CET Frankfurt (Main) Hauptbahnhof ‖3m⚠‖");
    const { fallbacks, missed } = fallbackRows(plan, 0);
    expect(fallbacks.map(summary)).toEqual([
      "0: 21:35 +7m late | ICE 729",
      "1: 21:45 +17m late | FlixBus N261",
      "2: 22:28 +1h00 very | via Fulda Bahnhof",
      "3: 23:33 +2h05 very | via Aschaffenburg Hbf · Gemünden (Main)",
      "4: 23:35 +2h07 very | FlixBus N61",
    ]);
    expect(missed.map(summary)).toEqual([
      "5: 21:28 +0 ok back | U4 (40006) · U3 (30009) · Stadtwerke Verkehrsgesellschaft Frankfurt 16 (160004) · RE50 (4534)",
    ]);
    // From 19:25 to 23:35 (250 minutes); after the plan's RE50, its change and ICE 885 are the plan's.
    expect(pieces(missed[0]?.bar ?? [], 250)).toEqual([
      ["U4 (40006)", 0, 1],
      ["2m⚠ tight", 1, 3],
      ["U3 (30009)", 3, 5],
      ["missed 4m✗ missed *", 5, 5],
      ["Stadtwerke Verkehrsgesellschaft Frankfurt 16 (160004)", 5, 5],
      ["1m⚠ tight", 5, 6],
      ["RE50 (4534) (plan)", 6, 83],
      ["8m ok (plan)", 83, 91],
      ["ICE 885 (plan)", 91, 123],
    ]);
  });

  // Origin: recorded — the page's fallbacks of Göteborg Centralstation → Freiburg Littenweiler
  // Bahnhof, Sat 9 Jan 2027 06:30 Europe/Stockholm (searched 6 Dec 2026): of the first
  // connection's 7m change at Freiburg Hauptbahnhof, the Stadtbahn 1 at 22:11 and a walk to
  // the station; mutant — kills naming a walk as a train (this commit, PR #159).
  test("one without a change names its train, a walk to the end adds none", () => {
    const tram = transcribed("2027-01-09", null, [
      "22:11 Freiburg Hauptbahnhof | VAG - Stadtbahn 1 (880005) → Littenweiler | 22:29 Freiburg, Laßbergstraße",
      ["walk", "Freiburg, Laßbergstraße", "Freiburg Littenweiler Bahnhof", "22:29", "22:35"],
    ]);
    const line =
      "22:11 CET VAG - Stadtbahn 1 (880005) → 22:29 CET Freiburg, Laßbergstraße walk 6m to Freiburg Littenweiler Bahnhof";
    const rows = fallbackRowsOf(
      [{ connection: tram, line, arrive: "22:35 CET (+18m)", missed: false }],
      fiveChanges,
      names,
      trips,
      5 * M,
      cet,
    );
    expect(rows.fallbacks.map(summary)).toEqual(["0: 22:35 +18m late | VAG - Stadtbahn 1 (880005)"]);
  });

  // Origin: feature — the user's request of 6 Dec 2026: each change's fallbacks collapsible
  // behind the change, which says how many and the first to land, this commit (PR #159).
  test("what the change says of them: how many, and of those making every change the first to land, the first of equals", () => {
    // The IC 2048's change at Heidelberg: the S1 back on the plan lands first.
    const atHeidelberg = fallbackRows(found("19:23 CET IC 2048"), 0);
    expect([atHeidelberg.count, atHeidelberg.best?.k]).toEqual(["3 fallbacks", 0]);
    // The ICE 9563's at Frankfurt: the U4 back on the plan at 21:28 misses a change; the ICE 729 counts.
    const atFrankfurt = fallbackRows(found("18:39 CET ICE 9563 → 19:21 CET Frankfurt (Main) Hauptbahnhof ‖3m⚠‖"), 0);
    expect([atFrankfurt.count, atFrankfurt.best?.k, atFrankfurt.best?.arrival]).toEqual(["6 fallbacks", 0, "21:35"]);
    // The ICE 912's at Südbahnhof: two land at 21:45 first, by the S-Bahn to the Hbf or by U-Bahn.
    const atSuedbahnhof = fallbackRows(found("19:07 CET ICE 912"), 1);
    expect(atSuedbahnhof.fallbacks.slice(0, 2).map(summary)).toEqual([
      "0: 21:45 +10m late | via Frankfurt (Main) Hauptbahnhof",
      "1: 21:45 +10m late | via Frankfurt (Main) Willy-Brandt-Platz · Frankfurt (Main) Hauptbahnhof",
    ]);
    expect(atSuedbahnhof.best?.k).toBe(0);
    // One alone: no plural.
    expect(fallbackRows(found("19:23 CET IC 2048"), 1).count).toBe("1 fallback");
  });
});
