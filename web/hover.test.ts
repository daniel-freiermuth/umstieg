import { describe, expect, test } from "vitest";
import type { XY } from "./geometry";
import { type Found, type Hit, againIn } from "./hover";

// Origin: bug — after a click whose search rebuilt the model, the hover kept the
// old model's target, so the connections the click found were drawn faded until
// the mouse moved, 5490702 (review finding 4776894939 on PR #145); data invented.

interface T extends Found {
  chains: number[];
}
const ride = (chains: number[]): Hit<T> => {
  const pts: XY[] = [
    [100, 0, 1],
    [200, 1, 2],
  ];
  return {
    pts,
    at: () => ({ id: "ride:7:100:200", pts, chains, spot: { piece: 3, from: 100, to: 200 } }),
  };
};
const stay = (from: number, to: number, chains: number[]): Hit<T> => {
  const pts: XY[] = [
    [from, 0, 1],
    [to, 0, 1],
  ];
  return {
    pts,
    at: (t) => ({ id: `stay:1:${String(from)}`, pts, chains, spot: { station: 1, t } }),
  };
};
const noStation = (): T => {
  throw new Error("not a station");
};

describe("againIn", () => {
  // Origin: bug — the hover kept the old model's target after a rebuild (see above), 5490702 (PR #145); data invented
  test("a hovered ride is the rebuilt model's, with the connections found since", () => {
    const old = ride([0]).at(150);
    expect(againIn(old, [stay(0, 90, [5]), ride([0, 4])], noStation)?.chains).toEqual([0, 4]);
  });
  // Origin: bug — the hover kept the old model's target after a rebuild (see above), 5490702 (PR #145); data invented
  test("a hovered stay is the same moment at the station, though its run starts elsewhere now", () => {
    const old = stay(120, 180, [0]).at(150);
    const now = againIn(old, [stay(100, 180, [0, 4])], noStation);
    expect(now?.chains).toEqual([0, 4]);
    expect(now?.spot).toEqual({ station: 1, t: 150 });
  });
  // Origin: bug — the hover kept the old model's target after a rebuild (see above), 5490702 (PR #145); data invented
  test("a hovered station's row is the rebuilt model's", () => {
    const old: Found = { id: "station:2", pts: [], need: { kind: "station", station: 2 } };
    const now: T = { id: "station:2", pts: [], chains: [0, 4] };
    expect(againIn(old, [], (s) => (s === 2 ? now : noStation()))).toBe(now);
  });
  // Origin: bug — the hover kept the old model's target after a rebuild (see above), 5490702 (PR #145); data invented
  test("nothing drawn there any more is no hover", () => {
    expect(againIn(ride([0]).at(150), [stay(0, 90, [5])], noStation)).toBeNull();
  });
});
