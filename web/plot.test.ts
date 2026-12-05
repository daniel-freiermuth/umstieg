// @vitest-environment jsdom
// The plot page's script (plot.ts) as a whole, on the page the server
// serves (plot.html) with a real plot's data: testdata/web/plot-worms-
// heidelberg.json, Worms Hbf → Heidelberg Hbf departing after Sat 5 Dec
// 2026 09:00, the box to 13:32 (earliest arrival 10:32, up to 3h00 later;
// Transitous + EFA + DB, searched 5 Dec 2026 with `umstieg serve`, the data
// as its page carried it). jsdom lays nothing out: the plot
// has the room the test gives it, none unless told. The worker is one
// running the same searches (search.ts, lanes.ts' Desk) in the page's
// thread; a search the test says fails throws, which a browser reports as
// the worker's "error" event unless the worker catches it.
// Origin: review — the shell in Svelte, 88c72cd (PR #155), findings 1 (the panel
// stayed at "Finding connections…" when the page was loaded with the plot
// closed) and 2 (a failed search stuck for the whole visit). The Worms plot
// predates the plots' boarding and alighting restrictions: its rides carry
// none (empty no_board and no_alight, as the page read every plot before).
/// <reference types="vite/client" />
import { fireEvent, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import altona from "../testdata/web/plot-altona-harburg.json?raw";
import data from "../testdata/web/plot-worms-heidelberg.json?raw";
import { Desk } from "./lanes";
import html from "./plot.html?raw";
import { type Answer, type Ask, Searches, type ToWorker } from "./search";

/** The page as the server serves it, carrying `plot`. */
const page = (plot: string): string => (/<body>([\s\S]*)<\/body>/.exec(html)?.[1] ?? "").replace("/*__DATA__*/", plot);

/** What the page's worker is told and does. */
const worker: {
  failing: Set<string>;
  asked: string[];
  holding: Set<string>;
  held: { lane: string; send: () => void }[];
  dead: boolean;
} = {
  /** The kinds of search ("best", "fallbacks") whose next request fails. */
  failing: new Set(),
  /** The kinds of search run, in order. */
  asked: [],
  /** The lanes ("picks", "detail") whose answers are held back, as a slow search's would be, until released. */
  holding: new Set(),
  /** The answers held back. */
  held: [],
  /** Whether the worker cannot start (its script not loaded): it runs nothing. */
  dead: false,
};
/** Sends the answers held back on `lane`, in order, and holds none from now on. */
function release(lane: string): void {
  worker.holding.delete(lane);
  for (const h of worker.held.filter((h) => h.lane === lane)) h.send();
  worker.held = worker.held.filter((h) => h.lane !== lane);
}
// The page's script loads its worker as Vite bundles it (`?worker&inline`): here the one below.
vi.mock("./search.worker?worker&inline", () => ({ default: InPage }));

/** The page's worker in its thread: each search run in a task of its own, as the worker runs them. */
class InPage extends EventTarget {
  constructor() {
    super();
    // What a browser fires at a worker whose script it could not load: a
    // plain Event, not an ErrorEvent, so no message.
    if (worker.dead)
      setTimeout(() => {
        this.dispatchEvent(new Event("error"));
      }, 0);
  }
  private searches: Searches | null = null;
  private readonly desk = new Desk<Ask, Answer>(
    (ask) => {
      worker.asked.push(ask.kind);
      if (worker.failing.delete(ask.kind)) throw new Error("out of memory");
      if (this.searches === null) throw new Error("asked before the ground came");
      return this.searches.answer(ask);
    },
    (reply) => {
      const send = (): boolean => this.dispatchEvent(new MessageEvent("message", { data: reply }));
      if (worker.holding.has(reply.lane)) worker.held.push({ lane: reply.lane, send });
      else send();
    },
    (run) =>
      setTimeout(() => {
        try {
          run();
        } catch (e) {
          // What a browser does with an error the worker leaves uncaught.
          this.dispatchEvent(new ErrorEvent("error", { message: `Uncaught ${String(e)}` }));
        }
      }, 0),
  );
  postMessage(m: ToWorker): void {
    if (worker.dead) return;
    if (m.kind === "ground") this.searches = new Searches(m.ground);
    else this.desk.receive(m);
  }
}

/** The plot's size: none (closed) unless the test opens it. The shell has the window's. */
let room = { width: 0, height: 0 };
/** What watches the plot's size (plot.ts redraws on it). */
let watchingPlot: (() => void)[] = [];

beforeEach(() => {
  vi.resetModules();
  worker.failing.clear();
  worker.asked.length = 0;
  worker.holding.clear();
  worker.held = [];
  worker.dead = false;
  room = { width: 0, height: 0 };
  watchingPlot = [];
  vi.stubGlobal(
    "ResizeObserver",
    class {
      constructor(private readonly seen: () => void) {}
      observe(target: Element): void {
        if (target.id === "plot") watchingPlot.push(this.seen);
      }
      disconnect(): void {
        // Nothing watched.
      }
    },
  );
  for (const [key, plot, shell] of [
    ["clientWidth", () => room.width, () => window.innerWidth],
    ["clientHeight", () => room.height, () => window.innerHeight],
  ] as const)
    Object.defineProperty(HTMLElement.prototype, key, {
      configurable: true,
      get(this: HTMLElement) {
        return this.id === "plot" ? plot() : this.classList.contains("shell") ? shell() : 0;
      },
    });
  // jsdom measures no text.
  Object.assign(SVGElement.prototype, { getComputedTextLength: () => 0 });
  document.body.innerHTML = page(data);
  // The search's link, no switch in it.
  history.replaceState(null, "", "/search");
});
afterEach(() => {
  localStorage.clear();
  vi.unstubAllGlobals();
});

/** The page loaded: its script run, afresh for each test (the modules were reset), hence imported here. */
async function load(): Promise<void> {
  await import("./plot");
}
const title = (): string => screen.getByRole("heading", { level: 2 }).textContent;
const rows = (): HTMLElement[] => [...document.querySelectorAll<HTMLElement>(".candidate")];
const busy = (): string | null => document.querySelector(".panel")?.getAttribute("aria-busy") ?? null;
const fallbacks = (): string[] => [...document.querySelectorAll(".change")].map((c) => c.textContent.trim());
const asked = (kind: string): number => worker.asked.filter((k) => k === kind).length;

// Origin: recorded — Worms Hbf → Heidelberg Hbf, Sat 5 Dec 2026 09:00, Transitous + EFA + DB, searched 5 Dec 2026 (testdata/web/plot-worms-heidelberg.json); feature 88c72cd (PR #155)
test("loaded with the panel over the whole width, the panel lists, selects and shows fallbacks; opened, the plot draws the selection", async () => {
  // As the panel's › button, End on the divider or a drag past 92 % store it.
  localStorage.setItem("umstieg.split", "1 0.3");
  await load();
  await waitFor(() => {
    expect(title()).toBe("58 best connections");
  });
  expect(busy()).toBe("false");
  const [first] = rows();
  if (!first) throw new Error("nothing listed");
  expect(first.textContent).toMatch(/^09:18 CET → 10:37 CET {2}1h19 {2}1× {2}min 33m/);
  await fireEvent.click(first);
  expect(title()).toBe("Selected connection");
  await waitFor(() => {
    expect(fallbacks()).not.toEqual(["Finding the fallbacks…"]);
  });
  expect(fallbacks()).toEqual([
    expect.stringMatching(/^If the change at Mannheim, Hauptbahnhof is missed:\s+• 10:48 CET S1 \(38117\)/),
  ]);
  // Not drawn (the ⓘ card's line samples are the plot element's too).
  expect(document.querySelector("#plot > svg")).toBeNull();

  // The plot's › button, and the plot has room.
  await fireEvent.click(screen.getByRole("button", { name: "Show the plot" }));
  room = { width: 800, height: 500 };
  for (const seen of watchingPlot) seen();
  await waitFor(() => {
    expect(document.querySelectorAll("#plot > svg .overlay .strong").length).toBeGreaterThan(0);
  });
  expect(document.querySelectorAll("#plot > svg .fallback polyline").length).toBeGreaterThan(0);
});

// Origin: recorded — Worms Hbf → Heidelberg Hbf, Sat 5 Dec 2026 09:00, Transitous + EFA + DB, searched 5 Dec 2026 (testdata/web/plot-worms-heidelberg.json); feature 88c72cd (PR #155)
test("the list's search failing says so where the list would be, not busy", async () => {
  worker.failing.add("best");
  await load();
  await waitFor(() => {
    expect(title()).toMatch(/^The search failed: .*out of memory$/);
  });
  expect(busy()).toBe("false");
  expect(rows()).toEqual([]);
});

// Origin: review — 88c72cd (PR #155, hunter): a worker that cannot start gets a
// plain Event (the HTML standard's "error" for a script that fails to load),
// which has no message, so the panel read "The search failed: undefined".
test("the worker failing to start says so where the list would be, not busy", async () => {
  worker.dead = true;
  await load();
  await waitFor(() => {
    expect(title()).toMatch(/^The search failed: /);
  });
  expect(title()).toBe("The search failed: the search worker could not start");
  expect(busy()).toBe("false");
  expect(rows()).toEqual([]);
});

// Origin: review — 88c72cd (PR #155, hunter): with the worker failed to start, a
// pick afterwards asked the dead worker, and the panel said "Finding
// connections…" (busy) for good.
test("the worker failed to start, a pick afterwards says the search failed, not busy", async () => {
  worker.dead = true;
  room = { width: 800, height: 500 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("The search failed: the search worker could not start");
  });
  // The plot watched from the start: a browser reports its size at once.
  for (const seen of watchingPlot) seen();
  const name = await waitFor(() => {
    const drawn = [...document.querySelectorAll("#plot > svg .station-name")].find(
      (t) => t.textContent === "Mannheim, Hauptbahnhof",
    );
    if (!drawn) throw new Error("Mannheim Hbf not drawn");
    return drawn;
  });
  await fireEvent.click(name);
  await waitFor(() => {
    expect(title()).toBe("The search failed: the search worker could not start");
  });
  expect(busy()).toBe("false");
  expect(rows()).toEqual([]);
});

// Origin: recorded — Worms Hbf → Heidelberg Hbf, Sat 5 Dec 2026 09:00, Transitous + EFA + DB, searched 5 Dec 2026 (testdata/web/plot-worms-heidelberg.json); feature 88c72cd (PR #155)
test("the fallbacks' search failing says so where they would be; back to the list, it is there, and selecting again asks again", async () => {
  worker.failing.add("fallbacks");
  await load();
  await waitFor(() => {
    expect(title()).toBe("58 best connections");
  });
  const [first] = rows();
  if (!first) throw new Error("nothing listed");
  await fireEvent.click(first);
  await waitFor(() => {
    expect(fallbacks()).toEqual([expect.stringMatching(/^The search failed: .*out of memory$/)]);
  });
  expect(busy()).toBe("false");

  await fireEvent.click(screen.getByRole("button", { name: "← all 58 connections" }));
  expect(title()).toBe("58 best connections");
  expect(rows()).toHaveLength(58);

  const [again] = rows();
  if (!again) throw new Error("nothing listed");
  await fireEvent.click(again);
  await waitFor(() => {
    expect(fallbacks()).toEqual([
      expect.stringMatching(/^If the change at Mannheim, Hauptbahnhof is missed:\s+• 10:48 CET S1 \(38117\)/),
    ]);
  });
  expect(asked("fallbacks")).toBe(2);
  expect(busy()).toBe("false");
});

// Origin: recorded — Worms Hbf → Heidelberg Hbf, Sat 5 Dec 2026 09:00, Transitous + EFA + DB, searched 5 Dec 2026 (testdata/web/plot-worms-heidelberg.json); feature 88c72cd (PR #155)
test("the picks' search failing says so where their list would be; picking again asks again", async () => {
  room = { width: 800, height: 500 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("58 best connections");
  });
  const station = (): Element => {
    const name = [...document.querySelectorAll("#plot > svg .station-name")].find(
      (t) => t.textContent === "Mannheim, Hauptbahnhof",
    );
    if (!name) throw new Error("Mannheim Hbf not drawn");
    return name;
  };
  worker.failing.add("best");
  await fireEvent.click(station());
  await waitFor(() => {
    expect(title()).toMatch(/^The search failed: .*out of memory$/);
  });
  expect(busy()).toBe("false");
  expect(rows()).toEqual([]);

  // Unpicked: the list; picked again: its search again, its list.
  await fireEvent.click(station());
  expect(title()).toBe("58 best connections");
  await fireEvent.click(station());
  await waitFor(() => {
    expect(title()).toBe("48 best connections pass it");
  });
  expect(rows()).toHaveLength(48);
  expect(asked("best")).toBe(3);
});

// Origin: review — 88c72cd (PR #155, round 3): with a connection selected, the picks'
// failed search kept the selection (kept while the search ran), so the
// failure never reached the panel.
test("a connection selected, the picks' search failing says so where their list would be", async () => {
  room = { width: 800, height: 500 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("58 best connections");
  });
  const [first] = rows();
  if (!first) throw new Error("nothing listed");
  await fireEvent.click(first);
  await waitFor(() => {
    expect(fallbacks()).not.toEqual(["Finding the fallbacks…"]);
  });
  const station = [...document.querySelectorAll("#plot > svg .station-name")].find(
    (t) => t.textContent === "Mannheim, Hauptbahnhof",
  );
  if (!station) throw new Error("Mannheim Hbf not drawn");
  worker.failing.add("best");
  await fireEvent.click(station);
  await waitFor(() => {
    expect(title()).toMatch(/^The search failed: .*out of memory$/);
  });
  expect(busy()).toBe("false");
  expect(asked("best")).toBe(2);
});

// Origin: review — 88c72cd (PR #155, hunter): with a connection selected and
// a pick's search still running, the fallbacks that came meanwhile were drawn
// (37 fallback lines) but the panel stayed at "Finding the fallbacks…".
test("a connection selected, its fallbacks found while the picks' search runs show at once", async () => {
  room = { width: 800, height: 500 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("58 best connections");
  });
  const [first] = rows();
  if (!first) throw new Error("nothing listed");
  const station = [...document.querySelectorAll("#plot > svg .station-name")].find(
    (t) => t.textContent === "Mannheim, Hauptbahnhof",
  );
  if (!station) throw new Error("Mannheim Hbf not drawn");
  // Selected, then picked (its change station) before either search answers.
  worker.holding.add("detail");
  worker.holding.add("picks");
  await fireEvent.click(first);
  await fireEvent.click(station);
  await waitFor(() => {
    expect(worker.held.map((h) => h.lane).sort()).toEqual(["detail", "picks"]);
  });
  expect(title()).toBe("Selected connection");
  expect(fallbacks()).toEqual(["Finding the fallbacks…"]);

  release("detail");
  await waitFor(() => {
    expect(fallbacks()).toEqual([
      expect.stringMatching(/^If the change at Mannheim, Hauptbahnhof is missed:\s+• 10:48 CET S1 \(38117\)/),
    ]);
  });
  // The picks' search still runs.
  expect(busy()).toBe("true");

  release("picks");
  await waitFor(() => {
    expect(busy()).toBe("false");
  });
  expect(title()).toBe("Selected connection");
  expect(fallbacks()).toHaveLength(1);
});

// Origin: review — 88c72cd (PR #155, round 2): a connection selected because the picks
// left only it never passed the panel's select, so its failed fallbacks stuck.
test("picks leaving one connection, its fallbacks failing: picking again asks again", async () => {
  room = { width: 800, height: 500 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("58 best connections");
  });
  const station = (name: string): Element => {
    const found = [...document.querySelectorAll("#plot > svg .station-name")].find((t) => t.textContent === name);
    if (!found) throw new Error(`${name} not drawn`);
    return found;
  };
  await fireEvent.click(station("Hofheim, Bahnhof"));
  await fireEvent.click(station("Frankenthal, Hauptbahnhof"));
  await waitFor(() => {
    expect(title()).toBe("3 best connections pass all 2");
  });
  worker.failing.add("fallbacks");
  await fireEvent.click(station("Neuostheim"));
  await waitFor(() => {
    expect(fallbacks()).toEqual([expect.stringMatching(/^The search failed: .*out of memory$/)]);
  });
  expect(title()).toBe("Selected connection");

  // Unpicked and picked again: the same one left (3 changes), its fallbacks asked again.
  await fireEvent.click(station("Neuostheim"));
  await fireEvent.click(station("Neuostheim"));
  await waitFor(() => {
    expect(fallbacks()).toHaveLength(3);
  });
  for (const change of fallbacks()) expect(change).toMatch(/^If the change at .* is missed:/);
  expect(title()).toBe("Selected connection");
  expect(asked("fallbacks")).toBe(2);
});

// Origin: review — 88c72cd (PR #155, hunter): on touch a tapped station's tooltip and
// highlight stayed after the tap that picked it and after a selection in the
// panel ("Selected connection" with the Frankenthal tooltip still up); only a
// tap on the background ended them, and that cleared the picks and the
// selection too. The picks of the test above (Hofheim, Frankenthal: 3 left).
test("on touch, a tap's tooltip and highlight end with the tap that picks, a selection or back in the panel, or a tap beside, which keeps the picks", async () => {
  room = { width: 800, height: 500 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("58 best connections");
  });
  const station = (name: string): Element => {
    const found = [...document.querySelectorAll("#plot > svg .station-name")].find((t) => t.textContent === name);
    if (!found) throw new Error(`${name} not drawn`);
    return found;
  };
  const tap = async (e: Element): Promise<void> => {
    await fireEvent.pointerDown(e, { pointerType: "touch", pointerId: 1 });
    await fireEvent.pointerUp(e, { pointerType: "touch", pointerId: 1 });
    await fireEvent.click(e);
  };
  const shown = (): boolean => document.querySelector<HTMLElement>("#tip")?.style.display === "block";
  const highlit = (): number => document.querySelectorAll("#plot > svg .hover-piece").length;

  // The first tap shows what hovering shows, the second picks: what it showed goes.
  await tap(station("Hofheim, Bahnhof"));
  expect(shown()).toBe(true);
  expect(highlit()).toBe(1);
  await tap(station("Hofheim, Bahnhof"));
  expect(shown()).toBe(false);
  expect(highlit()).toBe(0);
  await tap(station("Frankenthal, Hauptbahnhof"));
  await tap(station("Frankenthal, Hauptbahnhof"));
  await waitFor(() => {
    expect(title()).toBe("3 best connections pass all 2");
  });
  expect(shown()).toBe(false);
  expect(highlit()).toBe(0);

  // Tapped, then a tap beside: what it showed goes, the picks stay; a second tap beside clears them.
  await tap(station("Neuostheim"));
  expect(shown()).toBe(true);
  const plot = document.querySelector("#plot > svg");
  if (!plot) throw new Error("no plot");
  await tap(plot);
  expect(shown()).toBe(false);
  expect(highlit()).toBe(0);
  expect(title()).toBe("3 best connections pass all 2");

  // Tapped, then a connection selected in the panel.
  await tap(station("Neuostheim"));
  expect(shown()).toBe(true);
  const [first] = rows();
  if (!first) throw new Error("nothing listed");
  await fireEvent.click(first);
  expect(title()).toBe("Selected connection");
  expect(shown()).toBe(false);
  expect(highlit()).toBe(0);

  // Tapped, then back to the list in the panel.
  await tap(station("Neuostheim"));
  expect(shown()).toBe(true);
  await fireEvent.click(screen.getByRole("button", { name: "← all 3 connections" }));
  expect(title()).toBe("3 best connections pass all 2");
  expect(shown()).toBe(false);
  expect(highlit()).toBe(0);

  await tap(plot);
  expect(title()).toBe("58 best connections");
});

// The same review: what a tap shows ends with the pick; a mouse's hover stays,
// as it follows the mouse (the tooltip now says how to remove the pick).
// Origin: recorded — Worms Hbf → Heidelberg Hbf, Sat 5 Dec 2026 09:00, Transitous + EFA + DB, searched 5 Dec 2026 (testdata/web/plot-worms-heidelberg.json); feature 88c72cd (PR #155)
test("with a mouse, the hover stays after the click that picks", async () => {
  room = { width: 800, height: 500 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("58 best connections");
  });
  const hofheim = [...document.querySelectorAll("#plot > svg .station-name")].find(
    (t) => t.textContent === "Hofheim, Bahnhof",
  );
  if (!hofheim) throw new Error("Hofheim not drawn");
  await fireEvent.pointerMove(hofheim, { pointerType: "mouse" });
  await fireEvent.pointerDown(hofheim, { pointerType: "mouse", pointerId: 1, button: 0 });
  await fireEvent.pointerUp(hofheim, { pointerType: "mouse", pointerId: 1, button: 0 });
  await fireEvent.click(hofheim);
  await waitFor(() => {
    expect(title()).toBe("14 best connections pass it");
  });
  expect(document.querySelector<HTMLElement>("#tip")?.style.display).toBe("block");
  expect(document.querySelectorAll("#plot > svg .hover-piece")).toHaveLength(1);
});

// Origin: recorded — Hamburg-Altona → Hamburg Bf. Harburg departing after Sun
// 6 Dec 2026 16:30, the box an hour long (testdata/web/plot-altona-harburg.json:
// `umstieg serve` with restrictions, 6 Dec 2026, the data as its page carried
// it; Transitous + DB). Southwards the ICEs (683, 617, 885) may not be left at
// Harburg: the list keeps to that by default (28 connections), with the switch
// off it has 49.
const searchLink = "/search?from=Hamburg-Altona&to=Hamburg-Harburg&at=2026-12-06T16%3A30&extra_hours=1";
async function loadAltona(link: string): Promise<void> {
  document.body.innerHTML = page(altona);
  history.replaceState(null, "", link);
  await load();
}
const restrictions = (): HTMLInputElement =>
  screen.getByRole<HTMLInputElement>("checkbox", { name: "Respect boarding/alighting restrictions" });

// Review of PR #157 (comment 4810759307): the panel kept the fallbacks found
// before a flip, one of them a train passengers may not use there.
test("a connection selected, flipping the switch shows its fallbacks found anew, both ways", async () => {
  await loadAltona(searchLink);
  await waitFor(() => {
    expect(title()).toBe("28 best connections");
  });
  expect(restrictions().checked).toBe(true);
  // S1 to Hamburg Hbf, the RE3 from there.
  const row = rows().find((r) => r.textContent.startsWith("16:41 CET → 17:06 CET"));
  if (!row) throw new Error("16:41 not listed");
  await fireEvent.click(row);
  await waitFor(() => {
    expect(fallbacks()).not.toEqual(["Finding the fallbacks…"]);
  });
  const kept = fallbacks();
  expect(kept).toEqual([expect.stringMatching(/^If the change at Hamburg Hbf is missed:/)]);
  expect(kept.join()).not.toMatch(/ICE/);

  // Off: the ICE 683 from Hamburg Hbf, left at Harburg, is one; the list is the 49.
  await fireEvent.click(restrictions());
  await waitFor(() => {
    expect(fallbacks().join()).toMatch(/• 17:01 CET ICE 683 → 17:11 CET Hamburg Bf\. Harburg/);
  });
  expect(title()).toBe("Selected connection");
  await waitFor(() => {
    expect(screen.getByRole("button", { name: "← all 49 connections" })).toBeTruthy();
  });

  // On again: as at first.
  await fireEvent.click(restrictions());
  await waitFor(() => {
    expect(fallbacks()).toEqual(kept);
  });
  expect(screen.getByRole("button", { name: "← all 28 connections" })).toBeTruthy();
});

test("the switch follows the link: off with restrictions=off, and flipping it rewrites the link without a new search", async () => {
  await loadAltona(`${searchLink}&restrictions=off`);
  await waitFor(() => {
    expect(title()).toBe("49 best connections");
  });
  expect(restrictions().checked).toBe(false);
  await fireEvent.click(restrictions());
  expect(restrictions().checked).toBe(true);
  expect(location.pathname + location.search).toBe(searchLink);
  await waitFor(() => {
    expect(title()).toBe("28 best connections");
  });
  await fireEvent.click(restrictions());
  expect(location.pathname + location.search).toBe(`${searchLink}&restrictions=off`);
  // Each setting's list was searched once, in the page.
  expect(title()).toBe("49 best connections");
  expect(asked("best")).toBe(2);
});
