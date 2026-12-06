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
  pieces: plot.pieces.map(({ kind, trip, raw, skips, setdowns, span }) => ({ kind, trip, raw, skips, setdowns, span })),
  network: plot.network,
  limits: plot.limits,
  names: plot.names,
  trips: plot.trips,
  tz: plot.tz,
});

// Origin: recorded — Mannheim Hbf → Frankfurt (Main) Hauptbahnhof, Transitous, 25 Oct 2026 (testdata/web/plot.json); feature: computations in a worker, c07965b (PR #155)
test("the worker's list is McRAPTOR's on the page's data, through messages' copies", () => {
  const answer = structuredClone(new Searches(ground).answer({ kind: "best", needs: [] }));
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

// Origin: recorded — Mannheim Hbf → Frankfurt (Main) Hauptbahnhof, Transitous, 25 Oct 2026 (testdata/web/plot.json); feature: computations in a worker, c07965b (PR #155)
test("the worker's fallbacks are fallback.ts's, one list per change of the plan, in order", () => {
  const searches = new Searches(ground);
  const best = searches.answer({ kind: "best", needs: [] });
  if (best.kind !== "best") throw new Error(best.kind);
  const [plan] = best.found;
  if (!plan) throw new Error("no connection");
  const answer = structuredClone(searches.answer({ kind: "fallbacks", plan }));
  const fallbacks = new Fallbacks({ ...plot, clock: clockIn(plot.tz) });
  expect(answer).toEqual({
    kind: "fallbacks",
    changes: transfers(plan).map((_, change) => fallbacks.forChange(plan, change)),
  });
  // The plan changes at Frankfurt Süd, then at Willy-Brandt-Platz.
  expect(answer.kind === "fallbacks" && answer.changes.map((c) => c.map((a) => a.line))).toEqual([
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
