import { describe, expect, test } from "vitest";
import type { Connection } from "./model";
import {
  buffer,
  duration,
  header,
  type Order,
  inListOrder,
  piecesOf,
  route,
  signature,
  signatureOfPieces,
  trainName,
} from "./connections";
import { item } from "./util";

const M = 60e3;
const clock = (ms: number): string =>
  `${String(Math.floor(ms / M / 60)).padStart(2, "0")}:${String((ms / M) % 60).padStart(2, "0")}`;
const names = ["Origin", "Bus stop", "Mannheim, Hauptbahnhof", "Mannheim Bahnsteig 9", "Hamburg Hbf", "Hamburg Hbf"];
const trips = ["ICE 374 → Berlin", "ICE 593 → München Hbf"];

// Walk 5 min to the bus stop, ICE 374 at 09:00 via a stop to Mannheim (11:00),
// walk 2 min to platform 9, ICE 593 at 11:10 to Hamburg (14:00), walk on 3 min.
const trip: Connection = {
  steps: [
    { kind: "walk", from: 0, to: 1, start: 535 * M, end: 540 * M },
    {
      kind: "ride",
      trip: 0,
      passes: [],
      setdowns: [],
      starts: false,
      calls: [
        { station: 1, arr: null, dep: 540 * M },
        { station: 4, arr: 600 * M, dep: 602 * M },
        { station: 2, arr: 660 * M, dep: null },
      ],
    },
    { kind: "walk", from: 2, to: 3, start: 660 * M, end: 662 * M },
    {
      kind: "ride",
      trip: 1,
      passes: [],
      setdowns: [],
      starts: false,
      calls: [
        { station: 3, arr: null, dep: 670 * M },
        { station: 4, arr: 840 * M, dep: null },
      ],
    },
    { kind: "walk", from: 4, to: 5, start: 840 * M, end: 843 * M },
  ],
  departure: 535 * M,
  arrival: 843 * M,
  changes: 1,
  slack: 8 * M,
  odds: 0.5,
};

const firstRide = trip.steps[1] ?? trip.steps[0] ?? { kind: "walk", from: 0, to: 0, start: 0, end: 0 };

describe("words", () => {
  // Origin: feature — connection words and pieces, b83b6dc (no PR); data invented
  test("durations and buffers as the server writes them", () => {
    expect([duration(5 * M), duration(59 * M), duration(60 * M), duration(308 * M)]).toEqual([
      "5m",
      "59m",
      "1h00",
      "5h08",
    ]);
    expect([
      buffer(8 * M, 5 * M),
      buffer(4 * M, 5 * M),
      buffer(5 * M, 5 * M),
      buffer(0, 5 * M),
      buffer(-2 * M, 5 * M),
    ]).toEqual(["8m", "4m⚠", "5m", "0m⚠", "missed 2m✗"]);
    expect([trainName("ICE 593 → München Hbf"), trainName("RE 1")]).toEqual(["ICE 593", "RE 1"]);
  });

  // Origin: feature — connection words and pieces, b83b6dc (no PR); data invented
  test("header: leaving, arriving, duration, changes, worst buffer, the chance that every change works", () => {
    expect(header(trip, 5 * M, clock)).toBe("08:55 → 14:03  5h08  1×  min 8m  ≈ 50 %");
    expect(header({ ...trip, changes: 0, slack: null }, 5 * M, clock)).toBe("08:55 → 14:03  5h08  0×  direct");
  });

  // Origin: feature — connection words and pieces, b83b6dc (no PR); data invented
  test("route: walks at the ends listed, a walk between trains part of the change", () => {
    expect(route(trip, names, trips, 5 * M, clock)).toBe(
      "walk 5m to Bus stop 09:00 ICE 374 → 11:00 Mannheim, Hauptbahnhof ‖8m walk 2m‖ 11:10 Mannheim Bahnsteig 9 ICE 593 → 14:00 Hamburg Hbf walk 3m to Hamburg Hbf",
    );
    // Boarding where the last train arrived: the station isn't named again.
    const direct: Connection = {
      ...trip,
      steps: [
        firstRide,
        {
          kind: "ride",
          trip: 1,
          passes: [],
          setdowns: [],
          starts: false,
          calls: [
            { station: 2, arr: null, dep: 663 * M },
            { station: 4, arr: 840 * M, dep: null },
          ],
        },
      ],
    };
    expect(route(direct, names, trips, 5 * M, clock)).toBe(
      "09:00 ICE 374 → 11:00 Mannheim, Hauptbahnhof ‖3m⚠‖ 11:03 ICE 593 → 14:00 Hamburg Hbf",
    );
  });

  test("route of a fallback: up to the step where it is back on plan, a train or a walk", () => {
    // Origin: bug — a plan's final walk counted as back on plan at any time, and its line went
    // unmarked, hunter review round 851 on PR #146, 2910f79; data invented. Back from a walk: the walks
    // since the last train listed, that walk marked.
    const write = (c: Connection, rejoin: number): string => route(c, names, trips, 5 * M, clock, rejoin);
    expect(write(trip, 3)).toBe(
      "walk 5m to Bus stop 09:00 ICE 374 → 11:00 Mannheim, Hauptbahnhof ‖8m walk 2m‖ 11:10 Mannheim Bahnsteig 9 ICE 593 (back on plan)",
    );
    expect(write(trip, 0)).toBe("walk 5m to Bus stop (back on plan)");
    expect(write(trip, 2)).toBe(
      "walk 5m to Bus stop 09:00 ICE 374 → 11:00 Mannheim, Hauptbahnhof walk 2m to Mannheim Bahnsteig 9 (back on plan)",
    );
    const on: Connection = {
      ...trip,
      steps: [...trip.steps, { kind: "walk", from: 5, to: 0, start: 843 * M, end: 845 * M }],
    };
    expect(write(on, 5)).toBe(
      "walk 5m to Bus stop 09:00 ICE 374 → 11:00 Mannheim, Hauptbahnhof ‖8m walk 2m‖ 11:10 Mannheim Bahnsteig 9 ICE 593 → 14:00 Hamburg Hbf walk 3m to Hamburg Hbf walk 2m to Origin (back on plan)",
    );
  });

  // Origin: bug — a change's buffer counted from the stop's own time, not the latest reached, 091fc77 (PR #142); data invented
  test("a change's buffer counts from the latest time reached, as the header's: a loop doesn't make a miss look less missed", () => {
    // ICE 374 reaches Mannheim at 12:00; out and back (11:59 → 12:00 Hamburg, 11:58 → 11:59
    // Mannheim) and ICE 593 at 11:56, missed by 4 after 12:00, not by 3 after 11:59.
    const ride = (trip: number, from: number, dep: number, to: number, arr: number): Connection["steps"][number] => ({
      kind: "ride",
      trip,
      passes: [],
      setdowns: [],
      starts: false,
      calls: [
        { station: from, arr: null, dep: dep * M },
        { station: to, arr: arr * M, dep: null },
      ],
    });
    const loop: Connection = {
      steps: [ride(0, 1, 600, 2, 720), ride(1, 2, 719, 4, 720), ride(0, 4, 718, 2, 719), ride(1, 2, 716, 4, 840)],
      departure: 600 * M,
      arrival: 840 * M,
      changes: 3,
      slack: -4 * M,
      odds: 0.1,
    };
    expect(header(loop, 5 * M, clock)).toContain("min missed 4m✗");
    expect(route(loop, names, trips, 5 * M, clock)).toBe(
      "10:00 ICE 374 → 12:00 Mannheim, Hauptbahnhof ‖missed 1m✗‖ 11:59 ICE 593 → 12:00 Hamburg Hbf ‖missed 2m✗‖ 11:58 ICE 374 → 11:59 Mannheim, Hauptbahnhof ‖missed 4m✗‖ 11:56 ICE 593 → 14:00 Hamburg Hbf",
    );
    const waits = piecesOf(loop, names, trips, 5 * M, clock).filter((p) => p.kind === "wait");
    expect(waits.map((p) => [p.info, p.warn])).toEqual([
      ["missed 1m✗ at Mannheim, Hauptbahnhof", true],
      ["missed 2m✗ at Hamburg Hbf", true],
      ["missed 4m✗ at Mannheim, Hauptbahnhof", true],
    ]);
  });

  test("a change's buffer counts from the end of an earlier walk too, as McRAPTOR's slack and the drawn waits", () => {
    // Origin: bug — route() forgot a walk end at the next change, 091fc77 (review finding 4776743879 on PR #142); data invented
    // 10:00 → 10:30 Bus stop, walk 10m to Mannheim (10:40), 10:38 → 10:39 Hamburg, 10:35 →
    // 10:50: the last change is missed by 5 after 10:40, not by 4 after 10:39.
    const ride = (trip: number, from: number, dep: number, to: number, arr: number): Connection["steps"][number] => ({
      kind: "ride",
      trip,
      passes: [],
      setdowns: [],
      starts: false,
      calls: [
        { station: from, arr: null, dep: dep * M },
        { station: to, arr: arr * M, dep: null },
      ],
    });
    const walked: Connection = {
      steps: [
        ride(0, 0, 600, 1, 630),
        { kind: "walk", from: 1, to: 2, start: 630 * M, end: 640 * M },
        ride(1, 2, 638, 4, 639),
        ride(0, 4, 635, 3, 650),
      ],
      departure: 600 * M,
      arrival: 650 * M,
      changes: 2,
      slack: -5 * M,
      odds: 0.1,
    };
    expect(header(walked, 3 * M, clock)).toContain("min missed 5m✗");
    expect(route(walked, names, trips, 3 * M, clock)).toBe(
      "10:00 ICE 374 → 10:30 Bus stop ‖missed 2m✗ walk 10m‖ 10:38 Mannheim, Hauptbahnhof ICE 593 → 10:39 Hamburg Hbf ‖missed 5m✗‖ 10:35 ICE 374 → 10:50 Mannheim Bahnsteig 9",
    );
    const waits = piecesOf(walked, names, trips, 3 * M, clock).filter((p) => p.kind === "wait");
    expect(waits.map((p) => [p.info, p.warn])).toEqual([
      ["missed 2m✗ at Mannheim, Hauptbahnhof", true],
      ["missed 5m✗ at Hamburg Hbf", true],
    ]);
  });
});

describe("pieces", () => {
  // Origin: feature — connection words and pieces, b83b6dc (no PR); data invented
  test("rides from boarding to alighting, the wait after a walk, the walks", () => {
    const pieces = piecesOf(trip, names, trips, 5 * M, clock);
    expect(pieces.map((p) => [p.kind, p.info, p.warn, p.trip, p.raw.map(([t, s]) => [t / M, s])])).toEqual([
      [
        "walk",
        "walk 5m to Bus stop",
        false,
        null,
        [
          [535, 0],
          [540, 1],
        ],
      ],
      [
        "ride",
        "ICE 374 → Berlin · 09:00 Bus stop → 11:00 Mannheim, Hauptbahnhof",
        false,
        0,
        [
          [540, 1],
          [600, 4],
          [602, 4],
          [660, 2],
        ],
      ],
      [
        "walk",
        "walk 2m to Mannheim Bahnsteig 9",
        false,
        null,
        [
          [660, 2],
          [662, 3],
        ],
      ],
      [
        "wait",
        "8m at Mannheim Bahnsteig 9",
        false,
        null,
        [
          [662, 3],
          [670, 3],
        ],
      ],
      [
        "ride",
        "ICE 593 → München Hbf · 11:10 Mannheim Bahnsteig 9 → 14:00 Hamburg Hbf",
        false,
        1,
        [
          [670, 3],
          [840, 4],
        ],
      ],
      [
        "walk",
        "walk 3m to Hamburg Hbf",
        false,
        null,
        [
          [840, 4],
          [843, 5],
        ],
      ],
    ]);
  });

  // Origin: feature — connection words and pieces, b83b6dc (no PR); data invented
  test("a ride boarded and left where the train stands draws only the stretch ridden", () => {
    // ICE 374 boarded at its stop 4 (arrives 600, leaves 602) and left at 2,
    // where it stands until 665; a change of exactly the minimum is no warning.
    const middle: Connection = {
      ...trip,
      steps: [
        {
          kind: "ride",
          trip: 0,
          passes: [],
          setdowns: [],
          starts: false,
          calls: [
            { station: 4, arr: 600 * M, dep: 602 * M },
            { station: 2, arr: 660 * M, dep: 665 * M },
          ],
        },
        {
          kind: "ride",
          trip: 1,
          passes: [],
          setdowns: [],
          starts: false,
          calls: [
            { station: 2, arr: null, dep: 665 * M },
            { station: 5, arr: 700 * M, dep: null },
          ],
        },
      ],
    };
    const [ride, wait] = piecesOf(middle, names, trips, 5 * M, clock);
    expect(ride?.raw.map(([t, s]) => [t / M, s])).toEqual([
      [602, 4],
      [660, 2],
    ]);
    expect([wait?.info, wait?.warn]).toEqual(["5m at Mannheim, Hauptbahnhof", false]);
  });

  // Origin: feature — connection words and pieces, b83b6dc (no PR); data invented
  test("a missed change waits from the departure to the arrival, flagged", () => {
    const missed: Connection = {
      ...trip,
      steps: [
        firstRide,
        {
          kind: "ride",
          trip: 1,
          passes: [],
          setdowns: [],
          starts: false,
          calls: [
            { station: 2, arr: null, dep: 657 * M },
            { station: 4, arr: 840 * M, dep: null },
          ],
        },
      ],
    };
    const wait = piecesOf(missed, names, trips, 5 * M, clock)[1];
    expect([wait?.info, wait?.warn, wait?.raw.map(([t]) => t / M)]).toEqual([
      "missed 3m✗ at Mannheim, Hauptbahnhof",
      true,
      [657, 660],
    ]);
  });

  // Origin: feature — connection words and pieces, b83b6dc (no PR); data invented
  test("a connection and its drawing have the same key, and no other has", () => {
    const drawn = piecesOf(trip, names, trips, 5 * M, clock);
    expect(signatureOfPieces(drawn)).toBe(signature(trip.steps));
    const later = { ...trip, steps: trip.steps.slice(1) };
    expect(signature(later.steps)).not.toBe(signature(trip.steps));
  });
});

// Origin: bug — connections found through picks came after a listed one leaving in the same minute, 3cc2954 (review finding 4777207390 on PR #137); data invented
test("the list orders feasible connections first, then those missing a change, each by departure, then arrival", () => {
  // [missed, departure, arrival] by index; 1 and 2 leave with 0 at 09:00.
  const keys = [
    { missed: false, departure: 9 * 60 * M, arrival: 10.5 * 60 * M }, // listed X, 09:00 → 10:30
    { missed: true, departure: 8 * 60 * M, arrival: 9 * 60 * M },
    { missed: false, departure: 9 * 60 * M, arrival: 10 * 60 * M }, // found through a pick, 09:00 → 10:00
    { missed: false, departure: 8.5 * 60 * M, arrival: 11 * 60 * M },
  ].map((k) => ({ ...k, changes: 1, slack: 10 * M }));
  const none = { missed: true, departure: Infinity, arrival: Infinity, changes: 0, slack: null };
  expect(inListOrder([0, 1, 2, 3], (i) => keys[i] ?? none, "departure")).toEqual([3, 2, 0, 1]);
});

// Origin: mutant — kills `i - j → i + j` in inListOrder (Stryker on PR #137), 3cc2954; data invented
test("connections alike in all of that keep the server's order, their index, whatever order they come in", () => {
  const alike = { missed: false, departure: 9 * 60 * M, arrival: 10 * 60 * M, changes: 1, slack: 10 * M };
  expect(inListOrder([5, 2, 7], () => alike, "departure")).toEqual([2, 5, 7]);
});

// Origin: recorded — Mannheim Hbf → Würzburg Hbf, Sun 6 Dec 2026 17:00, Transitous + EFA + DB,
// searched 5 Dec 2026 (testdata/web/plot-mannheim-wuerzburg.json): six of its best connections
// (restricted), by index as listed here. Feature: the list's order chosen (the user's request of
// 15 Dec 2026).
describe("the list in each order: feasible ones first, then those missing a change; ties by departure, then arrival", () => {
  const t = (h: number, m: number): number => (h * 60 + m) * M;
  const keys = [
    { missed: false, departure: t(17, 3), arrival: t(19, 37), changes: 1, slack: 17 * M },
    { missed: true, departure: t(17, 7), arrival: t(19, 37), changes: 2, slack: -1 * M },
    { missed: false, departure: t(17, 29), arrival: t(20, 25), changes: 1, slack: 26 * M },
    { missed: false, departure: t(18, 0), arrival: t(21, 45), changes: 1, slack: 91 * M },
    { missed: false, departure: t(18, 3), arrival: t(20, 37), changes: 2, slack: 6 * M },
    { missed: false, departure: t(19, 29), arrival: t(21, 45), changes: 1, slack: 6 * M },
    // Invented: as much buffer as the 18:00 within more than enough (1h30), to show the cap.
    { missed: false, departure: t(17, 29), arrival: t(21, 35), changes: 1, slack: 108 * M },
  ];
  const order = (o: Order): number[] => inListOrder([0, 1, 2, 3, 4, 5, 6], (i) => item(keys, i), o);
  test.each<[Order, number[]]>([
    ["departure", [0, 2, 6, 3, 4, 5, 1]],
    // 20:25 before 20:37; 21:35 before 21:45; the 21:45s by departure.
    ["arrival", [0, 2, 4, 6, 3, 5, 1]],
    // 2h16, 2h34, 2h34 (the 17:03 leaving first), 2h56, 3h45, 4h06.
    ["duration", [5, 0, 4, 2, 3, 6, 1]],
    ["changes", [0, 2, 6, 3, 5, 4, 1]],
    // 1h48 and 1h31 both enough, the 17:29 leaving first; then 26m, 17m, 6m (18:03 leaving first).
    ["buffer", [6, 3, 2, 0, 4, 5, 1]],
  ])("by %s", (o, want) => {
    expect(order(o)).toEqual(want);
  });
});
