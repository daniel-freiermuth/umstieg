import { describe, expect, test } from "vitest";
import { changeOdds, connectionOdds, oddsText } from "./odds";
import type { Step } from "./model";

const M = 60e3;

// Origin: feature — the chance that a change works, from the delay distributions the user gave
// (15 Dec 2026): arriving 3 % up to 5 min early, 40 % up to 3 late, 20 % 3–6, 10 % 6–10, 6 %
// each 10–20, 20–35, 35–60, 60–100, 3 % later; leaving the first stop 50 % on time, 30 % up to
// 1 min late, 15 % 1–5, 5 % 5–10. Pinned to a hundredth.
describe("changeOdds", () => {
  test("onto a train starting there: its delay is that of leaving", () => {
    expect([0, 5, 10, 30, 90].map((m) => changeOdds(m * M, true))).toEqual([
      expect.closeTo(0.15, 2),
      expect.closeTo(0.6, 2),
      expect.closeTo(0.74, 2),
      expect.closeTo(0.83, 2),
      expect.closeTo(0.96, 2),
    ]);
    // More than 15 short: never, the arriving train no more than 5 early, the next no more than 10 late.
    expect(changeOdds(-16 * M, true)).toBe(0);
    // More than 110 to spare: as likely as the arriving train comes at all.
    expect(changeOdds(200 * M, true)).toBeCloseTo(0.97, 10);
  });

  test("onto a train passing through: late as it arrives, plus leaving's delay, so likelier", () => {
    for (const m of [-5, 0, 3, 10, 30]) expect(changeOdds(m * M, false)).toBeGreaterThan(changeOdds(m * M, true));
    expect(changeOdds(0, false)).toBeCloseTo(0.55, 2);
    // Missed by hours: only if the next train is more than 100 minutes late and the arriving one isn't.
    expect(changeOdds(-300 * M, false)).toBeCloseTo(0.97 * 0.03, 10);
  });

  test("more time to spare is never less likely", () => {
    for (const starts of [true, false]) {
      let last = 0;
      for (let s = -130 * M; s <= 130 * M; s += 30e3) {
        const p = changeOdds(s, starts);
        expect([starts, s, p >= last]).toEqual([starts, s, true]);
        last = p;
      }
    }
  });
});

describe("connectionOdds", () => {
  /** A train starting (or not) at `from` at `dep`, reaching `to` at `arr`, in minutes. */
  const ride = (from: number, dep: number, to: number, arr: number, starts = true): Step => ({
    kind: "ride",
    trip: from,
    passes: [],
    setdowns: [],
    starts,
    calls: [
      { station: from, arr: null, dep: dep * M },
      { station: to, arr: arr * M, dep: null },
    ],
  });

  // Origin: feature — the reason for the chance as a criterion (the user, 15 Dec 2026): two
  // tight changes are worse than one tight and one long, which the worst buffer can't tell; data invented
  test("the changes' chances multiply: two tight changes are less likely than one", () => {
    const tightTwice = connectionOdds({ steps: [ride(0, 0, 1, 20), ride(1, 25, 2, 40), ride(2, 45, 3, 60)] }, 5 * M);
    const tightOnce = connectionOdds({ steps: [ride(0, 0, 1, 20), ride(1, 25, 2, 40), ride(2, 75, 3, 90)] }, 5 * M);
    expect(tightTwice).toBeCloseTo(changeOdds(0, true) ** 2, 5);
    expect(tightOnce).toBeCloseTo(changeOdds(0, true) * changeOdds(30 * M, true), 5);
    expect(connectionOdds({ steps: [ride(0, 0, 1, 20)] }, 5 * M)).toBe(1);
  });

  // Origin: feature — the time needed to change trains, and a walk in its place (the user's
  // choice, 15 Dec 2026); data invented
  test("time to spare counts from the arrival plus the time to change, or from a walk's end if later", () => {
    const walk = (minutes: number): Step => ({ kind: "walk", from: 1, to: 2, start: 20 * M, end: (20 + minutes) * M });
    const via = (minutes: number): number =>
      connectionOdds({ steps: [ride(0, 0, 1, 20), walk(minutes), ride(2, 30, 3, 50)] }, 5 * M);
    // A 2-minute walk is quicker than changing: 5 to spare of 10. An 8-minute one: 2.
    expect(via(2)).toBeCloseTo(changeOdds(5 * M, true), 5);
    expect(via(8)).toBeCloseTo(changeOdds(2 * M, true), 5);
    // The setting: with 8 minutes to change, 2 to spare at the same station.
    expect(connectionOdds({ steps: [ride(0, 0, 1, 20), ride(1, 30, 3, 50)] }, 8 * M)).toBeCloseTo(
      changeOdds(2 * M, true),
      5,
    );
    // Onto a train passing through.
    expect(connectionOdds({ steps: [ride(0, 0, 1, 20), ride(1, 30, 3, 50, false)] }, 5 * M)).toBeCloseTo(
      changeOdds(5 * M, false),
      5,
    );
  });
});

test("oddsText: rounded to a percent, below one said so", () => {
  expect([oddsText(0.6449), oddsText(0.004), oddsText(0), oddsText(1)]).toEqual([
    "≈ 64 %",
    "< 1 %",
    "≈ 0 %",
    "≈ 100 %",
  ]);
});
