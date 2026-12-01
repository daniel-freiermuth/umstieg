import { describe, expect, test } from "bun:test";
import {
  type Call,
  type Connection,
  type Limits,
  type Need,
  type Presence,
  type Step,
  type Stretch,
  type Unless,
  ENOUGH_BUFFER,
  bestThrough,
  callsOf,
  detourUnless,
  meets,
} from "./best";
import { bestConnections } from "./raptor";
import { item } from "./util";

// Times are minutes, in the data ms.
const M = 60e3;
/**
 * A train: [station, minute] boards or alights, [station, arrival, departure] stops between;
 * `cancelled`: positions in `calls` of stops it passes without stopping; `from`: the
 * position of its first call in the train's calls; `setdowns`: positions in `calls` of
 * stops it has no departure at, given as [station, arrival, arrival] (drawn so).
 */
function ride(
  trip: number,
  calls: ([number, number] | [number, number, number])[],
  cancelled: number[] = [],
  from = 0,
  setdowns: number[] = [],
): Stretch {
  const raw = calls.flatMap(([s, ...ts]) => ts.map((t): [number, number] => [t * M, s]));
  // As the data names them: by the index of their first point.
  const first = (k: number): number => calls.slice(0, k).reduce((n, c) => n + c.length - 1, 0);
  return {
    kind: "ride",
    trip,
    raw,
    skips: cancelled.map(first),
    setdowns: setdowns.map(first),
    span: [from, from + calls.length - 1],
  };
}
/** A walk as the network has it: walked at some time (`at`), `minutes` long. */
const walk = (a: number, b: number, minutes: number, at = 0): Stretch => ({
  kind: "walk",
  trip: null,
  raw: [
    [at * M, a],
    [(at + minutes) * M, b],
  ],
  skips: [],
  setdowns: [],
  span: null,
});
const limits = (over: Partial<Limits> = {}): Limits => ({
  origin: 0,
  destination: 9,
  from: 0,
  until: 60 * M,
  maxDuration: 600 * M,
  maxChanges: 5,
  missedBy: 5 * M,
  minTransfer: 3 * M,
  keepDetours: false,
  lowerBound: null,
  ...over,
});
/** A connection as "trip:from>to@dep … walk a>b", for comparing. */
function show(c: Connection): string {
  return c.steps
    .map((s) => {
      if (s.kind === "walk") return `walk ${String(s.from)}>${String(s.to)}@${String(s.start / M)}`;
      const a = s.calls[0],
        b = s.calls[s.calls.length - 1];
      return `${String(s.trip)}:${String(a?.station)}>${String(b?.station)}@${String((a?.dep ?? 0) / M)}`;
    })
    .join(" ");
}
const search = (pieces: Stretch[], needs: Need[] = [], over: Partial<Limits> = {}): string[] =>
  bestThrough(
    pieces,
    pieces.map((_, i) => i),
    10,
    limits(over),
    needs,
  ).found.map(show);

describe("callsOf", () => {
  test("a run's points become stops: departure only first, arrival only last", () => {
    expect(
      callsOf([
        [0, 1],
        [10, 2],
        [12, 2],
        [20, 3],
      ]),
    ).toEqual([
      { station: 1, arr: null, dep: 0 },
      { station: 2, arr: 10, dep: 12 },
      { station: 3, arr: 20, dep: null },
    ]);
    expect(callsOf([])).toEqual([]);
  });
});

describe("the best connections", () => {
  // From 0 to 9: train 1 leaves at 10 via 1 (change, 10 min) to train 2; train 3
  // leaves at 20 via 2 (change, 14 min) to the same train 2.
  const net = [
    ride(1, [
      [0, 10],
      [1, 30],
    ]),
    ride(2, [
      [1, 40, 40],
      [2, 50, 50],
      [9, 70],
    ]),
    ride(3, [
      [0, 20],
      [2, 36],
    ]),
  ];

  test("without picks: none beaten", () => {
    // Train 3 leaves later and changes with more buffer: train 1 is beaten.
    expect(search(net)).toEqual(["3:0>2@20 2:2>9@50"]);
  });

  test("through a pick, the best of those passing it, beaten elsewhere or not", () => {
    const onTrain1: Need = { kind: "ride", trip: 1, from: 0, at: 10 * M, to: 1, until: 30 * M };
    expect(search(net, [onTrain1])).toEqual(["1:0>1@10 2:1>9@40"]);
    // At station 1 at 35 (waiting for train 2) or anywhere at 1: the same.
    expect(search(net, [{ kind: "stay", station: 1, at: 35 * M }])).toEqual(["1:0>1@10 2:1>9@40"]);
    expect(search(net, [{ kind: "station", station: 1 }])).toEqual(["1:0>1@10 2:1>9@40"]);
    // In train 2 standing at 2 (at 50), both pass; train 3's still beats.
    expect(search(net, [{ kind: "stay", station: 2, at: 50 * M }])).toEqual(["3:0>2@20 2:2>9@50"]);
    // Picks no connection passes together.
    const onTrain3: Need = { kind: "ride", trip: 3, from: 0, at: 20 * M, to: 2, until: 36 * M };
    expect(search(net, [onTrain1, onTrain3])).toEqual([]);
  });

  test("the window, the travel time and the changes limit", () => {
    expect(search(net, [], { from: 15 * M })).toEqual(["3:0>2@20 2:2>9@50"]);
    expect(search(net, [], { until: 15 * M })).toEqual(["1:0>1@10 2:1>9@40"]);
    expect(search(net, [], { maxDuration: 49 * M })).toEqual([]);
    expect(search(net, [], { maxDuration: 50 * M })).toEqual(["3:0>2@20 2:2>9@50"]);
    expect(search(net, [], { maxChanges: 0 })).toEqual([]);
  });

  test("forward only: a train is left only where the least remaining time is less than where it was boarded", () => {
    const onTrain1: Need = { kind: "ride", trip: 1, from: 0, at: 10 * M, to: 1, until: 30 * M };
    // Station 1 is further from 9 than 0 is: train 1 leads away.
    const lowerBound = [36, 40, 20, 0, 0, 0, 0, 0, 0, 0];
    expect(search(net, [onTrain1], { lowerBound })).toEqual([]);
    expect(search(net, [], { lowerBound })).toEqual(["3:0>2@20 2:2>9@50"]);
    // Equal is no progress either.
    expect(search(net, [onTrain1], { lowerBound: [36, 36, 20, 0, 0, 0, 0, 0, 0, 0] })).toEqual([]);
    // A station missing from the server's bounds is never left at...
    expect(search(net, [], { lowerBound: [36, 30, 20] })).toEqual([]);
    // ...nor a train boarded there: the server's search never boarded there.
    const away = [
      ride(41, [
        [9, 10],
        [0, 30],
      ]),
    ];
    expect(search(away, [], { origin: 9, destination: 0 })).toEqual(["41:9>0@10"]);
    expect(search(away, [], { origin: 9, destination: 0, lowerBound: [0] })).toEqual([]);
  });

  test("latest departure first, then earliest arrival; changes counted", () => {
    // Train 21 at 5 direct to 9 by 60; train 22 at 5 by 50 but with a change at 1.
    const pieces = [
      ride(21, [
        [0, 5],
        [9, 60],
      ]),
      ride(22, [
        [0, 5],
        [1, 20],
      ]),
      ride(23, [
        [1, 25],
        [9, 50],
      ]),
      ride(24, [
        [0, 30],
        [9, 90],
      ]),
    ];
    const found = bestThrough(pieces, [0, 1, 2, 3], 10, limits(), []).found;
    expect(found.map((c) => [show(c), c.changes])).toEqual([
      ["24:0>9@30", 0],
      ["22:0>1@5 23:1>9@25", 1],
      ["21:0>9@5", 0],
    ]);
  });

  test("no riding on where merged data has a train arrive before it left", () => {
    const back = [
      ride(25, [
        [0, 30],
        [1, 20],
        [9, 40],
      ]),
    ];
    expect(search(back)).toEqual([]);
    // Arriving the minute it left (squeezed live times) is fine.
    const squeezed = [
      ride(26, [
        [0, 30],
        [9, 30],
      ]),
    ];
    expect(search(squeezed)).toEqual(["26:0>9@30"]);
  });

  test("trains are neither left nor boarded where they only pass (a cancelled stop)", () => {
    // ICE 1 stops at 3, then passes 5 without stopping (call 2, but point 3
    // of its run); S 2 reaches 5 a minute before RE 3 leaves.
    const alight = [
      ride(
        1,
        [
          [0, 0],
          [3, 10, 11],
          [5, 30, 32],
          [9, 80],
        ],
        [2],
      ),
      ride(2, [
        [0, 0],
        [5, 39],
      ]),
      ride(3, [
        [5, 40],
        [9, 80],
      ]),
    ];
    expect(search(alight, [{ kind: "ride", trip: 3, from: 5, at: 40 * M, to: 9, until: 80 * M }])).toEqual([
      "2:0>5@0 3:5>9@40",
    ]);
    // From 1, ICE 1 isn't caught at 5 either.
    const board = [
      ride(
        1,
        [
          [1, 0],
          [5, 30, 32],
          [9, 80],
        ],
        [1],
      ),
      ride(2, [
        [0, 0],
        [5, 20],
      ]),
      ride(3, [
        [5, 40],
        [9, 90],
      ]),
    ];
    expect(search(board, [{ kind: "ride", trip: 2, from: 0, at: 0, to: 5, until: 20 * M }])).toEqual([
      "2:0>5@0 3:5>9@40",
    ]);
  });

  test("only the cancelled one of two stops at a station is passed", () => {
    // Loop train 1 calls at 2 twice, stopping only the first time.
    const loop = (first: number[]): Stretch =>
      ride(
        1,
        [
          [2, 10],
          [3, 20, 21],
          [4, 30, 31],
          [2, 40, 41],
          [9, 50],
        ],
        first,
      );
    const boarded = [
      loop([3]),
      ride(2, [
        [0, 0],
        [2, 5],
      ]),
      ride(3, [
        [4, 35],
        [9, 60],
      ]),
    ];
    expect(search(boarded, [{ kind: "ride", trip: 1, from: 2, at: 10 * M, to: 3, until: 20 * M }])).toEqual([
      "2:0>2@0 1:2>4@10 3:4>9@35",
    ]);
    // Cancelled the first time: left at 2 the second time.
    const left = [
      ride(
        1,
        [
          [3, 10],
          [2, 15, 16],
          [4, 20, 21],
          [2, 30, 31],
          [9, 50],
        ],
        [1],
      ),
      ride(5, [
        [0, 0],
        [4, 18],
      ]),
      ride(6, [
        [2, 35],
        [9, 45],
      ]),
    ];
    expect(search(left, [{ kind: "ride", trip: 6, from: 2, at: 35 * M, to: 9, until: 45 * M }])).toEqual([
      "5:0>4@0 1:4>2@21 6:2>9@35",
    ]);
  });

  test("trains are left but not boarded where they have no departure (a set-down stop)", () => {
    // ICE 1 only sets down at 5; S 2 reaches 5 before it.
    const net = [
      ride(
        1,
        [
          [0, 0],
          [5, 10, 10],
          [9, 30],
        ],
        [],
        0,
        [1],
      ),
      ride(2, [
        [0, 1],
        [5, 4],
      ]),
    ];
    expect(search(net)).toEqual(["1:0>9@0"]);
    // RE 3 leaves 5 after it: ICE 1 is left there (riding on to 9 passes 5 as well).
    const re = ride(3, [
      [5, 20],
      [9, 25],
    ]);
    expect(search([...net, re], [{ kind: "ride", trip: 1, from: 0, at: 0, to: 5, until: 10 * M }])).toEqual([
      "1:0>5@0 3:5>9@20",
      "1:0>9@0",
    ]);
  });

  test("a train is not caught earlier where it has no departure: no detour", () => {
    // ICE 1 only sets down at 6; boarding it at 2 after reaching 6 first is no detour.
    const net = [
      ride(5, [
        [0, 0],
        [7, 3],
      ]),
      ride(
        1,
        [
          [7, 8],
          [6, 12, 12],
          [2, 30, 30],
          [9, 40],
        ],
        [],
        0,
        [1],
      ),
      ride(4, [
        [0, 1],
        [6, 5],
      ]),
      ride(2, [
        [6, 8],
        [2, 15],
      ]),
    ];
    expect(search(net)).toEqual(["4:0>6@1 2:6>2@8 1:2>9@30", "5:0>7@0 1:7>9@8"]);
  });

  test("a train is not caught earlier where it is cancelled: no detour", () => {
    // ICE 1 passes 6 without stopping; boarding it at 2 after reaching 6 first is no detour.
    const net = [
      ride(5, [
        [0, 0],
        [7, 3],
      ]),
      ride(
        1,
        [
          [7, 8],
          [6, 12, 12],
          [2, 30, 30],
          [9, 40],
        ],
        [1],
      ),
      ride(4, [
        [0, 1],
        [6, 5],
      ]),
      ride(2, [
        [6, 8],
        [2, 15],
      ]),
    ];
    expect(search(net)).toEqual(["4:0>6@1 2:6>2@8 1:2>9@30", "5:0>7@0 1:7>9@8"]);
  });

  test("a detour counts only an alternative the onward rides allow", () => {
    // 1 from 0 to 1; 2 from 1 to 2; 3 from 1 via 3 (cancelled) and 2 to 4; 4 from 4 via 3 or 5 to 9.
    // Boarding 3 at 1 instead of 2 passes 3, so going on via 3 rules that alternative out.
    const net = (via: number): Stretch[] => [
      ride(1, [
        [0, 0],
        [1, 10],
      ]),
      ride(2, [
        [1, 12],
        [2, 18],
      ]),
      ride(
        3,
        [
          [1, 20],
          [3, 25, 25],
          [2, 30, 30],
          [4, 40],
        ],
        [1],
      ),
      ride(4, [
        [4, 45],
        [via, 50, 50],
        [9, 60],
      ]),
    ];
    expect(search(net(3), [], { until: 0 })).toEqual(["1:0>1@0 2:1>2@12 3:2>4@30 4:4>9@45"]);
    expect(search(net(5), [], { until: 0 })).toEqual(["1:0>1@0 3:1>4@20 4:4>9@45"]);
  });

  test("after a walk from the origin, boarding there instead counts only if listed: within the travel time", () => {
    // Bus 1 from 0 via 1 (30 to 35) to 9 at 60; a 10-minute walk from 0 to 1, leaving 0 at 25.
    const net = (leaves: number): Stretch[] => [
      ride(1, [
        [0, leaves],
        [1, 30, 35],
        [9, 60],
      ]),
      walk(0, 1, 10),
    ];
    const window = { until: 30 * M };
    expect(search(net(0), [], { ...window, maxDuration: 35 * M })).toEqual(["walk 0>1@25 1:1>9@35"]);
    expect(search(net(0), [], { ...window, maxDuration: 59 * M })).toEqual(["walk 0>1@25 1:1>9@35"]);
    expect(search(net(0), [], { ...window, maxDuration: 60 * M })).toEqual(["1:0>9@0"]);
    expect(search(net(25), [], { ...window, maxDuration: 35 * M })).toEqual(["1:0>9@25"]);
  });

  test("boarding there instead counts only if listed: reaching every stop in time, not just the destination", () => {
    // A walk from 0 to 1 (10 min) for bus 1 at 20, or bus 1 from 0 at 0; on to 2 at 60, where
    // bus 2 leaves at 57 (a change missed by 3 min) for 9 at 59. Boarded at 0, bus 1 reaches 2
    // after 59 minutes have passed: not listed, so walking to 1 for it is no detour.
    const net = [
      ride(1, [
        [0, 0],
        [1, 20, 20],
        [2, 60],
      ]),
      ride(2, [
        [2, 57],
        [9, 59],
      ]),
      walk(0, 1, 10),
    ];
    const window = { until: 30 * M };
    expect(search(net, [], { ...window, maxDuration: 59 * M })).toEqual(["walk 0>1@10 1:1>2@20 2:2>9@57"]);
    expect(search(net, [], { ...window, maxDuration: 60 * M })).toEqual(["1:0>2@0 2:2>9@57"]);
  });

  test("boarding there instead counts the stops from boarding that train on, not those before", () => {
    // A walk from 0 to 1 (10 min) for bus 1 at 20 to 2 at 60, where bus 2 leaves at 57 (a change
    // missed by 3 min) for 9 at 58. Bus 2 also left 0 at 0, reaching 2 and 9 within 59 minutes:
    // listed, so changing to it at 2 is a detour, though bus 1 reached 2 later than that.
    const net = [
      ride(1, [
        [1, 20],
        [2, 60],
      ]),
      ride(2, [
        [0, 0],
        [2, 57, 57],
        [9, 58],
      ]),
      walk(0, 1, 10),
    ];
    expect(search(net, [], { until: 30 * M, maxDuration: 59 * M })).toEqual(["2:0>9@0"]);
  });

  test("forward only: boarding there instead counts only where its ride reduces the best case too", () => {
    // A 5-minute walk from 0 to 1; 1 from 0 at 15 via 1 (20) and 2 (35) to 3 at 50;
    // 2 from 2 at 40 to 9 at 60; 4 from 3 at 52 to 9 at 57. 0 is as close to 9 as 2:
    // 1 from 0 to 2 is no progress, never listed, so the walk to it is no detour.
    const net = [
      walk(0, 1, 5),
      ride(1, [
        [0, 15],
        [1, 20, 20],
        [2, 35, 35],
        [3, 50],
      ]),
      ride(2, [
        [2, 40],
        [9, 60],
      ]),
    ];
    const lowerBound = [20, 35, 20, 5, 0, 0, 0, 0, 0, 0];
    expect(search(net)).toEqual(["1:0>2@15 2:2>9@40"]);
    expect(search(net, [], { lowerBound })).toEqual(["walk 0>1@15 1:1>2@20 2:2>9@40"]);
    // Leaving 1 at 3 instead, closer to 9 than 0, 1 from 0 is progress: the walk to it is pruned there.
    const on = [
      ...net,
      ride(4, [
        [3, 52],
        [9, 57],
      ]),
    ];
    expect(search(on, [], { lowerBound })).toEqual(["1:0>3@15 4:3>9@52", "walk 0>1@15 1:1>2@20 2:2>9@40"]);
  });

  test("boarding a train at the origin instead counts only if it leaves within the window", () => {
    // 1 from 0 at 25 to 1 at 40; 2 from 0 at 35 via 1 (45 to 50) to 9 at 70.
    const net = [
      ride(1, [
        [0, 25],
        [1, 40],
      ]),
      ride(2, [
        [0, 35],
        [1, 45, 50],
        [9, 70],
      ]),
    ];
    expect(search(net, [], { until: 30 * M, maxDuration: 45 * M })).toEqual(["1:0>1@25 2:1>9@50"]);
    expect(search(net, [], { until: 35 * M, maxDuration: 35 * M })).toEqual(["2:0>9@35"]);
  });

  test("no alternative boarding a train where it would pass a station the connection had been at by then", () => {
    // 1 from 0 via 2 to 3 at 20; 2 from 3 at 24 to 4; 5 from 3 at 25 back via 2 to 4 and 9.
    // Boarded at 3, 5 would pass 2 again: taking it at 4 is no detour.
    const net = [
      ride(1, [
        [0, 0],
        [2, 10, 10],
        [3, 20],
      ]),
      ride(2, [
        [3, 24],
        [4, 30],
      ]),
      ride(5, [
        [3, 25],
        [2, 35, 35],
        [4, 45, 45],
        [9, 60],
      ]),
    ];
    const on2: Need = { kind: "ride", trip: 2, from: 3, at: 24 * M, to: 4, until: 30 * M };
    expect(search(net, [on2], { until: 0 })).toEqual(["1:0>3@0 2:3>4@24 5:4>9@45"]);
  });

  test("a walk after a train leaves the origin no earlier: boarding where it leads instead is a detour", () => {
    // 1 from 0 to 1 at 10, a 3-minute walk to 2, 2 from 2 at 15 to 3; 5 from 2 at 30 via 3 (35) to 9.
    const net = [
      ride(1, [
        [0, 0],
        [1, 10],
      ]),
      walk(1, 2, 3),
      ride(2, [
        [2, 15],
        [3, 20],
      ]),
      ride(5, [
        [2, 30],
        [3, 35, 35],
        [9, 50],
      ]),
    ];
    const on2: Need = { kind: "ride", trip: 2, from: 2, at: 15 * M, to: 3, until: 20 * M };
    expect(search(net, [], { until: 0 })).toEqual(["1:0>1@0 walk 1>2@10 5:2>9@30"]);
    // Through 2's ride, 5 is boarded at 3 instead of 2: a detour.
    expect(search(net, [on2], { until: 0 })).toEqual([]);
  });

  test("a station a train only passes (cancelled) is no station or stay of a connection riding it", () => {
    // Boarded at its second call, 0: what it passes counts from there.
    const ice = (cancelled: number[]): Stretch[] => [
      ride(
        1,
        [
          [3, 0],
          [0, 10, 12],
          [5, 30, 32],
          [9, 80],
        ],
        cancelled,
      ),
    ];
    const needs: Need[][] = [[], [{ kind: "station", station: 5 }], [{ kind: "stay", station: 5, at: 31 * M }]];
    expect([needs.map((n) => search(ice([2]), n)), needs.map((n) => search(ice([]), n))]).toEqual([
      [["1:0>9@12"], [], []],
      [["1:0>9@12"], ["1:0>9@12"], ["1:0>9@12"]],
    ]);
  });

  test("a change missed by a little counts, with its buffer negative", () => {
    // Train 2 leaves 1 at 40; train 4 arrives there at 43.
    const late = [
      ...net,
      ride(4, [
        [0, 25],
        [1, 43],
      ]),
    ];
    const found = bestThrough(late, [0, 1, 2, 3], 10, limits(), [
      { kind: "ride", trip: 4, from: 0, at: 25 * M, to: 1, until: 43 * M },
    ]).found;
    expect(found.map((c) => [show(c), c.slack === null ? null : c.slack / M])).toEqual([["4:0>1@25 2:1>9@40", -3]]);
    expect(
      search(late, [{ kind: "ride", trip: 4, from: 0, at: 25 * M, to: 1, until: 43 * M }], { missedBy: 2 * M }),
    ).toEqual([]);
  });

  test("a change missed by a little goes back in time: what is found before it can't prune it", () => {
    // Train 1 arrives at 119; trains 2 and 3, missing their change by 4, at 118
    // with a negative buffer. Neither beats the other, whichever is found first.
    const direct = ride(1, [
      [0, 0],
      [9, 119],
    ]);
    const missed = [
      ride(2, [
        [0, 0],
        [1, 120],
      ]),
      ride(3, [
        [1, 116],
        [9, 118],
      ]),
    ];
    const both = ["2:0>1@0 3:1>9@116", "1:0>9@0"];
    expect([search([direct, ...missed]), search([...missed, direct])]).toEqual([both, both]);
    // Two changes missed: train 3 boarded at 113, before train 1 arrives at 1 less a missed change.
    const chain = [
      ride(1, [
        [0, 0],
        [1, 120],
      ]),
      ride(2, [
        [1, 116],
        [2, 117],
      ]),
      ride(3, [
        [2, 113],
        [9, 130],
      ]),
    ];
    expect(search(chain, [{ kind: "ride", trip: 3, from: 2, at: 113 * M, to: 9, until: 130 * M }])).toEqual([
      "1:0>1@0 2:1>2@116 3:2>9@113",
    ]);
  });

  test("with many changes allowed, what can't go back far enough in time is still cut off early", () => {
    // Train 1 leaves 0 at 50 for 9 at 60. Three locals per stop from 0 to 9,
    // the first all at 50: 3^9 ways along, each later and changing more. No
    // train runs back towards 0, so none of them can arrive by 60.
    const express = ride(1, [
      [0, 50],
      [9, 60],
    ]);
    const locals = [...Array(9).keys()].flatMap((s) =>
      [0, 1, 2].map((k) =>
        ride(10 + 3 * s + k, [
          [s, s === 0 ? 50 : 50 + 10 * s + k],
          [s + 1, 55 + 10 * s + k],
        ]),
      ),
    );
    const pieces = [express, ...locals];
    const { found, complete } = bestThrough(
      pieces,
      pieces.map((_, i) => i),
      10,
      limits({ maxChanges: 15 }),
      [],
      200,
    );
    expect([found.map(show), complete]).toEqual([["1:0>9@50"], true]);
  });

  test("riding back and forth, each change missed a little, goes back in time only as far as stations allow", () => {
    // Train 1 leaves 0 at 50 for 9 at 60. Twenty locals leave 0 at 50 too and
    // reach 1 from 61 on; trains shuttle between 1 and 2 every minute, one
    // minute each way. Back and forth between 1 and 2, each change missed by
    // 4, would reach 1 by 45 for train 2 to 9 at 40, but a connection is at 1
    // and 2 once: none of the locals gets anywhere.
    const locals = [...Array(20).keys()].map((k) =>
      ride(10 + k, [
        [0, 50],
        [1, 61 + k],
      ]),
    );
    const shuttles = [...Array(200).keys()].flatMap((m) => [
      ride(100 + 2 * m, [
        [1, m],
        [2, m + 1],
      ]),
      ride(101 + 2 * m, [
        [2, m],
        [1, m + 1],
      ]),
    ]);
    const pieces = [
      ride(1, [
        [0, 50],
        [9, 60],
      ]),
      ride(2, [
        [1, 40],
        [9, 45],
      ]),
      ...locals,
      ...shuttles,
    ];
    const { found, complete } = bestThrough(
      pieces,
      pieces.map((_, i) => i),
      10,
      limits({ maxChanges: 15 }),
      [],
      200,
    );
    expect([found.map(show), complete]).toEqual([["1:0>9@50"], true]);
  });

  test("walks: from the origin before the first train, after a train, to the destination", () => {
    const pieces = [
      walk(0, 5, 4, 26),
      ride(7, [
        [5, 30],
        [6, 50],
      ]),
      walk(6, 9, 3, 50),
      // A walk on from a walk is no connection, nor walking all the way.
      walk(5, 8, 1, 30),
      walk(0, 9, 30, 10),
    ];
    const [c, ...more] = bestThrough(pieces, [0, 1, 2, 3, 4], 10, limits({ from: 20 * M }), []).found;
    expect(more).toEqual([]);
    expect(c && show(c)).toBe("walk 0>5@26 7:5>6@30 walk 6>9@50");
    expect([c?.departure, c?.arrival, c?.changes].map((t) => (t ?? 0) / M)).toEqual([26, 53, 0]);
    expect(c?.steps.map((s) => (s.kind === "walk" ? [s.start / M, s.end / M] : null))).toEqual([
      [26, 30],
      null,
      [50, 53],
    ]);
    // Leaving the origin before the window isn't allowed either.
    expect(search(pieces, [], { from: 27 * M })).toEqual([]);
  });

  test("a picked walk from the origin, leaving soon after the window opens", () => {
    // The walk leaves at 2, less than its length less the missed change after 0.
    const pieces = [
      walk(0, 5, 10, 2),
      ride(7, [
        [5, 12],
        [9, 30],
      ]),
    ];
    expect(search(pieces, [{ kind: "walk", from: 0, to: 5, at: 2 * M }])).toEqual(["walk 0>5@2 7:5>9@12"]);
  });

  test("no station twice", () => {
    // Train 8 to 2, train 9 on to 3, train 10 back via 2 to 9: passing train 9
    // means being at 2 twice. Train 8 then 10 from 2 is fine.
    const pieces = [
      ride(8, [
        [0, 10],
        [2, 20],
      ]),
      ride(9, [
        [2, 25],
        [3, 30],
      ]),
      ride(10, [
        [3, 35],
        [2, 40, 40],
        [9, 50],
      ]),
    ];
    expect(search(pieces)).toEqual(["8:0>2@10 10:2>9@40"]);
    expect(search(pieces, [{ kind: "ride", trip: 9, from: 2, at: 25 * M, to: 3, until: 30 * M }])).toEqual([]);
  });

  test("ties are all kept; buffers beyond enough count the same", () => {
    // Two ways to the same train 2 at 1 with the same times: 11 via 3, 12 via 4.
    const pieces = [
      ride(11, [
        [0, 10],
        [3, 15],
        [1, 20],
      ]),
      ride(12, [
        [0, 10],
        [4, 15],
        [1, 20],
      ]),
      ride(2, [
        [1, 20 + ENOUGH_BUFFER / M + 30],
        [9, 300],
      ]),
      ride(13, [
        [0, 9],
        [1, 19],
      ]),
    ];
    // 13 leaves earlier for a buffer that is enough either way: beaten.
    expect(search(pieces).sort()).toEqual(["11:0>1@10 2:1>9@140", "12:0>1@10 2:1>9@140"]);
  });

  test("no detours: a train is boarded where it is first catchable comfortably", () => {
    // Freiburg (0) → Augsburg (9): ICE 374 at 55 via Offenburg (1) to Mannheim (3);
    // ICE 1067 at 81 via Offenburg to Stuttgart (2); ICE 593 from Mannheim via Stuttgart.
    const pieces = [
      ride(374, [
        [0, 55],
        [1, 85, 87],
        [3, 142],
      ]),
      ride(1067, [
        [0, 81],
        [1, 115, 117],
        [2, 183],
      ]),
      ride(593, [
        [3, 153],
        [2, 191, 197],
        [9, 281],
      ]),
    ];
    const on374: Need = { kind: "ride", trip: 374, from: 0, at: 55 * M, to: 1, until: 85 * M };
    // ICE 374 to Offenburg for ICE 1067, which left Freiburg after it: a detour.
    expect(search(pieces, [on374], { until: 120 * M })).toEqual(["374:0>3@55 593:3>9@153"]);
    // Known from ICE 1067's other piece: the order of the network's pieces doesn't matter.
    const split = [
      pieces[0],
      pieces[2],
      ride(
        1067,
        [
          [1, 117],
          [2, 183],
        ],
        [],
        1,
      ),
      ride(1067, [
        [0, 81],
        [1, 115],
      ]),
    ].flatMap((p) => (p ? [p] : []));
    expect(search(split, [on374], { until: 120 * M })).toEqual(["374:0>3@55 593:3>9@153"]);
    expect(search(pieces, [on374], { until: 120 * M, keepDetours: true }).sort()).toEqual([
      "374:0>1@55 1067:1>2@117 593:2>9@197",
      "374:0>3@55 593:3>9@153",
    ]);
  });

  test("no detours also where the network splits the train at the stop the connection stood at", () => {
    // Train 1 to 2 by 10; train 2 from 2 at 12 to 4 by 30; train 3 calls at 2
    // from 18 to 20 and goes on via 4 (32) to 9. Boarding 3 at 4 is a detour.
    const on2: Need = { kind: "ride", trip: 2, from: 2, at: 12 * M, to: 4, until: 30 * M };
    const pieces = (three: Stretch[]): Stretch[] => [
      ride(1, [
        [0, 0],
        [2, 10],
      ]),
      ride(2, [
        [2, 12],
        [4, 30],
      ]),
      ...three,
    ];
    const whole = ride(3, [
      [1, 5],
      [2, 18, 20],
      [4, 32],
      [9, 50],
    ]);
    expect(search(pieces([whole]), [on2])).toEqual([]);
    // Split at 2 (no connection rides train 3 through it): arriving there, then leaving.
    const split = [
      ride(3, [
        [1, 5],
        [2, 18],
      ]),
      ride(
        3,
        [
          [2, 20],
          [4, 32],
          [9, 50],
        ],
        [],
        1,
      ),
    ];
    expect(search(pieces(split), [on2])).toEqual([]);
    // A loop calling at 2 twice, the network without its stops in between: train 3 left 2
    // at 9 (not on the network), before the connection got there. As the server, only its
    // first call there counts.
    const loop = [
      ride(3, [
        [1, 5],
        [2, 8],
      ]),
      ride(
        3,
        [
          [2, 40],
          [4, 50],
          [9, 60],
        ],
        [],
        3,
      ),
    ];
    expect(search(pieces(loop), [on2])).toEqual(["1:0>2@0 2:2>4@12 3:4>9@50"]);
  });

  test("a detour raising the worst buffer stays", () => {
    // At 1 from 30: train 5 leaves at 31 (a 1-minute change, below the 3-minute
    // minimum) on to 2 and 9; train 6 takes 1 → 3 → 2 and changes there with 5 min.
    const pieces = [
      ride(4, [
        [0, 10],
        [1, 30],
      ]),
      ride(5, [
        [1, 31],
        [2, 40, 40],
        [9, 60],
      ]),
      ride(6, [
        [1, 32],
        [3, 34],
      ]),
      ride(7, [
        [3, 34],
        [2, 35],
      ]),
    ];
    const via3: Need = { kind: "station", station: 3 };
    expect(search(pieces, [via3])).toEqual(["4:0>1@10 6:1>3@32 7:3>2@34 5:2>9@40"]);
    // With 5 leaving 1 at 34 (4 minutes), going round for it is a detour.
    const comfortable = pieces.map((p) =>
      p.trip === 5
        ? ride(5, [
            [1, 34],
            [2, 40, 40],
            [9, 60],
          ])
        : p,
    );
    expect(search(comfortable, [via3])).toEqual([]);
  });

  test("a search cut short says so", () => {
    expect(bestThrough(net, [0, 1, 2], 10, limits(), [], 2).complete).toBe(false);
    expect(bestThrough(net, [0, 1, 2], 10, limits(), []).complete).toBe(true);
  });

  test("a search cut short has ridden on before changing early: no early change it finds is all it shows", () => {
    // Göteborg → Mannheim through SJ 481: leaving it at its first stop first
    // spent the step limit on everything from there, listing only changes at Halmstad.
    const pieces = [
      ride(1, [
        [0, 0],
        [1, 10, 11],
        [9, 60],
      ]),
      ride(2, [
        [1, 15],
        [9, 50],
      ]),
    ];
    const { found, complete } = bestThrough(pieces, [0, 1], 10, limits(), [], 2);
    expect([found.map(show), complete]).toEqual([["1:0>9@0"], false]);
    expect(search(pieces)).toEqual(["1:0>1@0 2:1>9@15", "1:0>9@0"]);
  });
});

describe("detourUnless", () => {
  const at = (
    station: number,
    arrival: number | null,
    since: number,
    slackOut: number | null = null,
    starts: number | null = null,
  ): Presence => ({ station, arrival, since, slackOut, starts });
  const calls = (...stops: [number, number][]): Call[] => stops.map(([station, dep]) => ({ station, arr: dep, dep }));
  const unless = (
    stops: Presence[],
    earlier: Call[],
    dep: number,
    {
      deadline = 100,
      until = 100,
      maxDuration = 100,
      reached = (): number | null => null,
    }: { deadline?: number; until?: number; maxDuration?: number; reached?: (s: number) => number | null } = {},
  ): Unless[] | null =>
    detourUnless(stops, earlier, dep, deadline, { until, maxDuration, minTransfer: 3, lowerBound: null }, reached);
  test("nothing to compare at the start", () => {
    expect(unless([], calls([0, 5]), 10)).toEqual([]);
    expect(unless([at(0, null, 5)], calls([0, 5]), 10)).toEqual([]);
  });
  test("at the origin any later departure of the train counts", () => {
    // At 0 since 5 (the first train), now at 1 (arrived 20) boarding at 30 a train that left 0 at 8.
    expect(unless([at(0, null, 5, 10), at(1, 20, 20)], calls([0, 8]), 30)).toBeNull();
    expect(unless([at(0, null, 9, 10), at(1, 20, 20)], calls([0, 8]), 30)).toEqual([]);
    // Leaving as the connection does: the same train, so boarding it later is a detour.
    expect(unless([at(0, null, 8, 10), at(1, 20, 20)], calls([0, 8]), 30)).toBeNull();
  });
  test("elsewhere only if catchable comfortably, with at least the detour's worst buffer", () => {
    // At 2 from 40 (left again 9 minutes later), now at 3 (arrived 50), boarding at 52: the
    // detour's worst buffer is 2. The train left 2 at 45 (5 minutes there) or 43 (3) or 42 (2).
    const stops = [at(0, null, 0, 0), at(2, 40, 40, 9), at(3, 50, 50)];
    expect([45, 43, 42, 39].map((d) => unless(stops, calls([2, d]), 52))).toEqual([null, null, [], []]);
    // Boarding at 57 here (7 minutes), 6 at 2 before: at 2 it must have been at least 6.
    const roomy = [at(0, null, 0, 0), at(2, 40, 40, 6), at(3, 50, 50)];
    expect([46, 45].map((d) => unless(roomy, calls([2, d]), 57))).toEqual([null, []]);
    // Every change since counts: a 1-minute one at 3 on the way from 2 to 4.
    const tight = [at(0, null, 0, 0), at(2, 40, 40, 9), at(3, 50, 50, 1), at(4, 60, 60)];
    expect(unless(tight, calls([2, 45]), 70)).toBeNull();
  });
  test("boarded earlier, the train would have passed the stations the connection has not been at yet", () => {
    // At 0, then at 2 (arrived 20) boarding at 30 a train that left 0 at 8 via 5 and 6.
    const stops = [at(0, null, 5, 10), at(2, 20, 20)];
    const train = calls([0, 8], [5, 12], [6, 15]);
    // 5 and 6 not visited: a detour unless the rest of the connection passes one.
    expect(unless(stops, train, 30)).toEqual([{ stations: [5, 6], by: Infinity, remaining: null }]);
    // 5 passed on the way to 2: a detour whatever follows, as long as 6 is not passed later.
    expect(unless(stops, train, 30, { reached: (s) => (s === 5 ? 1 : null) })).toEqual([
      { stations: [6], by: Infinity, remaining: null },
    ]);
    expect(unless(stops, calls([0, 8], [5, 12]), 30, { reached: (s) => (s === 5 ? 1 : null) })).toBeNull();
    // At a station the connection had been at by then (0's stop): that ride would end there, no alternative.
    expect(unless(stops, train, 30, { reached: (s) => (s === 6 ? 0 : null) })).toEqual([]);
  });
  test("where the train starts the connection, only an alternative leaving the origin within the window and limit", () => {
    // The origin (since 0) and a 10-minute walk to 1: boarding there at 35 a train that left 0 at 4.
    const stops = [at(0, null, 0, null, 0), at(1, 10, 10, null, 10)];
    const train = calls([0, 4]);
    // Arriving by 4 + 35 is that detour; arriving later, it was never listed.
    expect(unless(stops, train, 35, { deadline: 60, maxDuration: 35 })).toEqual([
      { stations: [], by: 39, remaining: null },
    ]);
    expect(unless(stops, train, 35, { deadline: 39, maxDuration: 35 })).toBeNull();
    // Leaving the origin after the window: no alternative.
    expect(unless(stops, train, 35, { until: 3 })).toEqual([]);
    expect(unless(stops, train, 35, { until: 4 })).toBeNull();
    // Boarded at 1 at 15, now at 2 (arrived 25) boarding at 35 a train that left 1 at 20: it
    // leaves the origin a walk (10 minutes) before, from the walk's end or the boarding there.
    const walked = [...stops, at(1, null, 15, null, 10), at(2, 25, 25)];
    const late = calls([1, 20]);
    const listed = { stations: [], by: 45, remaining: null };
    expect(unless(walked, late, 35, { deadline: 60, maxDuration: 35 })).toEqual([listed, listed]);
    expect(unless(walked, late, 35, { until: 9 })).toEqual([]);
    expect(unless(walked, late, 35, { until: 10 })).toBeNull();
  });
  test("with forward only, a detour whatever follows only where the earlier stop is no closer to the end", () => {
    // The origin and a 10-minute walk to 1: boarding there at 35 a train that left the origin at 4, arriving by 39.
    const forward = (lowerBound: number[], origin = 0): Unless[] | null =>
      detourUnless(
        [at(origin, null, 0, null, 0), at(1, 10, 10, null, 10)],
        calls([origin, 4]),
        35,
        39,
        { until: 100, maxDuration: 35, minTransfer: 3, lowerBound },
        () => null,
      );
    // From 0 as close as from 1, or further: any ride from 1 is progress from 0 too.
    expect(forward([20, 20])).toBeNull();
    expect(forward([30, 20])).toBeNull();
    // From 0 closer: a detour only where the connection leaves the train closer still.
    expect(forward([10, 20])).toEqual([{ stations: [], by: 39, remaining: 10 }]);
    // From an origin missing from the server's bounds: never, as forward only never leaves a train boarded there.
    expect(forward([10, 20], 2)).toEqual([{ stations: [], by: 39, remaining: -Infinity }]);
  });
});

describe("meets", () => {
  const steps: Step[] = [
    { kind: "walk", from: 0, to: 5, start: 0, end: 4 },
    {
      kind: "ride",
      trip: 7,
      passes: [],
      calls: [
        { station: 5, arr: null, dep: 10 },
        { station: 6, arr: 20, dep: 22 },
        { station: 7, arr: 30, dep: null },
      ],
    },
  ];
  test("each kind of pick", () => {
    expect([
      meets(steps, { kind: "ride", trip: 7, from: 6, at: 22, to: 7, until: 30 }),
      meets(steps, { kind: "ride", trip: 7, from: 6, at: 22, to: 7, until: 31 }),
      meets(steps, { kind: "ride", trip: 8, from: 6, at: 22, to: 7, until: 30 }),
      meets(steps, { kind: "ride", trip: 7, from: 5, at: 22, to: 7, until: 30 }),
      meets(steps, { kind: "ride", trip: 7, from: 6, at: 21, to: 7, until: 30 }),
      meets(steps, { kind: "walk", from: 0, to: 6, at: 0 }),
      meets(steps, { kind: "walk", from: 1, to: 5, at: 0 }),
      meets(steps, { kind: "station", station: 0 }),
      meets(steps, { kind: "walk", from: 0, to: 5, at: 0 }),
      meets(steps, { kind: "walk", from: 0, to: 5, at: 1 }),
      meets(steps, { kind: "station", station: 6 }),
      meets(steps, { kind: "station", station: 5 }),
      meets(steps, { kind: "station", station: 8 }),
      // Waiting for the train after the walk, standing at 6.
      meets(steps, { kind: "stay", station: 5, at: 7 }),
      meets(steps, { kind: "stay", station: 6, at: 21 }),
      meets(steps, { kind: "stay", station: 6, at: 23 }),
      meets(steps, { kind: "stay", station: 7, at: 30 }),
      meets(steps, { kind: "stay", station: 5, at: 4 }),
      meets(steps, { kind: "stay", station: 5, at: 3 }),
      meets(steps, { kind: "stay", station: 6, at: 7 }),
    ]).toEqual([
      true,
      false,
      false,
      false,
      false,
      false,
      false,
      true,
      true,
      false,
      true,
      true,
      false,
      true,
      true,
      false,
      false,
      true,
      false,
      false,
    ]);
    // Left where the train stands on: not staying there while it does.
    const off: Step[] = [
      {
        kind: "ride",
        trip: 7,
        passes: [],
        calls: [
          { station: 5, arr: null, dep: 10 },
          { station: 6, arr: 20, dep: 22 },
        ],
      },
      { kind: "walk", from: 6, to: 8, start: 20, end: 24 },
    ];
    expect([
      meets(off, { kind: "stay", station: 6, at: 20 }),
      meets(off, { kind: "stay", station: 6, at: 21 }),
      // Walked to only.
      meets(off, { kind: "station", station: 8 }),
    ]).toEqual([true, false, true]);
  });
});

// ---------------------------------------------------------------- reference

function random(seed: number): (n: number) => number {
  let x = seed;
  return (n) => {
    x = (x * 1103515245 + 12345) % 2147483648;
    return Math.floor((x / 2147483648) * n);
  };
}

/** Trains and walks among stations 0 (origin) to 6 (destination 9 is renamed 6); more `footpaths`, more walks in a row. */
function randomNet(rnd: (n: number) => number, footpaths = 4): Stretch[] {
  const pieces: Stretch[] = [];
  for (let trip = 0; trip < 6 + rnd(10); trip++) {
    const stops = 2 + rnd(4);
    let t = rnd(60);
    const calls: [number, number, number][] = [];
    let s = rnd(4);
    for (let k = 0; k < stops; k++) {
      // Mostly on towards 6, now and then back.
      s = Math.max(0, Math.min(6, rnd(5) === 0 ? s - 1 - rnd(2) : s + 1 + rnd(2)));
      if (calls.some((c) => c[0] === s)) continue;
      const stand = rnd(3);
      calls.push([s, t, t + stand]);
      t += stand + 1 + rnd(20);
    }
    if (calls.length < 2) continue;
    pieces.push(
      ride(
        trip,
        calls.map(([s, a, d], k): [number, number] | [number, number, number] =>
          k === 0 ? [s, d] : k === calls.length - 1 ? [s, a] : [s, a, d],
        ),
      ),
    );
  }
  // Footpaths: one length per pair of stations.
  const paths = new Set<string>();
  for (let w = 0; w < rnd(footpaths); w++) {
    const a = rnd(7),
      b = rnd(7);
    if (a !== b && !paths.has(`${String(a)}>${String(b)}`)) pieces.push(walk(a, b, 1 + rnd(6)));
    paths.add(`${String(a)}>${String(b)}`);
  }
  return pieces;
}

/**
 * Every connection by the rules, built without pruning and checked as a
 * whole; `loose`: by the four criteria's rules only (no detour rule, stations
 * again, walks after walks, but never back to the start: the origin, or where
 * the first train is boarded).
 */
function everyConnection(pieces: Stretch[], l: Limits, loose = false): Step[][] {
  const runs = pieces.flatMap((p) =>
    p.kind === "ride" && p.trip !== null ? [{ trip: p.trip, calls: callsOf(p.raw) }] : [],
  );
  const walks = pieces.flatMap((p) => {
    const a = p.raw[0],
      b = p.raw[p.raw.length - 1];
    return p.kind === "walk" && a && b ? [{ from: a[1], to: b[1], d: b[0] - a[0] }] : [];
  });
  const out: Step[][] = [];
  const grow = (path: Step[], at: number, time: number): void => {
    if (at === l.destination && path.some((s) => s.kind === "ride")) out.push(path);
    // Trains only as many as the changes allow; a walk after the last one still.
    const rides = path.filter((s) => s.kind === "ride").length;
    if (at === l.destination || path.length > (loose ? 8 : 6)) return;
    const last = path[path.length - 1];
    if (loose || last?.kind !== "walk")
      for (const w of walks.filter((w) => w.from === at))
        // Before the first train the time is open: from 0 on.
        grow([...path, { kind: "walk", from: at, to: w.to, start: time, end: time + w.d }], w.to, time + w.d);
    if (rides <= l.maxChanges)
      for (const run of runs)
        run.calls.forEach((b, i) => {
          if (b.station !== at || b.dep === null || (rides > 0 && b.dep < time - l.missedBy)) return;
          for (let j = i + 1; j < run.calls.length; j++) {
            const a = run.calls[j];
            if (a === undefined || a.arr === null) break;
            grow(
              [...path, { kind: "ride", trip: run.trip, calls: run.calls.slice(i, j + 1), passes: [] }],
              a.station,
              a.arr,
            );
          }
        });
  };
  grow([], l.origin, 0);
  return out.flatMap((path) => {
    // A walk to the first train starts when the connection leaves.
    const firstRide = path.findIndex((s) => s.kind === "ride");
    const ride = path[firstRide];
    if (ride?.kind !== "ride") return [];
    const dep = ride.calls[0]?.dep ?? 0;
    const lead = path.slice(0, firstRide).reduce((d, s) => d + (s.kind === "walk" ? s.end - s.start : 0), 0);
    const fixed = path.map((s, i) =>
      i < firstRide && s.kind === "walk" ? { ...s, start: dep - lead + s.start, end: dep - lead + s.end } : s,
    );
    if (loose) return looseValid(fixed, l) ? [fixed] : [];
    return valid(fixed, l) && (l.keepDetours || !detour(fixed, pieces, l)) ? [fixed] : [];
  });
}

/** The server's detour rule over a whole connection, its presences built from the path. */
function detour(path: Step[], pieces: Stretch[], l: Limits): boolean {
  const stops = new Map<number, ReturnType<typeof callsOf>>();
  for (const p of pieces)
    if (p.kind === "ride" && p.trip !== null) stops.set(p.trip, [...(stops.get(p.trip) ?? []), ...callsOf(p.raw)]);
  const at: Presence[] = [];
  // Per station, the presence it was reached for.
  const reached = new Map([[l.origin, 0]]);
  const unless: Unless[] = [];
  let rides = 0,
    lead = 0,
    deadline = Infinity,
    arrival = 0;
  for (const s of path) {
    if (s.kind === "walk") {
      const d = s.end - s.start;
      if (rides === 0) {
        lead += d;
        at.push(
          { station: l.origin, arrival: null, since: l.from, slackOut: null, starts: 0 },
          { station: s.to, arrival: l.from + d, since: l.from + d, slackOut: null, starts: d },
        );
      } else at.push({ station: s.to, arrival: s.end, since: s.end, slackOut: null, starts: null });
      reached.set(s.to, at.length - 1);
      arrival = s.end;
      continue;
    }
    const board = s.calls[0],
      alight = s.calls[s.calls.length - 1];
    const dep = board?.dep ?? null,
      arr = alight?.arr ?? null;
    if (!board || !alight || dep === null || arr === null) return true;
    if (rides === 0) deadline = dep - lead + l.maxDuration;
    const earlier = (stops.get(s.trip) ?? []).filter((c) => (c.dep ?? c.arr ?? Infinity) < dep);
    const u = detourUnless(at, earlier, dep, deadline, l, (st) => reached.get(st) ?? null);
    if (u === null) return true;
    unless.push(...u);
    const here = at[at.length - 1];
    if (rides > 0 && here) here.slackOut = here.arrival === null ? null : dep - here.arrival;
    else at.push({ station: board.station, arrival: null, since: dep, slackOut: null, starts: lead });
    for (const c of s.calls.slice(1)) reached.set(c.station, at.length);
    at.push({ station: alight.station, arrival: arr, since: arr, slackOut: null, starts: null });
    arrival = arr;
    rides++;
  }
  return unless.some(({ stations, by }) => arrival <= by && !stations.some((st) => reached.has(st)));
}

function valid(path: Step[], l: Limits): boolean {
  const rides = path.filter((s) => s.kind === "ride");
  const first = rides[0];
  if (!first) return false;
  const lead = path.slice(0, path.indexOf(first)).reduce((d, s) => d + (s.kind === "walk" ? s.end - s.start : 0), 0);
  const leave = (first.calls[0]?.dep ?? 0) - lead;
  const lastStep = path[path.length - 1];
  const arrival = lastStep?.kind === "walk" ? lastStep.end : (lastStep?.calls[lastStep.calls.length - 1]?.arr ?? 0);
  // Walks: never two in a row; the one before the first train not to the destination.
  if (path.some((s, i) => s.kind === "walk" && path[i + 1]?.kind === "walk")) return false;
  if (path[0]?.kind === "walk" && path[0].to === l.destination) return false;
  const stations = [
    l.origin,
    ...path.flatMap((s) => (s.kind === "walk" ? [s.to] : s.calls.slice(1).map((c) => c.station))),
  ];
  return (
    leave >= l.from &&
    leave <= l.until &&
    arrival - leave <= l.maxDuration &&
    rides.length - 1 <= l.maxChanges &&
    new Set(stations).size === stations.length &&
    new Set(rides.map((r) => r.trip)).size === rides.length &&
    slackOf(path) >= -l.missedBy
  );
}

/** `valid`, but stations again, except the start; trains again too; walks after walks, never to the origin. */
function looseValid(path: Step[], l: Limits): boolean {
  const rides = path.filter((s) => s.kind === "ride");
  const first = rides[0];
  if (!first) return false;
  const lead = path.slice(0, path.indexOf(first)).reduce((d, s) => d + (s.kind === "walk" ? s.end - s.start : 0), 0);
  const leave = (first.calls[0]?.dep ?? 0) - lead;
  const lastStep = path[path.length - 1];
  const arrival = lastStep?.kind === "walk" ? lastStep.end : (lastStep?.calls[lastStep.calls.length - 1]?.arr ?? 0);
  // Walks before the first train one after another from when it leaves, none to the destination.
  let ready = leave;
  for (const s of path.slice(0, path.indexOf(first))) {
    if (s.kind !== "walk" || s.start !== ready || s.to === l.destination) return false;
    ready = s.end;
  }
  if (path.some((s) => s.kind === "walk" && s.to === l.origin)) return false;
  const start = new Set([l.origin, item(first.calls, 0).station]);
  // After the first train is boarded, nothing comes back to the start, passing or stopping.
  const later = path
    .slice(path.indexOf(first))
    .flatMap((s) => (s.kind === "walk" ? [s.to] : s.calls.slice(1).map((c) => c.station)));
  return (
    leave >= l.from &&
    leave <= l.until &&
    arrival - leave <= l.maxDuration &&
    rides.length - 1 <= l.maxChanges &&
    !later.some((s) => start.has(s)) &&
    behindOf(path) <= l.missedBy
  );
}

interface Key {
  dep: number;
  arr: number;
  changes: number;
  slack: number;
}

/**
 * A whole path's departure (a walk before the first train counts), arrival, changes and buffer:
 * from each arrival (`bestThrough`'s rules), or `fromNow`, from the latest time reached (McRAPTOR's).
 */
function keyOfPath(p: Step[], fromNow = false): Key {
  const firstRide = p.findIndex((s) => s.kind === "ride");
  const r0 = p[firstRide];
  const lead = p.slice(0, firstRide).reduce((d, s) => d + (s.kind === "walk" ? s.end - s.start : 0), 0);
  const last = p[p.length - 1];
  const rides = p.filter((s) => s.kind === "ride").length;
  return {
    dep: (r0?.kind === "ride" ? (r0.calls[0]?.dep ?? 0) : 0) - lead,
    arr: last?.kind === "walk" ? last.end : (last?.calls[last.calls.length - 1]?.arr ?? 0),
    changes: rides - 1,
    slack: rides > 1 ? Math.min(fromNow ? 0 - behindOf(p) : slackOf(p), ENOUGH_BUFFER) : ENOUGH_BUFFER,
  };
}
const beaten = (a: Key, b: Key): boolean =>
  JSON.stringify(a) !== JSON.stringify(b) &&
  a.dep >= b.dep &&
  a.arr <= b.arr &&
  a.changes <= b.changes &&
  a.slack >= b.slack;

/** Picks from a random connection of `all`, so that some pass them. */
function randomNeeds(rnd: (n: number) => number, all: Step[][]): Need[] {
  const some = all[rnd(Math.max(all.length, 1))];
  const needs: Need[] = [];
  some?.forEach((s, i) => {
    if (rnd(3) > 0) return;
    if (s.kind === "walk") needs.push({ kind: "walk", from: s.from, to: s.to, at: s.start });
    else {
      const [a, b] = s.calls;
      if (a && b && a.dep !== null && b.arr !== null)
        needs.push({ kind: "ride", trip: s.trip, from: a.station, at: a.dep, to: b.station, until: b.arr });
      if (rnd(2) === 0 && b) needs.push({ kind: "station", station: b.station });
      const [stand, leave] = [b?.arr ?? null, b?.dep ?? null];
      if (b && stand !== null && leave !== null) needs.push({ kind: "stay", station: b.station, at: stand });
      // A point of the wait where the connection changes, missed (the next train left before) or not.
      const end = s.calls[s.calls.length - 1];
      const next = some[i + 1];
      const board = next?.kind === "ride" ? next.calls[0] : undefined;
      const [came, out] = [end?.arr ?? null, board?.dep ?? null];
      if (end && board?.station === end.station && came !== null && out !== null) {
        const [lo, hi] = [Math.min(came, out), Math.max(came, out)];
        needs.push({ kind: "stay", station: end.station, at: lo + rnd(hi - lo + 1) });
      }
    }
  });
  return needs;
}

function slackOf(path: Step[]): number {
  let worst = Infinity,
    ready: number | null = null;
  for (const s of path) {
    if (s.kind === "walk") {
      if (ready !== null) ready += s.end - s.start;
      continue;
    }
    if (ready !== null) worst = Math.min(worst, (s.calls[0]?.dep ?? 0) - ready);
    ready = s.calls[s.calls.length - 1]?.arr ?? 0;
  }
  return worst;
}

/** How far behind a train's departure the connection is at most when it boards it: the latest time reached before minus that departure. */
function behindOf(path: Step[]): number {
  let worst = -Infinity,
    ready: number | null = null,
    now = -Infinity;
  for (const s of path) {
    if (s.kind === "walk") {
      if (ready !== null) ready += s.end - s.start;
      now = Math.max(now, ready ?? now);
      continue;
    }
    if (ready !== null) worst = Math.max(worst, now - (s.calls[0]?.dep ?? 0));
    ready = s.calls[s.calls.length - 1]?.arr ?? 0;
    now = Math.max(now, ready);
  }
  return worst;
}

describe("on random networks", () => {
  test("the same as building every connection and keeping the best passing the picks", () => {
    const l = limits({ destination: 6, until: 40 * M, maxDuration: 70 * M, maxChanges: 3, missedBy: 3 * M });
    let withPicks = 0;
    for (let seed = 1; seed <= 3000; seed++) {
      const rnd = random(seed);
      const pieces = randomNet(rnd);
      const all = everyConnection(pieces, l);
      const needs = randomNeeds(rnd, all);
      if (needs.length && all.length > 1) withPicks++;
      const passing = all.filter((p) => needs.every((n) => meets(p, n)));
      const expected = passing
        .filter((p) => !passing.some((q) => beaten(keyOfPath(q), keyOfPath(p))))
        .map((steps) => show({ steps, departure: 0, arrival: 0, changes: 0, slack: null }))
        .sort();
      const got = bestThrough(
        pieces,
        pieces.map((_, i) => i),
        7,
        l,
        needs,
      );
      expect(got.complete).toBe(true);
      expect([seed, got.found.map(show).sort()]).toEqual([seed, [...new Set(expected)]]);
    }
    expect(withPicks).toBeGreaterThan(400);
  });
});

describe("bestConnections on random networks", () => {
  test("the best by the four criteria passing the picks: every such key, each by a connection that has it", () => {
    const l = limits({ destination: 6, until: 40 * M, maxDuration: 70 * M, maxChanges: 3, missedBy: 3 * M });
    let withPicks = 0;
    for (let seed = 1; seed <= 2000; seed++) {
      const rnd = random(seed);
      const pieces = randomNet(rnd, 8);
      const all = everyConnection(pieces, l, true);
      const needs = randomNeeds(rnd, all);
      if (needs.length && all.length > 1) withPicks++;
      const passing = all.filter((p) => needs.every((n) => meets(p, n)));
      const best = passing.filter((p) => !passing.some((q) => beaten(keyOfPath(q, true), keyOfPath(p, true))));
      const expected = [...new Set(best.map((p) => JSON.stringify(keyOfPath(p, true))))].sort();
      const got = bestConnections(
        pieces,
        pieces.map((_, i) => i),
        l,
        needs,
      );
      // Ties may come as one of them: the keys are what must match.
      const keys = [...new Set(got.map((c) => JSON.stringify(keyOfPath(c.steps, true))))].sort();
      expect([seed, keys]).toEqual([seed, expected]);
      // Each is a whole connection by the rules, passing the picks, and says what it is.
      for (const c of got) {
        expect([seed, looseValid(c.steps, l), needs.every((n) => meets(c.steps, n))]).toEqual([seed, true, true]);
        const k = keyOfPath(c.steps, true);
        const slack = c.slack === null ? ENOUGH_BUFFER : Math.min(c.slack, ENOUGH_BUFFER);
        expect([seed, c.departure, c.arrival, c.changes, slack]).toEqual([seed, k.dep, k.arr, k.changes, k.slack]);
      }
    }
    expect(withPicks).toBeGreaterThan(300);
  });
});
