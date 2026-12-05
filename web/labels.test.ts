// Origin: feature — user decision of 5 Dec 2026: on long trips and phones
// every row's name squeezed onto the axis piled up unreadably (Göteborg
// Centralstation → Freiburg Littenweiler, 9 Jan 2027, on a 390 px phone);
// when crowded, only the most important stations get a name (this commit,
// PR #156). The stations below are those of the Worms Hbf → Heidelberg Hbf
// plot (testdata/web/plot-worms-heidelberg.json); connections and weights
// invented. Applies to every test in this file without an Origin of its own.
import { describe, expect, test } from "vitest";
import { LABEL_GAP, type Weight, chooseLabels, labelGap, weigh } from "./labels";
import type { Call, Connection, Step } from "./model";

const [WORMS, HEIDELBERG, FRANKENTHAL, LUDWIGSHAFEN, MANNHEIM, LU_MITTE] = [0, 1, 2, 3, 4, 5];
const M = 60e3;

/** A ride calling at `stations` a minute apart from `t`, passing those at `passes` (positions). */
function ride(t: number, stations: number[], passes: number[] = []): Step {
  const calls = stations.map((station, k): Call => ({ station, arr: k > 0 ? t + k * M : null, dep: t + k * M }));
  return { kind: "ride", trip: t, calls, passes, setdowns: [] };
}
function connection(...steps: Step[]): Connection {
  return { steps, departure: 0, arrival: 0, changes: 0, slack: null };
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
