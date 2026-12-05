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
// Origin: review of PR #155 (the shell in Svelte), findings 1 (the panel
// stayed at "Finding connections…" when the page was loaded with the plot
// closed) and 2 (a failed search stuck for the whole visit).
/// <reference types="vite/client" />
import { fireEvent, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import data from "../testdata/web/plot-worms-heidelberg.json?raw";
import { Desk } from "./lanes";
import html from "./plot.html?raw";
import { type Answer, type Ask, Searches, type ToWorker } from "./search";

/** What the page's worker is told and does. */
const worker: {
  failing: Set<string>;
  asked: string[];
  holding: Set<string>;
  held: { lane: string; send: () => void }[];
} = {
  /** The kinds of search ("best", "fallbacks") whose next request fails. */
  failing: new Set(),
  /** The kinds of search run, in order. */
  asked: [],
  /** The lanes ("picks", "detail") whose answers are held back, as a slow search's would be, until released. */
  holding: new Set(),
  /** The answers held back. */
  held: [],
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
  document.body.innerHTML = (/<body>([\s\S]*)<\/body>/.exec(html)?.[1] ?? "").replace("/*__DATA__*/", data);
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
const rows = (): HTMLElement[] => [...document.querySelectorAll<HTMLElement>("button.connection")];
const busy = (): string | null => document.querySelector(".panel")?.getAttribute("aria-busy") ?? null;
/** Where the selection's fallbacks go: the search's state, else each change's fallbacks. */
const fallbacks = (): string[] =>
  [...document.querySelectorAll(".status, .change .fallbacks")].map((c) => c.textContent.trim());
const asked = (kind: string): number => worker.asked.filter((k) => k === kind).length;
const named = (): string[] => [...document.querySelectorAll("#plot > svg .station-name")].map((t) => t.textContent);
const unnamed = (): Element[] => [...document.querySelectorAll("#plot > svg .station-hit")];
/** The name shown over an unnamed row, and whether greyed. */
const peek = (): string | null => document.querySelector("#plot > svg .peek text")?.textContent ?? null;
const greyed = (): boolean => document.querySelector("#plot > svg .peek")?.classList.contains("blocked") ?? false;
const tipped = (): string | null => {
  const tip = document.querySelector<HTMLElement>("#tip");
  return tip?.style.display === "block" ? (tip.querySelector("b")?.textContent.trim() ?? null) : null;
};
const hovered = (): number => document.querySelectorAll("#plot > svg .hover-piece").length;
const plot = (): Element => {
  const svg = document.querySelector("#plot > svg");
  if (!svg) throw new Error("no plot drawn");
  return svg;
};

/**
 * A click on the plot's line `t` (its hit line, by the model's target
 * index), halfway along. jsdom does no hit testing and no SVG geometry: under
 * the pointer is that line, its points read from its attribute.
 */
async function clickLine(t: number): Promise<void> {
  const hit = document.querySelector(`#plot > svg .hit[data-t="${String(t)}"]`);
  if (!hit) throw new Error(`no line ${String(t)}`);
  const points = (hit.getAttribute("points") ?? "").split(" ").map((p) => {
    const [x = 0, y = 0] = p.split(",").map(Number);
    return { x, y };
  });
  const [a, b] = [points[0], points[points.length - 1]];
  if (!a || !b) throw new Error(`line ${String(t)} has no points`);
  vi.stubGlobal("SVGPolylineElement", SVGElement);
  Object.defineProperty(hit, "points", { value: points, configurable: true });
  Object.defineProperty(document, "elementsFromPoint", { value: () => [hit], configurable: true });
  await fireEvent.click(hit, { clientX: (a.x + b.x) / 2, clientY: (a.y + b.y) / 2 });
}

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
  expect(first.querySelector(".top")?.textContent.replace(/\s+/g, " ").trim()).toBe(
    "09:18 → 10:37 CET 1h19 1 change min 33m",
  );
  await fireEvent.click(first);
  expect(title()).toBe("Selected connection");
  await waitFor(() => {
    expect(fallbacks()).not.toEqual(["Finding the fallbacks…"]);
  });
  expect(fallbacks()).toEqual([expect.stringMatching(/^If missed:\s*10:48 CET S1 \(38117\)/)]);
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

test("a card hovered previews its connection in the plot; one of its trains hovered is emphasised there too", async () => {
  room = { width: 800, height: 500 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("58 best connections");
  });
  const [first] = rows();
  const block = first?.querySelector(".block");
  if (!first || !block) throw new Error("nothing listed");
  const emphasised = (): number => document.querySelectorAll("#plot > svg .hover-piece").length;
  await fireEvent.pointerEnter(first, { pointerType: "mouse" });
  expect(document.querySelectorAll("#plot > svg .overlay .strong").length).toBeGreaterThan(0);
  expect(emphasised()).toBe(0);
  // The first card's first train: one stretch of the connection.
  await fireEvent.pointerEnter(block, { pointerType: "mouse" });
  expect(emphasised()).toBe(1);
  await fireEvent.pointerLeave(block, { pointerType: "mouse" });
  expect(emphasised()).toBe(0);
  await fireEvent.pointerLeave(first, { pointerType: "mouse" });
  expect(document.querySelectorAll("#plot > svg .overlay .strong").length).toBe(0);
});

// Origin: review of PR #159: hovering a train of the selected connection set
// the preview to the selection and left it there, so after "back" the former
// selection stayed drawn strongly as if hovered.
test("a train of the selection hovered is emphasised; once left and back to the list, nothing stays previewed", async () => {
  room = { width: 800, height: 500 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("58 best connections");
  });
  const [first] = rows();
  if (!first) throw new Error("nothing listed");
  await fireEvent.click(first);
  expect(title()).toBe("Selected connection");
  const leg = document.querySelector(".timeline .leg");
  if (!leg) throw new Error("no timeline");
  const emphasised = (): number => document.querySelectorAll("#plot > svg .hover-piece").length;
  await fireEvent.pointerEnter(leg, { pointerType: "mouse" });
  expect(emphasised()).toBe(1);
  await fireEvent.pointerLeave(leg, { pointerType: "mouse" });
  expect(emphasised()).toBe(0);
  await fireEvent.click(screen.getByRole("button", { name: "← all 58 connections" }));
  expect(title()).toBe("58 best connections");
  expect(document.querySelectorAll("#plot > svg .overlay .strong").length).toBe(0);
});

// Origin: review of PR #159: a train hovered in the selection's timeline
// stayed emphasised when the picks' answer selected another connection
// (pinAfter): the timeline's rows are reused for the new connection's legs,
// without a pointerleave, so the old train was drawn in the new selection,
// the wrong one or nothing for the leg under the pointer.
test("a train of the selection hovered while the picks are searched goes when their answer selects another connection", async () => {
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
  // 09:20 → 13:16: RB63, S5, S6 to Mannheim Hbf, S3 to Heidelberg.
  const s3 = rows().find((r) => r.textContent.includes("→ 13:16 CET"));
  if (!s3) throw new Error("09:20 → 13:16 not listed");
  await fireEvent.click(s3);
  // Neuostheim picked; while its search runs, the first train (RB63) hovered.
  worker.holding.add("picks");
  await fireEvent.click(station("Neuostheim"));
  const legs = (): string[] => [...document.querySelectorAll(".timeline .leg")].map((l) => l.textContent);
  const [leg] = document.querySelectorAll(".timeline .leg");
  if (!leg) throw new Error("no timeline");
  await fireEvent.pointerEnter(leg, { pointerType: "mouse" });
  expect(hovered()).toBe(1);
  // The one left: RB63, S5, S6, then the RNV 5 from Mannheim Hbf.
  release("picks");
  await waitFor(() => {
    expect(legs()[3]).toMatch(/^12:18 Mannheim, Hauptbahnhof RNV 5/);
  });
  expect(title()).toBe("Selected connection");
  expect(hovered()).toBe(0);
});

test("the list's search failing says so where the list would be, not busy", async () => {
  worker.failing.add("best");
  await load();
  await waitFor(() => {
    expect(title()).toMatch(/^The search failed: .*out of memory$/);
  });
  expect(busy()).toBe("false");
  expect(rows()).toEqual([]);
});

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
    expect(fallbacks()).toEqual([expect.stringMatching(/^If missed:\s*10:48 CET S1 \(38117\)/)]);
  });
  expect(asked("fallbacks")).toBe(2);
  expect(busy()).toBe("false");
});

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

// Origin: review of PR #155, round 3: with a connection selected, the picks'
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

// Origin: review of PR #155 (hunter): with a connection selected and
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
    expect(fallbacks()).toEqual([expect.stringMatching(/^If missed:\s*10:48 CET S1 \(38117\)/)]);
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

// Origin: review of PR #155, round 2: a connection selected because the picks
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
  for (const change of fallbacks()) expect(change).toMatch(/^If missed:/);
  expect(title()).toBe("Selected connection");
  expect(asked("fallbacks")).toBe(2);
});

// Origin: user decision of 5 Dec 2026: every row's name squeezed onto the
// axis piled up unreadably on long trips and phones (Göteborg Centralstation
// → Freiburg Littenweiler, 9 Jan 2027); when crowded, the important ones get
// a name, the others a tick whose row shows its name when hovered or tapped.
test("with little room only the important stations are named, the ends always; a selection names its stations; an unnamed row hovered or tapped shows its name and the station's tooltip", async () => {
  // 100 px less the margins: 58 px, room for 5 names 12 px apart of the 51 rows.
  room = { width: 400, height: 100 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("58 best connections");
  });
  // Where the listed connections change most: Mannheim, Ludwigshafen, Bensheim.
  expect(named()).toEqual([
    "Worms Hbf",
    "Bensheim, Bahnhof",
    "Ludwigshafen, Hauptbahnhof",
    "Mannheim, Hauptbahnhof",
    "Heidelberg Hbf",
  ]);
  expect(unnamed()).toHaveLength(46);

  // The S5 to Mannheim (calling at Bobenheim and Frankenthal), the S3 on: where it boards, changes and
  // alights named, then its calls between as far as they fit, displacing the others.
  const [first] = rows();
  if (!first) throw new Error("nothing listed");
  await fireEvent.click(first);
  expect(named()).toEqual([
    "Worms Hbf",
    "Bobenheim, Bahnhof",
    "Frankenthal, Hauptbahnhof",
    "Mannheim, Hauptbahnhof",
    "Heidelberg Hbf",
  ]);

  // The top row without a name: hovered, its name over its neighbours and the station's tooltip; left, gone.
  const [hofheim] = unnamed();
  if (!hofheim) throw new Error("every row named");
  await fireEvent.pointerMove(hofheim);
  expect(peek()).toBe("Hofheim, Bahnhof");
  expect(tipped()).toBe("Hofheim, Bahnhof · any time");
  expect(document.querySelector("#tip")?.textContent).toMatch(
    /12 of the listed connections · click for the best through it/,
  );
  await fireEvent.pointerLeave(hofheim);
  expect(peek()).toBeNull();
  expect(tipped()).toBeNull();

  // A finger: the first tap shows it, the second picks it, which names it.
  await fireEvent.pointerDown(hofheim, { pointerType: "touch" });
  await fireEvent.click(hofheim);
  expect([peek(), tipped(), title()]).toEqual([
    "Hofheim, Bahnhof",
    "Hofheim, Bahnhof · any time",
    "Selected connection",
  ]);
  await fireEvent.pointerDown(hofheim, { pointerType: "touch" });
  await fireEvent.click(hofheim);
  await waitFor(() => {
    expect(title()).toMatch(/pass it$/);
  });
  expect(named()).toContain("Hofheim, Bahnhof");
  expect(peek()).toBeNull();

  // Room for all: every row named.
  room = { width: 400, height: 700 };
  for (const seen of watchingPlot) seen();
  await waitFor(() => {
    expect(named()).toHaveLength(51);
  });
  expect(unnamed()).toEqual([]);
});

// Origin: review of PR #156: with picks, an unnamed row outside their
// highlight hovered or tapped showed nothing at all, while before every such
// row had its name, greyed and blocked.
test("with picks, an unnamed row outside their highlight hovered or tapped shows its name greyed, without tooltip or pick", async () => {
  room = { width: 400, height: 100 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("58 best connections");
  });
  // The S5 from Worms Hbf at 10:17 to Bobenheim: Lützelsachsen, on the line from Weinheim to Heidelberg, isn't
  // reached through it.
  await clickLine(14);
  await waitFor(() => {
    expect(title()).toMatch(/pass it$/);
  });
  expect(document.querySelector(".picks")?.textContent).toMatch(/^S5 \(38507\) → Bensheim · 10:17/);
  const listed = title();
  const [grey] = document.querySelectorAll("#plot > svg .station-hit.blocked");
  if (!grey) throw new Error("every row reached");

  await fireEvent.pointerMove(grey);
  expect([peek(), greyed(), tipped(), hovered()]).toEqual(["Lützelsachsen, Bahnhof", true, null, 0]);
  await fireEvent.click(grey);
  expect(title()).toBe(listed);
  await fireEvent.pointerLeave(grey);
  expect(peek()).toBeNull();

  // A finger: a tap shows it too, another picks nothing; a tap on the background clears it with the picks.
  for (let tap = 0; tap < 2; tap++) {
    await fireEvent.pointerDown(grey, { pointerType: "touch" });
    await fireEvent.click(grey);
    expect([peek(), greyed(), tipped(), title()]).toEqual(["Lützelsachsen, Bahnhof", true, null, listed]);
  }
  await fireEvent.pointerDown(plot(), { pointerType: "touch" });
  await fireEvent.click(plot());
  expect([peek(), title()]).toEqual([null, "58 best connections"]);
});

// Origin: review of PR #156: where rows are closer than 6 px (51 rows in
// 58 px here, 112 in 269 px on a phone), every unnamed row's hover area was
// 6 px tall all the same; they overlapped and the lowest one won, so the
// pointer right on a tick hovered a row further down.
test("unnamed rows share the margin between them: each one's area around its own tick, none over another's", async () => {
  room = { width: 400, height: 100 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("58 best connections");
  });
  const areas = unnamed().map((r) => {
    const y = Number(r.getAttribute("y"));
    return [y, y + Number(r.getAttribute("height"))] as const;
  });
  const ticks = [...document.querySelectorAll("#plot > svg .tick")].map((t) =>
    Number((t.getAttribute("points") ?? "").split(/[ ,]/)[1]),
  );
  expect(ticks).toHaveLength(areas.length);
  areas.forEach(([top, bottom], k) => {
    expect(top).toBeLessThanOrEqual(ticks[k] ?? NaN);
    expect(bottom).toBeGreaterThanOrEqual(ticks[k] ?? NaN);
    expect(bottom).toBeLessThanOrEqual(areas[k + 1]?.[0] ?? Infinity);
  });
});

// Origin: review of PR #156: each unnamed row's tick was drawn over its
// area and caught the pointer (SVG hit-tests a painted stroke), so pointing
// at the tick ended the row's hover, and a click or tap on it reached the
// plot's background, clearing the picks and the selection instead of
// picking the station. jsdom tests no hits: what decides it is the page's
// style for the tick.
test("an unnamed row's tick leaves the pointer to the row's area", async () => {
  // The page's stylesheet, which the other tests do without.
  const style = document.createElement("style");
  style.textContent = /<style>([\s\S]*?)<\/style>/.exec(html)?.[1] ?? "";
  document.head.appendChild(style);
  try {
    room = { width: 400, height: 100 };
    await load();
    await waitFor(() => {
      expect(title()).toBe("58 best connections");
    });
    const ticks = [...document.querySelectorAll("#plot > svg .tick")];
    expect(ticks.length).toBeGreaterThan(0);
    for (const tick of ticks) expect(getComputedStyle(tick).pointerEvents).toBe("none");
    // The areas do catch it.
    for (const area of unnamed()) expect(getComputedStyle(area).pointerEvents).not.toBe("none");
  } finally {
    style.remove();
  }
});

// Origin: review of PR #156: a tapped grey row's name stayed after the picks
// changed without a tap on the plot (unpicked in the panel, or Escape),
// greyed although nothing left it grey.
test("a tapped grey row's name goes when the picks change: unpicked in the panel, or Escape", async () => {
  room = { width: 400, height: 100 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("58 best connections");
  });
  const unpicks = [
    () => fireEvent.click(screen.getByTitle("Click to remove")),
    () => fireEvent.keyDown(document, { key: "Escape" }),
  ];
  for (const unpick of unpicks) {
    // As in the test above: the S5 from Worms Hbf at 10:17 doesn't reach Lützelsachsen.
    await fireEvent.pointerDown(plot(), { pointerType: "mouse" });
    await clickLine(14);
    await waitFor(() => {
      expect(title()).toMatch(/pass it$/);
    });
    const [grey] = document.querySelectorAll("#plot > svg .station-hit.blocked");
    if (!grey) throw new Error("every row reached");
    await fireEvent.pointerDown(grey, { pointerType: "touch" });
    await fireEvent.click(grey);
    expect([peek(), greyed()]).toEqual(["Lützelsachsen, Bahnhof", true]);
    await unpick();
    expect([peek(), title()]).toEqual([null, "58 best connections"]);
  }
});

// Origin: review of PR #156: a click on a name or unnamed row re-placed the
// names at once (the picks changed), removing the element under the mouse
// without its pointerleave, the only thing that ended its hover: the
// tooltip and highlight stayed when the mouse left over bare margin.
test("an unnamed row clicked with the mouse is picked and named; its hover ends as the names are placed anew", async () => {
  room = { width: 400, height: 100 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("58 best connections");
  });
  const [hofheim] = unnamed();
  if (!hofheim) throw new Error("every row named");
  await fireEvent.pointerMove(hofheim);
  expect([tipped(), hovered()]).toEqual(["Hofheim, Bahnhof · any time", 1]);
  await fireEvent.click(hofheim);
  await waitFor(() => {
    expect(title()).toMatch(/pass it$/);
  });
  expect(named()).toContain("Hofheim, Bahnhof");
  expect(hofheim.isConnected).toBe(false);
  // On over the bare margin, which nothing handles, and out of the plot.
  await fireEvent.pointerMove(plot());
  await fireEvent.pointerLeave(plot());
  expect([tipped(), hovered(), peek()]).toEqual([null, 0, null]);
});
