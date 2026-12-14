import { describe, expect, test } from "vitest";
import { SHOWS, piecesShown, rowsShown, showIn, withShow } from "./show";
import { item } from "./util";

// Origin: feature — how much the plot draws, the user's request of 14 Dec 2026, this commit; data invented (a search
// link of the Harburg example, as the restrictions switch's test). Point: without the parameter (or with one it
// doesn't know) the default, and the link round-trips every setting.
describe("the setting in the link", () => {
  const link = "http://localhost:8080/search?from=Hamburg-Harburg&to=Hamburg+Hbf&at=2026-10-24T10%3A40";

  test("one fallback per change unless the link says otherwise; each setting round-trips", () => {
    expect(showIn(new URL(link).search).id).toBe("fallbacks-1");
    expect(showIn("?show=everything").id).toBe("fallbacks-1");
    for (const s of SHOWS) expect(showIn(new URL(withShow(link, s)).search)).toBe(s);
    expect(withShow(link, item(SHOWS, 0))).toBe(`${link}&show=best`);
    expect(withShow(`${link}&show=all`, item(SHOWS, 1))).toBe(link);
  });
});

// Origin: feature — how much the plot draws, this commit; data invented (piece indices), as the plot tests cover a
// recorded plot as a whole. Point: of each change, the first fallbacks in the panel's order, each piece once.
test("the pieces drawn: each connection's, and of each change the first fallbacks', each piece once", () => {
  const two = {
    pieces: [0, 1, 2],
    changes: [{ fallbacks: [{ pieces: [3, 4] }, { pieces: [5] }] }, { fallbacks: [{ pieces: [6] }, { pieces: [7] }] }],
  };
  // Another connection sharing the first train, without changes.
  const direct = { pieces: [0, 8], changes: [], fallbacks: Infinity };
  expect(piecesShown([{ ...two, fallbacks: 0 }, direct])).toEqual([0, 1, 2, 8]);
  expect(piecesShown([{ ...two, fallbacks: 1 }, direct])).toEqual([0, 1, 2, 3, 4, 6, 8]);
  expect(piecesShown([{ ...two, fallbacks: Infinity }])).toEqual([0, 1, 2, 3, 4, 5, 6, 7]);
});

// Origin: feature — how much the plot draws, this commit; data invented. Point: a station keeps its row if a piece
// drawn passes it, wherever on the piece, and the rows keep their order.
test("the rows drawn: those of the stations the pieces drawn pass", () => {
  const rows = [{ i: 4 }, { i: 1 }, { i: 7 }, { i: 2 }];
  const lines = [
    {
      raw: [
        [0, 1],
        [5, 2],
        [9, 3],
      ] as const,
    },
    {
      raw: [
        [0, 7],
        [1, 7],
      ] as const,
    },
  ];
  expect(rowsShown(rows, lines, [0])).toEqual([{ i: 1 }, { i: 2 }]);
  expect(rowsShown(rows, lines, [1, 0])).toEqual([{ i: 1 }, { i: 7 }, { i: 2 }]);
});
