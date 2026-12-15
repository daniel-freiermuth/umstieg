import { describe, expect, test } from "vitest";
import type { Limits, Need, Stretch } from "./model";
import { bestConnections } from "./raptor";
import type { Interval, Pt } from "./geometry";
import {
  type Line,
  type Network,
  type Route,
  type Segment,
  type Source,
  covers,
  intersectReach,
  mergeIntervals,
  network,
  onStretch,
  runsOf,
  stationsOf,
  stayAt,
} from "./reach";

// Times are plain minutes; heights follow the station.
const pt = (s: number, t: number): Pt => [t, 100 - 10 * s, s];
/**
 * A ride: [station, time] boards or alights, [station, arrival, departure] is
 * a stop in between; `cancelled` are positions in `calls` it only passes,
 * `setdown` those it has no departure at, `rules` those passengers may not
 * board it at or leave it at.
 */
function ride(
  trip: number,
  calls: ([number, number] | [number, number, number])[],
  cancelled: number[] = [],
  setdown: number[] = [],
  rules: { noBoard?: number[]; noAlight?: number[] } = {},
): Line {
  const raw = calls.flatMap(([s, ...ts]) => ts.map((t): [number, number] => [t, s]));
  // As the data names them: by the index of their first point.
  const first = (k: number): number => calls.slice(0, k).reduce((n, c) => n + c.length - 1, 0);
  return {
    kind: "ride",
    warn: false,
    trip,
    pts: raw.map(([t, s]) => pt(s, t)),
    raw,
    skips: cancelled.map(first),
    setdowns: setdown.map(first),
    noBoard: (rules.noBoard ?? []).map(first),
    noAlight: (rules.noAlight ?? []).map(first),
  };
}
const wait = (s: number, from: number, to: number, warn = false): Line => ({
  kind: "wait",
  warn,
  trip: null,
  pts: [pt(s, from), pt(s, to)],
  raw: [
    [from, s],
    [to, s],
  ],
  skips: [],
  setdowns: [],
  noBoard: [],
  noAlight: [],
});
const walk = (a: number, t: number, b: number, t2: number): Line => ({
  kind: "walk",
  warn: false,
  trip: null,
  pts: [pt(a, t), pt(b, t2)],
  raw: [
    [t, a],
    [t2, b],
  ],
  skips: [],
  setdowns: [],
  noBoard: [],
  noAlight: [],
});

/**
 * Named pieces shared by connections, like the plot's interned pieces; all
 * of them the network (what is drawn), `chains` the listed connections.
 */
class Plot {
  pieces: Line[] = [];
  names: string[] = [];
  chains: Route[] = [];
  constructor(pieces: Record<string, Line>, ...chains: string[][]) {
    for (const [name, line] of Object.entries(pieces)) {
      this.names.push(name);
      this.pieces.push(line);
    }
    this.chains = chains.map((c) => ({ pieces: c.map((name) => this.index(name)) }));
  }
  index(name: string): number {
    const i = this.names.indexOf(name);
    if (i < 0) throw new Error(`no piece ${name}`);
    return i;
  }
  /** Segments as "piece from-to", sorted. */
  show(segments: readonly Segment[]): string[] {
    return segments.map(([pi, a, b]) => `${this.names[pi] ?? "?"} ${String(a)}-${String(b)}`).sort();
  }
  get base(): number[] {
    return this.pieces.map((_, i) => i);
  }
  net(restricted = true): Network {
    return network(this.pieces, this.base, this.chains, restricted);
  }
  reach(src: Source): string[] {
    return this.show(this.net().reach(src));
  }
}

const [A, B, C, D, E, F] = [0, 1, 2, 3, 4, 15];

// Two connections changing at B: T1 → T2 waiting 10–30, T3 → T4 waiting 25–50.
const changesAtB = new Plot(
  {
    T1: ride(1, [
      [A, 0],
      [B, 10],
    ]),
    waitB0: wait(B, 10, 30),
    T2: ride(2, [
      [B, 30],
      [C, 40],
    ]),
    T3: ride(3, [
      [D, 15],
      [B, 25],
    ]),
    waitB1: wait(B, 25, 50),
    T4: ride(4, [
      [B, 50],
      [E, 60],
    ]),
  },
  ["T1", "waitB0", "T2"],
  ["T3", "waitB1", "T4"],
);

describe("reach through a station-time", () => {
  // Origin: feature — reach through a station-time, aac781a (exhaustive web tests, no PR); data invented
  test("forward everything leaving from then on, backward everything arriving by then", () => {
    // At B at 12: T3 arrives later (25), so it is not behind; its connection's
    // wait and onward train are ahead.
    expect(changesAtB.reach({ at: [[B, 12]] })).toEqual([
      "T1 0-10",
      "T2 30-40",
      "T4 50-60",
      "waitB0 10-30",
      "waitB1 25-50",
    ]);
  });

  // Origin: feature — reach through a station-time, aac781a (exhaustive web tests, no PR); data invented
  test("trains that left before are not ahead, trains arriving by then are behind", () => {
    expect(changesAtB.reach({ at: [[B, 40]] })).toEqual([
      "T1 0-10",
      "T3 15-25",
      "T4 50-60",
      "waitB0 10-30",
      "waitB1 25-50",
    ]);
  });

  // Origin: feature — reach through a station-time, aac781a (exhaustive web tests, no PR); data invented
  test("waits are clipped to the reachable time", () => {
    // On T3 (D 15 → B 25), as hovering it asks: waiting at B lights up from
    // 25 on, not from 10, where T1's connection starts waiting.
    const onT3: Source = { at: [], back: [[D, 15]], ride: { trip: 3, from: 15, until: 15 } };
    // T3 itself counts too: hovering it, it is part of what is reachable.
    expect(changesAtB.reach(onT3)).toEqual(["T2 30-40", "T3 15-25", "T4 50-60", "waitB0 25-30", "waitB1 25-50"]);
  });

  // Origin: feature — reach through a station-time, aac781a (exhaustive web tests, no PR); data invented
  test("back only and forward only", () => {
    expect(changesAtB.reach({ at: [], back: [[B, 27]] })).toEqual([
      "T1 0-10",
      "T3 15-25",
      "waitB0 10-27",
      "waitB1 25-27",
    ]);
    expect(changesAtB.reach({ at: [], fwd: [[B, 27]] })).toEqual([
      "T2 30-40",
      "T4 50-60",
      "waitB0 27-30",
      "waitB1 27-50",
    ]);
  });

  // Origin: feature — reach through a station-time, aac781a (exhaustive web tests, no PR); data invented
  test("a station at any time: everything through it", () => {
    // From D only T3 leaves, so T1 (never via D) is out.
    expect(changesAtB.reach({ at: [], fwd: [[D, -Infinity]], back: [[D, Infinity]] })).toEqual([
      "T2 30-40",
      "T3 15-25",
      "T4 50-60",
      "waitB0 25-30",
      "waitB1 25-50",
    ]);
  });
});

describe("reach is transitive over everything plotted", () => {
  // ICE 774 passes Kassel, ICE 772 passes it later; no connection changes
  // there. At Z a third connection waits 45–60 for RB 2.
  const [P, K, M, Z, Y, W] = [5, 6, 7, 8, 13, 14];
  const kassel = (at: number, leave: number): Plot =>
    new Plot(
      {
        ICE774: ride(774, [
          [A, 0],
          [K, 20, 22],
          [M, 40],
        ]),
        ICE772: ride(772, [
          [P, at - 15],
          [K, at, leave],
          [Z, leave + 20],
        ]),
        RB1: ride(1, [
          [Y, 30],
          [Z, 45],
        ]),
        waitZ: wait(Z, 45, 60),
        RB2: ride(2, [
          [Z, 60],
          [W, 70],
        ]),
      },
      ["ICE774"],
      ["ICE772"],
      ["RB1", "waitZ", "RB2"],
    );
  const onIce774: Source = { at: [], back: [[A, 0]], ride: { trip: 774, from: 0, until: 0 } };

  const cases: [string, number, number, string[]][] = [
    ["later train", 30, 32, ["ICE772 30-52", "ICE774 0-40", "RB2 60-70", "waitZ 52-60"]],
    ["leaving as ICE 774 arrives", 19, 20, ["ICE772 20-40", "ICE774 0-40", "RB2 60-70", "waitZ 45-60"]],
    ["left before", 15, 18, ["ICE774 0-40"]],
  ];
  for (const [name, at, leave, expected] of cases)
    // Origin: feature — reach through a station-time, aac781a (no PR); data invented
    test(`changing at a station no connection changes at: ${name}`, () => {
      expect(kassel(at, leave).reach(onIce774)).toEqual(expected);
    });

  // Q → K, walk 5 min to L, S1 L → R at 12; U X → L, wait, S2 L → R at 26.
  const [L, Q, R, X] = [9, 10, 11, 12];
  const walking = (minutes: number): Plot =>
    new Plot(
      {
        ICE774: ride(774, [
          [A, 0],
          [K, 20, 22],
          [M, 40],
        ]),
        RE: ride(1, [
          [Q, 0],
          [K, 5],
        ]),
        walk: walk(K, 5, L, 5 + minutes),
        waitL0: wait(L, 5 + minutes, 12 + minutes),
        S1: ride(2, [
          [L, 12 + minutes],
          [R, 20 + minutes],
        ]),
        U: ride(3, [
          [X, 0],
          [L, 24],
        ]),
        waitL1: wait(L, 24, 26),
        S2: ride(4, [
          [L, 26],
          [R, 35],
        ]),
      },
      ["ICE774"],
      ["RE", "walk", "waitL0", "S1"],
      ["U", "waitL1", "S2"],
    );

  // Origin: feature — walks in reach, aac781a (exhaustive web tests, no PR); data invented
  test("walks connect too, if there is time", () => {
    // Arriving at Kassel at 20: at L at 25 walking 5 minutes, at 27 walking 7.
    expect(walking(5).reach(onIce774)).toEqual(["ICE774 0-40", "S2 26-35", "waitL1 25-26"]);
    expect(walking(7).reach(onIce774)).toEqual(["ICE774 0-40"]);
  });

  // Origin: bug — walks didn't chain and the slower of two walks could win (found by the mutant pass), afbfda2 (no PR); data invented
  test("walks chain, both ways, and the shortest walk between two stations counts", () => {
    const F = 5;
    const plot = new Plot(
      {
        waitA: wait(A, 0, 5),
        T1: ride(1, [
          [A, 5],
          [B, 10],
        ]),
        fast: walk(B, 10, C, 12),
        slow: walk(B, 30, C, 40),
        hop: walk(C, 12, D, 14),
        waitD: wait(D, 14, 20),
        T2: ride(2, [
          [D, 20],
          [E, 30],
        ]),
        T0: ride(3, [
          [F, 0],
          [C, 5],
        ]),
        waitC: wait(C, 5, 15),
        T3: ride(4, [
          [C, 15],
          [E, 25],
        ]),
      },
      ["waitA", "T1", "fast"],
      ["slow"],
      ["hop", "waitD", "T2"],
      ["T0", "waitC", "T3"],
    );
    // On T1: at B at 10, at C at 12 (not 20), at D at 14.
    // The walks themselves count, and "slow" too: at B from 10, one can be there at 30.
    expect(plot.reach({ at: [], back: [[A, 5]], ride: { trip: 1, from: 5, until: 5 } })).toEqual([
      "T1 5-10",
      "T2 20-30",
      "T3 15-25",
      "fast 10-12",
      "hop 12-14",
      "slow 30-40",
      "waitA 0-5",
      "waitC 12-15",
      "waitD 14-20",
    ]);
    // On T2: at D by 20, at C by 18, at B by 16 (not 8), so T1 behind.
    expect(plot.reach({ at: [], back: [[D, 20]], ride: { trip: 2, from: 20, until: 20 } })).toEqual([
      "T0 0-5",
      "T1 5-10",
      "T2 20-30",
      "fast 10-12",
      "hop 12-14",
      "waitA 0-5",
      "waitC 5-15",
      "waitD 14-20",
    ]);
  });

  // Origin: mutant — kills a surviving Stryker mutant in reach's on-train stretches (mutation not recorded), afbfda2 (no PR); data invented
  test("on a train, its later and earlier stretches count, plotted or not in between", () => {
    // Train 7 from A to B and from C to D; no connection rides it from B to C.
    const plot = new Plot(
      {
        waitA: wait(A, 0, 5),
        T7a: ride(7, [
          [A, 5],
          [B, 10],
        ]),
        T7b: ride(7, [
          [C, 20],
          [D, 30],
        ]),
        waitD: wait(D, 30, 40),
        T8: ride(8, [
          [D, 40],
          [E, 50],
        ]),
      },
      ["waitA", "T7a"],
      ["T7b", "waitD", "T8"],
    );
    expect(plot.reach({ at: [], fwd: [[A, 5]] })).toEqual([
      "T7a 5-10",
      "T7b 20-30",
      "T8 40-50",
      "waitA 5-5",
      "waitD 30-40",
    ]);
    expect(plot.reach({ at: [], back: [[E, 50]] })).toEqual([
      "T7a 5-10",
      "T7b 20-30",
      "T8 40-50",
      "waitA 0-5",
      "waitD 30-40",
    ]);
    // On it at B at 10: from there on, and up to there.
    expect(plot.reach({ at: [], ride: { trip: 7, from: 10, until: 10 } })).toEqual([
      "T7a 5-10",
      "T7b 20-30",
      "T8 40-50",
      "waitA 0-5",
      "waitD 30-40",
    ]);
  });

  // Origin: feature — best connections listed, a train's stretches across gaps, 1923916 (no PR); data invented
  test("on a train, an earlier boarding (later alighting) than the hovered stretch counts across gaps", () => {
    // Train 9: A 10 → X 15, a gap (no connection rides X–Y), Y 18 → C 25 → E 35.
    const nine = {
      P1: ride(9, [
        [A, 10],
        [X, 15],
      ]),
      P2: ride(9, [
        [Y, 18],
        [C, 25],
      ]),
      P3: ride(9, [
        [C, 25],
        [E, 35],
      ]),
    };
    // Reached at A by 5: from A on, across the gap; hovering it at C (25) too.
    const ahead = new Plot(
      {
        ...nine,
        T1: ride(1, [
          [D, 0],
          [A, 5],
        ]),
      },
      ["T1"],
    );
    expect(ahead.reach({ at: [], fwd: [[D, 0]] })).toEqual(["P1 10-15", "P2 18-25", "P3 25-35", "T1 0-5"]);
    expect(ahead.reach({ at: [], fwd: [[D, 0]], ride: { trip: 9, from: 25, until: 25 } })).toEqual([
      "P1 10-15",
      "P2 18-25",
      "P3 25-35",
      "T1 0-5",
    ]);
    // Leaving it at E (35) leads on: everything before, across the gap; hovering it at A (10) too.
    const behind = new Plot(
      {
        ...nine,
        T2: ride(2, [
          [E, 40],
          [F, 45],
        ]),
      },
      ["T2"],
    );
    expect(behind.reach({ at: [], back: [[F, 45]] })).toEqual(["P1 10-15", "P2 18-25", "P3 25-35", "T2 40-45"]);
    expect(behind.reach({ at: [], back: [[F, 45]], ride: { trip: 9, from: 10, until: 10 } })).toEqual([
      "P1 10-15",
      "P2 18-25",
      "P3 25-35",
      "T2 40-45",
    ]);
  });

  // Origin: feature — best connections listed, zero-time stretches, 1923916 (no PR); data invented
  test("stretches taking no time lead onto others at that time, in any order", () => {
    // T2 leaves B at 10, where T1 arrives from A at 10, taking no time; T2 comes first.
    const forward = new Plot(
      {
        T2: ride(2, [
          [B, 10],
          [C, 20],
        ]),
        T1: ride(1, [
          [A, 10],
          [B, 10],
        ]),
      },
      [],
    );
    expect(forward.reach({ at: [], fwd: [[A, 10]] })).toEqual(["T1 10-10", "T2 10-20"]);
    // Backward: T4 reaches C at 20 taking no time from B; T3 reaches B at 20 and comes first.
    const backward = new Plot(
      {
        T3: ride(3, [
          [A, 15],
          [B, 20],
        ]),
        T4: ride(4, [
          [B, 20],
          [C, 20],
        ]),
      },
      [],
    );
    expect(backward.reach({ at: [], back: [[C, 20]] })).toEqual(["T3 15-20", "T4 20-20"]);
  });

  // Origin: mutant — kills a surviving Stryker mutant in reach's walks (mutation not recorded), afbfda2 (no PR); data invented
  test("walks there and back in no time end", () => {
    const plot = new Plot(
      {
        T1: ride(1, [
          [A, 0],
          [B, 10],
        ]),
        there: walk(B, 10, C, 10),
        back: walk(C, 10, B, 10),
        waitB: wait(B, 10, 20),
        T2: ride(2, [
          [B, 20],
          [D, 30],
        ]),
      },
      ["T1", "there"],
      ["back", "waitB", "T2"],
    );
    expect(plot.reach({ at: [[B, 10]] })).toEqual(["T1 0-10", "T2 20-30", "back 10-10", "there 10-10", "waitB 10-20"]);
  });

  // Origin: bug — hover reach changed trains at a passed (cancelled) call, b921908 (PR #57, Flourish finding 6456); data invented
  test("a call a train only passes (cancelled) is no change: neither boarded nor left there", () => {
    // ICE 1 passes B (cancelled) at 30–32; RE 3 leaves B at 40; T2 stops at B at 35; RB 5 leaves C at 90.
    const plot = new Plot(
      {
        ICE: ride(
          1,
          [
            [A, 0],
            [B, 30, 32],
            [C, 80],
          ],
          [1],
        ),
        RE: ride(3, [
          [B, 40],
          [C, 80],
        ]),
        T2: ride(2, [
          [D, 5],
          [B, 35],
        ]),
        T4: ride(4, [
          [D, 10],
          [B, 20],
        ]),
        RB: ride(5, [
          [C, 90],
          [E, 100],
        ]),
      },
      ["ICE"],
    );
    const net = plot.net();
    const hover = (trip: number, from: number): string[] => {
      const r = net.rides.find((x) => x.trip === trip && x.pts[0][0] === from);
      return r ? plot.show(net.reach(onStretch(r))) : [];
    };
    // On the ICE, hovered from A or leaving B: on to C and off there onto
    // the RB, but neither off at B onto the RE nor on at B from T4.
    expect([hover(1, 0), hover(1, 32)]).toEqual([
      ["ICE 0-80", "RB 90-100"],
      ["ICE 0-80", "RB 90-100"],
    ]);
    // On the RE: not back onto the ICE at B, but T2 and T4 stop there.
    expect(hover(3, 40)).toEqual(["RB 90-100", "RE 40-80", "T2 5-35", "T4 10-20"]);
    // Through B by T4: the RE, but not on the ICE there.
    expect(plot.reach({ at: [], fwd: [[B, 20]] })).toEqual(["RB 90-100", "RE 40-80"]);
    // At B by 40: T2 and T4, but not off the ICE there.
    expect(plot.reach({ at: [], back: [[B, 40]] })).toEqual(["T2 5-35", "T4 10-20"]);
    // Passing B is no standing there, nor being there at all.
    expect([net.stays.get(B), net.touching.get(B), net.chainsAt(B, 31)]).toEqual([undefined, undefined, []]);
    // So a moment or the station picked there is not on board.
    const station: Source = { at: [], fwd: [[B, -Infinity]], back: [[B, Infinity]], through: [B] };
    const there = ["RB 90-100", "RE 40-80", "T4 10-20"];
    expect([plot.reach({ at: [[B, 31]] }), plot.reach(station)]).toEqual([
      there,
      [...there.slice(0, 2), "T2 5-35", "T4 10-20"],
    ]);
  });

  // Origin: bug — hover reach boarded at a set-down-only stop, 026e7e8 (PR #94, Flourish finding 6967); data invented
  test("a call a train only sets down at is left there, never boarded", () => {
    // ICE 1 has no departure at B (10–10); S 2 reaches B at 4; RE 3 leaves B at 20.
    const plot = new Plot(
      {
        ICE: ride(
          1,
          [
            [A, 0],
            [B, 10, 10],
            [C, 30],
          ],
          [],
          [1],
        ),
        S: ride(2, [
          [D, 1],
          [B, 4],
        ]),
        RE: ride(3, [
          [B, 20],
          [E, 40],
        ]),
      },
      ["ICE"],
    );
    // By the S to B: on the RE there, not on the ICE.
    expect(plot.reach({ at: [[D, 1]] })).toEqual(["RE 20-40", "S 1-4"]);
    // On the ICE from A: on to C, and off at B onto the RE.
    expect(plot.reach({ at: [[A, 0]] })).toEqual(["ICE 0-30", "RE 20-40"]);
    // At C by 30: by the ICE from A, not from B off the S.
    expect(plot.reach({ at: [], back: [[C, 30]] })).toEqual(["ICE 0-30"]);
    // The ICE still stands at B.
    expect(plot.net().stays.get(B)?.spans).toEqual([{ from: 10, to: 10, trip: 1 }]);
  });
});

describe("network", () => {
  test("trains are boarded and left only where passengers may, while the switch says so", () => {
    // Origin: recorded — ICE 686 northwards at Hamburg-Harburg (1), IRIS plan board 24 Oct 2026
    // (queried 24 Oct 2026): arriving 10:44, leaving 10:46 hidden, at Hamburg Hbf (9) 10:57;
    // ICE 619 southwards, Transitous for 5 Dec 2026 (queried 5 Dec 2026, UTC): Hamburg Hbf
    // (9) 18:45, not to be left at Hamburg-Harburg (1) 18:55. Minutes after midnight.
    const plot = new Plot({
      ice686: ride(
        686,
        [
          [1, 644, 646],
          [9, 657],
        ],
        [],
        [],
        { noBoard: [0] },
      ),
      ice619: ride(
        619,
        [
          [9, 1125],
          [1, 1135],
        ],
        [],
        [],
        { noAlight: [0, 1] },
      ),
    });
    const stops = (restricted: boolean): [number, number, boolean, boolean][] =>
      plot.net(restricted).rides.map((r) => [r.trip, r.pts[0][0], ...r.stops]);
    expect(stops(true)).toEqual([
      [686, 644, false, true],
      [686, 646, false, true],
      [619, 1125, true, false],
    ]);
    expect(stops(false)).toEqual([
      [686, 644, true, true],
      [686, 646, true, true],
      [619, 1125, true, true],
    ]);
  });

  // Origin: feature — network stretches with the listed connections riding them, 1923916 (no PR); data invented
  test("stretches of the network's rides, with the listed connections riding them", () => {
    const plot = new Plot(
      {
        long: ride(1, [
          [A, 0],
          [B, 10, 12],
          [C, 20],
        ]),
        short: ride(1, [
          [A, 0],
          [B, 10],
        ]),
        other: ride(2, [
          [A, 0],
          [B, 10],
        ]),
      },
      ["long"],
      ["short"],
    );
    // Only "long" and "other" are the network here; "short" is a listed connection's piece.
    const net = network(plot.pieces, [plot.index("long"), plot.index("other")], plot.chains, true);
    expect(net.rides.map((r) => [r.trip, r.pts[0][0], r.pts[1][0], plot.names[r.piece], [...r.chains]])).toEqual([
      [1, 0, 10, "long", [0, 1]],
      [1, 10, 12, "long", [0]],
      [1, 12, 20, "long", [0]],
      [2, 0, 10, "other", []],
    ]);
  });

  // Origin: feature — network stays and who of the listed is there, 1923916 (no PR); data invented
  test("stays: waits and standing trains per station; who of the listed is there when", () => {
    const plot = new Plot(
      {
        T1: ride(1, [
          [A, 0],
          [B, 10, 10],
          [C, 20],
        ]),
        waitC: wait(C, 20, 30),
        T2: ride(2, [
          [C, 30],
          [D, 40],
        ]),
      },
      ["T1", "waitC", "T2"],
      ["waitC"],
    );
    const net = plot.net();
    // A stop without standing time is a stay too.
    expect(net.stays.get(B)?.spans).toEqual([{ from: 10, to: 10, trip: 1 }]);
    expect(net.stays.get(C)?.spans).toEqual([{ from: 20, to: 30 }]);
    expect([...net.stays.keys()].sort()).toEqual([B, C]);
    expect(net.waits).toEqual([plot.index("waitC")]);
    expect([
      net.chainsAt(C, 25),
      net.chainsAt(C, 19),
      net.chainsAt(C, 31),
      net.chainsAt(B, 10),
      net.chainsAt(D, 40),
    ]).toEqual([[0, 1], [], [], [0], []]);
  });

  // Origin: feature — network walks and touched stations, aac781a (exhaustive web tests, no PR); data invented
  test("walks list the connections walking them; stations touched by any point", () => {
    const plot = new Plot(
      {
        T1: ride(1, [
          [A, 0],
          [B, 10],
        ]),
        w: walk(B, 10, C, 15),
      },
      ["T1", "w"],
      ["w"],
    );
    const net = plot.net();
    expect([...net.walks].map(([pi, cs]) => [pi, [...cs]])).toEqual([[plot.index("w"), [0, 1]]]);
    expect([...net.touching].map(([s, cs]) => [s, [...cs]])).toEqual([
      [A, [0]],
      [B, [0, 1]],
      [C, [0, 1]],
    ]);
  });

  // Origin: bug — hovering a walk no longer named the listed connections walking it, 4d9e0c0 (PR #142); data invented
  test("a listed connection's walk is the network's walk from and to the same stations at the same times, whatever its piece", () => {
    // The page makes the listed connections' pieces itself: `own` is `w` again, `later` starts at 20.
    const plot = new Plot(
      {
        T1: ride(1, [
          [A, 0],
          [B, 10],
        ]),
        w: walk(B, 10, C, 15),
        own: walk(B, 10, C, 15),
        later: walk(B, 20, C, 25),
      },
      ["T1", "own"],
      ["T1", "later"],
    );
    const net = network(plot.pieces, [plot.index("T1"), plot.index("w")], plot.chains, true);
    expect([...net.walks].map(([pi, cs]) => [pi, [...cs]])).toEqual([[plot.index("w"), [0]]]);
  });

  // Origin: bug — hovering a merged wait reused an earlier moment's reach, 778b1d9 (PR #50, Flourish finding 6399); data invented
  test("the moment at a station changes when a train leaves inside a wait the network merged", () => {
    // Waits 0–10 and 5–30 at B are one wait of the network; T3 leaves B at 10
    // inside it: reachable from B at 2, not from B at 20.
    const plot = new Plot({
      T1: ride(1, [
        [A, -10],
        [B, 0],
      ]),
      T2: ride(2, [
        [D, -10],
        [B, 5],
      ]),
      waitB: wait(B, 0, 30),
      T3: ride(3, [
        [B, 10],
        [C, 20],
      ]),
      T4: ride(4, [
        [B, 30],
        [C, 40],
      ]),
    });
    const net = plot.net();
    expect(plot.show(net.reach({ at: [[B, 2]] }))).toContain("T3 10-20");
    expect(plot.show(net.reach({ at: [[B, 20]] }))).not.toContain("T3 10-20");
    expect(net.moment(B, 2)).not.toEqual(net.moment(B, 20));
    // Within what reaches the same, the same.
    expect(net.moment(B, 11)).toEqual(net.moment(B, 20));
  });

  // Origin: bug — moments at a wait walked to not told apart, 3dbface (PR #50, Flourish finding 6399); data invented
  test("the moment at a station changes when a wait walked to ends, also where no train leaves then", () => {
    // T2 leaves C at 10, missed by T1 arriving at 12: the network waits at C
    // from 10 to 12 (a change missed by a little), and nothing leaves C at 12.
    // Walking 5 minutes from B one is at C inside that wait from B at 6, past
    // it from B at 8.
    const plot = new Plot({
      T1: ride(1, [
        [A, 0],
        [C, 12],
      ]),
      waitC: wait(C, 10, 12),
      T2: ride(2, [
        [C, 10],
        [D, 20],
      ]),
      w: walk(B, 0, C, 5),
    });
    const net = plot.net();
    expect(plot.show(net.reach({ at: [[B, 6]] }))).toEqual(["waitC 11-12"]);
    expect(net.reach({ at: [[B, 8]] })).toEqual([]);
    expect(net.moment(B, 6)).not.toEqual(net.moment(B, 8));
  });

  // Origin: bug — a stay's cached reach reused the first moment's walk cuts, 0ce3169 (PR #65, Flourish finding 6461); data invented
  test("the moment at a station changes with where a wait walked to is cut, also where nothing leaves or arrives", () => {
    // Walking 5 minutes from B one is at C from 7 on from B at 2, from 13 on
    // from B at 8: C's wait is reached from then on.
    const plot = new Plot({ waitB: wait(B, 0, 30), w: walk(B, 40, C, 45), waitC: wait(C, 0, 60) });
    const net = plot.net();
    expect(plot.show(net.reach({ at: [[B, 2]] }))).toEqual(["w 40-45", "waitB 0-30", "waitC 7-60"]);
    expect(plot.show(net.reach({ at: [[B, 8]] }))).toEqual(["w 40-45", "waitB 0-30", "waitC 13-60"]);
    expect(net.moment(B, 2)).not.toEqual(net.moment(B, 8));
  });

  // Origin: mutant — kills the Stryker mutants in net.moment that cut a wait walked to/from too much, 597b442 (PR #65); data invented
  test("the moment at a station stays the same while a wait walked to or from is reached whole", () => {
    // 5 minutes on foot between B and C either way: from B at 10 and 15 one is
    // at C by the start of its wait 20–30, from B at 35, 36 and 38 one could
    // have left C after its end (and is there after the walk back leaves, no
    // wait).
    const plot = new Plot({ there: walk(B, 0, C, 5), waitC: wait(C, 20, 30), back: walk(C, 38, B, 43) });
    const net = plot.net();
    for (const ts of [
      [10, 15],
      [35, 36, 38],
    ]) {
      const [first = 0, ...rest] = ts;
      for (const t of rest) {
        expect(plot.show(net.reach({ at: [[B, t]] }))).toEqual(plot.show(net.reach({ at: [[B, first]] })));
        expect(net.moment(B, t)).toEqual(net.moment(B, first));
      }
    }
    expect(plot.show(net.reach({ at: [[B, 15]] }))).toContain("waitC 20-30");
    expect(plot.show(net.reach({ at: [[B, 35]] }))).toContain("waitC 20-30");
  });
});

describe("runs and stays", () => {
  // Origin: feature — runsOf, aac781a (exhaustive web tests, no PR); data invented
  test("runsOf merges overlapping and touching spans, in time order", () => {
    const spans = [
      { from: 40, to: 50 },
      { from: 10, to: 20 },
      { from: 20, to: 25 },
      { from: 12, to: 18 },
      { from: 26, to: 30 },
    ];
    expect(runsOf(spans)).toEqual([
      [10, 25],
      [26, 30],
      [40, 50],
    ]);
  });

  // Origin: feature — stayAt, aac781a (exhaustive web tests, no PR); data invented
  test("stayAt clamps the time into the run and finds the spans covering it", () => {
    const spans = [
      { from: 10, to: 20, id: "a" },
      { from: 15, to: 30, id: "b" },
    ];
    const ids = (time: number): [number, string[]] => {
      const { t, here } = stayAt(spans, 10, 30, time, 50, B);
      return [t, here.map((w) => w.id)];
    };
    expect(ids(5)).toEqual([10, ["a"]]);
    expect(ids(15)).toEqual([15, ["a", "b"]]);
    expect(ids(20)).toEqual([20, ["a", "b"]]);
    expect(ids(25)).toEqual([25, ["b"]]);
    expect(ids(99)).toEqual([30, ["b"]]);
    // The highlight is the whole run, whatever the time.
    expect(stayAt(spans, 10, 30, 25, 50, B).pts).toEqual([
      [10, 50, B],
      [30, 50, B],
    ]);
  });
});

// Seeded, so failures reproduce.
function random(seed: number): (n: number) => number {
  let x = seed;
  return (n) => {
    x = (x * 1103515245 + 12345) % 2147483648;
    return Math.floor((x / 2147483648) * n);
  };
}
const covered = (list: readonly Interval[], x: number): boolean => list.some(([a, b]) => a <= x && x <= b);
const randomIntervals = (rnd: (n: number) => number, n: number): Interval[] =>
  Array.from({ length: n }, (): Interval => {
    const a = rnd(20);
    return [a, a + rnd(6)];
  });
// Every half minute of 0..30.
const probes = Array.from({ length: 61 }, (_, i) => i / 2);

describe("interval algebra", () => {
  // Origin: feature — property test: mergeIntervals sorted/disjoint/same union against a point-set oracle on random intervals, aac781a (exhaustive web tests, no PR); data generated at random
  test("mergeIntervals: sorted, disjoint, same union", () => {
    for (let seed = 1; seed <= 300; seed++) {
      const rnd = random(seed);
      const list = randomIntervals(rnd, rnd(6));
      const runs = mergeIntervals(list);
      for (let k = 1; k < runs.length; k++) expect(runs[k]?.[0] ?? 0).toBeGreaterThan(runs[k - 1]?.[1] ?? 0);
      for (const x of probes) expect(covered(runs, x)).toBe(covered(list, x));
    }
  });

  // Origin: feature — property test: intersectReach against a point-set oracle on random interval lists, aac781a (exhaustive web tests, no PR); data generated at random
  test("intersectReach: exactly what every list covers, in any order", () => {
    for (let seed = 1; seed <= 300; seed++) {
      const rnd = random(seed);
      const lists = Array.from({ length: 1 + rnd(3) }, () =>
        Array.from({ length: rnd(5) }, (): Segment => {
          const [a, b] = randomIntervals(rnd, 1)[0] ?? [0, 0];
          return [rnd(3), a, b];
        }),
      );
      const of = (segments: readonly Segment[], pi: number): Interval[] =>
        segments.filter((s) => s[0] === pi).map(([, a, b]): Interval => [a, b]);
      const result = intersectReach(lists);
      const reversed = intersectReach([...lists].reverse());
      for (const pi of [0, 1, 2])
        for (const x of probes) {
          const all = lists.every((l) => covered(of(l, pi), x));
          expect(covered(of(result, pi), x)).toBe(all);
          expect(covered(of(reversed, pi), x)).toBe(all);
        }
    }
  });

  // Origin: feature — intersectReach of nothing, aac781a (exhaustive web tests, no PR); data invented
  test("intersectReach of nothing is nothing", () => {
    expect(intersectReach([])).toEqual([]);
    expect(intersectReach([[[0, 1, 5]], []])).toEqual([]);
    expect(intersectReach([[[0, 1, 5]], [[0, 7, 9]]])).toEqual([]);
  });
});

describe("reach on random timetables", () => {
  const base = (pieces: readonly Line[]): number[] => pieces.map((_, i) => i);
  // Connections of one to three rides over five stations, waiting between,
  // sometimes after a walk.
  function randomPlot(rnd: (n: number) => number): { pieces: Line[]; chains: Route[] } {
    const pieces: Line[] = [],
      chains: Route[] = [];
    let trip = 0;
    for (let c = 0; c < 6; c++) {
      const ids: number[] = [];
      let s = rnd(5),
        t = rnd(30);
      for (let r = 0, n = 1 + rnd(3); r < n; r++) {
        if (r > 0 && rnd(3) === 0) {
          const to = (s + 1 + rnd(4)) % 5,
            arrive = t + rnd(5);
          ids.push(pieces.push(walk(s, t, to, arrive)) - 1);
          [s, t] = [to, arrive];
        }
        if (r > 0) {
          const until = t + rnd(10);
          ids.push(pieces.push(wait(s, t, until)) - 1);
          t = until;
        }
        const calls: ([number, number] | [number, number, number])[] = [[s, t]];
        for (let k = 0, stops = 1 + rnd(3); k < stops; k++) {
          s = (s + 1 + rnd(4)) % 5;
          t += 1 + rnd(10);
          if (k < stops - 1) {
            const dep = t + rnd(3);
            calls.push([s, t, dep]);
            t = dep;
          } else calls.push([s, t]);
        }
        // Calls between a ride's ends may not be boarded or left: the connection rides through.
        const middle = calls.slice(1, -1).map((_, k) => k + 1);
        const rules = { noBoard: middle.filter(() => rnd(3) === 0), noAlight: middle.filter(() => rnd(3) === 0) };
        // Sometimes split into two runs at a stop between, as the network does where no drawn
        // connection rides through it: the first ends with its arrival, the next starts with its
        // departure.
        const m = middle[rnd(middle.length + 1)];
        if (m === undefined) ids.push(pieces.push(ride(++trip, calls, [], [], rules)) - 1);
        else {
          const [st, arr, dep] = calls[m] ?? [0, 0, 0];
          const part = (from: number, to: number): { noBoard: number[]; noAlight: number[] } => ({
            noBoard: rules.noBoard.filter((k) => from <= k && k <= to).map((k) => k - from),
            noAlight: rules.noAlight.filter((k) => from <= k && k <= to).map((k) => k - from),
          });
          ++trip;
          const arrival: [number, number] = [st, arr],
            departure: [number, number] = [st, dep ?? arr];
          const first = [...calls.slice(0, m), arrival];
          const second = [departure, ...calls.slice(m + 1)];
          const runs: [Line, [number, number]][] = [
            [ride(trip, first, [], [], part(0, m)), [0, m]],
            [ride(trip, second, [], [], part(m, calls.length - 1)), [m, calls.length - 1]],
          ];
          for (const [line, span] of runs) ids.push(pieces.push({ ...line, span }) - 1);
        }
      }
      chains.push({ pieces: ids });
    }
    return { pieces, chains };
  }
  // Whether every stretch of `inner` lies within `outer`.
  const within = (inner: readonly Segment[], outer: readonly Segment[]): boolean =>
    inner.every(([pi, a, b]) =>
      [a, (a + b) / 2, b].every((x) => outer.some(([qi, c, d]) => qi === pi && c <= x && x <= d)),
    );

  // Origin: feature — property test: reach is monotone in start/arrival time on random timetables, aac781a (exhaustive web tests, no PR); data generated at random
  test("starting earlier reaches at least as much ahead, arriving later at least as much behind", () => {
    let reaching = 0;
    for (let seed = 1; seed <= 200; seed++) {
      const rnd = random(seed);
      const { pieces, chains } = randomPlot(rnd);
      const net = network(pieces, base(pieces), chains, true);
      // A station something stays at, so there is something to reach.
      const stations = [...net.stays.keys()];
      const s = stations[rnd(stations.length)] ?? 0,
        t1 = 10 + rnd(30),
        t2 = t1 + rnd(20);
      const ahead = net.reach({ at: [], fwd: [[s, t2]] }),
        behind = net.reach({ at: [], back: [[s, t1]] });
      if (ahead.length && behind.length) reaching++;
      expect({ seed, ok: within(ahead, net.reach({ at: [], fwd: [[s, t1]] })) }).toEqual({ seed, ok: true });
      expect({ seed, ok: within(behind, net.reach({ at: [], back: [[s, t2]] })) }).toEqual({ seed, ok: true });
    }
    // Not vacuous: most cases reach something both ways.
    expect(reaching).toBeGreaterThan(50);
  });

  // Origin: feature — property test: a connection reaches itself on random timetables, aac781a (exhaustive web tests, no PR); data generated at random
  test("a connection at a station reaches itself onward and backward, also on board where it may not get on or off", () => {
    // Its stop-to-stop stretches, waits and walks (standing in a train is the moment's own stay).
    const stretches = (c: Route): Segment[] =>
      c.pieces.flatMap((q): Segment[] => {
        const pts = pieces(q);
        if (pieceOf(q)?.kind !== "ride") return [[q, pts[0]?.[0] ?? 0, pts[pts.length - 1]?.[0] ?? 0]];
        return pts.flatMap((b, k): Segment[] => {
          const a = pts[k - 1];
          return a && a[2] !== b[2] ? [[q, a[0], b[0]]] : [];
        });
      });
    let all: Line[] = [];
    const pieceOf = (q: number): Line | undefined => all[q];
    const pieces = (q: number): readonly Pt[] => pieceOf(q)?.pts ?? [];
    let aboard = 0,
      split = 0;
    for (let seed = 1; seed <= 200; seed++) {
      const rnd = random(seed);
      const plot = randomPlot(rnd);
      all = plot.pieces;
      const net = network(all, base(all), plot.chains, true);
      plot.chains.forEach((c, i) => {
        const own = stretches(c);
        const sources: Source[] = [];
        c.pieces.forEach((pi, n) => {
          const p = all[pi];
          const first = p?.pts[0];
          if (!p || !first) return;
          // In its train where the network splits it into two runs at a stop: from the first's
          // arrival to the next's departure there.
          const next = all[c.pieces[n + 1] ?? -1];
          const last = p.pts[p.pts.length - 1];
          if (p.trip !== null && next?.trip === p.trip && last) {
            split++;
            sources.push({ at: [[last[2], last[0]]] }, { at: [[last[2], next.pts[0]?.[0] ?? last[0]]] });
          }
          // Every wait reached at its own time.
          if (p.kind === "wait") sources.push({ at: [[first[2], first[0]]] });
          if (p.kind !== "ride") return;
          // In its train standing at a stop between its ends, and riding through that station.
          p.pts.forEach((b, k) => {
            const a = p.pts[k - 1];
            // A stay: its first point and the next at its station (none before the first).
            if (a?.[2] !== b[2]) return;
            aboard++;
            sources.push(
              { at: [[a[2], a[0]]] },
              { at: [], fwd: [[a[2], -Infinity]], back: [[a[2], Infinity]], through: [a[2]] },
            );
          });
        });
        for (const src of sources)
          expect({ seed, chain: i, src, ok: within(own, net.reach(src)) }).toEqual({ seed, chain: i, src, ok: true });
      });
    }
    // Not vacuous: many trains stand between their ends.
    expect(aboard).toBeGreaterThan(100);
    expect(split).toBeGreaterThan(50);
  });

  // The closure the slow way: relax every stretch and walk until nothing
  // changes, then mark what is reached as the fast way does.
  function slowReach(pieces: readonly Line[], chains: readonly Route[], src: Source): Segment[] {
    const net = network(pieces, base(pieces), chains, true);
    const ea = new Map<number, number>(),
      ld = new Map<number, number>(),
      boarded = new Map<number, number>(),
      alighted = new Map<number, number>();
    // Keep the earlier (later) time; whether it changed.
    const earlier = (m: Map<number, number>, x: number, t: number): boolean => {
      const v = m.get(x);
      if (v !== undefined && v <= t) return false;
      m.set(x, t);
      return true;
    };
    const later = (m: Map<number, number>, x: number, t: number): boolean => {
      const v = m.get(x);
      if (v !== undefined && v >= t) return false;
      m.set(x, t);
      return true;
    };
    for (const [s, t] of [...src.at, ...(src.fwd ?? [])]) earlier(ea, s, t);
    for (const [s, t] of [...src.at, ...(src.back ?? [])]) later(ld, s, t);
    if (src.ride) {
      boarded.set(src.ride.trip, src.ride.from);
      alighted.set(src.ride.trip, src.ride.until);
    }
    // On board where the source is: a train standing at a moment's station then (a standing
    // stretch, or where two runs of it meet as the page's search joins them, the first's last
    // call the second's first, both with a height), or calling at a station ridden through.
    const aboard = (trip: number, s: number, from: number, to: number): void => {
      for (const [x, t] of src.at)
        if (x === s && from <= t && t <= to) {
          earlier(boarded, trip, t);
          later(alighted, trip, t);
        }
    };
    for (const p of pieces)
      for (const q of pieces) {
        const end = p.pts[p.pts.length - 1],
          start = q.pts[0];
        if (p.trip !== null && p.trip === q.trip && p.span && p.span[1] === q.span?.[0] && end && end[2] === start?.[2])
          aboard(p.trip, end[2], end[0], start[0]);
      }
    for (const {
      trip,
      calls,
      pts: [a, b],
    } of net.rides) {
      if (calls[0] && a[2] === b[2]) aboard(trip, a[2], a[0], b[0]);
      if (calls[1] && src.through?.includes(b[2])) earlier(boarded, trip, b[0]);
      if (calls[0] && src.through?.includes(a[2])) later(alighted, trip, a[0]);
    }
    const walks = [...net.walks.keys()].map((pi) => pieces[pi]?.pts ?? []);
    for (let changed = true; changed;) {
      changed = false;
      for (const {
        trip,
        stops,
        pts: [a, b],
      } of net.rides) {
        const there = ea.get(a[2]),
          on = boarded.get(trip);
        // Boarded and left only where the train allows it.
        if (stops[0] && there !== undefined && there <= a[0]) changed = earlier(boarded, trip, a[0]) || changed;
        // Standing where the picked train is boarded leads nowhere else.
        const boarding = src.ride?.trip === trip && b[0] <= src.ride.from;
        if (stops[1] && on !== undefined && on <= a[0] && !boarding) changed = earlier(ea, b[2], b[0]) || changed;
        const by = ld.get(b[2]),
          off = alighted.get(trip);
        if (stops[1] && by !== undefined && by >= b[0]) changed = later(alighted, trip, b[0]) || changed;
        if (stops[0] && off !== undefined && off >= b[0]) changed = later(ld, a[2], a[0]) || changed;
      }
      for (const pts of walks) {
        const a = pts[0],
          b = pts[pts.length - 1];
        if (!a || !b) continue;
        const there = ea.get(a[2]),
          by = ld.get(b[2]);
        if (there !== undefined) changed = earlier(ea, b[2], there + b[0] - a[0]) || changed;
        if (by !== undefined) changed = later(ld, a[2], by - b[0] + a[0]) || changed;
      }
    }
    const raw = new Map<number, Interval[]>();
    const add = (pi: number, a: number, b: number): void => {
      raw.set(pi, [...(raw.get(pi) ?? []), [a, b]]);
    };
    for (const {
      trip,
      piece,
      pts: [a, b],
    } of net.rides) {
      const on = boarded.get(trip),
        off = alighted.get(trip);
      if ((on !== undefined && on <= a[0]) || (off !== undefined && off >= b[0])) add(piece, a[0], b[0]);
    }
    for (const pi of net.waits) {
      const pts = pieces[pi]?.pts ?? [];
      const first = pts[0],
        last = pts[pts.length - 1];
      if (!first || !last) continue;
      const there = ea.get(first[2]),
        by = ld.get(first[2]);
      if (there !== undefined && last[0] >= there) add(pi, Math.max(first[0], there), last[0]);
      if (by !== undefined && first[0] <= by) add(pi, first[0], Math.min(last[0], by));
    }
    for (const pi of net.walks.keys()) {
      const pts = pieces[pi]?.pts ?? [];
      const a = pts[0],
        b = pts[pts.length - 1];
      if (!a || !b) continue;
      const there = ea.get(a[2]),
        by = ld.get(b[2]);
      if ((there !== undefined && there <= a[0]) || (by !== undefined && by >= b[0])) add(pi, a[0], b[0]);
    }
    const out: Segment[] = [];
    for (const [pi, list] of raw) for (const [a, b] of mergeIntervals(list)) out.push([pi, a, b]);
    return out;
  }

  // Origin: feature — property test: reach equals relaxing every stretch and walk to a fixpoint (slowReach) on random timetables, afbfda2 (mutant pass, no PR)
  test("the same as relaxing every stretch and walk until nothing changes", () => {
    const show = (segments: readonly Segment[]): string[] => segments.map((x) => x.join(" ")).sort();
    let reaching = 0;
    for (let seed = 1; seed <= 200; seed++) {
      const rnd = random(seed);
      const { pieces, chains } = randomPlot(rnd);
      const net = network(pieces, base(pieces), chains, true);
      const s = rnd(5),
        t = 10 + rnd(30);
      // On a random stretch, as hovering it asks.
      const r = net.rides[rnd(net.rides.length)];
      const sources: Source[] = [
        { at: [[s, t]] },
        { at: [], back: [[s, t]] },
        { at: [], fwd: [[s, t]] },
        // A station picked: at it any time, also riding through it.
        { at: [], fwd: [[s, -Infinity]], back: [[s, Infinity]], through: [s] },
      ];
      if (r) sources.push(onStretch(r));
      // Where a train is split into two runs: just before the second leaves, and just after.
      for (const p of pieces) {
        const first = p.pts[0];
        if (p.span?.[0] && first) sources.push({ at: [[first[2], first[0] - 1]] }, { at: [[first[2], first[0] + 1]] });
      }
      for (const src of sources) {
        const fast = net.reach(src);
        if (fast.length) reaching++;
        expect({ seed, src, reach: show(fast) }).toEqual({ seed, src, reach: show(slowReach(pieces, chains, src)) });
      }
    }
    expect(reaching).toBeGreaterThan(400);
  });

  // Origin: feature — property test: alike moments at a station reach the same on random timetables, 0ce3169 (PR #65, Flourish finding 6461)
  test("two moments at a station alike reach the same", () => {
    const show = (segments: readonly Segment[]): string[] => segments.map((x) => x.join(" ")).sort();
    let alike = 0;
    for (let seed = 1; seed <= 200; seed++) {
      const rnd = random(seed);
      const { pieces, chains } = randomPlot(rnd);
      const net = network(pieces, base(pieces), chains, true);
      const stations = [...net.stays.keys()];
      const s = stations[rnd(stations.length)] ?? 0;
      for (let t1 = 0; t1 <= 60; t1 += 3)
        for (let t2 = t1 + 1; t2 <= 60; t2 += 4) {
          if (net.moment(s, t1) !== net.moment(s, t2)) continue;
          alike++;
          const [r1, r2] = [t1, t2].map((t) => show(net.reach({ at: [[s, t]] })));
          expect({ seed, s, t1, t2, reach: r2 }).toEqual({ seed, s, t1, t2, reach: r1 });
        }
    }
    expect(alike).toBeGreaterThan(1000);
  });
});

describe("a picked stretch", () => {
  // Origin: bug — a picked stretch led on from where it starts, be3557f (no PR traced); data invented
  test("leads on from where it ends, not from where it starts", () => {
    // Train 1 calls at B (standing 10–10) on its way from A to C; train 2 an
    // hour later. On train 1 from B to C one is never at B to wait for train 2,
    // but at C for anything leaving after 20 (train 3).
    const plot = new Plot({
      T1: ride(1, [
        [A, 0],
        [B, 10, 10],
        [C, 20],
      ]),
      T2: ride(2, [
        [A, 60],
        [B, 70, 70],
        [C, 80],
      ]),
      T3: ride(3, [
        [C, 30],
        [D, 40],
      ]),
    });
    expect(plot.reach({ at: [], back: [[B, 10]], ride: { trip: 1, from: 10, until: 10 } })).toEqual([
      "T1 0-20",
      "T3 30-40",
    ]);
  });
});

describe("covers", () => {
  // Train 1 from station 0 (10) to 1 (20), standing there until 25, on to 2 (40); a wait at 1, 20–30.
  const lines = [
    ride(1, [
      [0, 10],
      [1, 20, 25],
      [2, 40],
    ]),
    wait(1, 20, 30),
  ];
  // Origin: feature — hover previews the click (covers), e87b31d (no PR); data invented
  test("a stretch shares time with a segment of its piece", () => {
    const seg: Segment[] = [[0, 15, 22]];
    expect([
      covers(seg, lines, { piece: 0, from: 10, to: 20 }),
      covers(seg, lines, { piece: 0, from: 20, to: 25 }),
      // Touching ends share nothing.
      covers(seg, lines, { piece: 0, from: 5, to: 15 }),
      covers(seg, lines, { piece: 0, from: 22, to: 40 }),
      covers(seg, lines, { piece: 1, from: 20, to: 30 }),
      // Any of several segments will do.
      covers([[1, 0, 5], ...seg], lines, { piece: 0, from: 10, to: 20 }),
    ]).toEqual([true, true, false, false, false, true]);
  });
  // Origin: feature — hover previews the click (covers), e87b31d (no PR); data invented
  test("an instant stretch lies in a segment, ends included", () => {
    const seg: Segment[] = [[0, 15, 22]];
    expect([14, 15, 22, 23].map((t) => covers(seg, lines, { piece: 0, from: t, to: t }))).toEqual([
      false,
      true,
      true,
      false,
    ]);
  });
  // Origin: feature — hover previews the click (covers), e87b31d (no PR); data invented
  test("a moment at a station lies in a wait or a standing train there", () => {
    const waiting: Segment[] = [[1, 20, 28]];
    const standing: Segment[] = [[0, 21, 40]];
    expect([
      covers(waiting, lines, { station: 1, t: 28 }),
      covers(waiting, lines, { station: 1, t: 29 }),
      covers(standing, lines, { station: 1, t: 23 }),
      // Riding on from the station is not being there.
      covers(standing, lines, { station: 1, t: 30 }),
      covers(standing, lines, { station: 2, t: 30 }),
      covers(standing, lines, { station: 0, t: 21 }),
      // Inside the segment's time but before (at) its start.
      covers([[1, 22, 28]], lines, { station: 1, t: 21 }),
      covers([[1, 22, 28]], lines, { station: 1, t: 22 }),
      // In the segment's time, but before the wait there begins.
      covers([[1, 15, 30]], lines, { station: 1, t: 19 }),
      covers(
        [
          [0, 0, 5],
          [1, 20, 28],
        ],
        lines,
        { station: 1, t: 21 },
      ),
      // The wait's ends count.
      covers([[1, 15, 35]], lines, { station: 1, t: 20 }),
      covers([[1, 15, 35]], lines, { station: 1, t: 30 }),
    ]).toEqual([true, false, true, false, false, false, false, true, false, true, true, true]);
  });
  // Origin: bug — a passed (cancelled) call counted as the train being there, b921908 (PR #57, Flourish finding 6456); data invented
  test("a train only passing a station (cancelled) is not there", () => {
    const calls: ([number, number] | [number, number, number])[] = [
      [0, 10],
      [1, 20, 25],
      [2, 40],
    ];
    const on: Segment[] = [[0, 10, 40]];
    expect([
      covers(on, [ride(1, calls, [1])], { station: 1, t: 23 }),
      covers(on, [ride(1, calls)], { station: 1, t: 23 }),
    ]).toEqual([false, true]);
  });
  // Origin: feature — station names the highlight doesn't touch fade, d7214d9 (PR #61); data invented
  test("stationsOf: calls inside a segment and stays sharing time with it", () => {
    const of = (seg: Segment[]): number[] => [...stationsOf(seg, lines)].sort((a, b) => a - b);
    expect([
      of([[0, 10, 40]]),
      // A call at an end of the segment counts.
      of([[0, 0, 10]]),
      of([[0, 40, 50]]),
      // Standing at 1 (20–25) only.
      of([[0, 21, 24]]),
      // Riding from 1 to 2, between the calls: neither.
      of([[0, 26, 39]]),
      // Waiting at 1 from 20 to 30, a moment of it.
      of([[1, 29, 29]]),
      of([[1, 31, 35]]),
      of([]),
      of([
        [0, 5, 12],
        [1, 30, 31],
      ]),
    ]).toEqual([[0, 1, 2], [0], [2], [1], [], [1], [], [], [0, 1]]);
    // Only passing 1 (cancelled there), standing or not: not touched.
    const passing = [
      ride(
        1,
        [
          [0, 10],
          [1, 20, 25],
          [2, 40],
        ],
        [1],
      ),
    ];
    expect([...stationsOf([[0, 10, 40]], passing)]).toEqual([0, 2]);
    expect([...stationsOf([[0, 21, 24]], passing)]).toEqual([]);
  });
});

describe("picked moments and stations are met on board, whatever the train allows there", () => {
  /** A train as both the highlight and the page's search read it (one run). */
  const train = (
    trip: number,
    calls: ([number, number] | [number, number, number])[],
    rules: { noBoard?: number[]; noAlight?: number[] },
    from = 0,
  ): Line & Stretch => ({
    ...ride(trip, calls, [], [], rules),
    span: [from, from + calls.length - 1],
    starts: from === 0,
  });
  /**
   * The connections the page's search lists through `needs` from `origin` to `destination`
   * (switch on), and whether the highlight from `src` covers every stop-to-stop stretch they ride
   * (what can be hovered and picked as a train; standing is a stay, the moment's own).
   */
  function agree(
    pieces: (Line & Stretch)[],
    needs: Need[],
    src: Source,
    origin: number,
    destination: number,
  ): { listed: number; covered: boolean } {
    const base = pieces.map((_, i) => i);
    const limits: Limits = {
      origin,
      destination,
      start: 0,
      end: 2000,
      extra: 0,
      missedBy: 0,
      minTransfer: 0,
      restricted: true,
    };
    const listed = bestConnections(pieces, base, limits, needs);
    const reached = network(pieces, base, [], true).reach(src);
    const covered = listed.every((c) =>
      c.steps.every((s) => {
        if (s.kind !== "ride") return true;
        const [dep, arr] = [s.calls[0]?.dep ?? 0, s.calls[s.calls.length - 1]?.arr ?? 0];
        // Every run of its train.
        return pieces.every((p, pi) =>
          p.trip !== s.trip
            ? true
            : p.pts.every((b, k) => {
                const a = p.pts[k - 1];
                if (!a || a[2] === b[2] || a[0] < dep || b[0] > arr) return true;
                return covers(reached, pieces, { piece: pi, from: a[0], to: b[0] });
              }),
        );
      }),
    );
    return { listed: listed.length, covered };
  }

  // Origin: recorded — Snälltåget's NT from Stockholm (Entur's ServiceJourney fae5d39f),
  // Transitous departures at Lund C for 21 Dec 2026 (queried 4 Dec 2026), minutes UTC: Lund C (0)
  // 20:15 boarding only, Malmö C (1) 20:30/20:55 neither boarded nor left, København syd (2)
  // 21:33 alighting only. Review of PR #157 (comment 4811270172).
  const nt = [
    train(
      5,
      [
        [0, 1215],
        [1, 1230, 1255],
        [2, 1293],
      ],
      { noBoard: [1, 2], noAlight: [0, 1] },
    ),
  ];

  test("riding through Malmö C counts as being there: the highlight holds the whole train", () => {
    const station: Source = { at: [], fwd: [[1, -Infinity]], back: [[1, Infinity]], through: [1] };
    expect(agree(nt, [{ kind: "station", station: 1 }], station, 0, 2)).toEqual({ listed: 1, covered: true });
    // Standing in it there at 20:40 too.
    const moment: Source = { at: [[1, 1240]] };
    expect(agree(nt, [{ kind: "stay", station: 1, at: 1240 }], moment, 0, 2)).toEqual({ listed: 1, covered: true });
  });

  test("standing in it at Malmö C counts where the network splits it into two runs there", () => {
    // Origin: as above; split at Malmö C as the network may where no drawn connection rides
    // through (the page's search joins the runs). Review of PR #157 (comment 4814050714).
    const runs = [
      train(
        5,
        [
          [0, 1215],
          [1, 1230],
        ],
        { noBoard: [1], noAlight: [0, 1] },
      ),
      train(
        5,
        [
          [1, 1255],
          [2, 1293],
        ],
        { noBoard: [0, 1], noAlight: [0] },
        1,
      ),
    ];
    const moment: Source = { at: [[1, 1240]] };
    expect(agree(runs, [{ kind: "stay", station: 1, at: 1240 }], moment, 0, 2)).toEqual({ listed: 1, covered: true });
  });

  test("where the runs' shared stop has no height, the train stands at neither run's end", () => {
    // Origin: recorded — the same NT, Transitous departures at Eslöv for 21 Dec 2026 (queried 4
    // Dec 2026), minutes UTC: Eslöv (0) 20:03 boarding only, Lund C (1) 20:15 boarding only,
    // Malmö C (2) 20:30/20:55, København syd (3) 21:33/21:37 alighting only, Hamburg Hbf (4)
    // 04:05/04:09 next day alighting only. Split at Malmö C (calls 0–2 and 2–4) at a metric
    // without a height for it: one run ends at Lund, the next starts at København syd.
    const runs: Line[] = [
      {
        ...ride(
          5,
          [
            [0, 1203],
            [1, 1215],
          ],
          [],
          [],
          { noAlight: [0, 1] },
        ),
        span: [0, 2],
      },
      {
        ...ride(
          5,
          [
            [3, 1293, 1297],
            [4, 1685, 1689],
          ],
          [],
          [],
          { noBoard: [0, 1] },
        ),
        span: [2, 4],
      },
    ];
    // At Lund at 20:40 the train is long gone: none of it, as no one gets off it there.
    expect(network(runs, [0, 1], [], true).reach({ at: [[1, 1240]] })).toEqual([]);
  });

  test("standing in the ICE at Hamburg Hbf, where it may not be left, counts as being there", () => {
    // Origin: recorded — ICE 205, Transitous plan answers for 5 Dec 2026 (queried 5 Dec 2026),
    // minutes UTC: Hamburg-Altona (0) 15:26, Hamburg Dammtor (1) 15:32/15:34, Hamburg Hbf (2)
    // 15:38/15:45 and Hamburg-Harburg (3) 15:55/15:57 not to be left (southwards it serves Hamburg
    // only for boarding), Bremen Hbf (4) 16:41.
    const ice = [
      train(
        205,
        [
          [0, 926],
          [1, 932, 934],
          [2, 938, 945],
          [3, 955, 957],
          [4, 1001],
        ],
        { noAlight: [1, 2, 3] },
      ),
    ];
    const moment: Source = { at: [[2, 940]] };
    expect(agree(ice, [{ kind: "stay", station: 2, at: 940 }], moment, 0, 4)).toEqual({ listed: 1, covered: true });
  });
});

// Origin: feature — how much the plot draws, the user's request of 14 Dec 2026, this commit; data invented, as the
// other reach tests' (the plot tests cover a recorded plot as a whole). The network: T1 A → B (standing 10–12) → C,
// a wait at B merged over two connections (10–50, as the server sends it), T2 B → C at 30, T3 B → E at 50, a walk
// C → D at 20. Drawn: one connection, T1 to B, a wait there to 30 (its own pieces, as the page draws a connection),
// T2, a walk C → D at 40; and another connection's wait and walk alike (the walk added to kill CI's Stryker mutant
// `drawn !== null` in the walks' dedup on #173). Point: of the network's rides only the stretches drawn, with the
// network's own rules; the waits and walks drawn in place of the network's, each once; nothing else; and reach keeps
// to them.
test("drawing part of the network: only the stretches drawn, their waits and walks once, and reach over them", () => {
  const plot = new Plot({
    T1: ride(1, [
      [A, 0],
      [B, 10, 12],
      [C, 20],
    ]),
    waitB: wait(B, 10, 50),
    T2: ride(2, [
      [B, 30],
      [C, 40],
    ]),
    T3: ride(3, [
      [B, 50],
      [E, 60],
    ]),
    w: walk(C, 20, D, 25),
    own1: ride(1, [
      [A, 0],
      [B, 10],
    ]),
    ownWait: wait(B, 10, 30),
    own2: ride(2, [
      [B, 30],
      [C, 40],
    ]),
    otherWait: wait(B, 10, 30),
    ownWalk: walk(C, 40, D, 45),
    otherWalk: walk(C, 40, D, 45),
  });
  const base = ["T1", "waitB", "T2", "T3", "w"].map((n) => plot.index(n));
  const shown = ["own1", "ownWait", "own2", "otherWait", "ownWalk", "otherWalk"].map((n) => plot.index(n));
  const net = network(plot.pieces, base, [], true, shown);
  expect(net.rides.map((r) => [plot.names[r.piece], r.pts[0][0], r.pts[1][0]])).toEqual([
    ["T1", 0, 10],
    ["T2", 30, 40],
  ]);
  expect([net.waits.map((pi) => plot.names[pi]), [...net.walks.keys()].map((pi) => plot.names[pi])]).toEqual([
    ["ownWait"],
    ["ownWalk"],
  ]);
  expect(plot.show(net.reach({ at: [[A, 0]] }))).toEqual(["T1 0-10", "T2 30-40", "ownWait 10-30", "ownWalk 40-45"]);
});
