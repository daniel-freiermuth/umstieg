import { describe, expect, test } from "bun:test";
import { type Connection, ENOUGH_BUFFER, type Limits, type Need, type Step, type Stretch, callsOf } from "./model";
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
/** A box from 0 to 600 minutes. */
const limits = (over: Partial<Limits> = {}): Limits => ({
  origin: 0,
  destination: 9,
  start: 0,
  end: 600 * M,
  extra: 60 * M,
  missedBy: 5 * M,
  minTransfer: 3 * M,
  ...over,
});
/** A connection as "trip:from>to@dep … walk a>b@start", for comparing. */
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
const found = (pieces: Stretch[], needs: Need[] = [], over: Partial<Limits> = {}): Connection[] =>
  bestConnections(
    pieces,
    pieces.map((_, i) => i),
    limits(over),
    needs,
  );
const search = (pieces: Stretch[], needs: Need[] = [], over: Partial<Limits> = {}): string[] =>
  found(pieces, needs, over).map(show);
const rides = (c: Connection | undefined): Extract<Step, { kind: "ride" }>[] =>
  (c?.steps ?? []).flatMap((s) => (s.kind === "ride" ? [s] : []));

describe("bestConnections: the rules", () => {
  // Origin: feature — the page's search within a time box, not a window, 789b9d8e (PR #148); data invented
  test("any number of changes: the box bounds the time, not the trains", () => {
    // Seven trains from 0 through 1 to 6 on to 9, five minutes each, a minute to change.
    const stations = [0, 1, 2, 3, 4, 5, 6, 9];
    const net = stations.slice(1).map((s, k) =>
      ride(k + 1, [
        [item(stations, k), 10 + 6 * k],
        [s, 15 + 6 * k],
      ]),
    );
    const all = "1:0>1@10 2:1>2@16 3:2>3@22 4:3>4@28 5:4>5@34 6:5>6@40 7:6>9@46";
    expect(search(net)).toEqual([all]);
    // Arriving at 51: a box ending a minute before has none.
    expect(search(net, [], { end: 51 * M })).toEqual([all]);
    expect(search(net, [], { end: 50 * M })).toEqual([]);
  });

  // Origin: feature — the page's search within a time box, not a window, 789b9d8e (PR #148); data invented
  test("a late fast connection is listed when it arrives within the box: no window leaves it out", () => {
    // Train 1 leaves at 10 and arrives at 100; train 2 leaves at 90 and arrives at 95: it
    // beats train 1, however late after the box's start it leaves.
    const net = [
      ride(1, [
        [0, 10],
        [9, 100],
      ]),
      ride(2, [
        [0, 90],
        [9, 95],
      ]),
    ];
    expect(search(net, [], { end: 100 * M })).toEqual(["2:0>9@90"]);
    expect(search(net, [], { end: 95 * M })).toEqual(["2:0>9@90"]);
    // Leaving before the start doesn't count.
    expect(search(net, [], { start: 91 * M })).toEqual([]);
  });

  // Origin: feature — the page's search within a time box, not a window, 789b9d8e (PR #148); data invented
  test("a connection leaving long after the start counts when every arrival on the way is by the end", () => {
    // Train 1 at 10 by 30, train 2 at 200 by 230, train 3 at 300 by 330; train 4 at 205
    // to 1 by 220, then a 15-minute walk to 9 (by 235).
    const net = [
      ride(1, [
        [0, 10],
        [9, 30],
      ]),
      ride(2, [
        [0, 200],
        [9, 230],
      ]),
      ride(3, [
        [0, 300],
        [9, 330],
      ]),
      ride(4, [
        [0, 205],
        [1, 220],
      ]),
      walk(1, 9, 15),
    ];
    expect(search(net, [], { end: 230 * M })).toEqual(["2:0>9@200", "1:0>9@10"]);
    expect(search(net, [], { end: 235 * M })).toEqual(["4:0>1@205 walk 1>9@220", "2:0>9@200", "1:0>9@10"]);
    expect(search(net, [], { start: 11 * M, end: 235 * M })).toEqual(["4:0>1@205 walk 1>9@220", "2:0>9@200"]);
    expect(search(net, [], { end: 29 * M })).toEqual([]);
  });

  // Origin: feature — McRAPTOR's rules one by one, 5728f24e (PR #142); data invented
  test("a stop reached the minute the train is boarded is ridden to; one reached before it ends the ride", () => {
    // Train 1 calls at 9 the minute it leaves 0 (times to the minute).
    expect(
      search([
        ride(1, [
          [0, 10],
          [9, 10],
        ]),
      ]),
    ).toEqual(["1:0>9@10"]);
    // Train 2 gets to 3 before it leaves 0: merged data disagrees, no riding on from 0.
    expect(
      search([
        ride(2, [
          [0, 10],
          [3, 8, 12],
          [9, 20],
        ]),
      ]),
    ).toEqual([]);
  });

  // Origin: feature — McRAPTOR's rules one by one, 5728f24e (PR #142); data invented
  test("a walk's length is its end's time less its start's, whenever it was drawn", () => {
    // The walk from 1 to 9 is drawn at 30 to 35: five minutes after train 1 gets to 1.
    const [c] = found([
      ride(1, [
        [0, 10],
        [1, 20],
      ]),
      walk(1, 9, 5, 30),
    ]);
    expect([c && show(c), (c?.arrival ?? 0) / M]).toEqual(["1:0>1@10 walk 1>9@20", 25]);
  });

  // Origin: feature — McRAPTOR's rules one by one, 5728f24e (PR #142); data invented
  test("a walk from the origin starts when the connection leaves: the first train's departure less the walk", () => {
    const [c] = found([
      walk(0, 1, 5),
      ride(1, [
        [1, 10],
        [9, 20],
      ]),
    ]);
    expect([c && show(c), (c?.departure ?? 0) / M]).toEqual(["walk 0>1@5 1:1>9@10", 5]);
  });

  // Origin: feature — McRAPTOR's rules one by one, 5728f24e (PR #142); data invented
  test("walking back to the origin is cut, also when the first train was boarded after a walk from it", () => {
    // Walk 0 to 1, train 1 to 2 (the connection leaves at 8), walk back to 0 at 17
    // and train 2 from 0 at 20: leaving at 20 straight away beats it anyway, so the
    // rule only shows where a pick lies on the loop alone.
    const net = [
      walk(0, 1, 2),
      ride(1, [
        [1, 10],
        [2, 15],
      ]),
      walk(2, 0, 2),
      ride(2, [
        [0, 20],
        [9, 30],
      ]),
    ];
    expect(search(net)).toEqual(["2:0>9@20"]);
    expect(search(net, [{ kind: "station", station: 2 }])).toEqual([]);
  });

  // Origin: feature — the page's search within a time box, not a window, 789b9d8e (PR #148); data invented
  test("a loop out and back to where the first train is boarded is beaten by leaving later straight there", () => {
    // Walk 0 to 1, train 1 to 2 (the connection leaves at 8), walk back to 1 at 17
    // and train 3 from 1 at 20, or walk straight to train 3 (leaving at 18, no change):
    // with no upper wall on departure, the direct one is in the box too, and beats the loop.
    const net = [
      walk(0, 1, 2),
      ride(1, [
        [1, 10],
        [2, 15],
      ]),
      walk(2, 1, 2),
      ride(3, [
        [1, 20],
        [9, 30],
      ]),
    ];
    expect(search(net, [], { end: 30 * M })).toEqual(["walk 0>1@18 3:1>9@20"]);
    // Only a pick on the loop keeps it.
    expect(search(net, [{ kind: "station", station: 2 }])).toEqual(["walk 0>1@8 1:1>2@10 walk 2>1@15 3:1>9@20"]);
  });

  // Origin: feature — McRAPTOR follows a walk with a walk as the server draws them, 0453dea7 (PR #144); data invented
  test("arriving on foot beats arriving later by train: it walks on as well", () => {
    // At 2 on foot at 25 (train 1, walk) or by train at 30 (train 1, train 2): the
    // walk to 9 follows either, on foot sooner and without a change.
    expect(
      search([
        ride(1, [
          [0, 10],
          [1, 20],
        ]),
        walk(1, 2, 5),
        ride(2, [
          [1, 22],
          [2, 30],
        ]),
        walk(2, 9, 5),
      ]),
    ).toEqual(["1:0>1@10 walk 1>2@20 walk 2>9@25"]);
  });

  // Origin: feature — McRAPTOR's rules one by one, 5728f24e (PR #142); data invented
  test("latest departure first, then earliest arrival, whatever the order of the trains", () => {
    // Train 24 at 30 direct; at 5: train 21 direct by 60, or train 22 to 1 and on
    // with train 23 (by 50, 5 min to change) or train 26 (by 55, 20 min to change).
    const net = [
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
      ride(26, [
        [1, 40],
        [9, 55],
      ]),
      ride(24, [
        [0, 30],
        [9, 90],
      ]),
    ];
    const expected = ["24:0>9@30", "22:0>1@5 23:1>9@25", "22:0>1@5 26:1>9@40", "21:0>9@5"];
    expect(search(net)).toEqual(expected);
    expect(search([...net].reverse())).toEqual(expected);
  });
});

describe("bestConnections: walks on from walks", () => {
  // Origin: feature — McRAPTOR follows a walk with a walk as the server draws them, 0453dea7 (PR #144); data invented
  test("between two trains: several footpaths in a row", () => {
    expect(
      search([
        ride(1, [
          [0, 10],
          [1, 20],
        ]),
        walk(1, 2, 3),
        walk(2, 3, 4),
        ride(2, [
          [3, 30],
          [9, 40],
        ]),
      ]),
    ).toEqual(["1:0>1@10 walk 1>2@20 walk 2>3@23 2:3>9@30"]);
  });

  // Origin: feature — McRAPTOR follows a walk with a walk as the server draws them, 0453dea7 (PR #144); data invented
  test("from the origin: the connection leaves when the first walk starts, the first train's departure less both", () => {
    const [c] = found([
      walk(0, 1, 2),
      walk(1, 2, 3),
      ride(1, [
        [2, 10],
        [9, 20],
      ]),
    ]);
    expect([c && show(c), (c?.departure ?? 0) / M]).toEqual(["walk 0>1@5 walk 1>2@7 1:2>9@10", 5]);
    expect(c?.steps.map((s) => (s.kind === "walk" ? [s.start / M, s.end / M] : null))).toEqual([[5, 7], [7, 10], null]);
  });

  // Origin: feature — McRAPTOR follows a walk with a walk as the server draws them, 0453dea7 (PR #144); data invented
  test("after the last train, into the destination", () => {
    const [c] = found([
      ride(1, [
        [0, 10],
        [1, 20],
      ]),
      walk(1, 2, 3),
      walk(2, 9, 4),
    ]);
    expect([c && show(c), (c?.arrival ?? 0) / M]).toEqual(["1:0>1@10 walk 1>2@20 walk 2>9@23", 27]);
  });

  // Origin: feature — McRAPTOR follows a walk with a walk as the server draws them, 0453dea7 (PR #144); data invented
  test("walks only are no connection, over several footpaths too", () => {
    expect(search([walk(0, 9, 5)])).toEqual([]);
    expect(search([walk(0, 1, 2), walk(1, 2, 3), walk(2, 9, 4)])).toEqual([]);
  });

  // Origin: feature — McRAPTOR follows a walk with a walk as the server draws them, 0453dea7 (PR #144); data invented
  test("walks never lead back to the origin, before the first train or after", () => {
    // Out to 1 and back would be the only way to be at 1.
    const before = [
      walk(0, 1, 2),
      walk(1, 0, 2),
      ride(1, [
        [0, 10],
        [9, 20],
      ]),
    ];
    expect(search(before)).toEqual(["1:0>9@10"]);
    expect(search(before, [{ kind: "station", station: 1 }])).toEqual([]);
    // Train 1 to 1 (the connection leaves at 10), walks back to 0 by 17 and train 2 from
    // 0 at 20: leaving at 20 straight away beats it; with a pick on the loop, none.
    const after = [
      ride(1, [
        [0, 10],
        [1, 15],
      ]),
      walk(1, 2, 1),
      walk(2, 0, 1),
      ride(2, [
        [0, 20],
        [9, 30],
      ]),
    ];
    expect(search(after, [{ kind: "station", station: 2 }])).toEqual([]);
    expect(search(after)).toEqual(["2:0>9@20"]);
  });

  // Origin: feature — a connection may come back to where its first train is boarded after a walk from the origin, as the server does, 400bed15 (PR #144); data invented
  test("walks on after a train may lead back to where the first train was boarded, and a train through it", () => {
    // Walk 0 to 1, train 1 to 2 (the connection leaves at 8), walk to 3; back to 1 on foot
    // (train 3 from 1 at 20) or on train 2 through 1: with 3 picked both count.
    const net = [
      walk(0, 1, 2),
      ride(1, [
        [1, 10],
        [2, 15],
      ]),
      walk(2, 3, 1),
      walk(3, 1, 1),
      ride(3, [
        [1, 20],
        [9, 30],
      ]),
      ride(2, [
        [3, 20],
        [1, 25],
        [9, 35],
      ]),
    ];
    // Train 2 boarded back at 1 at 25 lands as boarded at 3 at 20, with 8 minutes to change instead of 4.
    expect(search(net, [{ kind: "station", station: 3 }])).toEqual([
      "walk 0>1@8 1:1>2@10 walk 2>3@15 walk 3>1@16 3:1>9@20",
      "walk 0>1@8 1:1>2@10 walk 2>3@15 walk 3>1@16 2:1>9@25",
    ]);
    // Otherwise leaving later straight to 1 beats either.
    expect(search(net)).toEqual(["walk 0>1@23 2:1>9@25", "walk 0>1@18 3:1>9@20"]);
  });

  // Origin: feature — McRAPTOR follows a walk with a walk as the server draws them, 0453dea7 (PR #144); data invented
  test("never on from the destination", () => {
    // On to 5 and back by train 2 would be the only way to be at 5.
    const net = [
      ride(1, [
        [0, 10],
        [1, 15],
      ]),
      walk(1, 9, 2),
      walk(9, 5, 2),
      ride(2, [
        [5, 25],
        [9, 35],
      ]),
    ];
    expect(search(net)).toEqual(["1:0>1@10 walk 1>9@15"]);
    expect(search(net, [{ kind: "station", station: 5 }])).toEqual([]);
  });

  // Origin: feature — McRAPTOR follows a walk with a walk as the server draws them, 0453dea7 (PR #144); data invented
  test("picked walks and stays before the first train: met when the connection leaves at the right time", () => {
    // It leaves at 5: walks 0 to 1 at 5, stands at 1 at 7 and walks on to 2, boards at 10.
    const net = [
      walk(0, 1, 2),
      walk(1, 2, 3),
      ride(1, [
        [2, 10],
        [9, 20],
      ]),
    ];
    const all = ["walk 0>1@5 walk 1>2@7 1:2>9@10"];
    const pick = { kind: "walk", from: 1, to: 2, at: 7 * M } as const;
    expect(search(net, [pick])).toEqual(all);
    for (const other of [{ from: 5 }, { to: 4 }, { at: 8 * M }])
      expect([other, search(net, [{ ...pick, ...other }])]).toEqual([other, []]);
    expect(search(net, [{ kind: "walk", from: 0, to: 1, at: 5 * M }])).toEqual(all);
    const stay = { kind: "stay", station: 1, at: 7 * M } as const;
    expect(search(net, [stay])).toEqual(all);
    for (const other of [{ station: 3 }, { at: 8 * M }])
      expect([other, search(net, [{ ...stay, ...other }])]).toEqual([other, []]);
    // Where the first train is boarded, when it leaves; at the origin, not before walking off.
    expect(search(net, [{ ...stay, station: 2, at: 10 * M }])).toEqual(all);
    expect(search(net, [{ ...stay, station: 2, at: 9 * M }])).toEqual([]);
    expect(search(net, [{ ...stay, station: 0, at: 5 * M }])).toEqual([]);
    // Not at the times the walks have before the train fixes them (from 0).
    expect(search(net, [{ ...pick, from: 0, to: 1, at: 0 }])).toEqual([]);
    expect(search(net, [{ ...stay, at: 2 * M }])).toEqual([]);
    // Several at once.
    expect(search(net, [pick, { ...stay, station: 2, at: 10 * M }])).toEqual(all);
  });

  // Origin: feature — the page's search within a time box, not a window, 789b9d8e (PR #148); data invented
  test("a longer way on foot to the first train is kept where it passes a pick", () => {
    // To 1 in 2 minutes, or in 4 via 2: for train 1 at 10, leaving at 8 or at 6.
    const net = [
      walk(0, 1, 2),
      walk(0, 2, 1),
      walk(2, 1, 3),
      ride(1, [
        [1, 10],
        [9, 20],
      ]),
    ];
    expect(search(net)).toEqual(["walk 0>1@8 1:1>9@10"]);
    expect(search(net, [{ kind: "station", station: 2 }])).toEqual(["walk 0>2@6 walk 2>1@7 1:1>9@10"]);
  });

  // Origin: feature — McRAPTOR follows a walk with a walk as the server draws them, 0453dea7 (PR #144); data invented
  test("of two walks as long to where the first train is boarded, the one meeting a picked walk is kept", () => {
    // To 3 in 5 minutes via 1 or via 2.
    const net = [
      walk(0, 1, 2),
      walk(0, 2, 3),
      walk(1, 3, 3),
      walk(2, 3, 2),
      ride(1, [
        [3, 10],
        [9, 20],
      ]),
    ];
    expect(search(net, [{ kind: "walk", from: 0, to: 1, at: 5 * M }])).toEqual(["walk 0>1@5 walk 1>3@7 1:3>9@10"]);
    expect(search(net, [{ kind: "walk", from: 0, to: 2, at: 5 * M }])).toEqual(["walk 0>2@5 walk 2>3@8 1:3>9@10"]);
  });

  // Origin: feature — McRAPTOR follows a walk with a walk as the server draws them, 0453dea7 (PR #144); data invented
  test("a stay picked between two walks after a train", () => {
    const net = [
      ride(1, [
        [0, 10],
        [1, 20],
      ]),
      walk(1, 2, 3),
      walk(2, 3, 4),
      ride(2, [
        [3, 30],
        [9, 40],
      ]),
    ];
    expect(search(net, [{ kind: "stay", station: 2, at: 23 * M }])).toEqual([
      "1:0>1@10 walk 1>2@20 walk 2>3@23 2:3>9@30",
    ]);
    expect(search(net, [{ kind: "stay", station: 2, at: 24 * M }])).toEqual([]);
  });

  // Origin: feature — McRAPTOR follows a walk with a walk as the server draws them, 0453dea7 (PR #144); data invented
  test("loops of walks taking no time end: round one, only where they pass a pick", () => {
    const net = [
      ride(1, [
        [0, 10],
        [1, 20],
      ]),
      walk(1, 2, 0),
      walk(2, 1, 0),
      ride(2, [
        [1, 25],
        [9, 40],
      ]),
    ];
    expect(search(net)).toEqual(["1:0>1@10 2:1>9@25"]);
    expect(search(net, [{ kind: "station", station: 2 }])).toEqual(["1:0>1@10 walk 1>2@20 walk 2>1@20 2:1>9@25"]);
    // Among labels the loop's don't beat (train 3 leaves later): coming back equal, a label
    // is still dropped, not kept as a tie (train 4 after train 1: a longer buffer).
    const among = [
      ...net,
      ride(3, [
        [0, 15],
        [1, 40],
      ]),
      ride(4, [
        [1, 45],
        [9, 60],
      ]),
    ];
    expect(search(among)).toEqual(["3:0>1@15 4:1>9@45", "1:0>1@10 2:1>9@25", "1:0>1@10 4:1>9@45"]);
    // Before the first train, with a picked walk on the loop.
    const lead = [
      walk(0, 1, 2),
      walk(1, 2, 0),
      walk(2, 1, 0),
      ride(1, [
        [2, 10],
        [9, 20],
      ]),
    ];
    expect(search(lead, [{ kind: "walk", from: 1, to: 2, at: 10 * M }])).toEqual(["walk 0>1@8 walk 1>2@10 1:2>9@10"]);
  });
});

describe("bestConnections: passed stops and set-down-only stops", () => {
  // Origin: feature — McRAPTOR's rules one by one, 5728f24e (PR #142); data invented
  test("passed stops are listed as positions in the ride, those before boarding and after leaving not", () => {
    // Train 1 boarded at 0 (third call) and left at 9 (seventh), passing 5 before,
    // 6 between and 8 after; the stops stand a minute, so they have two points each.
    const [c] = found([
      ride(
        1,
        [
          [4, 0],
          [5, 3, 4],
          [0, 10, 11],
          [6, 13, 14],
          [3, 15, 16],
          [7, 18, 19],
          [9, 30, 31],
          [8, 35, 36],
          [2, 40],
        ],
        [1, 3, 7],
      ),
    ]);
    expect(c && show(c)).toBe("1:0>9@11");
    expect(rides(c).map((r) => r.passes)).toEqual([[1]]);
  });

  // Origin: feature — McRAPTOR's rules one by one, 5728f24e (PR #142); data invented
  test("passing a station is no being there", () => {
    // Train 1 passes 3 (cancelled there).
    const net = [
      ride(
        1,
        [
          [0, 10],
          [3, 15, 16],
          [9, 30],
        ],
        [1],
      ),
    ];
    expect(search(net)).toEqual(["1:0>9@10"]);
    expect(search(net, [{ kind: "station", station: 3 }])).toEqual([]);
  });
});

describe("bestConnections: runs of one train", () => {
  // Train 7 drawn as two runs meeting at 3 (its fourth call): 1, 2 (passed), 5
  // (set down only), 3 (where the first run ends, set down only there), then 6
  // (passed), 8 (set down only), 4, 9.
  const first = ride(
    7,
    [
      [1, 10],
      [2, 12, 13],
      [5, 15, 15],
      [3, 20],
    ],
    [1],
    0,
    [2, 3],
  );
  const second = ride(
    7,
    [
      [3, 22],
      [6, 24, 25],
      [8, 27, 27],
      [4, 28, 29],
      [9, 35],
    ],
    [1],
    3,
    [2],
  );

  // Origin: feature — McRAPTOR's rules one by one, 5728f24e (PR #142); data invented
  test("riding through where they meet is staying on: one ride, its calls and passed stops as the train's", () => {
    for (const net of [
      [first, second],
      [second, first],
    ]) {
      const [c] = found(net, [], { origin: 1 });
      expect(c && show(c)).toBe("7:1>9@10");
      expect(c?.changes).toBe(0);
      const [r] = rides(c);
      expect(
        r?.calls.map((k) => [k.station, k.arr === null ? null : k.arr / M, k.dep === null ? null : k.dep / M]),
      ).toEqual([
        [1, null, 10],
        [2, 12, 13],
        [5, 15, 15],
        [3, 20, 22],
        [6, 24, 25],
        [8, 27, 27],
        [4, 28, 29],
        [9, 35, null],
      ]);
      expect(r?.passes).toEqual([1, 4]);
    }
  });

  // Origin: feature — McRAPTOR's rules one by one, 5728f24e (PR #142); data invented
  test("boarded where they meet, though the first run sets down only there", () => {
    expect(search([first, second], [], { origin: 3 })).toEqual(["7:3>9@22"]);
  });

  // Origin: feature — McRAPTOR's rules one by one, 5728f24e (PR #142); data invented
  test("never boarded where either run sets down only or passes", () => {
    for (const origin of [2, 5, 6, 8]) expect([origin, search([first, second], [], { origin })]).toEqual([origin, []]);
    expect(search([first, second], [], { origin: 4 })).toEqual(["7:4>9@29"]);
  });
});

describe("bestConnections: picks", () => {
  // Origin: feature — McRAPTOR's rules one by one, 5728f24e (PR #142); data invented
  test("a station picked: called at", () => {
    // Train 1 direct is better; train 2 calls at 3.
    const net = [
      ride(1, [
        [0, 10],
        [9, 30],
      ]),
      ride(2, [
        [0, 5],
        [3, 10, 11],
        [9, 40],
      ]),
    ];
    expect(search(net)).toEqual(["1:0>9@10"]);
    expect(search(net, [{ kind: "station", station: 3 }])).toEqual(["2:0>9@5"]);
  });

  // Origin: feature — McRAPTOR's rules one by one, 5728f24e (PR #142); data invented
  test("a stay picked: standing at that station over that time", () => {
    // Direct trains only. Train 2 stands at 3 from 10 to 12; each of trains 1 (at 4
    // from 10 to 12), 3 (at 3 from 12 to 14) and 4 (at 3 from 8 to 9) is better but
    // doesn't stand at 3 at 11.
    const stays = ride(2, [
      [0, 5],
      [3, 10, 12],
      [9, 40],
    ]);
    const others = [
      ride(1, [
        [0, 8],
        [4, 10, 12],
        [9, 30],
      ]),
      ride(3, [
        [0, 9],
        [3, 12, 14],
        [9, 30],
      ]),
      ride(4, [
        [0, 7],
        [3, 8, 9],
        [9, 30],
      ]),
    ];
    // Changing between them may meet the pick too: only the direct ones are compared.
    const direct = (found: string[]): string[] => found.filter((c) => !c.includes(" "));
    for (const other of others) {
      // Without the pick the other is the best.
      expect(direct(search([stays, other]))).toEqual(search([other]));
      expect(direct(search([stays, other], [{ kind: "stay", station: 3, at: 11 * M }]))).toEqual(["2:0>9@5"]);
    }
  });

  // Origin: bug — McRAPTOR dropped what a picked stay on a missed change's wait needs, and let missed changes add up, 81164b62 (PR #142); data invented
  test("a stay picked on a missed change's wait: only the later arrival stands there then", () => {
    // Train 2 reaches 1 at 15, train 1 at 20; train 3 leaves at 18, so train 1 misses
    // it by 2 (a train waits) and stands at 1 from 18 to 20. Arriving at 15 waits 15 to 18.
    const net = [
      ride(2, [
        [0, 10],
        [1, 15],
      ]),
      ride(1, [
        [0, 10],
        [1, 20],
      ]),
      ride(3, [
        [1, 18],
        [9, 40],
      ]),
    ];
    expect(search(net)).toEqual(["2:0>1@10 3:1>9@18"]);
    expect(search(net, [{ kind: "stay", station: 1, at: 19 * M }])).toEqual(["1:0>1@10 3:1>9@18"]);
  });

  // Origin: bug — McRAPTOR pruning while a picked stay/walk is to come (slow hovers seen on Göteborg → Freiburg-Littenweiler), 0a3a5b18 (PR #142); data invented
  test("a stay picked where a walk leads: the later arrival walked there stands there then", () => {
    // Trains 1 and 2 reach 1 at 20 and 24, a 2-minute walk leads to 2, train 3 leaves
    // there at 24: walked from train 2 it is missed by 2 (a train waits), standing at 2
    // from 24 to 26; walked from train 1 one stands there from 22 to 24. The walks back
    // and to 3 make loops among the stations walked to 2 from (3 too far away to lead to
    // anything): finding them ends.
    const net = [
      ride(1, [
        [0, 10],
        [1, 20],
      ]),
      ride(2, [
        [0, 10],
        [1, 24],
      ]),
      walk(1, 2, 2),
      walk(2, 1, 2),
      walk(1, 3, 200),
      walk(3, 1, 200),
      ride(3, [
        [2, 24],
        [9, 40],
      ]),
    ];
    expect(search(net)).toEqual(["1:0>1@10 walk 1>2@20 3:2>9@24"]);
    expect(search(net, [{ kind: "stay", station: 2, at: 25 * M }])).toEqual(["2:0>1@10 walk 1>2@24 3:2>9@24"]);
  });

  // Origin: bug — McRAPTOR dropped what a picked stay on a missed change's wait needs, and let missed changes add up, 81164b62 (PR #142); data invented
  test("missed changes don't add up: a train is caught at most missedBy before the latest time reached", () => {
    // Train 1 reaches 1 at 20. Out and back on shuttles 2 (1 at 16 to 2 at 18) and 3 (2 at
    // 14 to 1 at 16) misses each change by 4, within 5, but would be back at 1 "at 16" to
    // catch train 4 at 12, 8 before arriving. Only train 5 at 25 is caught.
    const net = [
      ride(1, [
        [0, 10],
        [1, 20],
      ]),
      ride(2, [
        [1, 16],
        [2, 18],
      ]),
      ride(3, [
        [2, 14],
        [1, 16],
      ]),
      ride(4, [
        [1, 12],
        [9, 30],
      ]),
      ride(5, [
        [1, 25],
        [9, 40],
      ]),
    ];
    expect(search(net)).toEqual(["1:0>1@10 5:1>9@25"]);
    // Within the limit after the loop, the shuttles still do: train 4 at 16 is 4 behind.
    expect(
      search([
        ...net.slice(0, 3),
        ride(4, [
          [1, 16],
          [9, 30],
        ]),
      ]),
    ).toContain("1:0>1@10 4:1>9@16");
  });

  // Origin: feature — a change's buffer counts from the latest time reached, 6c12d8c0 (PR #142); data invented
  test("a change's buffer counts from the latest time reached: a loop doesn't make a missed change look less missed", () => {
    // Train 1 reaches 1 at 20; train 4 left at 16, missed by 4. Out and back on shuttles 2
    // (1 at 19 to 2 at 20) and 3 (2 at 18 to 1 at 19) is back "at 19", but train 4 is still
    // missed by 4, with two changes more: only the direct change is listed, with its buffer.
    const net = [
      ride(1, [
        [0, 10],
        [1, 20],
      ]),
      ride(2, [
        [1, 19],
        [2, 20],
      ]),
      ride(3, [
        [2, 18],
        [1, 19],
      ]),
      ride(4, [
        [1, 16],
        [9, 30],
      ]),
    ];
    const got = found(net);
    expect(got.map(show)).toEqual(["1:0>1@10 4:1>9@16"]);
    expect(got[0]?.slack).toBe(-4 * M);
  });

  // Origin: feature — McRAPTOR's rules one by one, 5728f24e (PR #142); data invented
  test("standing at the origin before the first train is no stay there", () => {
    const net = [
      ride(1, [
        [0, 10],
        [9, 30],
      ]),
    ];
    expect(search(net, [{ kind: "stay", station: 0, at: 10 * M }])).toEqual([]);
  });

  // Origin: feature — McRAPTOR's rules one by one, 5728f24e (PR #142); data invented
  test("a ride picked: that train between those two stops at those times", () => {
    const net = [
      ride(1, [
        [0, 10],
        [1, 20, 21],
        [9, 30],
      ]),
    ];
    const pick = { kind: "ride", trip: 1, from: 0, at: 10 * M, to: 1, until: 20 * M } as const;
    expect(search(net, [pick])).toEqual(["1:0>9@10"]);
    for (const other of [{ trip: 2 }, { from: 5 }, { at: 11 * M }, { to: 4 }, { until: 21 * M }])
      expect([other, search(net, [{ ...pick, ...other }])]).toEqual([other, []]);
  });

  // Origin: feature — McRAPTOR's rules one by one, 5728f24e (PR #142); data invented
  test("a walk picked: from that station to that one at that time", () => {
    const net = [
      ride(1, [
        [0, 10],
        [1, 20],
      ]),
      walk(1, 2, 5),
      ride(2, [
        [2, 30],
        [9, 40],
      ]),
    ];
    const pick = { kind: "walk", from: 1, to: 2, at: 20 * M } as const;
    expect(search(net, [pick])).toEqual(["1:0>1@10 walk 1>2@20 2:2>9@30"]);
    for (const other of [{ from: 5 }, { to: 4 }, { at: 21 * M }])
      expect([other, search(net, [{ ...pick, ...other }])]).toEqual([other, []]);
  });
});

describe("callsOf", () => {
  // Origin: feature — picks list the best connections through them, found in the page, b83b6dc0 (pre-PR, main); data invented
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

// ---------------------------------------------------------------- reference

/** Whether the whole connection `steps` meets `n`: the picks as the reference checks them. */
function meets(steps: readonly Step[], n: Need): boolean {
  switch (n.kind) {
    case "ride":
      return steps.some(
        (s) =>
          s.kind === "ride" &&
          s.trip === n.trip &&
          s.calls.some((c, k) => {
            const next = s.calls[k + 1];
            return c.station === n.from && c.dep === n.at && next?.station === n.to && next.arr === n.until;
          }),
      );
    case "walk":
      return steps.some((s) => s.kind === "walk" && s.from === n.from && s.to === n.to && s.start === n.at);
    case "station":
      return steps.some((s) =>
        s.kind === "walk"
          ? s.from === n.station || s.to === n.station
          : s.calls.some((c, k) => c.station === n.station && !s.passes.includes(k)),
      );
    case "stay":
      return presence(steps).some(([s, a, b]) => s === n.station && a <= n.at && n.at <= b);
  }
}

/**
 * Where and when a connection stays: in a train standing at a stop, and
 * between arriving somewhere (by train or on foot) and the next departure
 * from there; a missed change from the departure to the arrival.
 */
function presence(steps: readonly Step[]): [station: number, from: number, to: number][] {
  const out: [number, number, number][] = [];
  let here: [number, number] | null = null;
  for (const s of steps) {
    if (s.kind === "walk") {
      if (here) out.push([here[0], here[1], s.start]);
      here = [s.to, s.end];
      continue;
    }
    const first = s.calls[0],
      last = s.calls[s.calls.length - 1];
    if (!first || !last) continue;
    if (here && first.dep !== null) out.push([here[0], Math.min(here[1], first.dep), Math.max(here[1], first.dep)]);
    // Passing a stop (cancelled) is no standing there.
    s.calls.slice(1, -1).forEach((c, k) => {
      if (c.arr !== null && c.dep !== null && !s.passes.includes(k + 1)) out.push([c.station, c.arr, c.dep]);
    });
    here = last.arr === null ? null : [last.station, last.arr];
  }
  return out;
}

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
  // Origin: feature — a selection's fallbacks are the best connections from the change, b140f4cf (PR #146); data invented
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
 * Every connection by the four criteria's rules only, built without pruning
 * (but for the box's end: nothing arrives after it) and checked as a whole:
 * stations again, trains again, any number of them, walks after walks, but
 * never back to the origin (unless `backToOrigin`), and a change missed by at
 * most `missedBy` from the latest time reached (`looseValid`). At most `steps`
 * steps, so that it ends.
 */
function allConnections(pieces: Stretch[], l: Limits, backToOrigin = false, steps = 10): Step[][] {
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
    const rides = path.filter((s) => s.kind === "ride").length;
    if (at === l.destination || path.length >= steps) return;
    for (const w of walks.filter((w) => w.from === at))
      // Before the first train the time is open: from 0 on.
      if (rides === 0 || time + w.d <= l.end)
        grow([...path, { kind: "walk", from: at, to: w.to, start: time, end: time + w.d }], w.to, time + w.d);
    for (const run of runs)
      run.calls.forEach((b, i) => {
        if (b.station !== at || b.dep === null || (rides > 0 && b.dep < time - l.missedBy)) return;
        for (let j = i + 1; j < run.calls.length; j++) {
          const a = run.calls[j];
          if (a === undefined || a.arr === null || a.arr > l.end) break;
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
    return looseValid(fixed, l, backToOrigin) ? [fixed] : [];
  });
}

/** `valid`, but stations again, trains again too; walks after walks, never to the origin (unless `backToOrigin`); within the box. */
function looseValid(path: Step[], l: Limits, backToOrigin = false): boolean {
  const rides = path.filter((s) => s.kind === "ride");
  const first = rides[0];
  if (!first) return false;
  const lead = path.slice(0, path.indexOf(first)).reduce((d, s) => d + (s.kind === "walk" ? s.end - s.start : 0), 0);
  const leave = (first.calls[0]?.dep ?? 0) - lead;
  // Every arrival on the way: at each call ridden to, at each walk's end.
  const arrivals = path.flatMap((s) => (s.kind === "walk" ? [s.end] : s.calls.slice(1).map((c) => c.arr ?? Infinity)));
  // Walks before the first train one after another from when it leaves, none to the destination.
  let ready = leave;
  for (const s of path.slice(0, path.indexOf(first))) {
    if (s.kind !== "walk" || s.start !== ready || s.to === l.destination) return false;
    ready = s.end;
  }
  if (!backToOrigin && path.some((s) => s.kind === "walk" && s.to === l.origin)) return false;
  // Back at the origin, walks only from there on are still no connection (a pointless train before them).
  const back = path.map((s) => (s.kind === "walk" ? s.to : s.calls[s.calls.length - 1]?.station)).lastIndexOf(l.origin);
  if (!path.slice(back + 1).some((s) => s.kind === "ride")) return false;
  // After the first train is boarded, nothing comes back to the origin, passing or stopping.
  const later = path
    .slice(path.indexOf(first))
    .flatMap((s) => (s.kind === "walk" ? [s.to] : s.calls.slice(1).map((c) => c.station)));
  return (
    leave >= l.start &&
    arrivals.every((t) => t <= l.end) &&
    (backToOrigin || !later.includes(l.origin)) &&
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
 * A whole path's departure (a walk before the first train counts), arrival, changes and buffer,
 * the buffer from the latest time reached (as McRAPTOR counts it).
 */
function keyOfPath(p: Step[]): Key {
  const firstRide = p.findIndex((s) => s.kind === "ride");
  const r0 = p[firstRide];
  const lead = p.slice(0, firstRide).reduce((d, s) => d + (s.kind === "walk" ? s.end - s.start : 0), 0);
  const last = p[p.length - 1];
  const rides = p.filter((s) => s.kind === "ride").length;
  return {
    dep: (r0?.kind === "ride" ? (r0.calls[0]?.dep ?? 0) : 0) - lead,
    arr: last?.kind === "walk" ? last.end : (last?.calls[last.calls.length - 1]?.arr ?? 0),
    changes: rides - 1,
    slack: rides > 1 ? Math.min(0 - behindOf(p), ENOUGH_BUFFER) : ENOUGH_BUFFER,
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

/** A random box: from 0 to 40, ending tight (20 to 100 minutes on), or late. */
function randomBox(rnd: (n: number) => number): Limits {
  const start = rnd(40) * M;
  const end = rnd(3) === 0 ? 1000 * M : start + (20 + rnd(80)) * M;
  return limits({ destination: 6, start, end, missedBy: 3 * M });
}

describe("bestConnections on random networks", () => {
  // Origin: property — McRAPTOR's best by the four criteria through picks against brute-force enumeration, 66080131 (PR #142)
  test("the best by the four criteria passing the picks: every such key, each by a connection that has it", () => {
    let withPicks = 0;
    for (let seed = 1; seed <= 2000; seed++) {
      const rnd = random(seed);
      const pieces = randomNet(rnd, 8);
      const l = randomBox(rnd);
      const every = allConnections(pieces, l);
      const needs = randomNeeds(rnd, every);
      if (needs.length && every.length > 1) withPicks++;
      // Also only those boarding a train right at the origin: the best of them, though one walking first beats them.
      for (const rideFirst of [false, true]) {
        const all = rideFirst ? every.filter((p) => p[0]?.kind === "ride") : every;
        const passing = all.filter((p) => needs.every((n) => meets(p, n)));
        const best = passing.filter((p) => !passing.some((q) => beaten(keyOfPath(q), keyOfPath(p))));
        const expected = [...new Set(best.map((p) => JSON.stringify(keyOfPath(p))))].sort();
        const got = bestConnections(
          pieces,
          pieces.map((_, i) => i),
          l,
          needs,
          { rideFirst },
        );
        // Ties may come as one of them: the keys are what must match.
        const keys = [...new Set(got.map((c) => JSON.stringify(keyOfPath(c.steps))))].sort();
        expect([seed, rideFirst, keys]).toEqual([seed, rideFirst, expected]);
        // Each is a whole connection by the rules, passing the picks, and says what it is.
        for (const c of got) {
          expect([seed, looseValid(c.steps, l), needs.every((n) => meets(c.steps, n))]).toEqual([seed, true, true]);
          expect([seed, !rideFirst || c.steps[0]?.kind === "ride"]).toEqual([seed, true]);
          const k = keyOfPath(c.steps);
          const slack = c.slack === null ? ENOUGH_BUFFER : Math.min(c.slack, ENOUGH_BUFFER);
          expect([seed, c.departure, c.arrival, c.changes, slack]).toEqual([seed, k.dep, k.arr, k.changes, k.slack]);
        }
      }
    }
    expect(withPicks).toBeGreaterThan(300);
  });

  // Never back to the origin is not pruning only: a missed change back at the origin catches a
  // train that left it before the box's start (below); and walks only from the origin on, after
  // a train out and back, would be a connection (`looseValid` keeps that out with the rule off).
  const bestKeys = (paths: Step[][]): string[] => {
    const best = paths.filter((p) => !paths.some((q) => beaten(keyOfPath(q), keyOfPath(p))));
    return [...new Set(best.map((p) => JSON.stringify(keyOfPath(p))))].sort();
  };

  // Origin: feature — the page searches the time box (no change missed, never back to the origin), 022fd71a (PR #148); data invented
  test("with no change missed, never back to the origin only prunes: without picks, the same best keys without it", () => {
    for (let seed = 1; seed <= 2000; seed++) {
      const rnd = random(seed);
      const pieces = randomNet(rnd, 8);
      const l = { ...randomBox(rnd), missedBy: 0 };
      expect([seed, bestKeys(allConnections(pieces, l, true))]).toEqual([seed, bestKeys(allConnections(pieces, l))]);
    }
  });

  // Origin: feature — the page searches the time box (no change missed, never back to the origin), 022fd71a (PR #148); data invented
  test("never back to the origin: a change missed there doesn't catch a train that left before the box's start", () => {
    // The box starts at 10: train 1 out to 1 by 11, a minute's walk back to 0 (at 12), train 2
    // left at 8, missed by 4.
    const net = [
      ride(1, [
        [0, 10],
        [1, 11],
      ]),
      walk(1, 0, 1),
      ride(2, [
        [0, 8],
        [9, 30],
      ]),
    ];
    const l = limits({ start: 10 * M });
    expect(search(net, [], l)).toEqual([]);
    // Without the rule it would be the one connection.
    expect(bestKeys(allConnections(net, l, true))).toEqual([
      JSON.stringify({ dep: 10 * M, arr: 30 * M, changes: 1, slack: -4 * M }),
    ]);
  });
});
