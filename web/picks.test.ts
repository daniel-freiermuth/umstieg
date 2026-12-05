import { describe, expect, test } from "vitest";
import type { Pt } from "./geometry";
import { type Picked, atHeights, narrow, pinAfter, reachedOver, toggle } from "./picks";
import { type Line, type Network, type Ride, type Segment, type Source, covers, network, onStretch } from "./reach";

const pick = (id: string, station: number | null, segments: Segment[] | null = null): Picked => ({
  id,
  info: id,
  pts: [],
  raw: [],
  need: station === null ? null : { kind: "station", station },
  reach: segments === null ? null : { key: `r:${id}`, segments },
});
const sorted = (segments: readonly Segment[]): Segment[] =>
  [...segments].sort((a, b) => a[0] - b[0] || a[1] - b[1] || a[2] - b[2]);

describe("narrow", () => {
  test("nothing picked lists nothing", () => {
    expect(narrow([])).toBeNull();
  });

  test("connections must pass every pick that asks something of them", () => {
    const c = narrow([pick("Mannheim", 5), pick("anything", null), pick("Ludwigshafen", 2)]);
    expect(c?.needs).toEqual([
      { kind: "station", station: 5 },
      { kind: "station", station: 2 },
    ]);
    expect(c?.info).toBe("Mannheim + anything + Ludwigshafen");
  });

  test("the highlight is what every highlighted pick reaches, whatever the order", () => {
    const a = pick("a", null, [
      [0, 0, 10],
      [1, 5, 20],
    ]);
    const b = pick("b", null, [
      [0, 5, 15],
      [2, 0, 9],
    ]);
    const plain = pick("c", null);
    const ab = narrow([a, plain, b])?.reach;
    const ba = narrow([b, a, plain])?.reach;
    expect(sorted(ab?.segments ?? [])).toEqual([[0, 5, 10]]);
    expect(sorted(ba?.segments ?? [])).toEqual([[0, 5, 10]]);
    // The key changes with the picks, so the highlight is redrawn.
    expect(ab?.key).toBe("r:a|c|r:b");
  });

  test("picks without a highlight have none together", () => {
    expect(narrow([pick("a", 1), pick("b", 1)])?.reach).toBeNull();
  });
});

describe("pinAfter", () => {
  const cases: [string, number[], number | null, number | null][] = [
    ["one left is selected", [4], null, 4],
    ["one left replaces the old selection", [4], 7, 4],
    ["the selection stays while listed", [3, 7, 9], 7, 7],
    ["the selection goes when no longer listed", [3, 9], 7, null],
    ["nothing selected stays so", [3, 9], null, null],
    ["an empty list selects nothing", [], 7, null],
  ];
  for (const [name, chains, pinned, expected] of cases)
    test(name, () => {
      expect(pinAfter(chains, pinned)).toBe(expected);
    });
});

describe("toggle", () => {
  test("adds a new pick at the end and removes a picked one by id", () => {
    const a = pick("a", 1),
      b = pick("b", 2);
    const picks = toggle(toggle([], a), b);
    expect(picks.map((p) => p.id)).toEqual(["a", "b"]);
    // The same line clicked again is a new object with the same id.
    expect(toggle(picks, pick("a", 1)).map((p) => p.id)).toEqual(["b"]);
    expect(picks.map((p) => p.id)).toEqual(["a", "b"]);
  });
});

describe("atHeights", () => {
  // A piece's calls as (time, station), whatever the metric.
  const piece = (...raw: [number, number][]): { raw: [number, number][] } => ({ raw });
  // A pick of a stretch of piece 0, from its first to its last call.
  const stretch = (...raw: [number, number][]): Picked => ({
    ...pick("ride", null),
    raw,
    spot: { piece: 0, from: raw[0]?.[0] ?? 0, to: raw[raw.length - 1]?.[0] ?? 0 },
  });
  // Where a marker is drawn: time and height.
  const drawn = (p: Picked | undefined): number[][] => (p?.pts ?? []).map(([t, y]) => [t, y]);

  test("a picked stretch follows its line in the new metric, through stops that only now have a height", () => {
    // A (station 0) at 0 → X (1) at 5 → C (2) at 10, picked where X had no
    // height: the line, and the pick, went straight A → C.
    const ride: Picked = {
      ...stretch([0, 0], [10, 2]),
      pts: [
        [0, 120, 0],
        [10, 0, 2],
      ],
      need: { kind: "ride", trip: 4, from: 0, at: 0, to: 2, until: 10 },
      reach: { key: "r", segments: [[0, 0, 10]] },
    };
    const [r] = atHeights([ride], [piece([0, 0], [5, 1], [10, 2])], [10, 50, 0]);
    expect(drawn(r)).toEqual([
      [0, 10],
      [5, 50],
      [10, 0],
    ]);
    expect({ ...r, pts: ride.pts }).toEqual(ride);
    expect(ride.pts[0]).toEqual([0, 120, 0]);
  });

  test("a picked stretch ending at a stop the new metric has no height for stays on the line past it", () => {
    const ride = stretch([0, 0], [5, 1]);
    expect(drawn(atHeights([ride], [piece([0, 0], [5, 1], [10, 2])], [10, null, 0])[0])).toEqual([
      [0, 10],
      [5, 5],
    ]);
  });

  test("a picked stretch starting at a stop the new metric has no height for starts on the line before it", () => {
    const ride = stretch([15, 1], [20, 2]);
    expect(drawn(atHeights([ride], [piece([10, 0], [15, 1], [20, 2])], [10, null, 0])[0])).toEqual([
      [15, 5],
      [20, 0],
    ]);
  });

  test("a picked stretch the line no longer runs along is left out", () => {
    // A has no height in the new metric, and the line starts at B.
    const ride = stretch([0, 0], [10, 1]);
    expect(atHeights([ride], [piece([0, 0], [10, 1], [20, 2])], [null, 20, 0])[0]?.pts).toEqual([]);
  });

  test("a picked stretch ending at a stop with no height in a hop that takes no time ends where that hop starts", () => {
    // A at 0 → B at 10 → X at 10 → C at 10, picked A → X, X now without a height.
    const ride = stretch([0, 0], [10, 2]);
    expect(drawn(atHeights([ride], [piece([0, 0], [10, 1], [10, 2], [10, 3])], [30, 20, null, 0])[0])).toEqual([
      [0, 30],
      [10, 20],
    ]);
  });

  test("a picked stretch keeps to its stops where the next or last hop takes no time", () => {
    // A at 0 → B at 10 → C at 10 → D at 20: B → C is a hop of its own.
    const line = piece([0, 0], [10, 1], [10, 2], [20, 3]);
    const heights = [30, 20, 10, 0];
    const [ab, bc, cd, ac] = atHeights(
      [stretch([0, 0], [10, 1]), stretch([10, 1], [10, 2]), stretch([10, 2], [20, 3]), stretch([0, 0], [10, 2])],
      [line],
      heights,
    );
    expect(drawn(ab)).toEqual([
      [0, 30],
      [10, 20],
    ]);
    expect(drawn(bc)).toEqual([
      [10, 20],
      [10, 10],
    ]);
    expect(drawn(cd)).toEqual([
      [10, 10],
      [20, 0],
    ]);
    // Picked where B had no height: A → C, now through B.
    expect(drawn(ac)).toEqual([
      [0, 30],
      [10, 20],
      [10, 10],
    ]);
  });

  // Picked as station 1's row, and as a stay at station 2.
  const station: Picked = {
    ...pick("station", 1),
    pts: [
      [0, 90, 1],
      [20, 90, 1],
    ],
    raw: [
      [0, 1],
      [20, 1],
    ],
  };
  const stay: Picked = {
    ...pick("stay", null),
    pts: [
      [5, 40, 2],
      [15, 40, 2],
    ],
    raw: [
      [5, 2],
      [15, 2],
    ],
    spot: { station: 2, t: 8 },
  };

  test("a station's row or a stay moves to the station's height, and is left out without one, as its line is", () => {
    const [s, w] = atHeights([station, stay], [], [null, 250, null]);
    expect(s?.pts).toEqual([
      [0, 250, 1],
      [20, 250, 1],
    ]);
    expect(w?.pts).toEqual([]);
  });

  test("a station's row or a stay is back on its line after a metric that left its station out", () => {
    const [s, w] = atHeights(atHeights([station, stay], [], [null, null, null]), [], [null, 250, 30]);
    expect(s?.pts).toEqual([
      [0, 250, 1],
      [20, 250, 1],
    ]);
    expect(w?.pts).toEqual([
      [5, 30, 2],
      [15, 30, 2],
    ]);
  });
});

describe("reachedOver", () => {
  // The network as drawn at `heights`: stations without one are left out of the lines.
  const drawnAt = (pieces: Pick<Line, "kind" | "trip" | "raw">[], heights: (number | null)[]): Network =>
    network(
      pieces.map((p): Line => ({
        ...p,
        warn: false,
        pts: p.raw.flatMap(([t, s]): Pt[] => {
          const h = heights[s] ?? null;
          return h === null ? [] : [[t, h, s]];
        }),
        skips: [],
        setdowns: [],
        noBoard: [],
        noAlight: [],
      })),
      pieces.map((_, k) => k),
      [],
      true,
    );
  // Train 0: A (station 0) at 0 → X (1) at 10 → B (2) at 20; train 1: X at 15 → C (3) at 30.
  const trains: Pick<Line, "kind" | "trip" | "raw">[] = [
    {
      kind: "ride",
      trip: 0,
      raw: [
        [0, 0],
        [10, 1],
        [20, 2],
      ],
    },
    {
      kind: "ride",
      trip: 1,
      raw: [
        [15, 1],
        [30, 3],
      ],
    },
  ];
  const withX = drawnAt(trains, [30, 20, 10, 0]),
    withoutX = drawnAt(trains, [30, null, 10, 0]);
  // Station A's row, picked: what is reachable through it at any time.
  const from: Source = { at: [], fwd: [[0, -Infinity]], back: [[0, Infinity]] };
  const picked = (net: Network): Picked => ({
    ...pick("station:0", 0),
    reach: { key: "station:0", segments: net.reach(from), from },
  });

  test("a pick's highlight after a metric switch is what picking it there reaches, both ways", () => {
    // Changing to train 1 at X takes X on the lines.
    expect(sorted(withX.reach(from))).toEqual([
      [0, 0, 20],
      [1, 15, 30],
    ]);
    expect(withoutX.reach(from)).toEqual([[0, 0, 20]]);
    expect(reachedOver([picked(withX)], withoutX)).toEqual([picked(withoutX)]);
    expect(reachedOver([picked(withoutX)], withX)).toEqual([picked(withX)]);
  });

  test("a picked moment at a station is named as the new heights' network names it, apart from moments reaching otherwise", () => {
    // A wait at station 0 from 0 to 100; train 0 leaves it at 50 for station 1,
    // which has no height at first: alike moments at 10 and 70 there, not after.
    const pieces: Pick<Line, "kind" | "trip" | "raw">[] = [
      {
        kind: "wait",
        trip: null,
        raw: [
          [0, 0],
          [100, 0],
        ],
      },
      {
        kind: "ride",
        trip: 0,
        raw: [
          [50, 0],
          [60, 1],
        ],
      },
    ];
    const before = drawnAt(pieces, [10, null]),
      after = drawnAt(pieces, [10, 5]);
    expect(before.moment(0, 10)).toBe(before.moment(0, 70));
    const src: Source = { at: [[0, 10]] };
    const stay = (net: Network): Picked => ({
      ...pick("stay:0:0", null),
      reach: { key: net.moment(0, 10), segments: net.reach(src), from: src },
    });
    const [moved] = reachedOver([stay(before)], after);
    expect(moved).toEqual(stay(after));
    // Hovering the stay at 70 there reaches less (the train has left), and is named apart.
    expect(after.reach({ at: [[0, 70]] })).not.toEqual(moved?.reach?.segments);
    expect(moved?.reach?.key).not.toBe(after.moment(0, 70));
  });

  test("a picked stretch whose stops lose their height reaches what picking the line it lies on there does, and again its own after switching back", () => {
    const ride = (trip: number, ...raw: [number, number][]): Pick<Line, "kind" | "trip" | "raw"> => ({
      kind: "ride",
      trip,
      raw,
    });
    const pieces = [
      // Another train under way at 10.
      ride(2, [5, 4], [15, 5]),
      // Train 0 at stations 0, 1, 2, 3 at 0, 10, 20, 30, its later part listed first.
      ride(0, [20, 2], [30, 3]),
      ride(0, [0, 0], [10, 1], [20, 2]),
      // From station 2 at 25: one getting off train 0 there catches it.
      ride(1, [25, 2], [40, 3]),
      // From station 1 at 12: one on train 0 from 10 on does not.
      ride(3, [12, 1], [22, 4]),
    ];
    // Station 1 loses its height: train 0 runs 0 → 20 at once.
    const all = drawnAt(pieces, [5, 4, 3, 2, 1, 0]),
      merged = drawnAt(pieces, [5, null, 3, 2, 1, 0]);
    const stretchAt = (net: Network, t: number): Ride => {
      const r = net.rides.find((x) => x.trip === 0 && x.pts[0][0] === t);
      if (r === undefined) throw new Error(`no stretch from ${String(t)}`);
      return r;
    };
    // Picked 10 → 20; it now lies on the line 0 → 20.
    const src = onStretch(stretchAt(all, 10));
    const picked: Picked = {
      ...pick("ride:0:10:20", null),
      reach: { key: "ride:0:10:20", segments: all.reach(src), from: src },
    };
    const [moved] = reachedOver([picked], merged);
    const segments = moved?.reach?.segments ?? [];
    expect(segments).toEqual(merged.reach(onStretch(stretchAt(merged, 0))));
    expect(covers(segments, [], { piece: 2, from: 0, to: 20 })).toBe(true);
    expect(covers(segments, [], { piece: 3, from: 25, to: 40 })).toBe(true);
    expect(reachedOver(moved ? [moved] : [], all)).toEqual([picked]);
    expect(covers(picked.reach?.segments ?? [], [], { piece: 4, from: 12, to: 22 })).toBe(false);
  });

  test("highlights from anything but one moment at a station keep their name", () => {
    const sources: Source[] = [
      from,
      { at: [], back: [[0, 0]], ride: { trip: 0, from: 0, until: 0 } },
      {
        at: [
          [0, 0],
          [1, 10],
        ],
      },
      { at: [[0, 0]], fwd: [[1, 10]] },
      { at: [[0, 0]], back: [[1, 10]] },
      { at: [[0, 0]], ride: { trip: 0, from: 0, until: 0 } },
    ];
    for (const src of sources) {
      const p: Picked = { ...pick("p", null), reach: { key: "k", segments: [], from: src } };
      expect(reachedOver([p], withX)).toEqual([{ ...p, reach: { key: "k", segments: withX.reach(src), from: src } }]);
    }
  });

  test("picks without a highlight stay as they are", () => {
    const plain = pick("walk", null);
    expect(reachedOver([plain], withX)).toEqual([plain]);
  });

  test("a picked train stretch reaches over the network as the switch now says, both ways", () => {
    // Origin: recorded — IRIS plan boards of Hamburg Hbf (0) and Hamburg-Harburg (1), 24 Oct
    // 2026 10:00–11:00 (queried 24 Oct 2026), minutes after midnight, Berlin time: ME 82867 Hbf
    // 10:26 → Harburg 10:36, a wait there, ICE 686 Harburg 10:46 → Hbf 10:57, its departure at
    // Harburg hidden (not to be boarded there). Review of PR #157 (comment 4810938273).
    const line = (kind: Line["kind"], trip: number | null, raw: [number, number][], noBoard: number[] = []): Line => ({
      kind,
      warn: false,
      trip,
      pts: raw.map(([t, s]): Pt => [t, 10 * s, s]),
      raw,
      skips: [],
      setdowns: [],
      noBoard,
      noAlight: [],
    });
    const pieces = [
      line("ride", 82867, [
        [626, 0],
        [636, 1],
      ]),
      line("wait", null, [
        [636, 1],
        [646, 1],
      ]),
      line(
        "ride",
        686,
        [
          [646, 1],
          [657, 0],
        ],
        [0],
      ),
    ];
    const over = (restricted: boolean): Network => network(pieces, [0, 1, 2], [], restricted);
    // Picking ICE 686's stretch on a network, as the page does.
    const picked = (net: Network): Picked => {
      const ice = net.rides.find((r) => r.trip === 686);
      if (!ice) throw new Error("no ICE 686");
      const from = onStretch(ice);
      return { ...pick("ice", null), reach: { key: "ice", segments: net.reach(from), from } };
    };
    const [on, off] = [over(true), over(false)];
    // Not boarded at Harburg: the feeder and the wait lead nowhere; with the switch off they do.
    expect(sorted(picked(on).reach?.segments ?? [])).toEqual([[2, 646, 657]]);
    expect(sorted(picked(off).reach?.segments ?? [])).toEqual([
      [0, 626, 636],
      [1, 636, 646],
      [2, 646, 657],
    ]);
    // After a flip, the highlight as picked under the new setting (the pick keeps where it was
    // picked; what it reaches is found again).
    const highlight = (p: Picked[]): Segment[] => sorted(p[0]?.reach?.segments ?? []);
    expect(highlight(reachedOver([picked(off)], on))).toEqual(highlight([picked(on)]));
    expect(highlight(reachedOver([picked(on)], off))).toEqual(highlight([picked(off)]));
  });
});
