import { readFileSync } from "node:fs";
import { expect, test } from "vitest";
import { decodeData, load } from "./data";
import { parseJson } from "./decode";
import { Fallbacks, transfers } from "./fallback";
import { bestConnections } from "./raptor";
import { type Ground, Searches, clockIn } from "./search";

// A real plot's data (Mannheim Hbf → Frankfurt Hbf, src/plot.rs output, as
// in data.test.ts): ICE 692 to Frankfurt Süd, then U1 and U5 or RE54 to the
// Hbf; later U-Bahn trains are fallbacks. The sample's limits are made up
// for decoding; here they are the trip's: to Frankfurt Hbf, the box from
// 09:20 (leaving Mannheim) to 12:20, and its network has every piece, as the
// server sends every fallback's stretches.
const data = decodeData(parseJson(readFileSync(new URL("../testdata/web/plot.json", import.meta.url), "utf8")), "data");
const plot = load({
  ...data,
  network: data.pieces.map((_, i) => i),
  limits: { ...data.limits, destination: 1, start: 29881940, end: 29882120 },
});
/** The ground as plot.ts sends it to the worker, through a message's copy (structured clone). */
const ground: Ground = structuredClone({
  pieces: plot.pieces.map(({ kind, trip, raw, skips, setdowns, noBoard, noAlight, span, starts }) => ({
    kind,
    trip,
    raw,
    skips,
    setdowns,
    noBoard,
    noAlight,
    span,
    starts,
  })),
  network: plot.network,
  limits: plot.limits,
  names: plot.names,
  trips: plot.trips,
  tz: plot.tz,
});

// Origin: recorded — Mannheim Hbf → Frankfurt (Main) Hauptbahnhof, Transitous, 25 Oct 2026 (testdata/web/plot.json); feature: computations in a worker, c07965b (PR #155)
test("the worker's list is McRAPTOR's on the page's data, through messages' copies", () => {
  const answer = structuredClone(
    new Searches(ground).answer({ kind: "best", needs: [], restricted: true, minTransfer: plot.limits.minTransfer }),
  );
  const direct = bestConnections(plot.pieces, plot.network, plot.limits, []);
  expect(answer).toEqual({ kind: "best", found: direct });
  expect(direct.map((c) => c.steps.flatMap((s) => (s.kind === "ride" ? [plot.trips[s.trip]] : [])))).toEqual([
    [
      "ICE 692 → Berlin Gesundbrunnen",
      "U1 (10001) → Frankfurt (Main) Ginnheim Mitte",
      "U5 (2100024) → Frankfurt (Main) Hauptbahnhof",
    ],
    ["ICE 692 → Berlin Gesundbrunnen", "RE54 (4608) → Frankfurt(Main)Hbf"],
  ]);
});

// Origin: recorded — Mannheim Hbf → Frankfurt (Main) Hauptbahnhof, Transitous, 25 Oct 2026 (testdata/web/plot.json); feature: computations in a worker, c07965b (PR #155); several plans at once, for the plot drawing their fallbacks (this commit)
test("the worker's fallbacks are fallback.ts's, for each plan one list per change, in order", () => {
  const searches = new Searches(ground);
  const best = searches.answer({ kind: "best", needs: [], restricted: true, minTransfer: plot.limits.minTransfer });
  if (best.kind !== "best") throw new Error(best.kind);
  const plans = best.found;
  expect(plans).toHaveLength(2);
  const answer = structuredClone(
    searches.answer({ kind: "fallbacks", plans, restricted: true, minTransfer: plot.limits.minTransfer }),
  );
  const fallbacks = new Fallbacks({ ...plot, clock: clockIn(plot.tz) });
  expect(answer).toEqual({
    kind: "fallbacks",
    fallbacks: plans.map((plan) => transfers(plan).map((_, change) => fallbacks.forChange(plan, change))),
  });
  // The first plan changes at Frankfurt Süd, then at Willy-Brandt-Platz.
  expect(answer.kind === "fallbacks" && answer.fallbacks[0]?.map((c) => c.map((a) => a.line))).toEqual([
    [
      "10:24 CET RE54 (4608) → 10:29 CET Frankfurt (Main) Hauptbahnhof",
      "10:28 CET U3 (30008) → 10:30 CET Frankfurt (Main) Willy-Brandt-Platz ‖3m⚠‖ 10:33 CET U4 (40001) → 10:35 CET Frankfurt (Main) Hauptbahnhof",
    ],
    ["10:33 CET U4 (40001) → 10:35 CET Frankfurt (Main) Hauptbahnhof"],
  ]);
});

// Origin: recorded — Mannheim Hbf → Frankfurt (Main) Hauptbahnhof, Transitous, 25 Oct 2026 (testdata/web/plot.json); feature: computations in a worker, c07965b (PR #155)
test("times are written as the page writes them, in the plot's zone", () => {
  // 29881949 unix minutes: the sample's ICE leaving Mannheim, Thursday 26 November 2026.
  expect(clockIn("Europe/Berlin")(29881949 * 60e3)).toBe("09:29 CET");
  expect(clockIn("Europe/London")(29881949 * 60e3)).toBe("08:29 GMT");
});

// Origin: recorded — Hamburg-Altona → Hamburg Bf. Harburg after Sun 6 Dec 2026 16:30
// (testdata/web/plot-altona-harburg.json, as plot.test.ts): southwards the ICEs may not be left
// at Harburg. One worker answers each request as the switch was when it was asked.
test("each request keeps to the restrictions or not, as it says", () => {
  const altona = load(
    decodeData(
      parseJson(readFileSync(new URL("../testdata/web/plot-altona-harburg.json", import.meta.url), "utf8")),
      "data",
    ),
  );
  const searches = new Searches(structuredClone({ ...altona, tz: altona.tz }));
  const count = (restricted: boolean): number => {
    const a = searches.answer({ kind: "best", needs: [], restricted, minTransfer: plot.limits.minTransfer });
    return a.kind === "best" ? a.found.length : -1;
  };
  expect([count(true), count(false), count(true)]).toEqual([30, 49, 30]);
  // A connection changing to the RE3 (82131) at Hamburg Hbf.
  const listed = searches.answer({ kind: "best", needs: [], restricted: true, minTransfer: plot.limits.minTransfer });
  const plan = (listed.kind === "best" ? listed.found : []).find((c) =>
    c.steps.some((s) => s.kind === "ride" && altona.trips[s.trip] === "RE3 (82131) → Uelzen"),
  );
  if (!plan) throw new Error("no connection with the RE3");
  const ices = (restricted: boolean): string[] => {
    const a = searches.answer({ kind: "fallbacks", plans: [plan], restricted, minTransfer: plot.limits.minTransfer });
    return a.kind === "fallbacks" ? a.fallbacks.flat(2).flatMap((f) => (f.line.includes("ICE") ? [f.line] : [])) : [];
  };
  // Missing the RE3 at Hamburg Hbf: the ICE 683 left at Harburg only with the switch off.
  expect(ices(true)).toEqual([]);
  expect(ices(false)).toContain("17:01 CET ICE 683 → 17:11 CET Hamburg Bf. Harburg");
  expect(ices(true)).toEqual([]);
});
