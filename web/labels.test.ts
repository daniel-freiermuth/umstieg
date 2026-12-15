// Origin: feature — user decision of 5 Dec 2026: on long trips and phones
// every row's name squeezed onto the axis piled up unreadably (Göteborg
// Centralstation → Freiburg Littenweiler, 9 Jan 2027, on a 390 px phone);
// when crowded, only the most important stations get a name (this commit,
// PR #156). The stations below are those of the Worms Hbf → Heidelberg Hbf
// plot (testdata/web/plot-worms-heidelberg.json); connections and weights
// invented. Applies to every test in this file without an Origin of its own.
import { describe, expect, test } from "vitest";
import data from "../testdata/web/plot-worms-heidelberg.json?raw";
import { decodeData, load } from "./data";
import { parseJson } from "./decode";
import {
  LABEL_GAP,
  MIN_ROW_GAP,
  ROW_ROOM,
  type Weight,
  chooseLabels,
  labelGap,
  rowGap,
  rowRoom,
  rowStations,
  weigh,
  withRoom,
} from "./labels";
import type { Call, Connection, Step } from "./model";
import { bestConnections } from "./raptor";
import { item } from "./util";

const [WORMS, HEIDELBERG, FRANKENTHAL, LUDWIGSHAFEN, MANNHEIM, LU_MITTE] = [0, 1, 2, 3, 4, 5];
const M = 60e3;

/** A ride calling at `stations` a minute apart from `t`, passing those at `passes` (positions). */
function ride(t: number, stations: number[], passes: number[] = []): Step {
  const calls = stations.map((station, k): Call => ({ station, arr: k > 0 ? t + k * M : null, dep: t + k * M }));
  return { kind: "ride", trip: t, calls, passes, setdowns: [], starts: false };
}
function connection(...steps: Step[]): Connection {
  return { steps, departure: 0, arrival: 0, changes: 0, slack: null, odds: 1 };
}

describe("weigh", () => {
  // Changing at Mannheim; or riding to Ludwigshafen, walking to its Mitte
  // stop and taking the S-Bahn on through Mannheim, which passes Frankenthal.
  const viaMannheim = connection(
    ride(0, [WORMS, FRANKENTHAL, LUDWIGSHAFEN, MANNHEIM]),
    ride(10, [MANNHEIM, HEIDELBERG]),
  );
  const walking = connection(
    ride(1, [WORMS, FRANKENTHAL, LUDWIGSHAFEN], [1]),
    { kind: "walk", from: LUDWIGSHAFEN, to: LU_MITTE, start: 0, end: 0 },
    ride(20, [LU_MITTE, MANNHEIM, HEIDELBERG]),
  );

  // Origin: feature — station labels that don't fit (PR #156); mutant — CI's Stryker on
  // PR #156 found dropping the boarding equivalent, so this commit counts only where each
  // step ends and no longer pins the ends' counts; data invented.
  test("changes where a step ends and the next starts, both ends of a walk between trains", () => {
    const w = weigh([viaMannheim, walking], []);
    // Origin and destination are named anyway: how they count doesn't matter.
    expect([FRANKENTHAL, LUDWIGSHAFEN, MANNHEIM, LU_MITTE].map((s) => w.get(s)?.changes)).toEqual([0, 1, 1, 1]);
  });

  test("calls once per connection, not where a train only passes", () => {
    const w = weigh([viaMannheim, walking], []);
    expect([WORMS, HEIDELBERG, FRANKENTHAL, LUDWIGSHAFEN, MANNHEIM, LU_MITTE].map((s) => w.get(s)?.calls)).toEqual([
      2, 2, 1, 2, 2, 1,
    ]);
  });

  test("stretches touching a station, each once", () => {
    const w = weigh(
      [],
      [
        [WORMS, FRANKENTHAL],
        [FRANKENTHAL, LUDWIGSHAFEN],
        [LUDWIGSHAFEN, LU_MITTE, LUDWIGSHAFEN],
      ],
    );
    expect(w.get(LUDWIGSHAFEN)).toEqual({ changes: 0, calls: 0, stretches: 2 });
    expect(w.get(FRANKENTHAL)).toEqual({ changes: 0, calls: 0, stretches: 2 });
    expect(w.get(MANNHEIM)).toBeUndefined();
  });
});

describe("chooseLabels", () => {
  // Rows top to bottom: the origin first, the destination last.
  const rows = [WORMS, FRANKENTHAL, LUDWIGSHAFEN, LU_MITTE, MANNHEIM, HEIDELBERG];
  const ends = [WORMS, HEIDELBERG];
  const weight = (changes: number, calls: number, stretches: number): Weight => ({ changes, calls, stretches });
  const weights = new Map([
    [FRANKENTHAL, weight(0, 5, 9)],
    [LUDWIGSHAFEN, weight(2, 5, 1)],
    [LU_MITTE, weight(0, 5, 3)],
    [MANNHEIM, weight(7, 9, 9)],
  ]);
  const chosen = (
    height: number,
    { always = [], passed = [], within = rows }: { always?: number[]; passed?: number[]; within?: number[] } = {},
  ): number[] =>
    [...chooseLabels(within, height, { ends, always: new Set(always), passed: new Set(passed), weights })].sort(
      (a, b) => a - b,
    );

  test("with room for all, every row is named", () => {
    expect(chosen(5 * LABEL_GAP)).toEqual([...rows].sort((a, b) => a - b));
  });

  test("as many as fit LABEL_GAP apart from the first name's row to the last's", () => {
    expect(chosen(3 * LABEL_GAP)).toHaveLength(4);
    expect(chosen(3 * LABEL_GAP - 1)).toHaveLength(3);
  });

  test("origin and destination always, even when not even they fit", () => {
    expect(chosen(0)).toEqual([WORMS, HEIDELBERG]);
  });

  test("by changes first, then calls, then stretches", () => {
    expect(chosen(2 * LABEL_GAP)).toEqual([WORMS, HEIDELBERG, MANNHEIM]);
    expect(chosen(3 * LABEL_GAP)).toEqual([WORMS, HEIDELBERG, LUDWIGSHAFEN, MANNHEIM]);
    // Equal changes and calls: Frankenthal touches more stretches than Ludwigshafen Mitte.
    expect(chosen(4 * LABEL_GAP)).toEqual([WORMS, HEIDELBERG, FRANKENTHAL, LUDWIGSHAFEN, MANNHEIM]);
  });

  // Origin: mutant — kills `b.calls - a.calls → b.calls + a.calls` and the same for
  // stretches in chooseLabels (CI's Stryker on PR #156), this commit: the heavier
  // station is the lower row, so keeping the rows' order picks the wrong one; data invented.
  test("calls, then stretches, decide also when the heavier station is further down", () => {
    const pair = [WORMS, FRANKENTHAL, LU_MITTE, HEIDELBERG];
    const pick = (above: Weight, below: Weight): number[] => [
      ...chooseLabels(pair, 2 * LABEL_GAP, {
        ends,
        always: new Set(),
        passed: new Set(),
        weights: new Map([
          [FRANKENTHAL, above],
          [LU_MITTE, below],
        ]),
      }),
    ];
    expect(pick(weight(1, 2, 9), weight(1, 4, 0))).toContain(LU_MITTE);
    expect(pick(weight(1, 4, 2), weight(1, 4, 6))).toContain(LU_MITTE);
  });

  test("what is looked at is named, displacing the weighty", () => {
    expect(chosen(3 * LABEL_GAP, { always: [LU_MITTE] })).toEqual([WORMS, HEIDELBERG, MANNHEIM, LU_MITTE]);
    // More looked at than fit: all of it all the same.
    expect(chosen(LABEL_GAP, { always: [FRANKENTHAL, LU_MITTE] })).toEqual([WORMS, HEIDELBERG, FRANKENTHAL, LU_MITTE]);
  });

  // Origin: feature — Göteborg C → Freiburg Littenweiler on a 390 × 844 phone
  // (browser check of 5 Dec 2026): the selected 06:39 calls at 31 stations, 23
  // names fit; with all of them named the names shrank to 9 px (this commit,
  // PR #156); review — by weight, not top to bottom (review of PR #156, folded
  // into this commit); data invented.
  test("a selection's calls between its changes come next, before the weighty, as far as they fit, by weight", () => {
    // Changing at Ludwigshafen, calling at Frankenthal and Ludwigshafen Mitte on the way.
    expect(chosen(3 * LABEL_GAP, { always: [LUDWIGSHAFEN], passed: [FRANKENTHAL, LU_MITTE] })).toEqual([
      WORMS,
      HEIDELBERG,
      FRANKENTHAL,
      LUDWIGSHAFEN,
    ]);
    // By weight, not top to bottom (review of PR #156): the S6 through Frankenthal and Ludwigshafen, changing
    // at Mannheim; Ludwigshafen, the lower row, is where more change.
    expect(chosen(3 * LABEL_GAP, { always: [MANNHEIM], passed: [FRANKENTHAL, LUDWIGSHAFEN] })).toEqual([
      WORMS,
      HEIDELBERG,
      LUDWIGSHAFEN,
      MANNHEIM,
    ]);
  });

  test("equal weights: top to bottom", () => {
    const same = new Map(rows.map((s) => [s, weight(1, 1, 1)]));
    const named = chooseLabels(rows, 3 * LABEL_GAP, { ends, always: new Set(), passed: new Set(), weights: same });
    expect(rows.filter((s) => named.has(s))).toEqual([WORMS, FRANKENTHAL, LUDWIGSHAFEN, HEIDELBERG]);
  });

  test("stations not in view take no room, the ends and what is looked at neither", () => {
    // Zoomed in on Ludwigshafen to Mannheim: neither end, nor Frankenthal looked at, has a row.
    expect(chosen(LABEL_GAP, { always: [FRANKENTHAL], within: [LUDWIGSHAFEN, LU_MITTE, MANNHEIM] })).toEqual([
      LUDWIGSHAFEN,
      MANNHEIM,
    ]);
  });
});

describe("labelGap", () => {
  test("LABEL_GAP, closer only when more names must show than fit", () => {
    expect([labelGap(0, 10), labelGap(1, 0), labelGap(3, 48), labelGap(5, 24)]).toEqual([
      LABEL_GAP,
      LABEL_GAP,
      LABEL_GAP,
      6,
    ]);
  });
});

describe("rowStations: the stations given a row", () => {
  // Origin: recorded — Worms Hbf → Heidelberg Hbf, Sat 5 Dec 2026 09:00, Transitous + EFA + DB, searched
  // 5 Dec 2026 (testdata/web/plot-worms-heidelberg.json): its 58 best connections (restricted) board,
  // change and alight at 5 of the plot's 51 rows' stations; its fastest (38m) makes the gap 15m, so the
  // rides' stops between get 4 more. Feature: rows only for what is shown, the user's request of 15 Dec 2026.
  test("on the recorded plot: where the best connections board, change and alight, and stops between every 15 minutes", () => {
    const plot = load(decodeData(parseJson(data), "data"));
    const best = bestConnections(plot.pieces, plot.network, plot.limits, []);
    const fastest = Math.min(...best.map((c) => c.arrival - c.departure));
    expect([fastest / M, rowGap(fastest) / M]).toEqual([38, 15]);
    const ends = [plot.limits.origin, plot.limits.destination];
    const names = (s: Set<number>): string[] => [...s].map((i) => item(plot.names, i)).sort();
    const where = [
      "Bensheim, Bahnhof",
      "Heidelberg Hbf",
      "Ludwigshafen, Hauptbahnhof",
      "Mannheim, Hauptbahnhof",
      "Worms Hbf",
    ];
    expect(names(rowStations(best, ends, Infinity))).toEqual(where);
    expect(names(rowStations(best, ends, rowGap(fastest)))).toEqual(
      [
        ...where,
        "Bürstadt, Bahnhof",
        "Frankenthal, Hauptbahnhof",
        "Ladenburg, Bahnhof",
        "Weinheim, Hauptbahnhof",
      ].sort(),
    );
  });

  // Origin: data invented — the recorded plots don't separate the rules (the most stopped at
  // first, then the nearest the middle, never a stop passed only, again until close enough);
  // stations named after the Worms plot's. Feature as above.
  test("between two kept stations too far apart: the stop most rides stop at, then the nearest the middle, again until close enough", () => {
    const [BOBENHEIM, OGGERSHEIM] = [6, 7];
    // Worms 0' – Bobenheim 1' – Frankenthal 2' – Oggersheim 3' – Ludwigshafen 4' – Mannheim 5'.
    const line = ride(0, [WORMS, BOBENHEIM, FRANKENTHAL, OGGERSHEIM, LUDWIGSHAFEN, MANNHEIM]);
    // A second ride stops at Oggersheim: most stopped at, it comes first.
    const other = ride(100, [OGGERSHEIM, LUDWIGSHAFEN]);
    const both = [connection(line), connection(other)];
    expect([...rowStations(both, [], 4 * M)].sort()).toEqual([WORMS, LUDWIGSHAFEN, MANNHEIM, OGGERSHEIM].sort());
    // Closer: Worms to Oggersheim (3') too far, Frankenthal nearest its middle; then Worms – Frankenthal (2'), Bobenheim.
    expect([...rowStations(both, [], 1.5 * M)].sort()).toEqual(
      [WORMS, BOBENHEIM, FRANKENTHAL, OGGERSHEIM, LUDWIGSHAFEN, MANNHEIM].sort(),
    );
    // Frankenthal passed only (cancelled): Bobenheim instead, the only stop between.
    const passing = [connection(ride(0, [WORMS, BOBENHEIM, FRANKENTHAL, OGGERSHEIM, LUDWIGSHAFEN], [2]))];
    expect([...rowStations(passing, [MANNHEIM], 3 * M)].sort()).toEqual(
      [WORMS, BOBENHEIM, LUDWIGSHAFEN, MANNHEIM].sort(),
    );
    // A walk's both ends.
    const walk: Step = { kind: "walk", from: LUDWIGSHAFEN, to: LU_MITTE, start: 0, end: M };
    expect([...rowStations([connection(walk)], [], Infinity)].sort()).toEqual([LUDWIGSHAFEN, LU_MITTE].sort());
  });

  // Origin: feature as above; data invented.
  test("the gap: a quarter of the fastest connection, at least MIN_ROW_GAP", () => {
    expect([rowGap(38 * M), rowGap(72 * M), rowGap(150 * M)]).toEqual([MIN_ROW_GAP, 18 * M, 37.5 * M]);
  });
});

// Origin: feature — zoomed in, other stations get rows as room allows (the user's choice of 15 Dec 2026); data invented.
describe("withRoom: others' rows zoomed in", () => {
  test("none at the full span, ROW_ROOM·z/(z−1) px each zoomed in z times, towards ROW_ROOM", () => {
    expect([rowRoom(1), rowRoom(0.5), rowRoom(2), rowRoom(4)]).toEqual([
      Infinity,
      Infinity,
      2 * ROW_ROOM,
      (4 / 3) * ROW_ROOM,
    ]);
  });
  test("the shown ones, then the weightiest others up to the budget, equal ones top to bottom", () => {
    const w = (changes: number, calls = 0, stretches = 0): Weight => ({ changes, calls, stretches });
    const weights = new Map([
      [FRANKENTHAL, w(0, 3)],
      [LUDWIGSHAFEN, w(2)],
      [LU_MITTE, w(0, 3)],
    ]);
    const inView = [WORMS, FRANKENTHAL, LUDWIGSHAFEN, LU_MITTE, MANNHEIM, HEIDELBERG];
    const shown = new Set([WORMS, HEIDELBERG]);
    expect(withRoom(inView, shown, 1, weights)).toEqual(new Set([WORMS, HEIDELBERG]));
    expect(withRoom(inView, shown, 3, weights)).toEqual(new Set([WORMS, HEIDELBERG, LUDWIGSHAFEN]));
    expect(withRoom(inView, shown, 4, weights)).toEqual(new Set([WORMS, HEIDELBERG, LUDWIGSHAFEN, FRANKENTHAL]));
    // Out of view, a shown one takes no room.
    expect(withRoom([FRANKENTHAL, LU_MITTE], shown, 1, weights)).toEqual(new Set([FRANKENTHAL]));
  });
});
