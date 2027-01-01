import { readFileSync } from "node:fs";
import { describe, expect, test } from "vitest";
import { type Data, addPiece, applyHeights, decodeData, extent, load } from "./data";
import { type Json, parseJson } from "./decode";
import { network } from "./reach";

// A real plot's data (Mannheim Hbf → Frankfurt Hbf, src/plot.rs output): one
// connection's stretches and two of its fallbacks'.
const text = readFileSync(new URL("../testdata/web/plot.json", import.meta.url), "utf8");
const json = parseJson(text);
const fresh = (): Data => decodeData(json, "data");
const MIN = 60e3;

/** The fixture with one value replaced at a path of keys and indices. */
function patched(path: (string | number)[], value: Json): Json {
  const go = (v: Json, rest: (string | number)[]): Json => {
    const [key, ...more] = rest;
    if (key === undefined) return value;
    if (Array.isArray(v) && typeof key === "number") return v.map((x: Json, i) => (i === key ? go(x, more) : x));
    if (typeof v === "object" && v !== null && !Array.isArray(v) && typeof key === "string")
      return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, k === key ? go(x, more) : x]));
    throw new Error(`no ${String(key)}`);
  };
  return go(json, path);
}
function without(key: string, from: (string | number)[]): Json {
  const go = (v: Json, rest: (string | number)[]): Json => {
    const [k, ...more] = rest;
    if (Array.isArray(v) && typeof k === "number") return v.map((x: Json, i) => (i === k ? go(x, more) : x));
    if (typeof v === "object" && v !== null && !Array.isArray(v))
      return k === undefined
        ? Object.fromEntries(Object.entries(v).filter(([name]) => name !== key))
        : Object.fromEntries(Object.entries(v).map(([name, x]) => [name, name === k ? go(x, more) : x]));
    throw new Error(`no ${String(k)}`);
  };
  return go(json, from);
}

describe("decodeData", () => {
  // Origin: recorded — Mannheim Hbf → Frankfurt (Main) Hauptbahnhof, Transitous, 25 Oct 2026 (testdata/web/plot.json); test added aac781a (no PR)
  test("decodes the real sample", () => {
    const d = fresh();
    expect(d.title).toBe("Mannheim Hbf → Frankfurt (Main) Hauptbahnhof");
    expect(d.metrics.map((m) => m.id)).toEqual(["remaining-time", "fastest-real", "hyperbolic", "axis", "ratio"]);
    const { info, ...piece } = d.pieces[2] ?? { info: "" };
    expect(info).toMatch(/^U1 \(10001\) → Frankfurt \(Main\) Ginnheim Mitte/);
    expect(piece).toEqual({
      kind: "ride",
      trip: 3,
      pts: [
        [29881990, 2],
        [29881991, 8],
        [29881991, 8],
        [29881992, 9],
      ],
      skips: [],
      setdowns: [],
      no_board: [],
      no_alight: [],
      span: [0, 2],
      starts: false,
    });
  });

  // Origin: mutant — the plot data's `starts` (where a board says a train starts, PR #174) went undecoded in every test: the recorded samples predate it; data: the real sample, the third piece's flag added
  test("a ride says whether its train starts at its first call; plots made before say nothing", () => {
    const withFlag = (starts: Json): Json =>
      patched(["pieces", 2], {
        kind: "ride",
        info: "U1 (10001) → Frankfurt (Main) Ginnheim Mitte",
        trip: 3,
        pts: [
          [29881990, 2],
          [29881991, 8],
          [29881991, 8],
          [29881992, 9],
        ],
        skips: [],
        setdowns: [],
        no_board: [],
        no_alight: [],
        span: [0, 2],
        starts,
      });
    const d = decodeData(withFlag(true), "data");
    expect([d.pieces[2]?.starts, d.pieces[3]?.starts]).toEqual([true, false]);
    expect(() => decodeData(withFlag("yes"), "data")).toThrow("data.pieces[2].starts: expected a boolean");
  });

  // Origin: recorded — Mannheim Hbf → Frankfurt (Main) Hauptbahnhof, Transitous, 25 Oct 2026 (testdata/web/plot.json); single values replaced to make it malformed; asserted by feature aac781a (no PR)
  test("rejects malformed data, naming where", () => {
    const cases: [Json, string][] = [
      [patched(["pieces", 3, "kind"], "bus"), "data.pieces[3].kind: expected one of ride, wait, walk"],
      [patched(["pieces", 2, "pts", 1], [29881991, 8, 0]), "data.pieces[2].pts[1]: expected a pair"],
      [patched(["pieces", 2, "pts", 1, 1], "8"), "data.pieces[2].pts[1][1]: expected a number"],
      [patched(["pieces", 0, "trip"], "0"), "data.pieces[0].trip: expected a number"],
      [patched(["metrics", 1, "heights", 4], "2"), "data.metrics[1].heights[4]: expected a number"],
      [patched(["about", 1], 1), "data.about[1]: expected a string"],
      [patched(["back"], 1), "data.back: expected a string"],
      [without("tz", []), "data.tz: expected a value"],
      [without("end", ["limits"]), "data.limits.end: expected a value"],
      [patched(["limits", "extra"], "3"), "data.limits.extra: expected a number"],
    ];
    for (const [value, message] of cases) expect(() => decodeData(value, "data")).toThrow(message);
  });

  // Origin: mutant — the plot data's `bahn` (bahn.de booking links, PR #193) went undecoded in every test: the recorded samples predate it; data: ICE 983's calls as umstieg's live search Ingolstadt Hbf → Holzkirchen (22 Dec 2026, searched 21 Dec) sent them, a München Hbf stop number added to its last call, then single values made malformed
  test("the trains for bahn.de come with their calls and stops; plots made before have none", () => {
    expect(fresh().bahn).toEqual({ stations: [], trains: [] });
    const withBahn = (bahn: Json): Json =>
      typeof json === "object" && json !== null && !Array.isArray(json)
        ? Object.fromEntries([...Object.entries(json), ["bahn", bahn]])
        : json;
    const ice = {
      name: "ICE           983",
      calls: [
        [0, 29965380, 29965382, null],
        [2, 29965422, null, "8000261"],
      ],
    };
    const bahn = { stations: ["8000183", null, "8000261"], trains: [null, ice, { ...ice, name: null }] };
    expect(decodeData(withBahn(bahn), "data").bahn).toEqual(bahn);
    const cases: [Json, string][] = [
      [withBahn({ ...bahn, stations: [1] }), "data.bahn.stations[0]: expected a string"],
      [withBahn({ ...bahn, trains: [{ ...ice, name: 1 }] }), "data.bahn.trains[0].name: expected a string"],
      [
        withBahn({ ...bahn, trains: [{ ...ice, calls: [[0, null, null]] }] }),
        "data.bahn.trains[0].calls[0]: expected four items",
      ],
      [
        withBahn({ ...bahn, trains: [{ ...ice, calls: [[0, null, null, null, null]] }] }),
        "data.bahn.trains[0].calls[0]: expected four items",
      ],
      [
        withBahn({ ...bahn, trains: [{ ...ice, calls: [["0", null, null, null]] }] }),
        "data.bahn.trains[0].calls[0][0]: expected a number",
      ],
      [
        withBahn({ ...bahn, trains: [{ ...ice, calls: [[0, "08:02", null, null]] }] }),
        "data.bahn.trains[0].calls[0][1]: expected a number",
      ],
      [
        withBahn({ ...bahn, trains: [{ ...ice, calls: [[0, null, "08:02", null]] }] }),
        "data.bahn.trains[0].calls[0][2]: expected a number",
      ],
      [
        withBahn({ ...bahn, trains: [{ ...ice, calls: [[0, null, null, 8000261]] }] }),
        "data.bahn.trains[0].calls[0][3]: expected a string",
      ],
      [withBahn({ stations: [] }), "data.bahn.trains: expected a value"],
      [withBahn({ trains: [] }), "data.bahn.stations: expected a value"],
      [withBahn({ stations: [], trains: [{ calls: [] }] }), "data.bahn.trains[0].name: expected a value"],
      [withBahn({ stations: [], trains: [{ name: "x" }] }), "data.bahn.trains[0].calls: expected a value"],
    ];
    for (const [value, message] of cases) expect(() => decodeData(value, "data")).toThrow(message);
  });

  // Origin: recorded — Mannheim Hbf → Frankfurt (Main) Hauptbahnhof, Transitous, 25 Oct 2026 (testdata/web/plot.json); single values replaced by null; asserted by feature aac781a (no PR)
  test("nullable fields take null", () => {
    expect(decodeData(patched(["back"], null), "data").back).toBeNull();
    expect(decodeData(patched(["metrics", 0, "heights", 3], null), "data").metrics[0]?.heights[3]).toBeNull();
  });
});

describe("load", () => {
  // Origin: recorded — Mannheim Hbf → Frankfurt (Main) Hauptbahnhof, Transitous, 25 Oct 2026 (testdata/web/plot.json); asserted by feature aac781a (no PR)
  test("minutes become milliseconds", () => {
    const plot = load(fresh());
    expect(plot.pieces[0]?.raw).toEqual([
      [29881949 * MIN, 0],
      [29881986 * MIN, 2],
    ]);
  });

  // Origin: recorded — Mannheim Hbf → Frankfurt (Main) Hauptbahnhof, Transitous, 25 Oct 2026 (testdata/web/plot.json); limits asserted by feature 027e6bb (PR #148, time box)
  test("the search's limits come in milliseconds: the time box and its tolerance", () => {
    expect(load(fresh()).limits).toEqual({
      origin: 0,
      destination: 3,
      start: 29337300 * MIN,
      end: 29337720 * MIN,
      extra: 180 * MIN,
      missedBy: 5 * MIN,
      minTransfer: 5 * MIN,
      // Kept to unless the page's switch says otherwise.
      restricted: true,
    });
  });

  // Origin: recorded — Mannheim Hbf → Frankfurt (Main) Hauptbahnhof, Transitous, 25 Oct 2026 (testdata/web/plot.json), whose waits 1, 3 and 9 still carry the `"warn": true` of a server before 4d9e0c0
  test("no network piece is a tight change, whatever an older recording says", () => {
    expect(load(fresh()).pieces.filter((p) => p.warn)).toEqual([]);
  });
});

describe("applyHeights", () => {
  // Origin: recorded — Mannheim Hbf → Frankfurt (Main) Hauptbahnhof, Transitous, 25 Oct 2026 (testdata/web/plot.json); test added aac781a (no PR)
  test("points get the metric's heights; rows highest first", () => {
    const plot = load(fresh());
    const rows = applyHeights(plot, 0);
    // remaining-time: Mannheim 36, Südbahnhof 4, … Frankfurt Hbf 0.
    expect(rows[0]).toEqual({ i: 0, name: "Mannheim Hbf", y: 36 });
    expect(rows.at(-1)).toEqual({ i: 1, name: "Frankfurt (Main) Hauptbahnhof", y: 0 });
    expect(rows.map((r) => r.y)).toEqual([...rows.map((r) => r.y)].sort((a, b) => b - a));
    expect(plot.pieces[0]?.pts).toEqual([
      [29881949 * MIN, 36, 0],
      [29881986 * MIN, 4, 2],
    ]);
    // Switching metric replaces the heights.
    applyHeights(plot, 4);
    expect(plot.pieces[0]?.pts.map((p) => p[1])).toEqual([100, 2.62]);
  });

  // Origin: recorded — Mannheim Hbf → Frankfurt (Main) Hauptbahnhof, Transitous, 25 Oct 2026 (testdata/web/plot.json); asserted by feature aac781a (no PR)
  test("equal heights are ordered by name", () => {
    const plot = load(fresh());
    // remaining-time 2: Ostendstraße (4), Hauptwache (6), Willy-Brandt-Platz (9).
    const twos = applyHeights(plot, 0).filter((r) => r.y === 2);
    expect(twos.map((r) => r.name)).toEqual([
      "Frankfurt (Main) Hauptwache",
      "Frankfurt (Main) Ostendstraße",
      "Frankfurt (Main) Willy-Brandt-Platz",
    ]);
  });

  // Origin: recorded — Mannheim Hbf → Frankfurt (Main) Hauptbahnhof, Transitous, 25 Oct 2026 (testdata/web/plot.json); Südbahnhof's height replaced by null; asserted by feature aac781a (no PR)
  test("stations without a height are left out of rows and lines", () => {
    // No height for Südbahnhof (2), where the connection changes.
    const plot = load(decodeData(patched(["metrics", 0, "heights", 2], null), "data"));
    const rows = applyHeights(plot, 0);
    expect(rows.map((r) => r.i)).not.toContain(2);
    expect(rows).toHaveLength(9);
    expect(plot.pieces[0]?.pts).toEqual([[29881949 * MIN, 36, 0]]);
    expect(plot.pieces[1]?.pts).toEqual([]);
  });
});

// Origin: recorded — Mannheim Hbf → Frankfurt (Main) Hauptbahnhof, Transitous, 25 Oct 2026 (testdata/web/plot.json); asserted by feature 1923916 (no PR)
test("extent: the network's times padded by 10 minutes, heights from 0, fallbacks ignored", () => {
  const plot = load(fresh());
  applyHeights(plot, 0);
  // The connection runs 09:29–10:15; its fallbacks until 10:35.
  expect(extent(plot, plot.network)).toEqual({ t0: (29881949 - 10) * MIN, t1: (29881995 + 10) * MIN, y0: 0, y1: 36 });
});

// Origin: recorded — Mannheim Hbf → Frankfurt (Main) Hauptbahnhof, Transitous, 25 Oct 2026 (testdata/web/plot.json); test added aac781a (no PR)
test("reach on the sample: on the ICE, the rest of the connection lies ahead", () => {
  const plot = load(fresh());
  applyHeights(plot, 0);
  const net = network(plot.pieces, plot.network, plot.chains, plot.limits.restricted);
  const ice = net.rides[0];
  if (!ice) throw new Error("no ride");
  const [a] = ice.pts;
  const reached = net.reach({ at: [], back: [[a[2], a[0]]], ride: { trip: ice.trip, from: a[0], until: a[0] } });
  // The ICE and every piece after it, whole; the fallbacks aren't in the network.
  expect(reached.map(([pi, from, to]) => [pi, (from / MIN) % 1000, (to / MIN) % 1000]).sort()).toEqual([
    [0, 949, 986],
    [1, 986, 990],
    [2, 990, 992],
    [3, 992, 993],
    [4, 993, 995],
  ]);
});
test("a piece the page adds is drawn at the heights shown, and its connection counts on hover", () => {
  // Origin: review finding 4810173471 on PR #157: flipping the switch listed connections whose
  // pieces had no points (no preview, not counted on hover). The sample's ICE 692 stretch, as a
  // connection the page finds anew (its own piece, as `chainOf` adds it).
  const plot = load(fresh());
  applyHeights(plot, 0);
  const ice = plot.pieces[0];
  if (!ice) throw new Error("no ride");
  const added = addPiece(plot, { kind: "ride", info: ice.info, warn: false, trip: ice.trip, raw: ice.raw }, 0);
  expect(plot.pieces[added]?.pts).toEqual(ice.pts);
  const net = network(plot.pieces, plot.network, [{ pieces: [added] }], true);
  // Its one stretch, Mannheim Hbf → Frankfurt Süd, is the network's ICE 692 stretch.
  expect(net.rides.filter((r) => r.chains.has(0)).map((r) => r.piece)).toEqual([0]);
});
