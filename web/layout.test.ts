import { describe, expect, test } from "vitest";
import {
  DEFAULT_SPLIT,
  dragTo,
  nextSheet,
  readSplit,
  sheetHeight,
  snapSheet,
  splitAt,
  stepTo,
  storedSplit,
  wideAt,
  widenPanel,
  widenPlot,
} from "./layout";

// Origin: feature — 88c72cd (PR #155), the plot page's shell in Svelte (panel left of the plot with a
// resizable split; on narrow screens a sheet below the plot), asked for in
// the Svelte PR: these are its layout rules, not data. The pixel sizes are
// the viewports it was checked in (Chromium at 1400×900, 1024×768, 390×844).

// Origin: feature — the shell's split and sheet (see above), 88c72cd (PR #155); sizes from the viewports it was checked in
test("panel and plot stand side by side from a 900 px wide shell on, a phone's 390 px gets the sheet", () => {
  expect(wideAt(1400)).toBe(true);
  expect(wideAt(900)).toBe(true);
  expect(wideAt(899)).toBe(false);
  expect(wideAt(390)).toBe(false);
});

describe("the divider", () => {
  // Origin: feature — the shell's split and sheet (see above), 88c72cd (PR #155); sizes from the viewports it was checked in
  test("starts with the panel at 30 % and the plot at 70 %", () => {
    expect(readSplit(null)).toEqual({ panel: 0.3, last: 0.3 });
  });

  // Origin: feature — the shell's split and sheet (see above), 88c72cd (PR #155); sizes from the viewports it was checked in
  test("dragged near an edge closes that side; elsewhere it keeps both sides at least 15 %", () => {
    expect(dragTo(-0.1)).toBe(0);
    expect(dragTo(0.08)).toBe(0);
    expect(dragTo(0.1)).toBe(0.15);
    expect(dragTo(0.5)).toBe(0.5);
    expect(dragTo(0.9)).toBe(0.85);
    expect(dragTo(0.92)).toBe(1);
    expect(dragTo(1.2)).toBe(1);
  });

  // Origin: feature — the shell's split and sheet (see above), 88c72cd (PR #155); sizes from the viewports it was checked in
  test("arrow keys move it by 5 %, onto whole percents, past 15 % from an edge onto the edge and back", () => {
    expect(stepTo(0.3, 1)).toBe(0.35);
    expect(stepTo(0.3, -1)).toBe(0.25);
    // A dragged share lands on the percent grid.
    expect(stepTo(0.4321, 1)).toBe(0.48);
    // Onto the narrowest a side gets, then closing it.
    expect(stepTo(0.2, -1)).toBe(0.15);
    expect(stepTo(0.15, -1)).toBe(0);
    expect(stepTo(0, -1)).toBe(0);
    expect(stepTo(0, 1)).toBe(0.15);
    expect(stepTo(0.8, 1)).toBe(0.85);
    expect(stepTo(0.85, 1)).toBe(1);
    expect(stepTo(1, 1)).toBe(1);
    expect(stepTo(1, -1)).toBe(0.85);
  });

  // Origin: feature — the shell's split and sheet (see above), 88c72cd (PR #155); sizes from the viewports it was checked in
  test("remembers the last share between the edges, which the buttons go back to", () => {
    expect(splitAt(DEFAULT_SPLIT, 0.5)).toEqual({ panel: 0.5, last: 0.5 });
    expect(splitAt({ panel: 0.5, last: 0.5 }, 0)).toEqual({ panel: 0, last: 0.5 });
    expect(splitAt({ panel: 0.5, last: 0.5 }, 1)).toEqual({ panel: 1, last: 0.5 });
  });

  // Origin: feature — the shell's split and sheet (see above), 88c72cd (PR #155); sizes from the viewports it was checked in
  test("‹ widens the plot to the whole width, or brings it back where the panel had it all", () => {
    expect(widenPlot({ panel: 0.4, last: 0.4 })).toEqual({ panel: 0, last: 0.4 });
    expect(widenPlot({ panel: 1, last: 0.4 })).toEqual({ panel: 0.4, last: 0.4 });
    expect(widenPlot({ panel: 0, last: 0.4 })).toEqual({ panel: 0, last: 0.4 });
  });

  // Origin: feature — the shell's split and sheet (see above), 88c72cd (PR #155); sizes from the viewports it was checked in
  test("› widens the panel to the whole width, or brings it back where the plot had it all", () => {
    expect(widenPanel({ panel: 0.4, last: 0.4 })).toEqual({ panel: 1, last: 0.4 });
    expect(widenPanel({ panel: 0, last: 0.4 })).toEqual({ panel: 0.4, last: 0.4 });
    expect(widenPanel({ panel: 1, last: 0.4 })).toEqual({ panel: 1, last: 0.4 });
  });

  // Origin: feature — the shell's split and sheet (see above), 88c72cd (PR #155); sizes from the viewports it was checked in
  test("is stored as its two shares and read back the same, closed sides included", () => {
    expect(storedSplit({ panel: 0.25, last: 0.4 })).toBe("0.25 0.4");
    for (const s of [
      { panel: 0.25, last: 0.4 },
      { panel: 0, last: 0.3 },
      { panel: 1, last: 0.7 },
    ])
      expect(readSplit(storedSplit(s))).toEqual(s);
  });

  // Origin: feature — the shell's split and sheet (see above), 88c72cd (PR #155); sizes from the viewports it was checked in
  test("stored values that don't read as a split give the default", () => {
    for (const bad of ["", "0.5", "x y", "0.5 x", "-0.1 0.3", "1.5 0.3", "0.5 0", "0.5 1", "0.5 -2", "0.5,0.3"])
      expect(readSplit(bad), bad).toEqual(DEFAULT_SPLIT);
  });
});

describe("the sheet", () => {
  // A 390×844 phone: what is left below the header.
  const total = 700;
  const title = 56;

  // Origin: feature — the shell's split and sheet (see above), 88c72cd (PR #155); sizes from the viewports it was checked in
  test("is its title only, half the height, or all of it", () => {
    expect(sheetHeight("title", total, title)).toBe(56);
    expect(sheetHeight("half", total, title)).toBe(350);
    expect(sheetHeight("full", total, title)).toBe(700);
  });

  // Origin: feature — the shell's split and sheet (see above), 88c72cd (PR #155); sizes from the viewports it was checked in
  test("never more than there is, nor half less than its title", () => {
    expect(sheetHeight("title", 40, title)).toBe(40);
    expect(sheetHeight("half", 40, title)).toBe(40);
    expect(sheetHeight("half", 100, title)).toBe(56);
  });

  // Origin: feature — the shell's split and sheet (see above), 88c72cd (PR #155); sizes from the viewports it was checked in
  test("dragged, snaps to the nearest height, the lower one on a tie", () => {
    expect(snapSheet(0, total, title)).toBe("title");
    expect(snapSheet(150, total, title)).toBe("title");
    // Halfway between 56 and 350.
    expect(snapSheet(203, total, title)).toBe("title");
    expect(snapSheet(204, total, title)).toBe("half");
    expect(snapSheet(500, total, title)).toBe("half");
    expect(snapSheet(600, total, title)).toBe("full");
    expect(snapSheet(900, total, title)).toBe("full");
  });

  // Origin: feature — the shell's split and sheet (see above), 88c72cd (PR #155); sizes from the viewports it was checked in
  test("a tap on its handle steps it up, from the top back to the title", () => {
    expect(nextSheet("title")).toBe("half");
    expect(nextSheet("half")).toBe("full");
    expect(nextSheet("full")).toBe("title");
  });
});
