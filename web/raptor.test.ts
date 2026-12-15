import { describe, expect, test } from "vitest";
import {
  type Call,
  type Connection,
  ENOUGH_BUFFER,
  type Limits,
  type Need,
  type Step,
  type Stretch,
  alightAt,
  boardAt,
  callsOf,
} from "./model";
import { connectionOdds, oddsOfRisk, riskOf } from "./odds";
import { beats, bestConnections, strengths } from "./raptor";
import { item } from "./util";

// Times are minutes, in the data ms.
const M = 60e3;
/**
 * A train: [station, minute] boards or alights, [station, arrival, departure] stops between;
 * `cancelled`: positions in `calls` of stops it passes without stopping; `from`: the
 * position of its first call in the train's calls; `setdowns`: positions in `calls` of
 * stops it has no departure at, given as [station, arrival, arrival] (drawn so); `rules`:
 * positions in `calls` of stops passengers may not board it at, or leave it at.
 */
function ride(
  trip: number,
  calls: ([number, number] | [number, number, number])[],
  cancelled: number[] = [],
  from = 0,
  setdowns: number[] = [],
  rules: { noBoard?: number[]; noAlight?: number[] } = {},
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
    noBoard: (rules.noBoard ?? []).map(first),
    noAlight: (rules.noAlight ?? []).map(first),
    span: [from, from + calls.length - 1],
    // Where its first call is the train's first, it starts there.
    starts: from === 0,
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
  noBoard: [],
  noAlight: [],
  span: null,
  starts: false,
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
  restricted: true,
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
  // Origin: feature — the page's search within a time box, not a window, 027e6bb (PR #148); data invented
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

  // Origin: feature — the page's search within a time box, not a window, 027e6bb (PR #148); data invented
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

  // Origin: feature — the chance that all changes work as a criterion (the user, 15 Dec 2026):
  // two tight changes are worse than one tight and one long, which the worst buffer can't tell;
  // data invented
  test("of connections alike but for their changes, the one likelier to make them is listed", () => {
    // Train 1 reaches 1 at 20; on by train 2 (23) to 2 and train 3 (43) to 9, or by train 4
    // (23) to 3 and train 5 (55) to 9: both arrive at 60, with two changes, the worst of 3.
    const net = [
      ride(1, [
        [0, 10],
        [1, 20],
      ]),
      ride(2, [
        [1, 23],
        [2, 40],
      ]),
      ride(3, [
        [2, 43],
        [9, 60],
      ]),
      ride(4, [
        [1, 23],
        [3, 25],
      ]),
      ride(5, [
        [3, 55],
        [9, 60],
      ]),
    ];
    expect(search(net)).toEqual(["1:0>1@10 4:1>3@23 5:3>9@55"]);
    // Trains 2 and 3 a minute later (4 to change at 1 and at 2): the worst buffer is the bigger
    // that way, the chance the smaller (1 to spare twice, against 0 and 27): both listed.
    const later = [
      ...net.filter((p) => p.trip !== 2 && p.trip !== 3),
      ride(2, [
        [1, 24],
        [2, 40],
      ]),
      ride(3, [
        [2, 44],
        [9, 60],
      ]),
    ];
    expect(search(later)).toEqual(["1:0>1@10 4:1>3@23 5:3>9@55", "1:0>1@10 2:1>2@24 3:2>9@44"]);
  });

  // Origin: feature — the time needed to change trains is the page's setting (the user, 15 Dec
  // 2026), the chance counted from it; data invented
  test("the time needed to change trains: the chance counts from it, or from a walk's end if later", () => {
    // Train 1 reaches 1 at 20; train 2 leaves 1 at 26, train 3 leaves 2, a 4-minute walk away,
    // at 27; both reach 9 at 40. With 3 minutes to change: 3 to spare onto train 2, 3 onto
    // train 3 (from the walk's end), whose buffer is the worse (3 after the walk, 6 at 1):
    // train 2 alone. With 6 minutes: none to spare onto train 2, 1 onto train 3: both.
    const net = [
      ride(1, [
        [0, 10],
        [1, 20],
      ]),
      ride(2, [
        [1, 26],
        [9, 40],
      ]),
      walk(1, 2, 4),
      ride(3, [
        [2, 27],
        [9, 40],
      ]),
    ];
    expect(search(net)).toEqual(["1:0>1@10 2:1>9@26"]);
    expect(search(net, [], { minTransfer: 6 * M })).toEqual(["1:0>1@10 2:1>9@26", "1:0>1@10 walk 1>2@20 3:2>9@27"]);
  });

  // Origin: mutant — kills `Math.max(a.now, arr)` → `Math.min` where a label's readiness is set on
  // arrival (Stryker on PR #174); data invented: no recorded search has a missed change onto a train
  // arriving before the latest time reached. Point: the time to spare counts from the latest time
  // reached, not from such an arrival.
  test("after a missed change onto a train arriving before the latest time reached, the next change counts from that time", () => {
    // Train 1 reaches 1 at 20; train 2 left there at 18 (missed by 2) and reaches 2 at 19, before
    // 20; train 3 leaves 2 at 21. No time needed to change: 2 short onto train 2, 1 to spare onto 3.
    const net = [
      ride(1, [
        [0, 10],
        [1, 20],
      ]),
      ride(2, [
        [1, 18],
        [2, 19],
      ]),
      ride(3, [
        [2, 21],
        [9, 30],
      ]),
    ];
    const list = found(net, [], { minTransfer: 0 });
    expect(list.map(show)).toEqual(["1:0>1@10 2:1>2@18 3:2>9@21"]);
    expect(list[0]?.odds).toBe(oddsOfRisk(riskOf(-2 * M, true) + riskOf(1 * M, true)));
  });

  // Origin: feature — the page's search within a time box, not a window, 027e6bb (PR #148); data invented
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

  // Origin: feature — McRAPTOR's rules one by one, 091fc77 (PR #142); data invented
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

  // Origin: feature — McRAPTOR's rules one by one, 091fc77 (PR #142); data invented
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

  // Origin: feature — McRAPTOR's rules one by one, 091fc77 (PR #142); data invented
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

  // Origin: feature — McRAPTOR's rules one by one, 091fc77 (PR #142); data invented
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

  // Origin: feature — the page's search within a time box, not a window, 027e6bb (PR #148); data invented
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

  // Origin: feature — McRAPTOR follows a walk with a walk as the server draws them, 4c64e88 (PR #144); data invented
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

  // Origin: feature — McRAPTOR's rules one by one, 091fc77 (PR #142); data invented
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

  test("back on plan: the plan itself stays next to a later one meeting it further on", () => {
    // Origin: feature — back on plan as a fallback criterion, decided with the user, 2910f79; data invented.
    // The plan: train 1 from 0 at 10 to 2, train 5 from 2 at 20 through 3 (30) to 9 (40). Train 6
    // to 3 leaves later and boards train 5 there with as much time: on the four criteria it
    // beats the plan. Back on plan the plan is since it leaves (10), train 6 to it since train 5
    // reaches 3 (30), as train 7 to it; train 2 never.
    const net = [
      ride(1, [
        [0, 10],
        [2, 15],
      ]),
      ride(5, [
        [2, 20],
        [3, 30, 30],
        [9, 40],
      ]),
      ride(6, [
        [0, 12],
        [3, 25],
      ]),
      ride(7, [
        [0, 26],
        [3, 28],
      ]),
      ride(2, [
        [0, 12],
        [9, 50],
      ]),
    ];
    const leg = (k: number): Step => ({
      kind: "ride",
      trip: k,
      calls: callsOf(item(net, k === 1 ? 0 : 1).raw),
      passes: [],
      setdowns: [],
      starts: false,
    });
    const back = bestConnections(
      net,
      net.map((_, i) => i),
      limits(),
      [],
      { plan: [leg(1), leg(5)] },
    );
    expect(back.map((c) => [show(c), c.back && [c.back.since / M, c.back.step]])).toEqual([
      ["7:0>3@26 5:3>9@30", [30, 1]],
      ["6:0>3@12 5:3>9@30", [30, 1]],
      ["2:0>9@12", undefined],
      ["1:0>2@10 5:2>9@20", [10, 0]],
    ]);
    // Without it, the plan is beaten.
    expect(search(net)).toEqual(["7:0>3@26 5:3>9@30", "6:0>3@12 5:3>9@30", "2:0>9@12"]);
  });

  /** The connections with `plan` over `net`, each with since when and from which step it is back on it. */
  const withPlan = (net: Stretch[], plan: Step[]): [string, number[] | undefined][] =>
    bestConnections(
      net,
      net.map((_, i) => i),
      limits(),
      [],
      { plan },
    ).map((c) => [show(c), c.back && [c.back.since / M, c.back.step]]);
  /** The ride of `piece`'s train from its call `from` to its call `to`. */
  const legOf = (piece: Stretch, from: number, to: number): Step => ({
    kind: "ride",
    trip: piece.trip ?? -1,
    calls: callsOf(piece.raw).slice(from, to + 1),
    passes: [],
    setdowns: [],
    starts: false,
  });

  test("back on plan: the plan's calls are told apart by station and time", () => {
    // Origin: mutant — kills `c.station === a.station → true`, `c.arr === b.arr → true` in
    // bestConnections' legs (CI on PR #146), 2910f79; data invented. The plan: train 1 from 0 at 10 to 2
    // (15), train 5 from 2 at 20 to 9 (40). Train 5 calls at 2 before (at 5) and starts at 9 (at
    // 3): the plan boards and leaves it at the later calls, and is back on itself from the start.
    const one = ride(1, [
      [0, 10],
      [2, 15],
    ]);
    const loop = ride(5, [
      [9, 3],
      [2, 5, 5],
      [3, 10, 10],
      [2, 18, 20],
      [9, 40],
    ]);
    expect(withPlan([one, loop], [legOf(one, 0, 1), legOf(loop, 3, 4)])).toEqual([["1:0>2@10 5:2>9@20", [10, 0]]]);
    // Origin: mutant — kills `c.station === a.station && c.dep === a.dep → c.dep === a.dep` (and
    // `||`), `c.station === b.station && c.arr === b.arr → c.arr === b.arr` (and `||`) there (CI
    // on PR #146), 2910f79; data invented. Train 5 takes no time from 3 to 2 and from 4 to 9 (squeezed
    // live times): train 6 to 3 for it is back since train 5 is at 2 (20), not since it is at 3.
    const squeezed = ride(5, [
      [3, 20],
      [2, 20, 20],
      [4, 40, 40],
      [9, 40],
    ]);
    const six = ride(6, [
      [0, 12],
      [3, 14],
    ]);
    expect(withPlan([one, squeezed, six], [legOf(one, 0, 1), legOf(squeezed, 1, 3)])).toEqual([
      ["6:0>3@12 5:3>9@20", [20, 1]],
      ["1:0>2@10 5:2>9@20", [10, 0]],
    ]);
  });

  test("back on plan: another train with the plan's times is not the plan's", () => {
    // Origin: mutant — kills `s.trip !== run.trip → false` in bestConnections' legs (CI on PR
    // #146), 2910f79; data invented. Train 8 runs as train 5 from 2 (20) to 9 (40), from 3 (18) on:
    // train 6 to it is never back on the plan.
    const one = ride(1, [
      [0, 10],
      [2, 15],
    ]);
    const five = ride(5, [
      [2, 20],
      [9, 40],
    ]);
    const net = [
      one,
      five,
      ride(6, [
        [0, 12],
        [3, 16],
      ]),
      ride(8, [
        [3, 18],
        [2, 19, 20],
        [9, 40],
      ]),
    ];
    // Changing to train 5 at 2 is back on it since train 8 is there (19). Train 8 itself from
    // 2, never back on the plan, stays: passing through, it may be late too, so the change onto
    // it works more likely than onto train 5, which starts there.
    expect(withPlan(net, [legOf(one, 0, 1), legOf(five, 0, 1)])).toEqual([
      ["6:0>3@12 8:3>9@18", undefined],
      ["6:0>3@12 8:3>2@18 5:2>9@20", [19, 2]],
      ["1:0>2@10 5:2>9@20", [10, 0]],
      ["1:0>2@10 8:2>9@20", undefined],
    ]);
  });

  test("back on plan by walks before the first train: only at the plan's walk when it sets off, once the departure is fixed", () => {
    // Origin: mutant — kills `out + (l.back?.arr ?? 0) → out - …` in bestConnections (CI on PR
    // #146), 2910f79; data invented. The plan: train 1 to 1, the walk to 2, train 2 at 30 to 9. From 0,
    // walking to 1 (3m) and the plan's walk on (2m) for train 2 leaves at 25: at 1 at 28 (at 22
    // with the mutant, in time for a walk at 26).
    const two = ride(2, [
      [2, 30],
      [9, 40],
    ]);
    const withOne = (at: number): [string, number[] | undefined][] => {
      const one = ride(1, [
        [5, 0],
        [1, at],
      ]);
      const plan: Step[] = [
        legOf(one, 0, 1),
        { kind: "walk", from: 1, to: 2, start: at * M, end: (at + 2) * M },
        legOf(two, 0, 1),
      ];
      return withPlan([one, walk(0, 1, 3), walk(1, 2, 2), two], plan);
    };
    // Train 1 at 1 at 28: the plan walks on as the connection gets there, back since 28 from
    // that walk.
    expect(withOne(28)).toEqual([["walk 0>1@25 walk 1>2@28 2:2>9@30", [28, 1]]]);
    // Origin: bug — a plan's final walk counted as back on plan at any time, hunter review
    // round 851 on PR #146, 2910f79; data invented. Train 1 at 1 at 26: the plan walks on before the
    // connection gets there, so it is back on train 2 only, since it leaves (30).
    expect(withOne(26)).toEqual([["walk 0>1@25 walk 1>2@28 2:2>9@30", [30, 2]]]);
  });

  test("back on plan by a walk of the plan only if at its start when the plan sets off on it", () => {
    // Origin: bug — a plan's final walk counted as back on plan at any time, hunter review
    // round 851 on PR #146, 2910f79; data invented. The plan: train 1 from 0 at 10 to 1 (20), the walk to
    // 9 (5m). Train 2 gets to 1 at 21, after the plan walked on: not back, beaten by train 4
    // (later, landing earlier). Train 3 gets to 1 at 20, as the plan walks on: back since 20.
    const one = ride(1, [
      [0, 10],
      [1, 20],
    ]);
    const late = ride(2, [
      [0, 11],
      [1, 21],
    ]);
    const plan: Step[] = [legOf(one, 0, 1), { kind: "walk", from: 1, to: 9, start: 20 * M, end: 25 * M }];
    const four = ride(4, [
      [0, 12],
      [9, 24],
    ]);
    expect(withPlan([one, walk(1, 9, 5), late, four], plan)).toEqual([
      ["4:0>9@12", undefined],
      ["1:0>1@10 walk 1>9@20", [10, 0]],
    ]);
    const three = ride(3, [
      [0, 12],
      [1, 20],
    ]);
    expect(withPlan([one, walk(1, 9, 5), late, three], plan)).toEqual([
      ["3:0>1@12 walk 1>9@20", [20, 1]],
      ["1:0>1@10 walk 1>9@20", [10, 0]],
    ]);
    // A walk between two trains of the plan alike: train 2 at 1 after the plan walked on to 2 is
    // back on plan on train 5, since it gets to 2 (26).
    const five = ride(5, [
      [2, 30],
      [9, 40],
    ]);
    const between: Step[] = [
      legOf(one, 0, 1),
      { kind: "walk", from: 1, to: 2, start: 20 * M, end: 25 * M },
      legOf(five, 0, 1),
    ];
    expect(withPlan([one, walk(1, 2, 5), five, late], between)).toEqual([
      ["2:0>1@11 walk 1>2@21 5:2>9@30", [26, 2]],
      ["1:0>1@10 walk 1>2@20 5:2>9@30", [10, 0]],
    ]);
  });
});

describe("bestConnections: walks on from walks", () => {
  // Origin: feature — McRAPTOR follows a walk with a walk as the server draws them, 4c64e88 (PR #144); data invented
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

  // Origin: feature — McRAPTOR follows a walk with a walk as the server draws them, 4c64e88 (PR #144); data invented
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

  // Origin: feature — McRAPTOR follows a walk with a walk as the server draws them, 4c64e88 (PR #144); data invented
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

  // Origin: feature — McRAPTOR follows a walk with a walk as the server draws them, 4c64e88 (PR #144); data invented
  test("walks only are no connection, over several footpaths too", () => {
    expect(search([walk(0, 9, 5)])).toEqual([]);
    expect(search([walk(0, 1, 2), walk(1, 2, 3), walk(2, 9, 4)])).toEqual([]);
  });

  // Origin: feature — McRAPTOR follows a walk with a walk as the server draws them, 4c64e88 (PR #144); data invented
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

  // Origin: feature — a connection may come back to where its first train is boarded after a walk from the origin, as the server does, 4c64e88 (PR #144); data invented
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

  // Origin: feature — McRAPTOR follows a walk with a walk as the server draws them, 4c64e88 (PR #144); data invented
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

  // Origin: feature — McRAPTOR follows a walk with a walk as the server draws them, 4c64e88 (PR #144); data invented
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

  // Origin: feature — the page's search within a time box, not a window, 027e6bb (PR #148); data invented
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

  // Origin: feature — McRAPTOR follows a walk with a walk as the server draws them, 4c64e88 (PR #144); data invented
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

  // Origin: feature — McRAPTOR follows a walk with a walk as the server draws them, 4c64e88 (PR #144); data invented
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

  // Origin: feature — McRAPTOR follows a walk with a walk as the server draws them, 4c64e88 (PR #144); data invented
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
  // Origin: feature — McRAPTOR's rules one by one, 091fc77 (PR #142); data invented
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

  // Origin: feature — McRAPTOR's rules one by one, 091fc77 (PR #142); data invented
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

  // Origin: feature — McRAPTOR's rules one by one, 091fc77 (PR #142); data invented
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

  // Origin: feature — McRAPTOR's rules one by one, 091fc77 (PR #142); data invented
  test("boarded where they meet, though the first run sets down only there", () => {
    expect(search([first, second], [], { origin: 3 })).toEqual(["7:3>9@22"]);
  });

  // Origin: feature — McRAPTOR's rules one by one, 091fc77 (PR #142); data invented
  test("never boarded where either run sets down only or passes", () => {
    for (const origin of [2, 5, 6, 8]) expect([origin, search([first, second], [], { origin })]).toEqual([origin, []]);
    expect(search([first, second], [], { origin: 4 })).toEqual(["7:4>9@29"]);
  });
});

describe("bestConnections: boarding and alighting restrictions", () => {
  // Origin: recorded — Snälltåget's night train from Stockholm (Entur's ServiceJourney
  // fae5d39f), Transitous departures at Lund C for 21 Dec 2026 (queried 4 Dec 2026), minutes
  // UTC from 21 Dec: Lund C (1) 20:15 boarding only, Malmö C (2) 20:30/20:55 neither,
  // København syd (3) 21:33/21:37, Hamburg Hbf (4) 04:05/04:09 and Berlin Hbf (9) 06:51
  // alighting only. (Entur's journey e14b9d82 from Malmö C, a train of its own, may be boarded
  // at Hamburg Hbf for Berlin.)
  const nt = (from = 0, calls = [0, 1, 2, 3, 4]): Stretch => {
    const all: [number, number, number][] = [
      [1, 1215, 1215],
      [2, 1230, 1255],
      [3, 1293, 1297],
      [4, 1685, 1689],
      [9, 1851, 1851],
    ];
    const picked = calls.map((k): [number, number] | [number, number, number] => {
      const [s, a, d] = all[k] ?? [0, 0, 0];
      return k === calls[0] ? [s, d] : k === calls[calls.length - 1] ? [s, a] : [s, a, d];
    });
    const at = (ks: number[]): number[] => ks.flatMap((k) => (calls.includes(k) ? [calls.indexOf(k)] : []));
    return ride(5, picked, [], from, [], { noBoard: at([1, 2, 3, 4]), noAlight: at([0, 1]) });
  };
  // Leaving at `at`: the box from then until after Berlin.
  const window = (origin: number, at: number): Partial<Limits> => ({ origin, start: at * M, end: 2000 * M });

  test("the train from Stockholm is not boarded at Hamburg for Berlin, unless the switch is off", () => {
    expect(search([nt()], [], window(4, 1689))).toEqual([]);
    expect(search([nt()], [], { ...window(4, 1689), restricted: false })).toEqual(["5:4>9@1689"]);
  });

  test("nor boarded or left at Malmö C, but ridden through it", () => {
    for (const [origin, destination, at] of [
      [1, 2, 1215],
      [2, 3, 1255],
    ] as const) {
      const over = { ...window(origin, at), destination };
      expect(search([nt()], [], over)).toEqual([]);
      expect(search([nt()], [], { ...over, restricted: false })).toEqual([
        `5:${String(origin)}>${String(destination)}@${String(at)}`,
      ]);
    }
    expect(search([nt()], [], { ...window(1, 1215), destination: 3 })).toEqual(["5:1>3@1215"]);
  });

  test("where two runs of it meet, either run's rules hold there", () => {
    // The network splits it at Malmö C: Lund C → Malmö C, and Malmö C → Berlin.
    const runs = [nt(0, [0, 1]), nt(1, [1, 2, 3, 4])];
    expect(search(runs, [], { ...window(1, 1215), destination: 2 })).toEqual([]);
    expect(search(runs, [], { ...window(2, 1255), destination: 3 })).toEqual([]);
    expect(search(runs, [], { ...window(1, 1215), destination: 3 })).toEqual(["5:1>3@1215"]);
    expect(search(runs, [], { ...window(2, 1255), destination: 3, restricted: false })).toEqual(["5:2>3@1255"]);
  });

  test("an ICE northwards is not boarded at Hamburg-Harburg for Hamburg Hbf", () => {
    // Origin: recorded — IRIS plan boards of Hamburg-Harburg (1) and Hamburg Hbf (9), 24 Oct
    // 2026 (queried 24 Oct 2026), minutes in Berlin time: ICE 686 10:44/10:46, its departure
    // hidden (`hi="1"`), at Hbf 10:57; RE 14508 10:43, at Hbf 10:56.
    const net = [
      ride(
        686,
        [
          [1, 644, 646],
          [9, 657],
        ],
        [],
        0,
        [],
        { noBoard: [0] },
      ),
      ride(14508, [
        [1, 643],
        [9, 656],
      ]),
    ];
    const over = { origin: 1, start: 640 * M, end: 700 * M };
    expect(search(net, [], over)).toEqual(["14508:1>9@643"]);
    expect(search(net, [], { ...over, restricted: false })).toEqual(["686:1>9@646", "14508:1>9@643"]);
  });
});

describe("bestConnections: picks", () => {
  // Origin: feature — McRAPTOR's rules one by one, 091fc77 (PR #142); data invented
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

  // Origin: feature — McRAPTOR's rules one by one, 091fc77 (PR #142); data invented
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

  // Origin: bug — McRAPTOR dropped what a picked stay on a missed change's wait needs, and let missed changes add up, 091fc77 (PR #142); data invented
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

  // Origin: bug — McRAPTOR pruning while a picked stay/walk is to come (slow hovers seen on Göteborg → Freiburg-Littenweiler), 091fc77 (PR #142); data invented
  test("a stay picked where a walk leads: the later arrival walked there stands there then", () => {
    // Trains 1 and 2 reach 1 at 21 and 24, a 2-minute walk leads to 2, train 3 leaves
    // there at 24: walked from train 2 it is missed by 2 (a train waits), standing at 2
    // from 24 to 26; walked from train 1 one stands there from 23 to 24. The walks back
    // and to 3 make loops among the stations walked to 2 from (3 too far away to lead to
    // anything): finding them ends. (With train 1 at 20, walking to 2, back and to 2 again
    // by 26 would miss train 3 by as much, but ready a minute earlier, 3 to change after
    // train 2: the likelier change.)
    const net = [
      ride(1, [
        [0, 10],
        [1, 21],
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
    expect(search(net)).toEqual(["1:0>1@10 walk 1>2@21 3:2>9@24"]);
    expect(search(net, [{ kind: "stay", station: 2, at: 25 * M }])).toEqual(["2:0>1@10 walk 1>2@24 3:2>9@24"]);
  });

  // Origin: bug — McRAPTOR dropped what a picked stay on a missed change's wait needs, and let missed changes add up, 091fc77 (PR #142); data invented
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

  // Origin: feature — a change's buffer counts from the latest time reached, 091fc77 (PR #142); data invented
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

  // Origin: feature — McRAPTOR's rules one by one, 091fc77 (PR #142); data invented
  test("standing at the origin before the first train is no stay there", () => {
    const net = [
      ride(1, [
        [0, 10],
        [9, 30],
      ]),
    ];
    expect(search(net, [{ kind: "stay", station: 0, at: 10 * M }])).toEqual([]);
  });

  // Origin: feature — McRAPTOR's rules one by one, 091fc77 (PR #142); data invented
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

  // Origin: feature — McRAPTOR's rules one by one, 091fc77 (PR #142); data invented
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

// Origin: bug — a tie of a listed connection, found through a pick, was labelled "beaten overall", hunter review round 820 on PR #142, 4d9e0c0; data invented
test("a tie of a listed connection, found through a pick, is beaten by no listed connection; a worse one is", () => {
  // Train 1 from 0, or a walk to 1 and train 2: both leave at 10, at 5 by 20, train 3 to 9. With
  // no path rule but never back to the origin, the list keeps both (ties all kept).
  const net = [
    ride(1, [
      [0, 10],
      [5, 20],
    ]),
    walk(0, 1, 5),
    ride(2, [
      [1, 15],
      [5, 20],
    ]),
    ride(3, [
      [5, 25],
      [9, 40],
    ]),
    ride(4, [
      [1, 15],
      [5, 22],
    ]),
  ];
  const listed = found(net);
  expect(listed.map(show).sort()).toEqual(["1:0>5@10 3:5>9@25", "walk 0>1@10 2:1>5@15 3:5>9@25"]);
  const throughOne = found(net, [{ kind: "stay", station: 1, at: 15 * M }]);
  expect(throughOne.map(show)).toEqual(["walk 0>1@10 2:1>5@15 3:5>9@25"]);
  const [tie] = throughOne;
  expect(tie !== undefined && listed.some((l) => beats(l, tie))).toBe(false);
  // Train 4 gets to 5 later: a smaller buffer at the change.
  const worse = found(net, [{ kind: "ride", trip: 4, from: 1, at: 15 * M, to: 5, until: 22 * M }]);
  expect(worse.map(show)).toEqual(["walk 0>1@10 4:1>5@15 3:5>9@25"]);
  const [beaten] = worse;
  expect(beaten !== undefined && listed.some((l) => beats(l, beaten))).toBe(true);
});

// Origin: mutant — kills each criterion's comparison replaced by `true` and `odds >=` by `>` in `beats` (Stryker on PR #174, when the chance joined it); data invented: only keys matter, one criterion worse at a time
test("beats: better in one criterion and worse in none; worse in any one, not", () => {
  const base: Connection = { steps: [], departure: 10 * M, arrival: 60 * M, changes: 1, slack: 5 * M, odds: 0.5 };
  // Better by the chance alone: beats; equal odds and better elsewhere too.
  expect(beats({ ...base, odds: 0.6 }, base)).toBe(true);
  expect(beats({ ...base, arrival: 59 * M }, base)).toBe(true);
  // Better by the chance, worse by one other: no.
  const better = { ...base, odds: 0.6 };
  expect([
    beats({ ...better, departure: 9 * M }, base),
    beats({ ...better, arrival: 61 * M }, base),
    beats({ ...better, changes: 2 }, base),
    beats({ ...better, slack: 4 * M }, base),
    beats({ ...base, arrival: 59 * M, odds: 0.4 }, base),
  ]).toEqual([false, false, false, false, false]);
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
      setdowns: [],
      starts: false,
      calls: [
        { station: 5, arr: null, dep: 10 },
        { station: 6, arr: 20, dep: 22 },
        { station: 7, arr: 30, dep: null },
      ],
    },
  ];
  // Origin: feature — a selection's fallbacks are the best connections from the change, 2910f79 (PR #146); data invented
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
        setdowns: [],
        starts: false,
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
        [],
        // Starting there or passing through: a change onto it counts the one or the other way.
        rnd(2),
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
    p.kind === "ride" && p.trip !== null ? [{ trip: p.trip, starts: p.starts, calls: callsOf(p.raw) }] : [],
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
            [
              ...path,
              {
                kind: "ride",
                trip: run.trip,
                calls: run.calls.slice(i, j + 1),
                passes: [],
                setdowns: [],
                starts: run.starts && i === 0,
              },
            ],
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

/** When a step ends: a walk's end, a ride's arrival where it is left. */
const endOf = (s: Step): number => (s.kind === "walk" ? s.end : (s.calls[s.calls.length - 1]?.arr ?? 0));
/** When `steps` are where their step `k` starts: the step before's end, or when the first starts. */
function before(steps: Step[], k: number): number {
  const prev = steps[k - 1];
  if (prev) return endOf(prev);
  const first = steps[0];
  return first?.kind === "walk" ? first.start : (first?.calls[0]?.dep ?? 0);
}
const sameStep = (a: Step | undefined, b: Step | undefined): boolean =>
  a?.kind === "walk"
    ? b?.kind === "walk" && a.from === b.from && a.to === b.to
    : a?.kind === "ride" &&
      b?.kind === "ride" &&
      a.trip === b.trip &&
      JSON.stringify(a.calls) === JSON.stringify(b.calls);

/**
 * Since when `path` is back on `plan` (Infinity: never), as defined: from then on both go
 * alike to the destination, so their ends are the same steps, counted back from the
 * destination, and maybe one more ride of the same train left at the same call but boarded
 * at another; they meet where the later of the two boards it (or where the same steps
 * start, at a walk of the plan only if the path is there by the time the plan sets off on
 * it, else at the next step), back since the later of the two arrivals there.
 */
function backOf(path: Step[], plan: Step[]): number {
  let m = 0;
  while (m < Math.min(path.length, plan.length) && sameStep(path[path.length - 1 - m], plan[plan.length - 1 - m])) m++;
  const [p, q] = [path.length - 1 - m, plan.length - 1 - m];
  const [a, b] = [path[p], plan[q]];
  if (a?.kind === "ride" && b?.kind === "ride" && a.trip === b.trip) {
    const [aEnd, bEnd] = [a.calls[a.calls.length - 1], b.calls[b.calls.length - 1]];
    const at = (c: Call | undefined, d: Call | undefined): boolean => c?.station === d?.station;
    if (at(aEnd, bEnd) && aEnd?.arr === bEnd?.arr) {
      const [aOn, bOn] = [a.calls[0], b.calls[0]];
      // Boarded ahead of the plan: on the train where the plan boards it.
      const ahead = a.calls.findIndex((c, k) => k > 0 && at(c, bOn) && c.dep === bOn?.dep);
      if (ahead > 0) return Math.max(a.calls[ahead]?.arr ?? Infinity, before(plan, q));
      // After the plan boarded it: the plan traveller on it where the connection boards it.
      const after = b.calls.findIndex((c, k) => k > 0 && at(c, aOn) && c.dep === aOn?.dep);
      if (after > 0) return Math.max(before(path, p), b.calls[after]?.arr ?? Infinity);
    }
  }
  for (let k = 1; k <= m; k++) {
    const s = item(plan, q + k);
    if (s.kind === "ride" || before(path, p + k) <= s.start) return Math.max(before(path, p + k), before(plan, q + k));
  }
  return Infinity;
}

/**
 * `valid`, but stations again, trains again too; walks after walks, never to the origin (unless
 * `backToOrigin`); within the box; a change is missed by at most `missedBy` everywhere, a plan's
 * too (found so).
 */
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
  // Back at the origin, walks only from there on are still no connection (a pointless train before
  // them).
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
  back: number;
  odds: number;
}

/**
 * A whole path's departure (a walk before the first train counts), arrival, changes and buffer,
 * the buffer from the latest time reached (as McRAPTOR counts it), since when it is back on
 * `plan`, and the chance that its changes work, `minTransfer` needed to change trains.
 */
function keyOfPath(p: Step[], minTransfer: number, plan: Step[] = []): Key {
  const firstRide = p.findIndex((s) => s.kind === "ride");
  const r0 = p[firstRide];
  const lead = p.slice(0, firstRide).reduce((d, s) => d + (s.kind === "walk" ? s.end - s.start : 0), 0);
  const rides = p.filter((s) => s.kind === "ride").length;
  return {
    dep: (r0?.kind === "ride" ? (r0.calls[0]?.dep ?? 0) : 0) - lead,
    arr: endOf(p[p.length - 1] ?? item(p, 0)),
    changes: rides - 1,
    slack: rides > 1 ? Math.min(0 - behindOf(p), ENOUGH_BUFFER) : ENOUGH_BUFFER,
    back: backOf(p, plan),
    odds: connectionOdds({ steps: p }, minTransfer),
  };
}
const beaten = (a: Key, b: Key): boolean =>
  JSON.stringify(a) !== JSON.stringify(b) &&
  a.dep >= b.dep &&
  a.arr <= b.arr &&
  a.changes <= b.changes &&
  a.slack >= b.slack &&
  a.back <= b.back &&
  a.odds >= b.odds;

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
  // Origin: feature — property test: McRAPTOR against brute force on random networks, back on plan among the criteria, 2910f79 (PR #146); data generated at random
  test("the best by the five criteria passing the picks: every such key, each by a connection that has it", () => {
    let withPicks = 0;
    let back = 0;
    let caught = 0;
    for (let seed = 1; seed <= 2000; seed++) {
      const rnd = random(seed);
      const pieces = randomNet(rnd, 8);
      const l = randomBox(rnd);
      const every = allConnections(pieces, l);
      const needs = randomNeeds(rnd, every);
      if (needs.length && every.length > 1) withPicks++;
      // A plan to get back on: a connection from a random station, none twice (a plan
      // through a station twice could walk the same footpath twice: the search meets it at the
      // first; real plans don't go round so). Missed by as much as the search allows, as the
      // list's are (fallbacks may miss changes like the list).
      const plans = allConnections(pieces, { ...l, origin: rnd(6) }).filter((p) => {
        const at = p.flatMap((s) => (s.kind === "walk" ? [s.from] : s.calls.slice(0, -1).map((c) => c.station)));
        return new Set(at).size === at.length;
      });
      const plan = plans[rnd(Math.max(plans.length, 1))] ?? [];
      // The train a change missed, one of the plan's after its first (none with one train):
      // never caught, boarded where the plan boards it or at a stop before (a departure no
      // later than that), or further on after the latest time reached (a missed change); further
      // on by its departure there it may be.
      const later = plan.filter((s) => s.kind === "ride").slice(1);
      const missed = later[rnd(Math.max(later.length, 1))];
      const catches = (p: Step[]): boolean => {
        let now = -Infinity;
        return p.some((s) => {
          if (s.kind === "walk") {
            now = Math.max(now, s.end);
            return false;
          }
          const caught = s.trip === missed?.trip && (boardAt(s) <= boardAt(missed) || boardAt(s) < now);
          now = Math.max(now, alightAt(s));
          return caught;
        });
      };
      // With the plan, from a minute on: before its first train a label holds 0 for its open
      // departure, so a connection leaving at 0 can tie with it and be dropped (seed 1732, with or
      // without a plan); real departures are never 0.
      const fromOne: Limits = { ...l, start: Math.max(l.start, M) };
      const everyFromOne = allConnections(pieces, fromOne);
      // Also only those boarding a train right at the origin: the best of them, though one walking
      // first beats them. And with the plan.
      const variants: [rideFirst: boolean, withPlan: boolean][] = [
        [false, false],
        [true, false],
        [false, true],
        [true, true],
      ];
      for (const [rideFirst, withPlan] of variants) {
        const [lim, all, steps] = withPlan ? [fromOne, everyFromOne, plan] : [l, every, []];
        const passing = all
          .filter((p) => (!rideFirst || p[0]?.kind === "ride") && needs.every((n) => meets(p, n)))
          .filter((p) => !(withPlan && catches(p)))
          .map((p) => keyOfPath(p, lim.minTransfer, steps));
        if (withPlan && all.some((p) => catches(p) && needs.every((n) => meets(p, n)))) caught++;
        const best = passing.filter((p) => !passing.some((q) => beaten(q, p)));
        const expected = [...new Set(best.map((k) => JSON.stringify(k)))].sort();
        const got = bestConnections(
          pieces,
          pieces.map((_, i) => i),
          lim,
          needs,
          withPlan ? { rideFirst, plan, ...(missed && { missed }) } : { rideFirst },
        );
        if (got.some((c) => c.back)) back++;
        // Ties may come as one of them: the keys are what must match.
        const keys = [...new Set(got.map((c) => JSON.stringify(keyOfPath(c.steps, lim.minTransfer, steps))))].sort();
        const variant = [seed, rideFirst, withPlan];
        expect([...variant, keys]).toEqual([...variant, expected]);
        // Each is a whole connection by the rules, passing the picks, and says what it is.
        for (const c of got) {
          expect([
            ...variant,
            looseValid(c.steps, lim),
            needs.every((n) => meets(c.steps, n)),
            withPlan && catches(c.steps),
          ]).toEqual([...variant, true, true, false]);
          expect([...variant, !rideFirst || c.steps[0]?.kind === "ride"]).toEqual([...variant, true]);
          const k = keyOfPath(c.steps, lim.minTransfer, steps);
          const slack = c.slack === null ? ENOUGH_BUFFER : Math.min(c.slack, ENOUGH_BUFFER);
          expect([...variant, c.departure, c.arrival, c.changes, slack, c.back?.since ?? Infinity, c.odds]).toEqual([
            ...variant,
            k.dep,
            k.arr,
            k.changes,
            k.slack,
            k.back,
            k.odds,
          ]);
        }
      }
    }
    expect(withPicks).toBeGreaterThan(300);
    // Fewer back on the plan than not: the missed train, often the way back, is none.
    expect(back).toBeGreaterThan(200);
    expect(caught).toBeGreaterThan(300);
  });

  // Never back to the origin is not pruning only: a missed change back at the origin catches a
  // train that left it before the box's start (below); and walks only from the origin on, after
  // a train out and back, would be a connection (`looseValid` keeps that out with the rule off).
  const bestKeys = (paths: Step[][], minTransfer: number): string[] => {
    const best = paths.filter((p) => !paths.some((q) => beaten(keyOfPath(q, minTransfer), keyOfPath(p, minTransfer))));
    return [...new Set(best.map((p) => JSON.stringify(keyOfPath(p, minTransfer))))].sort();
  };

  // Origin: feature — the page searches the time box (no change missed, never back to the origin), 027e6bb (PR #148); data invented
  test("with no change missed, never back to the origin only prunes: without picks, the same best keys without it", () => {
    for (let seed = 1; seed <= 2000; seed++) {
      const rnd = random(seed);
      const pieces = randomNet(rnd, 8);
      const l = { ...randomBox(rnd), missedBy: 0 };
      expect([seed, bestKeys(allConnections(pieces, l, true), l.minTransfer)]).toEqual([
        seed,
        bestKeys(allConnections(pieces, l), l.minTransfer),
      ]);
    }
  });

  // Origin: feature — the page searches the time box (no change missed, never back to the origin), 027e6bb (PR #148); data invented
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
    // Without the rule it would be the one connection: ready at 1 by 14 (11 and 3 to change; the
    // walk back ends at 12), so 6 short of train 2, which starts at 0.
    expect(bestKeys(allConnections(net, l, true), l.minTransfer)).toEqual([
      JSON.stringify({
        dep: 10 * M,
        arr: 30 * M,
        changes: 1,
        slack: -4 * M,
        back: Infinity,
        odds: oddsOfRisk(riskOf(-6 * M, true)),
      }),
    ]);
  });
});

describe("strengths: what one of the best connections is kept for", () => {
  // A connection by its times (minutes), changes, worst buffer (minutes; null: direct) and chance.
  const conn = (dep: number, arr: number, changes: number, slack: number | null, odds = 0.5): Connection => ({
    steps: [],
    departure: dep * M,
    arrival: arr * M,
    changes,
    slack: slack === null ? null : slack * M,
    odds,
  });
  const h = (hh: number, mm: number): number => hh * 60 + mm;

  // Origin: recorded — Worms Hbf → Heidelberg Hbf, Sat 5 Dec 2026 09:00, Transitous + EFA + DB,
  // searched 5 Dec 2026 (testdata/web/plot-worms-heidelberg.json): of its 58 best connections the
  // seven there by 11:04 from 09:18 on, as the page finds them (restricted). Feature: the user's
  // request of 15 Dec 2026, tinting what a connection is among the best for.
  test("the fastest for its times, the others for their buffer: a later train after a longer change", () => {
    const fast = conn(h(9, 20), h(10, 32), 1, 5);
    const early = conn(h(9, 18), h(10, 37), 1, 33);
    const best = [
      fast,
      early,
      conn(h(9, 44), h(10, 37), 1, 14),
      conn(h(9, 49), h(10, 37), 1, 5),
      conn(h(9, 44), h(11, 4), 1, 43),
      conn(h(9, 49), h(11, 4), 1, 34),
    ];
    const long = conn(h(9, 18), h(11, 4), 1, 62);
    best.push(long);
    // Nothing leaves at 09:20 or later and is there by 10:32.
    expect(strengths(fast, best)).toEqual({ times: true, changes: false, buffer: false, odds: false });
    // The 09:20 is there sooner, but with 5m to change; this one has 33m.
    expect(strengths(early, best)).toEqual({ times: false, changes: false, buffer: true, odds: false });
    // Everything faster gives at most 43m; this one 1h02.
    expect(strengths(long, best)).toEqual({ times: false, changes: false, buffer: true, odds: false });
  });

  // Origin: recorded — Hamburg-Altona → Hamburg-Harburg, 6 Dec 2026 16:30, the box an hour long
  // (testdata/web/plot-altona-harburg.json): two of its best leave at 16:53 and are there at 17:17,
  // one with a change missed by 3m, the other with two changes, missed by 1m; a tie of the first
  // (another way with the same figures) is no faster. Feature as above.
  test("as fast, with fewer changes or a smaller miss: each kept for what it beats the other on; a tie is no rival", () => {
    const one = conn(h(16, 53), h(17, 17), 1, -3);
    const two = conn(h(16, 53), h(17, 17), 2, -1);
    const best = [one, two, conn(h(16, 53), h(17, 17), 1, -3)];
    expect(strengths(one, best)).toEqual({ times: false, changes: true, buffer: false, odds: false });
    expect(strengths(two, best)).toEqual({ times: false, changes: false, buffer: true, odds: false });
    expect(strengths(one, [one, conn(h(16, 53), h(17, 17), 1, -3)])).toEqual({
      times: true,
      changes: false,
      buffer: false,
      odds: false,
    });
  });

  // Origin: data invented — no recorded pair has a faster connection with more than enough (1h30)
  // to change and a slower one with still more: the 09:49 → 12:08 (1h43, recorded in Worms →
  // Heidelberg above) against an invented 09:55 → 12:00 with 1h34. Point: 1h43 isn't tinted for
  // beating 1h34, more than enough counting as enough.
  test("more than enough buffer is no strength over enough", () => {
    const faster = conn(h(9, 55), h(12, 0), 1, 94);
    const slower = conn(h(9, 49), h(12, 8), 1, 103);
    expect(strengths(slower, [faster, slower])).toEqual({ times: false, changes: false, buffer: false, odds: false });
    expect(strengths(faster, [faster, slower])).toEqual({ times: true, changes: false, buffer: false, odds: false });
  });
});
