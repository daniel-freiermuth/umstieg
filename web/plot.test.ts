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
import { type Json, array, field, nullable, number, object, parseJson, string } from "./decode";
import { Desk } from "./lanes";
import html from "./plot.html?raw";
import { type Answer, type Ask, Searches, type ToWorker } from "./search";
import { item } from "./util";

/** The page as the server serves it, carrying `plot`. */
const page = (plot: string): string => (/<body>([\s\S]*)<\/body>/.exec(html)?.[1] ?? "").replace("/*__DATA__*/", plot);

/** What the page's worker is told and does. */
const worker: {
  failing: Set<string>;
  asked: string[];
  holding: Set<string>;
  held: { lane: string; send: () => void }[];
  dead: boolean;
  nothing: Set<string>;
  current: InPage | null;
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
  /** The kinds of search ("best") whose next request finds nothing. */
  nothing: new Set(),
  /**
   * The worker of the page loaded last: a page gone (the test over, or the page opened again) takes its worker
   * with it, as a browser ends it, so searches still waiting there neither run nor count for the next page.
   */
  current: null,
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
    worker.current = this;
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
      if (ask.kind === "best" && worker.nothing.delete(ask.kind)) return { kind: "best", found: [] };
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
        if (worker.current !== this) return;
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
  worker.nothing.clear();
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
      // Svelte's bind:clientWidth (the fallbacks' bars) stops watching an element as it goes.
      unobserve(): void {
        // Nothing watched but the plot.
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
  // The search's link, no switch in it, the whole network drawn: the tests below pick its lines by their places
  // in it (those of what the setting "show" draws are further down).
  history.replaceState(null, "", "/search?show=all");
});
afterEach(() => {
  localStorage.clear();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

/** The page loaded: its script run, afresh for each test (the modules were reset), hence imported here. */
async function load(): Promise<void> {
  await import("./plot");
}
const title = (): string => screen.getByRole("heading", { level: 2 }).textContent;
const rows = (): HTMLElement[] => [...document.querySelectorAll<HTMLElement>("a.connection")];
const busy = (): string | null => document.querySelector(".panel")?.getAttribute("aria-busy") ?? null;
/**
 * Where the selection's fallbacks go: the search's state, else each change's fallbacks, opened
 * (they come collapsed behind their change).
 */
async function fallbacks(): Promise<string[]> {
  for (const head of document.querySelectorAll<HTMLButtonElement>(".change .head[aria-expanded='false']"))
    await fireEvent.click(head);
  return [...document.querySelectorAll(".status, .change .fallbacks")].map((c) => c.textContent.trim());
}
const asked = (kind: string): number => worker.asked.filter((k) => k === kind).length;
const named = (): string[] => [...document.querySelectorAll("#plot > svg .station-name")].map((t) => t.textContent);
/** The rows without a name: their areas in the band at the axis (a named row's is `.named`). */
const unnamed = (): Element[] => [...document.querySelectorAll("#plot > svg .station-hit:not(.named)")];
/** Every row's area in the band at the axis, top to bottom, and the rows' heights. */
const areas = (): Element[] => [...document.querySelectorAll("#plot > svg .station-hit")];
const rowHeights = (): number[] =>
  [...document.querySelectorAll("#plot > svg .station > line")].map((l) => Number(l.getAttribute("y1")));
/** An element's top and bottom. */
const span = (e: Element): [number, number] => {
  const y = Number(e.getAttribute("y"));
  return [y, y + Number(e.getAttribute("height"))];
};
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
 * The pointer on the plot's line `t` (its hit line, by the model's target
 * index), halfway along: the line and where. jsdom does no hit testing and no
 * SVG geometry: under the pointer is that line, its points read from its
 * attribute.
 */
function atLine(t: number): { hit: Element; at: { clientX: number; clientY: number } } {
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
  return { hit, at: { clientX: (a.x + b.x) / 2, clientY: (a.y + b.y) / 2 } };
}
/** A click on the plot's line `t` (atLine). */
async function clickLine(t: number): Promise<void> {
  const { hit, at } = atLine(t);
  await fireEvent.click(hit, at);
}

// Origin: recorded — Worms Hbf → Heidelberg Hbf, Sat 5 Dec 2026 09:00, Transitous + EFA + DB, searched 5 Dec 2026 (testdata/web/plot-worms-heidelberg.json); feature 88c72cd (PR #155)
test("loaded with the panel over the whole width, the panel lists, selects and shows fallbacks; opened, the plot draws the selection", async () => {
  // As the panel's › button, End on the divider or a drag past 92 % store it.
  localStorage.setItem("umstieg.split", "1 0.3");
  await load();
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
  });
  expect(busy()).toBe("false");
  const [first] = rows();
  if (!first) throw new Error("nothing listed");
  expect(first.querySelector(".top")?.textContent.replace(/\s+/g, " ").trim()).toBe(
    "09:18 → 10:37 CET 1h19 1 change min 33m ≈ 86 %",
  );
  await fireEvent.click(first);
  expect(title()).toBe("Selected connection");
  await waitFor(async () => {
    expect(await fallbacks()).not.toEqual(["Finding the fallbacks…"]);
  });
  expect(await fallbacks()).toEqual([expect.stringMatching(/^If missed:\s*10:48 CET S1 \(38117\)/)]);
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

// Origin: feature — back to the list as it was scrolled (the user's request of 1 Jan 2027); recorded — Worms Hbf →
// Heidelberg Hbf (testdata/web/plot-worms-heidelberg.json). jsdom lays nothing out: how far it is scrolled is made up.
test("a selection opens at its top; back on the same list it is scrolled as it was left, on another list at its top", async () => {
  await load();
  await waitFor(() => {
    expect([title(), busy()]).toEqual(["64 best connections", "false"]);
  });
  const scroller = document.querySelector<HTMLElement>(".scroll");
  if (!scroller) throw new Error("no panel");
  const back = async (): Promise<void> => {
    await fireEvent.click(screen.getByRole("button", { name: /^← all/ }));
  };
  for (const top of [700, 300]) {
    scroller.scrollTop = top;
    await fireEvent.click(item(rows(), 40));
    expect([title(), scroller.scrollTop]).toEqual(["Selected connection", 0]);
    scroller.scrollTop = 90;
    await back();
    expect([rows().length, scroller.scrollTop]).toEqual([64, top]);
  }
  // The selection kept over a flip of the switch, the list behind it another one.
  const first = item(rows(), 0);
  await fireEvent.click(first);
  await fireEvent.change(screen.getByRole("spinbutton", { name: /Time to change trains/ }), {
    target: { value: "20" },
  });
  await waitFor(() => {
    expect(busy()).toBe("false");
  });
  scroller.scrollTop = 90;
  expect(title()).toBe("Selected connection");
  await back();
  expect(rows().length).not.toBe(64);
  expect(scroller.scrollTop).toBe(0);
});

// Origin: feature — a connection opened in a new tab (the user's request of 1 Jan 2027); recorded — Worms Hbf →
// Heidelberg Hbf (testdata/web/plot-worms-heidelberg.json)
test("a card links to the page with its connection selected, whatever else the link says by then", async () => {
  await load();
  await waitFor(() => {
    expect([title(), busy()]).toEqual(["64 best connections", "false"]);
  });
  const metric = document.querySelector<HTMLSelectElement>("#metric");
  const other = metric?.options[1];
  if (!metric || !other) throw new Error("no other metric");
  await fireEvent.change(metric, { target: { value: other.value } });
  await fireEvent.change(showSelect(), { target: { value: "best" } });
  const card = item(rows(), 40);
  const href = card.getAttribute("href") ?? "";
  await fireEvent.click(card);
  expect(href).toBe(location.href);
  const link = new URL(href).searchParams;
  expect([link.get("metric"), link.get("show"), link.has("select")]).toEqual([other.text, "best", true]);
});

// Origin: recorded — Worms Hbf → Heidelberg Hbf, Sat 5 Dec 2026 09:00, Transitous + EFA + DB, searched 5 Dec 2026 (testdata/web/plot-worms-heidelberg.json); feature — the best connections as cards (this commit, PR #159)
test("a card hovered previews its connection in the plot; one of its trains hovered is emphasised there too", async () => {
  room = { width: 800, height: 500 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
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
  // Leaving the card keeps its preview (the gap to the next card); leaving the list ends it.
  await fireEvent.pointerLeave(first, { pointerType: "mouse" });
  expect(document.querySelectorAll("#plot > svg .overlay .strong").length).toBeGreaterThan(0);
  await fireEvent.pointerLeave(first.parentElement ?? first, { pointerType: "mouse" });
  expect(document.querySelectorAll("#plot > svg .overlay .strong").length).toBe(0);
});

// Origin: the user's request of 7 Dec 2026, on the recorded Worms Hbf → Heidelberg Hbf plot (testdata/web/plot-worms-heidelberg.json): moving the mouse from one card to the next
// crossed the gap between them, where the first card's pointerleave ended its
// preview, so for a moment the whole plot was drawn unfocused.
test("from one card to the next, the preview goes straight from the first connection to the second", async () => {
  room = { width: 800, height: 500 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
  });
  const [first, second] = rows();
  if (!first || !second) throw new Error("nothing listed");
  const strong = (): string[] =>
    [...document.querySelectorAll("#plot > svg .overlay .strong")].map((e) => e.getAttribute("points") ?? "");
  await fireEvent.pointerEnter(first, { pointerType: "mouse" });
  const firstDrawn = strong();
  // In the gap: the first connection still previewed, the plot still focused on it.
  await fireEvent.pointerLeave(first, { pointerType: "mouse" });
  expect(strong()).toEqual(firstDrawn);
  expect(document.querySelector("#plot > svg")?.classList.contains("focus")).toBe(true);
  await fireEvent.pointerEnter(second, { pointerType: "mouse" });
  expect(strong().length).toBeGreaterThan(0);
  expect(strong()).not.toEqual(firstDrawn);
});

// Origin: review — of PR #159, fixed in this commit, on the recorded Worms Hbf → Heidelberg Hbf plot (testdata/web/plot-worms-heidelberg.json): hovering a train of the selected connection set
// the preview to the selection and left it there, so after "back" the former
// selection stayed drawn strongly as if hovered.
test("a train of the selection hovered is emphasised; once left and back to the list, nothing stays previewed", async () => {
  room = { width: 800, height: 500 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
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
  await fireEvent.click(screen.getByRole("button", { name: "← all 64 connections" }));
  expect(title()).toBe("64 best connections");
  expect(document.querySelectorAll("#plot > svg .overlay .strong").length).toBe(0);
});

// Origin: feature — the fallbacks as small bars, collapsed behind their change (the user's request of 6 Dec 2026), this commit (PR #159); recorded — Worms Hbf → Heidelberg Hbf, Sat 5 Dec 2026 09:00, Transitous + EFA + DB, searched 5 Dec 2026 (testdata/web/plot-worms-heidelberg.json)
test("a fallback of the selection hovered in its timeline is emphasised in the plot, its pieces as drawn; left or back to the list, not", async () => {
  room = { width: 800, height: 500 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
  });
  const [first] = rows();
  if (!first) throw new Error("nothing listed");
  await fireEvent.click(first);
  await waitFor(() => {
    expect(document.querySelector("button.head")).not.toBeNull();
  });
  // Collapsed behind the change, which says what is there; the plot draws them all the same.
  const head = document.querySelector<HTMLButtonElement>("button.head");
  if (!head) throw new Error("no change");
  expect([head.getAttribute("aria-expanded"), head.textContent.replace(/\s+/g, " ").trim()]).toEqual([
    "false",
    "33m change · 12 fallbacks · best 11:04 +27m›",
  ]);
  expect(document.querySelector(".change .row")).toBeNull();
  expect(document.querySelectorAll("#plot > svg .fallback polyline").length).toBeGreaterThan(0);
  await fireEvent.click(head);
  const fallback = document.querySelector(".change .row");
  if (!fallback) throw new Error("no fallback");
  // The S1 (38117) at 10:48: the wait for it after the missed train, then the S1 itself.
  await fireEvent.pointerEnter(fallback, { pointerType: "mouse" });
  expect(hovered()).toBe(2);
  await fireEvent.pointerLeave(fallback, { pointerType: "mouse" });
  expect(hovered()).toBe(0);
  await fireEvent.pointerEnter(fallback, { pointerType: "mouse" });
  // Back to the list without leaving it (its row goes with the selection).
  await fireEvent.click(screen.getByRole("button", { name: "← all 64 connections" }));
  expect(hovered()).toBe(0);
});

// Origin: review — of PR #159, fixed in this commit, on the recorded Worms Hbf → Heidelberg Hbf plot: a train hovered in the selection's timeline
// stayed emphasised when the picks' answer selected another connection
// (pinAfter): the timeline's rows are reused for the new connection's legs,
// without a pointerleave, so the old train was drawn in the new selection,
// the wrong one or nothing for the leg under the pointer. Moved onto the rows of the shown connections (the user's
// request of 15 Dec 2026): the stations picked before (Hofheim, Neuostheim) have no row any more, and no third
// station among the rows leaves one connection, so the third pick is a train of the list.
test("a train of the selection hovered while the picks are searched goes when their answer selects another connection", async () => {
  room = { width: 800, height: 500 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
  });
  const station = (name: string): Element => {
    const found = [...document.querySelectorAll("#plot > svg .station-name")].find((t) => t.textContent === name);
    if (!found) throw new Error(`${name} not drawn`);
    return found;
  };
  await fireEvent.click(station("Bürstadt, Bahnhof"));
  await fireEvent.click(station("Ladenburg, Bahnhof"));
  await waitFor(() => {
    expect(title()).toBe("6 best connections pass all 2");
  });
  // 09:20 → 12:32: RB63 (13712) to Bensheim, RB68 (15315) to Heidelberg.
  const rb68 = rows().find((r) => r.querySelector(".top")?.textContent.replace(/\s+/g, " ").includes("09:20 → 12:32"));
  if (!rb68) throw new Error("09:20 → 12:32 not listed");
  await fireEvent.click(rb68);
  // The RB63 (13716) from Worms Hbf at 11:20 picked; while its search runs, the first train (RB63 13712) hovered.
  worker.holding.add("picks");
  await clickLine(72);
  const legs = (): string[] => [...document.querySelectorAll(".timeline .leg")].map((l) => l.textContent);
  const [leg] = document.querySelectorAll(".timeline .leg");
  if (!leg) throw new Error("no timeline");
  await fireEvent.pointerEnter(leg, { pointerType: "mouse" });
  expect(hovered()).toBe(1);
  // The one left: the RB63 (13716), then the same RB68 (15315).
  release("picks");
  await waitFor(() => {
    expect(legs()[0]).toMatch(/^11:20 Worms Hbf RB63 \(13716\)/);
  });
  expect(title()).toBe("Selected connection");
  expect(hovered()).toBe(0);
});

// Origin: review — of PR #221 (hunter), on the recorded Worms Hbf → Heidelberg Hbf plot (testdata/web/plot-worms-heidelberg.json),
// with the picks of the test above: a connection selected in place of another by the picks (pinAfter) opened scrolled as
// the other was. jsdom lays nothing out: how far it is scrolled is made up.
test("a connection the picks select in another's place opens at its top, and the list stays as it was left", async () => {
  room = { width: 800, height: 500 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
  });
  await fireEvent.click(item(stationNamed("Bürstadt, Bahnhof"), 0));
  await fireEvent.click(item(stationNamed("Ladenburg, Bahnhof"), 0));
  await waitFor(() => {
    expect(title()).toBe("6 best connections pass all 2");
  });
  const scroller = document.querySelector<HTMLElement>(".scroll");
  const rb68 = rows().find((r) => r.querySelector(".top")?.textContent.replace(/\s+/g, " ").includes("09:20 → 12:32"));
  if (!scroller || !rb68) throw new Error("09:20 → 12:32 not listed");
  scroller.scrollTop = 250;
  await fireEvent.click(rb68);
  scroller.scrollTop = 400;
  // The RB63 (13716) at 11:20 picked too: one connection left.
  await clickLine(72);
  await waitFor(() => {
    expect(document.querySelector(".timeline .leg")?.textContent).toMatch(/^11:20 Worms Hbf RB63 \(13716\)/);
  });
  expect(scroller.scrollTop).toBe(0);
  // That pick removed, back on the list of the two before it.
  const picked = [...document.querySelectorAll(".pick")];
  await fireEvent.click(item(picked, 2));
  await fireEvent.click(await screen.findByRole("button", { name: "← all 6 connections" }));
  expect([title(), scroller.scrollTop]).toEqual(["6 best connections pass all 2", 250]);
});

/**
 * The panel's scroller, kept within its content as a browser does, which jsdom doesn't. The sizes are made up: 700 px
 * high, over the cards at 170 px each and 150 px above them (the settings from 30 to 80 px), or the height the content
 * is held at if that is more.
 */
function scrolling(): HTMLElement {
  const scroller = document.querySelector<HTMLElement>(".scroll");
  if (!scroller) throw new Error("no panel");
  const pane = 700;
  let top = 0;
  const within = (): number => {
    const held = [...scroller.querySelectorAll<HTMLElement>(":scope > *")].map(
      (c) => parseFloat(c.style.minHeight) || 0,
    );
    return Math.max(0, Math.min(top, Math.max(150 + 170 * rows().length, ...held) - pane));
  };
  Object.defineProperty(scroller, "clientHeight", { value: pane });
  for (const setting of scroller.querySelectorAll("input"))
    setting.getBoundingClientRect = () => new DOMRect(0, 30 - scroller.scrollTop, 100, 50);
  Object.defineProperty(scroller, "scrollTop", {
    get: () => (top = within()),
    set: (to: number) => {
      top = to;
      top = within();
    },
  });
  return scroller;
}

// Origin: review — of PR #221 (hunter), on the recorded Worms Hbf → Heidelberg Hbf plot
// (testdata/web/plot-worms-heidelberg.json): the cards gone while the picks were searched, the browser scrolled up
// before the one connection left was selected, so back on the full list it was at its top; with the picks' list
// known, it was not. The sizes are made up (scrolling).
test("the list is scrolled as it was left also after a pick from it that selected a connection, searched or known", async () => {
  room = { width: 800, height: 500 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
  });
  const scroller = scrolling();
  scroller.scrollTop = 1500;
  for (const searched of [true, false]) {
    if (searched) worker.holding.add("picks");
    // The RB68 (15311) from Bensheim at 09:55: one connection takes it.
    await clickLine(49);
    if (searched) {
      expect([title(), rows().length, scroller.scrollTop]).toEqual(["Finding connections…", 0, 0]);
      release("picks");
    }
    await waitFor(() => {
      expect(title()).toBe("Selected connection");
    });
    await fireEvent.click(item([...document.querySelectorAll(".pick")], 0));
    await fireEvent.click(await screen.findByRole("button", { name: "← all 64 connections" }));
    expect([rows().length, scroller.scrollTop]).toEqual([64, 1500]);
  }
});

// Origin: as above; the list of other picks at its top also where it is known, as where it is searched.
test("the list of other picks starts at its top, searched or known; in another order it stays where it is", async () => {
  room = { width: 800, height: 500 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
  });
  const scroller = scrolling();
  const station = (): Element => item(stationNamed("Bürstadt, Bahnhof"), 0);
  for (let k = 0; k < 2; k++) {
    scroller.scrollTop = 300;
    await fireEvent.click(station());
    await waitFor(() => {
      expect(title()).toMatch(/pass it$/);
    });
    expect(scroller.scrollTop).toBe(0);
    scroller.scrollTop = 300;
    await fireEvent.click(item([...document.querySelectorAll(".pick")], 0));
    expect([title(), scroller.scrollTop]).toEqual(["64 best connections", 0]);
  }
  scroller.scrollTop = 60;
  const order = screen.getByRole("combobox", { name: "Order by" });
  await fireEvent.change(order, { target: { value: "buffer" } });
  expect(scroller.scrollTop).toBe(60);
});

// Origin: review — of PR #221 (hunter), on the recorded Worms Hbf → Heidelberg Hbf plot
// (testdata/web/plot-worms-heidelberg.json): with the panel scrolled a little, the cards gone while the list was searched
// with a new setting, the browser scrolled up and the setting moved. The sizes are made up (scrolling); the failure too
// (the worker throws): what it says at the top is not left out of view.
test("a setting changed in a scrolled panel stays where it is while the list is searched and after; a failure is shown at the top", async () => {
  await load();
  await waitFor(() => {
    expect([title(), busy()]).toEqual(["64 best connections", "false"]);
  });
  const scroller = scrolling();
  scroller.scrollTop = 60;
  const set = (minutes: string): Promise<boolean> =>
    fireEvent.change(screen.getByRole("spinbutton", { name: /Time to change trains/ }), { target: { value: minutes } });
  worker.holding.add("list");
  await set("20");
  expect([title(), rows().length, scroller.scrollTop]).toEqual(["Finding connections…", 0, 60]);
  release("list");
  await waitFor(() => {
    expect(rows().length).toBeGreaterThan(0);
  });
  expect(scroller.scrollTop).toBe(60);
  // Known by now: the list of the setting before.
  await set("5");
  expect([rows().length, scroller.scrollTop]).toEqual([64, 60]);
  worker.failing.add("best");
  await set("30");
  await waitFor(() => {
    expect([title(), busy()]).toEqual([expect.stringMatching(/^The search failed: /), "false"]);
  });
  expect(scroller.scrollTop).toBe(0);
});

// Origin: review — of PR #221 (hunter), on the recorded Worms Hbf → Heidelberg Hbf plot
// (testdata/web/plot-worms-heidelberg.json): a time typed, the list scrolled, then the time set by a click elsewhere:
// held as high as it was scrolled, the panel was empty, for good if fewer connections were found. The sizes are made up
// (scrolling).
test("a setting changed while scrolled out of view: the search is seen, and the list found starts at its top, searched or known", async () => {
  await load();
  await waitFor(() => {
    expect([title(), busy()]).toEqual(["64 best connections", "false"]);
  });
  const scroller = scrolling();
  const set = (minutes: string): Promise<boolean> =>
    fireEvent.change(screen.getByRole("spinbutton", { name: /Time to change trains/ }), { target: { value: minutes } });
  // Held for a change in view before: not for this one.
  scroller.scrollTop = 60;
  await set("6");
  await waitFor(() => {
    expect(rows().length).toBeGreaterThan(0);
  });
  expect(scroller.scrollTop).toBe(60);
  scroller.scrollTop = 1500;
  worker.holding.add("list");
  await set("20");
  expect([title(), rows().length, scroller.scrollTop]).toEqual(["Finding connections…", 0, 0]);
  release("list");
  await waitFor(() => {
    expect(rows().length).toBeGreaterThan(0);
  });
  expect(scroller.scrollTop).toBe(0);
  scroller.scrollTop = 1500;
  await set("5");
  expect([rows().length, scroller.scrollTop]).toEqual([64, 0]);
});

// Origin: review — of PR #221 (hunter), on the recorded Worms Hbf → Heidelberg Hbf plot
// (testdata/web/plot-worms-heidelberg.json): a connection selected that the list of the new setting lacks: the list in
// its place started at its top, and the setting moved. The sizes are made up (scrolling).
test("a setting that drops the selected connection stays where it is, searched or known; going back leads where it did", async () => {
  await load();
  await waitFor(() => {
    expect([title(), busy()]).toEqual(["64 best connections", "false"]);
  });
  const scroller = scrolling();
  const set = (minutes: string): Promise<boolean> =>
    fireEvent.change(screen.getByRole("spinbutton", { name: /Time to change trains/ }), { target: { value: minutes } });
  const listed = async (minutes: string): Promise<string[]> => {
    await set(minutes);
    await waitFor(() => {
      expect([rows().length > 0, busy()]).toEqual([true, "false"]);
    });
    return rows().map((r) => r.getAttribute("href") ?? "");
  };
  const select = async (without: readonly string[]): Promise<void> => {
    const row = rows().find((r) => !without.includes(r.getAttribute("href") ?? ""));
    if (!row) throw new Error("all listed with the other setting");
    await fireEvent.click(row);
    expect([title(), scroller.scrollTop]).toEqual(["Selected connection", 0]);
    // The selection is higher than the panel: jsdom has no height for it.
    const content = scroller.querySelector<HTMLElement>(":scope > *");
    if (!content) throw new Error("no panel");
    content.style.minHeight = "2000px";
    scroller.scrollTop = 60;
  };
  const five = await listed("5");
  await listed("20");
  // Known: the list for 5 min.
  await select(five);
  await set("5");
  expect([title(), scroller.scrollTop]).toEqual(["64 best connections", 60]);
  // Searched: none of 20 min's own is listed for 6 either.
  await listed("20");
  await select(five);
  worker.holding.add("list");
  await set("6");
  expect([title(), scroller.scrollTop]).toEqual(["Selected connection", 60]);
  release("list");
  await waitFor(() => {
    expect(title()).toMatch(/best connections$/);
  });
  expect(scroller.scrollTop).toBe(60);
  // Gone back after a setting that kept the selection, its list the same as before: as that was left.
  scroller.scrollTop = 500;
  await select([]);
  await set("5");
  expect([title(), scroller.scrollTop]).toEqual(["Selected connection", 60]);
  await fireEvent.click(screen.getByRole("button", { name: /^← all/ }));
  expect([rows().length > 0, scroller.scrollTop]).toEqual([true, 500]);
  // By Escape while the list is searched, when there is no button: at the top.
  scroller.scrollTop = 0;
  await select([]);
  worker.holding.add("list");
  await set("7");
  await fireEvent.keyDown(document, { key: "Escape" });
  expect([title(), scroller.scrollTop]).toEqual(["Finding connections…", 0]);
  release("list");
  await waitFor(() => {
    expect(rows().length).toBeGreaterThan(0);
  });
  expect(scroller.scrollTop).toBe(0);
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
    expect(title()).toBe("64 best connections");
  });
  const [first] = rows();
  if (!first) throw new Error("nothing listed");
  await fireEvent.click(first);
  await waitFor(async () => {
    expect(await fallbacks()).toEqual([expect.stringMatching(/^The search failed: .*out of memory$/)]);
  });
  expect(busy()).toBe("false");

  await fireEvent.click(screen.getByRole("button", { name: "← all 64 connections" }));
  expect(title()).toBe("64 best connections");
  expect(rows()).toHaveLength(64);

  const [again] = rows();
  if (!again) throw new Error("nothing listed");
  await fireEvent.click(again);
  await waitFor(async () => {
    expect(await fallbacks()).toEqual([expect.stringMatching(/^If missed:\s*10:48 CET S1 \(38117\)/)]);
  });
  expect(asked("fallbacks")).toBe(2);
  expect(busy()).toBe("false");
});

// Origin: recorded — Worms Hbf → Heidelberg Hbf, Sat 5 Dec 2026 09:00, Transitous + EFA + DB, searched 5 Dec 2026 (testdata/web/plot-worms-heidelberg.json); feature 88c72cd (PR #155)
test("the picks' search failing says so where their list would be; picking again asks again", async () => {
  room = { width: 800, height: 500 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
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
  expect(title()).toBe("64 best connections");
  await fireEvent.click(station());
  await waitFor(() => {
    expect(title()).toBe("52 best connections pass it");
  });
  expect(rows()).toHaveLength(52);
  expect(asked("best")).toBe(3);
});

// Origin: review — 88c72cd (PR #155, round 3): with a connection selected, the picks'
// failed search kept the selection (kept while the search ran), so the
// failure never reached the panel.
test("a connection selected, the picks' search failing says so where their list would be", async () => {
  room = { width: 800, height: 500 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
  });
  const [first] = rows();
  if (!first) throw new Error("nothing listed");
  await fireEvent.click(first);
  await waitFor(async () => {
    expect(await fallbacks()).not.toEqual(["Finding the fallbacks…"]);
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
    expect(title()).toBe("64 best connections");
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
  expect(await fallbacks()).toEqual(["Finding the fallbacks…"]);

  release("detail");
  await waitFor(async () => {
    expect(await fallbacks()).toEqual([expect.stringMatching(/^If missed:\s*10:48 CET S1 \(38117\)/)]);
  });
  // The picks' search still runs.
  expect(busy()).toBe("true");

  release("picks");
  await waitFor(() => {
    expect(busy()).toBe("false");
  });
  expect(title()).toBe("Selected connection");
  expect(await fallbacks()).toHaveLength(1);
});

// Origin: review — 88c72cd (PR #155, round 2): a connection selected because the picks
// left only it never passed the panel's select, so its failed fallbacks stuck.
// Moved onto the rows of the shown connections (the user's request of 15 Dec 2026): as in the test of the
// hovered train above, Bürstadt and Ladenburg leave 6, the RB63 (13716) from Worms Hbf at 11:20 one.
test("picks leaving one connection, its fallbacks failing: picking again asks again", async () => {
  room = { width: 800, height: 500 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
  });
  const station = (name: string): Element => {
    const found = [...document.querySelectorAll("#plot > svg .station-name")].find((t) => t.textContent === name);
    if (!found) throw new Error(`${name} not drawn`);
    return found;
  };
  await fireEvent.click(station("Bürstadt, Bahnhof"));
  await fireEvent.click(station("Ladenburg, Bahnhof"));
  await waitFor(() => {
    expect(title()).toBe("6 best connections pass all 2");
  });
  worker.failing.add("fallbacks");
  await clickLine(72);
  await waitFor(async () => {
    expect(await fallbacks()).toEqual([expect.stringMatching(/^The search failed: .*out of memory$/)]);
  });
  expect(title()).toBe("Selected connection");

  // Unpicked and picked again: the same one left (1 change), its fallbacks asked again.
  await clickLine(72);
  await clickLine(72);
  await waitFor(async () => {
    expect(await fallbacks()).toEqual([expect.stringMatching(/^If missed:/)]);
  });
  expect(title()).toBe("Selected connection");
  expect(asked("fallbacks")).toBe(2);
});

// Origin: review — 88c72cd (PR #155, hunter): on touch a tapped station's tooltip and
// highlight stayed after the tap that picked it and after a selection in the
// panel ("Selected connection" with the Frankenthal tooltip still up); only a
// tap on the background ended them, and that cleared the picks and the
// selection too. Moved onto the rows of the shown connections (the user's request of 15 Dec 2026): the picks of
// the tests above (Bürstadt, Ladenburg: 6 left), Bensheim, where all 6 change, tapped beside them (Hofheim and
// Neuostheim before).
test("on touch, a tap's tooltip and highlight end with the tap that picks, a selection or back in the panel, or a tap beside, which keeps the picks", async () => {
  room = { width: 800, height: 500 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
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

  // The first tap shows what hovering shows, the second picks: what it showed goes.
  await tap(station("Bürstadt, Bahnhof"));
  expect([tipped(), hovered()]).toEqual(["Bürstadt, Bahnhof · any time", 1]);
  await tap(station("Bürstadt, Bahnhof"));
  expect([tipped(), hovered()]).toEqual([null, 0]);
  await tap(station("Ladenburg, Bahnhof"));
  await tap(station("Ladenburg, Bahnhof"));
  await waitFor(() => {
    expect(title()).toBe("6 best connections pass all 2");
  });
  expect([tipped(), hovered()]).toEqual([null, 0]);

  // Tapped, then a tap beside: what it showed goes, the picks stay; a second tap beside clears them.
  await tap(station("Bensheim, Bahnhof"));
  expect([tipped(), hovered()]).toEqual(["Bensheim, Bahnhof · any time", 1]);
  await tap(plot());
  expect([tipped(), hovered(), title()]).toEqual([null, 0, "6 best connections pass all 2"]);

  // Tapped, then a connection selected in the panel.
  await tap(station("Bensheim, Bahnhof"));
  expect(tipped()).not.toBeNull();
  const [first] = rows();
  if (!first) throw new Error("nothing listed");
  await fireEvent.click(first);
  expect([tipped(), hovered(), title()]).toEqual([null, 0, "Selected connection"]);

  // Tapped, then back to the list in the panel.
  await tap(station("Bensheim, Bahnhof"));
  expect(tipped()).not.toBeNull();
  await fireEvent.click(screen.getByRole("button", { name: "← all 6 connections" }));
  expect([tipped(), hovered(), title()]).toEqual([null, 0, "6 best connections pass all 2"]);

  await tap(plot());
  expect(title()).toBe("64 best connections");
});

// The same review: what a tap shows ends with the pick; a mouse's hover stays,
// as it follows the mouse (the tooltip now says how to remove the pick). On a
// line: a click on a name places the names anew, which ends its hover (below).
// The S5 from Worms Hbf at 10:17, as in the tests below.
// Origin: recorded — Worms Hbf → Heidelberg Hbf, Sat 5 Dec 2026 09:00, Transitous + EFA + DB, searched 5 Dec 2026 (testdata/web/plot-worms-heidelberg.json); feature 88c72cd (PR #155), moved onto a line by the station labels that don't fit (this commit)
test("with a mouse, the hover stays after the click on a line that picks it", async () => {
  room = { width: 400, height: 100 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
  });
  const { hit, at } = atLine(14);
  await fireEvent.pointerMove(hit, { pointerType: "mouse", ...at });
  expect([tipped(), hovered()]).toEqual(["■ S5 (38507) → Bensheim", 1]);
  await fireEvent.pointerDown(hit, { pointerType: "mouse", pointerId: 1, button: 0, ...at });
  await fireEvent.pointerUp(hit, { pointerType: "mouse", pointerId: 1, button: 0, ...at });
  await fireEvent.click(hit, at);
  await waitFor(() => {
    expect(title()).toBe("9 best connections pass it");
  });
  expect([tipped(), hovered()]).toEqual(["■ S5 (38507) → Bensheim", 1]);
});

// Origin: feature — this commit (PR #156), user decision of 5 Dec 2026: every row's name squeezed onto the
// axis piled up unreadably on long trips and phones (Göteborg Centralstation
// → Freiburg Littenweiler, 9 Jan 2027); when crowded, the important ones get
// a name, the others a tick whose row shows its name when hovered or tapped.
// Moved onto the rows of the shown connections (the user's request of 15 Dec 2026): 9 rows at load (51 before),
// and a selection with more rows than names (the first listed has 4): the 09:20 RB63 via Bensheim.
test("with little room only the important stations are named, the ends always; a selection names its stations; an unnamed row hovered or tapped shows its name and the station's tooltip", async () => {
  // 100 px less the margins: 58 px, room for 5 names 12 px apart of the 9 rows.
  room = { width: 400, height: 100 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
  });
  // Where the listed connections change most: Mannheim, Ludwigshafen, Bensheim.
  expect(named()).toEqual([
    "Worms Hbf",
    "Bensheim, Bahnhof",
    "Ludwigshafen, Hauptbahnhof",
    "Mannheim, Hauptbahnhof",
    "Heidelberg Hbf",
  ]);
  expect(unnamed()).toHaveLength(4);

  // The RB63 to Bensheim (calling at Bürstadt), the RB68 on (calling at Weinheim): where it boards, changes and
  // alights named, then its calls between as far as they fit, displacing the others.
  const rb63 = rows().find((r) => r.querySelector(".top")?.textContent.replace(/\s+/g, " ").includes("09:20 → 10:32"));
  if (!rb63) throw new Error("09:20 → 10:32 not listed");
  await fireEvent.click(rb63);
  expect(named()).toEqual([
    "Worms Hbf",
    "Bürstadt, Bahnhof",
    "Bensheim, Bahnhof",
    "Weinheim, Hauptbahnhof",
    "Heidelberg Hbf",
  ]);
  // Its fallbacks found: their stations get rows too (Frankenthal, Mannheim), unnamed.
  await waitFor(async () => {
    expect(await fallbacks()).not.toEqual(["Finding the fallbacks…"]);
  });

  // The top row without a name: hovered, its name over its neighbours and the station's tooltip; left, gone.
  const [frankenthal] = unnamed();
  if (!frankenthal) throw new Error("every row named");
  await fireEvent.pointerMove(frankenthal);
  expect(peek()).toBe("Frankenthal, Hauptbahnhof");
  expect(tipped()).toBe("Frankenthal, Hauptbahnhof · any time");
  expect(document.querySelector("#tip")?.textContent).toMatch(
    /51 of the listed connections · click for the best through it/,
  );
  await fireEvent.pointerLeave(frankenthal);
  expect(peek()).toBeNull();
  expect(tipped()).toBeNull();

  // A finger: the first tap shows it, the second picks it, which names it.
  await fireEvent.pointerDown(frankenthal, { pointerType: "touch" });
  await fireEvent.click(frankenthal);
  expect([peek(), tipped(), title()]).toEqual([
    "Frankenthal, Hauptbahnhof",
    "Frankenthal, Hauptbahnhof · any time",
    "Selected connection",
  ]);
  await fireEvent.pointerDown(frankenthal, { pointerType: "touch" });
  await fireEvent.click(frankenthal);
  await waitFor(() => {
    expect(title()).toMatch(/pass it$/);
  });
  expect(named()).toContain("Frankenthal, Hauptbahnhof");
  expect(peek()).toBeNull();

  // Room for all: every row named.
  room = { width: 400, height: 700 };
  for (const seen of watchingPlot) seen();
  await waitFor(() => {
    expect(named()).toHaveLength(7);
  });
  expect(unnamed()).toEqual([]);
});

// Origin: review — this commit (PR #156, 6 Dec 2026): on a crowded plot an unnamed
// row's share of the margin is a pixel or two (51 rows in 58 px here then, 112
// in 269 px on a 390 × 844 phone), while the name a first tap shows is
// 16 px tall and took no pointer: the second tap, on the name the finger
// sees, fell on a neighbour's share and showed that row instead of picking.
// The next review: the box then taking the tap covered only the name, not
// the tick at the axis, where the first tap likely landed; a second tap
// there still fell on a neighbour's share. Moved onto the rows of the shown connections (the user's request of
// 15 Dec 2026): 9 rows here, the top unnamed one Bürstadt (Hofheim before).
test("on a crowded plot the name a tap shows takes the second tap in its row's band at the axis, the tick too: it picks that row", async () => {
  room = { width: 400, height: 100 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
  });
  const [burstadt] = unnamed();
  if (!burstadt) throw new Error("every row named");
  await fireEvent.pointerDown(burstadt, { pointerType: "touch" });
  await fireEvent.click(burstadt);
  expect([peek(), tipped()]).toEqual(["Bürstadt, Bahnhof", "Bürstadt, Bahnhof · any time"]);
  // jsdom tests no hits: what takes the tap on the tick is a box of the peek over the tick's place, across the band
  // at the axis (the row's area's width, to the axis, where the tick ends) and the name's height.
  const [from, at, to] = (document.querySelector("#plot > svg .tick")?.getAttribute("points") ?? "")
    .split(/[ ,]/)
    .map(Number);
  const band = Number(burstadt.getAttribute("x"));
  const box = [...document.querySelectorAll("#plot > svg .peek rect")].find((r) => {
    const [x = NaN, y, w = NaN, h] = ["x", "y", "width", "height"].map((a) => Number(r.getAttribute(a)));
    return x === band && x + w === to && (from ?? NaN) >= x && y === (at ?? NaN) - 8 && h === 16;
  });
  if (!box) throw new Error("no box over the row's band");
  await fireEvent.pointerDown(box, { pointerType: "touch" });
  await fireEvent.click(box);
  await waitFor(() => {
    expect(title()).toMatch(/pass it$/);
  });
  expect(document.querySelector(".picks")?.textContent).toMatch(/Bürstadt, Bahnhof/);
  expect(named()).toContain("Bürstadt, Bahnhof");
  expect(peek()).toBeNull();
});

// Origin: review — this commit (PR #156, 6 Dec 2026): the box taking the second tap
// spanned the whole margin (x 0 to the axis), over the name layer: where a
// neighbour's name, longer than the shown one, still showed left of it, a
// tap on it picked the tapped row instead of showing that station (at 400 ×
// 100 every unnamed row's box lay over a name's line). The names end left
// of the band at the axis; the shown name's background hides what is under
// it. Moved onto the rows of the shown connections (the user's request of 15 Dec 2026): the top unnamed row is
// Bürstadt (Hofheim before).
test("the name a tap shows takes the next tap only in the band at the axis and on its own background, not over the neighbours' names", async () => {
  room = { width: 400, height: 100 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
  });
  const [burstadt] = unnamed();
  if (!burstadt) throw new Error("every row named");
  await fireEvent.pointerDown(burstadt, { pointerType: "touch" });
  await fireEvent.click(burstadt);
  expect(peek()).toBe("Bürstadt, Bahnhof");
  // jsdom tests no hits: what takes the tap are the peek's `.tap` elements (the page's style, see the test of what
  // takes the pointer below).
  const band = Number(burstadt.getAttribute("x"));
  const back = document.querySelector("#plot > svg .peek .back");
  const taking = [...document.querySelectorAll("#plot > svg .peek .tap")];
  expect(taking).toContain(back);
  for (const e of taking) if (e !== back) expect(Number(e.getAttribute("x"))).toBeGreaterThanOrEqual(band);
  const nameEnds = [...document.querySelectorAll("#plot > svg .station-name")].map((t) => Number(t.getAttribute("x")));
  expect(Math.max(...nameEnds)).toBeLessThan(band);
  // The tap on its background picks it.
  if (!back) throw new Error("no background");
  await fireEvent.pointerDown(back, { pointerType: "touch" });
  await fireEvent.click(back);
  await waitFor(() => {
    expect(title()).toMatch(/pass it$/);
  });
  expect(named()).toContain("Bürstadt, Bahnhof");
});

/**
 * At 400 × 100: the ICE 1093 from Weinheim Hbf at 10:57 to Heidelberg Hbf picked (2 connections pass it), the
 * 09:20 → 11:13 selected and its fallbacks found. Those after missing the ICE go on through Neu-Edingen and
 * Ladenburg, outside the pick's highlight: their stations get rows, unnamed and grey. The top one (Neu-Edingen,
 * Gewerbegebiet) is returned. The rows of the picks' list itself all lie inside the highlight, and zoomed in, the
 * rows added always have room for their names, so a selection's fallbacks are where an unnamed row can be grey.
 */
async function greyRow(): Promise<Element> {
  await clickLine(57);
  await waitFor(() => {
    expect(title()).toBe("2 best connections pass it");
  });
  expect(document.querySelector(".picks")?.textContent).toMatch(/^ICE 1093 → Stuttgart Hbf · 10:57/);
  const ice = rows().find((r) => r.querySelector(".top")?.textContent.replace(/\s+/g, " ").includes("09:20 → 11:13"));
  if (!ice) throw new Error("09:20 → 11:13 not listed");
  await fireEvent.click(ice);
  await waitFor(async () => {
    expect(await fallbacks()).not.toEqual(["Finding the fallbacks…"]);
  });
  const [grey] = document.querySelectorAll("#plot > svg .station-hit.blocked:not(.named)");
  if (!grey) throw new Error("every row reached");
  return grey;
}

// Origin: review — this commit (PR #156): with picks, an unnamed row outside their
// highlight hovered or tapped showed nothing at all, while before every such
// row had its name, greyed and blocked. Moved onto the rows of the shown connections (the user's request of 15 Dec
// 2026): the rows of the picks' list all lie inside their highlight (Lützelsachsen, used before, has no row); a
// selection's fallbacks can leave it (greyRow), and the panel's step back is now to the list, not to a selection.
test("with picks, an unnamed row outside their highlight hovered or tapped shows its name greyed, without tooltip or pick", async () => {
  room = { width: 400, height: 100 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
  });
  const grey = await greyRow();
  const listed = title();

  await fireEvent.pointerMove(grey);
  expect([peek(), greyed(), tipped(), hovered()]).toEqual(["Neu-Edingen, Gewerbegebiet", true, null, 0]);
  await fireEvent.click(grey);
  expect(title()).toBe(listed);
  await fireEvent.pointerLeave(grey);
  expect(peek()).toBeNull();

  // A finger: a tap shows it too, another picks nothing; a tap on the
  // background ends it and keeps the picks (review of PR #155: a tap beside
  // what a tap shows ends only that).
  for (let tap = 0; tap < 2; tap++) {
    await fireEvent.pointerDown(grey, { pointerType: "touch" });
    await fireEvent.click(grey);
    expect([peek(), greyed(), tipped(), title()]).toEqual(["Neu-Edingen, Gewerbegebiet", true, null, listed]);
  }
  await fireEvent.pointerDown(plot(), { pointerType: "touch" });
  await fireEvent.click(plot());
  expect([peek(), title()]).toEqual([null, listed]);
  // Tapped again, then back to the picks' list in the panel: it goes; a tap on
  // the background, nothing shown, clears the picks.
  await fireEvent.pointerDown(grey, { pointerType: "touch" });
  await fireEvent.click(grey);
  expect(peek()).toBe("Neu-Edingen, Gewerbegebiet");
  await fireEvent.click(screen.getByRole("button", { name: "← all 2 connections" }));
  expect([peek(), title()]).toEqual([null, "2 best connections pass it"]);
  await fireEvent.pointerDown(plot(), { pointerType: "touch" });
  await fireEvent.click(plot());
  expect([peek(), title()]).toEqual([null, "64 best connections"]);
});

// Origin: review — this commit (PR #156): where rows are closer than 6 px (51 rows in
// 58 px here then, 112 in 269 px on a phone), every unnamed row's hover area was
// 6 px tall all the same; they overlapped and the lowest one won, so the
// pointer right on a tick hovered a row further down. The next review (6 Dec
// 2026): rows at one height (the default metric, the remaining time, is in
// whole minutes: then 7 rows at one height and six threes) each got halfway
// to their neighbours at that height, 0 px: 10 of the 46 unnamed rows then
// (Bürstadt, Lützelsachsen, Mannheim Arena/Maimarkt, Mannheim Paradeplatz,
// MA-Seckenheim, …) could not be hovered or tapped at all, however far
// zoomed in. Moved onto the rows of the shown connections (the user's request of 15 Dec 2026): the 9 rows at load
// share no height, so the plot is zoomed in (Alt+wheel 800 around 300 px at 1400 × 400), where other stations come
// into view and 4 rows share the first height; every row's area is checked, named or not.
test("rows share the band at the axis between them: each its own area, none over another's, around its own tick; rows at one height split the span around it, none 0 px tall", async () => {
  room = { width: 1400, height: 400 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
  });
  const before = rowHeights();
  await fireEvent.wheel(plot(), { deltaY: -800, altKey: true, clientX: 700, clientY: 300 });
  await waitFor(() => {
    expect(rowHeights()).not.toEqual(before);
  });
  const ys = rowHeights();
  expect(Math.max(...ys.map((y) => ys.filter((z) => z === y).length))).toBe(4);
  expect(areas().filter((r) => !(Number(r.getAttribute("height")) > 0))).toEqual([]);
  const spans = areas().map(span);
  expect(spans).toHaveLength(ys.length);
  // The rows at one height (one after another, top to bottom): their areas together around their tick.
  for (const y of ys) {
    expect(item(spans, ys.indexOf(y))[0]).toBeLessThanOrEqual(y);
    expect(item(spans, ys.lastIndexOf(y))[1]).toBeGreaterThanOrEqual(y);
  }
  spans.forEach(([top, bottom], k) => {
    expect(bottom).toBeGreaterThan(top);
    expect(bottom).toBeLessThanOrEqual((spans[k + 1]?.[0] ?? Infinity) + 1e-9);
  });
});

// Origin: review — this commit (PR #156), 6 Dec 2026, on the recorded Worms → Heidelberg
// plot (testdata/web/plot-worms-heidelberg.json): the rows at the first or last
// height in view have no neighbour on that side, so their span reached 6 px
// per row past their tick, off the svg, where no pointer reaches them. Zoomed
// in on the height here (Alt+wheel at 1400 × 400), the 7 rows at the last
// height (tick at 362 px) reached 42 px below it, to 404 px: the last row's
// area half below the svg (the review's zoom put one wholly below it). Moved onto the rows of the shown connections
// (the user's request of 15 Dec 2026): zoomed in, only as many rows as have room come into view, and of the zooms
// tried (Alt+wheel 300, 500, 800 around 50–350 px) none left rows enough at the last height to reach below the svg;
// Alt+wheel 800 around 350 px leaves 3 at the first height, its tick at 13 px, whose 6 px per row reached 5 px above it.
test("zoomed in, the rows at the first and last height in view keep their areas inside the svg, each still around its tick", async () => {
  room = { width: 1400, height: 400 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
  });
  const before = rowHeights();
  await fireEvent.wheel(plot(), { deltaY: -800, altKey: true, clientX: 700, clientY: 350 });
  await waitFor(() => {
    expect(rowHeights()).not.toEqual(before);
  });
  const ys = rowHeights();
  const spans = areas().map(span);
  expect(spans).toHaveLength(ys.length);
  // The first height in view: rows sharing it, near the top.
  const first = Math.min(...ys);
  expect(ys.filter((y) => y === first).length).toBeGreaterThan(1);
  expect(first).toBeLessThan(6 * ys.filter((y) => y === first).length);
  for (const [top, bottom] of spans) {
    expect(top).toBeGreaterThanOrEqual(0);
    expect(bottom).toBeLessThanOrEqual(400);
    expect(bottom).toBeGreaterThan(top);
  }
  for (const y of ys) {
    expect(item(spans, ys.indexOf(y))[0]).toBeLessThanOrEqual(y);
    expect(item(spans, ys.lastIndexOf(y))[1]).toBeGreaterThanOrEqual(y);
  }
  spans.forEach(([, bottom], k) => {
    expect(bottom).toBeLessThanOrEqual((spans[k + 1]?.[0] ?? Infinity) + 1e-9);
  });
});

/** The timers the plot's zoom runs on, faked once the page has loaded (the worker's searches done). */
const fakeFrames = (): void => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "requestAnimationFrame", "cancelAnimationFrame"] });
};
/** A polyline's points. */
const pointsOf = (e: Element): [number, number][] =>
  (e.getAttribute("points") ?? "").split(" ").map((p) => {
    const [x = NaN, y = NaN] = p.split(",").map(Number);
    return [x, y];
  });
/** The base layer's move as [sx, sy, tx, ty] (`matrix(sx 0 0 sy tx ty)`), none if it isn't moved. */
const baseMoved = (): number[] | null => {
  const m = /^matrix\((.*)\)$/.exec(document.querySelector("#plot > svg .base")?.getAttribute("transform") ?? "");
  if (!m) return null;
  const [sx = NaN, , , sy = NaN, tx = NaN, ty = NaN] = (m[1] ?? "").split(" ").map(Number);
  return [sx, sy, tx, ty];
};

// Origin: feature — the user's request of 6 Dec 2026: on the Göteborg Centralstation → Bad Dürkheim plot
// (21 Dec 2026, 451 rides, ~12 300 SVG elements) every wheel step drew the plot anew, 52–65 ms script,
// 24–28 ms style and 9–10 ms layout in headless Chromium; now the drawing is moved until the wheel is still, this commit
// (PR #163). Here on the recorded Worms → Heidelberg plot (testdata/web/plot-worms-heidelberg.json).
test("while the wheel turns, the drawing is moved, not drawn anew; still for 150 ms, it is drawn anew once, where the moves took it", async () => {
  room = { width: 1400, height: 400 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
  });
  fakeFrames();
  const drawn = plot();
  const ride = (): Element => {
    const r = document.querySelector("#plot > svg .base .ride");
    if (!r) throw new Error("no ride drawn");
    return r;
  };
  const first = ride();
  const before = pointsOf(first);
  const times = (): string[] => [...document.querySelectorAll("#plot > svg .axis text")].map((t) => t.textContent);
  const timesBefore = times();
  for (let k = 0; k < 3; k++) {
    await fireEvent.wheel(plot(), { deltaY: -200, clientX: 700, clientY: 200 });
    vi.advanceTimersByTime(16);
  }
  // The same drawing, its lines where they were drawn, the layer moved; the axis's times anew.
  expect(plot()).toBe(drawn);
  expect(ride()).toBe(first);
  expect(pointsOf(first)).toEqual(before);
  const [sx = NaN, sy = NaN, tx = NaN, ty = NaN] = baseMoved() ?? [];
  // Three steps of e^0.3 on both axes.
  expect(sx).toBeCloseTo(Math.exp(0.9));
  expect(sy).toBeCloseTo(Math.exp(0.9));
  const timesMoved = times();
  expect(timesMoved).not.toEqual(timesBefore);

  // 150 ms after the last step, 16 of them gone with its frame.
  vi.advanceTimersByTime(133);
  expect(plot()).toBe(drawn);
  vi.advanceTimersByTime(1);
  const again = plot();
  expect(again).not.toBe(drawn);
  // Drawn where it was moved to (its points written to 0.1 px, then scaled), the axis as it was moved.
  expect(baseMoved()).toBeNull();
  const after = pointsOf(ride());
  expect(after).toHaveLength(before.length);
  before.forEach(([x, y], k) => {
    const [ax, ay] = item(after, k);
    expect(Math.abs(ax - (sx * x + tx))).toBeLessThan(0.25);
    expect(Math.abs(ay - (sy * y + ty))).toBeLessThan(0.25);
  });
  expect(times()).toEqual(timesMoved);
  // Once.
  vi.advanceTimersByTime(1000);
  expect(plot()).toBe(again);
});

// Origin: feature — as above, this commit (PR #163): a drag drew the plot anew on every move as well. On the
// recorded Worms → Heidelberg plot (testdata/web/plot-worms-heidelberg.json).
test("a drag moves the drawing as far as the mouse, drawn anew once let go", async () => {
  room = { width: 1400, height: 400 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
  });
  fakeFrames();
  // Zoomed in first: everything shown can't be panned.
  await fireEvent.wheel(plot(), { deltaY: -500, clientX: 700, clientY: 200 });
  vi.advanceTimersByTime(150);
  const drawn = plot();
  const press = { pointerType: "mouse", pointerId: 1, button: 0 };
  await fireEvent.pointerDown(plot(), { ...press, clientX: 700, clientY: 200 });
  await fireEvent.pointerMove(window, { ...press, clientX: 750, clientY: 230 });
  vi.advanceTimersByTime(16);
  expect(plot()).toBe(drawn);
  // The pan's spans differ from the drawn ones in the last digits.
  expect(baseMoved()?.map((v) => Math.round(v * 1e6) / 1e6)).toEqual([1, 1, 50, 30]);
  await fireEvent.pointerUp(window, press);
  expect(plot()).not.toBe(drawn);
  expect(baseMoved()).toBeNull();
});

// Origin: feature — as above, this commit (PR #163): with the mouse resting on a line, each wheel step also
// drew its highlight anew (~16 ms more on the Göteborg plot). The S5 from Worms Hbf at 10:17, as in the tests
// above, on the recorded Worms → Heidelberg plot (testdata/web/plot-worms-heidelberg.json).
test("the wheel ends the mouse's hover, and nothing is hovered while it turns; drawn anew, the mouse moving hovers again", async () => {
  room = { width: 400, height: 100 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
  });
  const { hit, at } = atLine(14);
  await fireEvent.pointerMove(hit, { pointerType: "mouse", ...at });
  expect([tipped(), hovered()]).toEqual(["■ S5 (38507) → Bensheim", 1]);
  fakeFrames();
  // Around the mouse: the line stays under it.
  await fireEvent.wheel(plot(), { deltaY: -100, ...at });
  expect([tipped(), hovered()]).toEqual([null, 0]);
  await fireEvent.pointerMove(hit, { pointerType: "mouse", ...at });
  vi.advanceTimersByTime(16);
  expect([tipped(), hovered()]).toEqual([null, 0]);
  // Drawn anew: still nothing until the mouse moves.
  vi.advanceTimersByTime(150);
  expect([tipped(), hovered()]).toEqual([null, 0]);
  const moved = atLine(14);
  await fireEvent.pointerMove(moved.hit, { pointerType: "mouse", ...moved.at });
  expect([tipped(), hovered()]).toEqual(["■ S5 (38507) → Bensheim", 1]);
});

// Origin: bug — this commit (PR #156), seen by Daniel, 6 Dec 2026, on the Göteborg Centralstation → Freiburg
// Littenweiler plot (9 Jan 2027 06:30, 67 of 94 rows named): with the mouse in
// the margin beside the name Lund C, away from any name, Ballingslöv was
// highlighted and its name written over Lund C. The unnamed rows' areas
// spanned the whole margin, so they lay under the names pushed away from
// their rows. They belong in the band at the axis, where the ticks and leaders
// are; the names' column is the names'.
test("rows hover in the band at the axis, by their ticks and leaders' ends, never in the names' column", async () => {
  room = { width: 400, height: 100 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
  });
  const nameEnds = [...document.querySelectorAll("#plot > svg .station-name")].map((t) => Number(t.getAttribute("x")));
  const axis = Number((document.querySelector("#plot > svg .tick")?.getAttribute("points") ?? "").split(/[ ,]/)[2]);
  expect(nameEnds.length).toBeGreaterThan(0);
  expect(unnamed().length).toBeGreaterThan(0);
  for (const area of areas()) {
    const x = Number(area.getAttribute("x"));
    expect(x).toBeGreaterThan(Math.max(...nameEnds));
    expect(x + Number(area.getAttribute("width"))).toBe(axis);
  }
});

// Origin: review — this commit (PR #156): each unnamed row's tick was drawn over its
// area and caught the pointer (SVG hit-tests a painted stroke), so pointing
// at the tick ended the row's hover, and a click or tap on it reached the
// plot's background, clearing the picks and the selection instead of
// picking the station. The next review found the named rows' leaders doing
// the same: drawn after the areas, their diagonal crosses the unnamed rows
// between a name and its row (5 names over 51 rows here then, over 9 now). jsdom tests no
// hits: what decides it is the page's style for each kind of element in
// the name layer; a new kind must say whether it takes the pointer. So for
// the name an unnamed row shows over its neighbours (review of PR #156,
// 6 Dec 2026): shown by a tap, a box over its row's margin takes the next
// tap, which on a crowded plot fell on a neighbour's share of a pixel or
// two; shown by the mouse nothing does, as it would end the row's hover;
// greyed, nothing does. The next review: whether it took the pointer
// followed the last press on the plot, not what showed the name, so after
// one tap the mouse hovering a row (a touch laptop, an iPad's trackpad)
// drew a box catching the pointer over the neighbours' areas.
// Moved onto the rows of the shown connections (the user's request of 15 Dec 2026): the rows tapped and hovered are
// Bürstadt and Weinheim (Hofheim and Bobenheim before); the grey row is a fallback's, as in the test with picks
// above (greyRow).
test("in the name layer only the names and the rows' areas take the pointer, not the ticks or the leaders; the name a tap shows takes it, not one the mouse or a grey row shows, also after a tap", async () => {
  // The page's stylesheet, which the other tests do without.
  const style = document.createElement("style");
  style.textContent = /<style>([\s\S]*?)<\/style>/.exec(html)?.[1] ?? "";
  document.head.appendChild(style);
  try {
    room = { width: 400, height: 100 };
    await load();
    await waitFor(() => {
      expect(title()).toBe("64 best connections");
    });
    const takesPointer: Record<string, boolean> = {
      "station-name": true,
      "station-hit": true,
      tick: false,
      leader: false,
    };
    const layer = [...document.querySelectorAll("#plot > svg .names > *")].map(
      (e) => [e.classList[0] ?? "", getComputedStyle(e).pointerEvents !== "none"] as const,
    );
    expect(new Set(layer.map(([kind]) => kind))).toEqual(new Set(Object.keys(takesPointer)));
    for (const [kind, takes] of layer) expect([kind, takes]).toEqual([kind, takesPointer[kind]]);

    const takes = (): boolean =>
      [...document.querySelectorAll("#plot > svg .peek *")].some((e) => getComputedStyle(e).pointerEvents !== "none");
    const [burstadt, , other] = unnamed();
    if (!burstadt || !other) throw new Error("every row named");
    await fireEvent.pointerMove(burstadt);
    expect([peek(), takes()]).toEqual(["Bürstadt, Bahnhof", false]);
    await fireEvent.pointerLeave(burstadt);
    await fireEvent.pointerDown(burstadt, { pointerType: "touch" });
    await fireEvent.pointerUp(burstadt, { pointerType: "touch" });
    await fireEvent.click(burstadt);
    expect([peek(), takes()]).toEqual(["Bürstadt, Bahnhof", true]);
    // The mouse after the tap: what it hovers takes nothing.
    await fireEvent.pointerMove(other, { pointerType: "mouse" });
    expect([peek(), takes()]).toEqual(["Weinheim, Hauptbahnhof", false]);
    await fireEvent.pointerLeave(other, { pointerType: "mouse" });
    // Shown by a tap, its kinds: the name takes nothing, its background and the box over the row's band at the axis
    // the tap.
    await fireEvent.pointerDown(burstadt, { pointerType: "touch" });
    await fireEvent.click(burstadt);
    const peekTakes: Record<string, boolean> = { back: true, name: false, band: true };
    const shown = [...document.querySelectorAll("#plot > svg .peek > *")].map(
      (e) => [e.classList[0] ?? "", getComputedStyle(e).pointerEvents !== "none"] as const,
    );
    expect(new Set(shown.map(([kind]) => kind))).toEqual(new Set(Object.keys(peekTakes)));
    for (const [kind, t] of shown) expect([kind, t]).toEqual([kind, peekTakes[kind]]);
    await fireEvent.pointerDown(plot(), { pointerType: "touch" });
    await fireEvent.click(plot());
    // A grey row, as in the test with picks above: tapped, its name takes nothing.
    await fireEvent.pointerDown(plot(), { pointerType: "mouse" });
    const grey = await greyRow();
    await fireEvent.pointerDown(grey, { pointerType: "touch" });
    await fireEvent.click(grey);
    expect([peek(), greyed(), takes()]).toEqual(["Neu-Edingen, Gewerbegebiet", true, false]);
  } finally {
    style.remove();
  }
});

// Origin: review — this commit (PR #156): a tapped grey row's name stayed after the picks
// changed without a tap on the plot (unpicked in the panel, or Escape),
// greyed although nothing left it grey. Moved onto the rows of the shown connections (the user's request of 15 Dec
// 2026): the grey row is a fallback's, as in the test with picks above (greyRow). Escape first: it also clears the
// selection, which unpicking in the panel keeps.
test("a tapped grey row's name goes when the picks change: unpicked in the panel, or Escape", async () => {
  room = { width: 400, height: 100 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
  });
  const unpicks = [
    [() => fireEvent.keyDown(document, { key: "Escape" }), "64 best connections"],
    [() => fireEvent.click(screen.getByTitle("Click to remove")), "Selected connection"],
  ] as const;
  for (const [unpick, after] of unpicks) {
    await fireEvent.pointerDown(plot(), { pointerType: "mouse" });
    const grey = await greyRow();
    await fireEvent.pointerDown(grey, { pointerType: "touch" });
    await fireEvent.click(grey);
    expect([peek(), greyed()]).toEqual(["Neu-Edingen, Gewerbegebiet", true]);
    await unpick();
    expect([peek(), title()]).toEqual([null, after]);
  }
});

// Origin: review — this commit (PR #156): a click on a name or unnamed row re-placed the
// names at once (the picks changed), removing the element under the mouse
// without its pointerleave, the only thing that ended its hover: the
// tooltip and highlight stayed when the mouse left over bare margin. Moved onto the rows of the shown connections
// (the user's request of 15 Dec 2026): the top unnamed row is Bürstadt (Hofheim before).
test("an unnamed row clicked with the mouse is picked and named; its hover ends as the names are placed anew", async () => {
  room = { width: 400, height: 100 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
  });
  const [burstadt] = unnamed();
  if (!burstadt) throw new Error("every row named");
  await fireEvent.pointerMove(burstadt);
  expect([tipped(), hovered()]).toEqual(["Bürstadt, Bahnhof · any time", 1]);
  await fireEvent.click(burstadt);
  await waitFor(() => {
    expect(title()).toMatch(/pass it$/);
  });
  expect(named()).toContain("Bürstadt, Bahnhof");
  expect(burstadt.isConnected).toBe(false);
  // On over the bare margin, which nothing handles, and out of the plot.
  await fireEvent.pointerMove(plot());
  await fireEvent.pointerLeave(plot());
  expect([tipped(), hovered(), peek()]).toEqual([null, 0, null]);
});

// Origin: review — this commit (PR #156, 6 Dec 2026): picking an unnamed row by its area
// names it, and named rows had no area: a second click where the first was,
// beside the tick, fell on the bare margin and cleared all the picks and the
// selection instead of unpicking the station; on touch, so did the tap meant
// to show its tooltip again. Moved onto the rows of the shown connections (the user's request of 15 Dec 2026): the
// top unnamed row is Bürstadt (Hofheim before).
test("a row picked in the band at the axis is named and still there: clicked there again it is unpicked; tapped there again, its tooltip shows, the next tap unpicks", async () => {
  room = { width: 400, height: 100 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
  });
  const [burstadt] = unnamed();
  if (!burstadt) throw new Error("every row named");
  const [top, bottom] = span(burstadt);
  const at = (top + bottom) / 2;
  // jsdom tests no hits: what is under the pointer there, in the band at the axis, as the names are now.
  const there = (): Element => {
    const area = areas().find((a) => {
      const [t, b] = span(a);
      return t <= at && at < b;
    });
    if (!area) throw new Error("nothing there: the click falls on the bare margin");
    return area;
  };
  const picked = (): string => document.querySelector(".picks")?.textContent ?? "";
  await fireEvent.click(burstadt);
  await waitFor(() => {
    expect(title()).toMatch(/pass it$/);
  });
  expect(named()).toContain("Bürstadt, Bahnhof");
  // Another pick, so that unpicking one is told from clearing them all.
  const other = unnamed().find((a) => !a.classList.contains("blocked"));
  if (!other) throw new Error("nothing else reached");
  await fireEvent.pointerMove(other);
  const otherName = peek() ?? "";
  await fireEvent.pointerLeave(other);
  await fireEvent.click(other);
  await waitFor(() => {
    expect(picked()).toContain(otherName);
  });
  expect(picked()).toContain("Bürstadt, Bahnhof");
  await fireEvent.click(there());
  await waitFor(() => {
    expect(picked()).not.toContain("Bürstadt, Bahnhof");
  });
  expect(picked()).toContain(otherName);

  // A finger: two taps pick it, the third shows its tooltip, the fourth unpicks it.
  for (let tap = 0; tap < 2; tap++) {
    await fireEvent.pointerDown(there(), { pointerType: "touch" });
    await fireEvent.click(there());
  }
  await waitFor(() => {
    expect(picked()).toContain("Bürstadt, Bahnhof");
  });
  expect(named()).toContain("Bürstadt, Bahnhof");
  await fireEvent.pointerDown(there(), { pointerType: "touch" });
  await fireEvent.click(there());
  expect(tipped()).toBe("Bürstadt, Bahnhof · any time");
  expect(picked()).toContain("Bürstadt, Bahnhof");
  await fireEvent.pointerDown(there(), { pointerType: "touch" });
  await fireEvent.click(there());
  await waitFor(() => {
    expect(picked()).not.toContain("Bürstadt, Bahnhof");
  });
  expect(picked()).toContain(otherName);
});

// Origin: review — this commit (PR #156, 6 Dec 2026): a tap on a grey name already
// shown set `peeked`, which shows nothing for a named row: the next tap on
// the background only ended that, and the picks stayed. Before, a tap on a
// grey name did nothing; so it does again, also on a named row's area in the
// band at the axis. Moved onto the rows of the shown connections (the user's request of 15 Dec 2026): those rows
// are all inside the picks' highlight; zoomed in on the heights around Weinheim (Alt+wheel 1000 around 400 px),
// stations without a row come into view as room allows, Lützelsachsen among them, named.
test("with picks, a tap on a grey name or its area at the axis does nothing: the next tap on the background clears the picks", async () => {
  // Room for all names in view, so the grey rows are named.
  room = { width: 400, height: 700 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
  });
  const before = rowHeights();
  await fireEvent.wheel(plot(), { deltaY: -1000, altKey: true, clientX: 200, clientY: 400 });
  await waitFor(() => {
    expect(rowHeights()).not.toEqual(before);
  });
  expect(unnamed()).toEqual([]);
  for (const kind of [".station-name", ".station-hit.named"]) {
    // The S5 from Worms Hbf at 10:17 to Bobenheim (on to Bensheim) doesn't reach Lützelsachsen.
    await fireEvent.pointerDown(plot(), { pointerType: "mouse" });
    await clickLine(14);
    await waitFor(() => {
      expect(title()).toMatch(/pass it$/);
    });
    expect([...document.querySelectorAll("#plot > svg .station-name.blocked")].map((t) => t.textContent)).toContain(
      "Lützelsachsen, Bahnhof",
    );
    const listed = title();
    const grey = document.querySelector(`#plot > svg ${kind}.blocked`);
    if (!grey) throw new Error(`no grey ${kind}`);
    await fireEvent.pointerDown(grey, { pointerType: "touch" });
    await fireEvent.click(grey);
    expect([peek(), tipped(), title()]).toEqual([null, null, listed]);
    await fireEvent.pointerDown(plot(), { pointerType: "touch" });
    await fireEvent.click(plot());
    expect([kind, title()]).toEqual([kind, "64 best connections"]);
  }
});

// Origin: recorded — Hamburg-Altona → Hamburg Bf. Harburg departing after Sun
// 6 Dec 2026 16:30, the box an hour long (testdata/web/plot-altona-harburg.json:
// `umstieg serve` with restrictions, 6 Dec 2026, the data as its page carried
// it; Transitous + DB). Southwards the ICEs (683, 617, 885) may not be left at
// Harburg: the list keeps to that by default (30 connections), with the switch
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
// before a flip, one of them a train passengers may not use there. Test added
// 1b4f4cc; its fallbacks read from the selection's timeline (one change, its
// fallbacks "If missed:" under it, without bullets) by the cards (this commit, PR #159).
test("a connection selected, flipping the switch shows its fallbacks found anew, both ways", async () => {
  await loadAltona(searchLink);
  await waitFor(() => {
    expect(title()).toBe("30 best connections");
  });
  expect(restrictions().checked).toBe(true);
  // S1 to Hamburg Hbf, the RE3 from there.
  const row = rows().find((r) => r.textContent.startsWith("16:41 CET → 17:06 CET"));
  if (!row) throw new Error("16:41 not listed");
  await fireEvent.click(row);
  await waitFor(async () => {
    expect(await fallbacks()).not.toEqual(["Finding the fallbacks…"]);
  });
  const kept = await fallbacks();
  expect(kept).toEqual([expect.stringMatching(/^If missed:/)]);
  expect(kept.join()).not.toMatch(/ICE/);

  // Off: the ICE 683 from Hamburg Hbf, left at Harburg, is one; the list is the 49.
  await fireEvent.click(restrictions());
  await waitFor(async () => {
    expect((await fallbacks()).join()).toMatch(/17:01 CET ICE 683 → 17:11 CET Hamburg Bf\. Harburg/);
  });
  expect(title()).toBe("Selected connection");
  await waitFor(() => {
    expect(screen.getByRole("button", { name: "← all 49 connections" })).toBeTruthy();
  });

  // On again: as at first.
  await fireEvent.click(restrictions());
  await waitFor(async () => {
    expect(await fallbacks()).toEqual(kept);
  });
  expect(screen.getByRole("button", { name: "← all 30 connections" })).toBeTruthy();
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
  // The worker may first finish the drawn fallbacks of the 49, slower with the chance as a criterion.
  await waitFor(
    () => {
      expect(title()).toBe("30 best connections");
    },
    { timeout: 5000 },
  );
  await fireEvent.click(restrictions());
  expect(location.pathname + location.search).toBe(`${searchLink}&restrictions=off`);
  // Each setting's list was searched once, in the page.
  expect(title()).toBe("49 best connections");
  expect(asked("best")).toBe(2);
});

const transferInput = (): HTMLInputElement =>
  screen.getByRole<HTMLInputElement>("spinbutton", { name: /Time to change trains/ });
/** The top line of the card of the listed connection leaving at `leaves` ("16:41"). */
const topOf = (leaves: string): string | undefined =>
  rows()
    .map((r) => r.querySelector(".top")?.textContent.replace(/\s+/g, " ").trim())
    .find((t) => t?.startsWith(leaves));

// Origin: feature — the time needed to change trains as the panel's setting, kept in localStorage
// (the user, 15 Dec 2026); recorded — the Altona → Harburg plot above, made before plots said which
// trains start where: the RE3 counts as passing through. Review of PR #174 (hunter): the plot went
// blank while the list was searched again.
test("the time needed to change trains: kept for every plot; set, the list is found again with it and its chances count from it", async () => {
  room = { width: 800, height: 500 };
  localStorage.setItem("umstieg.transfer", "8");
  await loadAltona(searchLink);
  await waitFor(() => {
    expect(title()).toMatch(/best connections$/);
  });
  expect(transferInput().value).toBe("8");
  // The S1 to Hamburg Hbf, the RE3 from there: 3 minutes to change are 5 short of 8.
  const at8 = [title(), topOf("16:41")];
  expect(at8[1]).toMatch(/^16:41 → 17:06 CET 25m 1 change min 3m ⚠ ≈ \d+ %$/);
  const drawn = (): number => document.querySelectorAll("#plot > svg .hit").length;
  const drawnAt8 = drawn();
  expect(drawnAt8).toBeGreaterThan(0);
  // While the list with 3 is searched, the plot keeps drawing the list before.
  worker.holding.add("list");
  await fireEvent.change(transferInput(), { target: { value: "3" } });
  expect(localStorage.getItem("umstieg.transfer")).toBe("3");
  expect(drawn()).toBe(drawnAt8);
  release("list");
  await waitFor(() => {
    expect(asked("best")).toBe(2);
  });
  await waitFor(() => {
    expect(busy()).toBe("false");
  });
  // Enough with 3: no longer flagged, and likelier.
  const at3 = topOf("16:41") ?? "";
  expect(at3).toMatch(/^16:41 → 17:06 CET 25m 1 change min 3m ≈ \d+ %$/);
  const percent = (s: string | undefined): number => Number(/≈ (\d+) %/.exec(s ?? "")?.[1]);
  expect(percent(at3)).toBeGreaterThan(percent(at8[1]));
  // Back: that list again, not searched anew; the link never says.
  await fireEvent.change(transferInput(), { target: { value: "8" } });
  expect([title(), topOf("16:41")]).toEqual(at8);
  expect(asked("best")).toBe(2);
  expect(location.pathname + location.search).toBe(searchLink);
  // Review of PR #174 (hunter): drawing the best alone, no fallbacks are asked again on the way
  // back, and the cards still change with the setting.
  await fireEvent.change(document.querySelector<HTMLSelectElement>("#show") ?? fail("no #show"), {
    target: { value: "best" },
  });
  await fireEvent.change(transferInput(), { target: { value: "3" } });
  expect(topOf("16:41")).toBe(at3);
  await fireEvent.change(transferInput(), { target: { value: "8" } });
  expect([title(), topOf("16:41")]).toEqual(at8);
});

const picksShown = (): string[] =>
  [...document.querySelectorAll(".picks .pick span:first-child")].map((p) => p.textContent);
const legs = (): string[] => [...document.querySelectorAll(".timeline .leg")].map((l) => l.textContent);
/** The page opened again at the link it shows now, carrying `plot`: its script run afresh. */
async function reopen(plot = data): Promise<string> {
  const link = location.pathname + location.search;
  vi.resetModules();
  worker.asked.length = 0;
  document.body.innerHTML = page(plot);
  history.replaceState(null, "", link);
  await load();
  return link;
}
/** The Worms plot's 10:17 → 12:26 as a link selects it: the S5 to Weinheim, the RNV 5 to Heidelberg, Stadtwerke, the walk. */
const viaWeinheim = JSON.stringify([
  ["ride", "Worms Hbf", "2026-12-05T09:17Z", "S5 (38507) → Bensheim", "Weinheim, Hauptbahnhof", "2026-12-05T10:16Z"],
  [
    "ride",
    "Weinheim, Hauptbahnhof",
    "2026-12-05T10:39Z",
    "RNV 5 (1350533) → Weinheim",
    "Heidelberg, Stadtwerke",
    "2026-12-05T11:21Z",
  ],
  ["walk", "Heidelberg, Stadtwerke", "2026-12-05T11:21Z", "Heidelberg Hbf"],
]);

// Origin: recorded — Worms Hbf → Heidelberg Hbf, Sat 5 Dec 2026 09:00, Transitous + EFA + DB, searched 5 Dec 2026
// (testdata/web/plot-worms-heidelberg.json); feature — the link holds the picks and the selection (this commit).
// The connection selected is beaten overall: only the picks' search finds it, after the list's.
test("the picks and the selection go into the link, by names and times; opened, the link picks and selects them again", async () => {
  room = { width: 800, height: 500 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
  });
  const station = (name: string): Element => {
    const found = [...document.querySelectorAll("#plot > svg .station-name")].find((t) => t.textContent === name);
    if (!found) throw new Error(`${name} not drawn`);
    return found;
  };
  // The walk from Heidelberg, Stadtwerke to Heidelberg Hbf at 12:21, then Weinheim, Hauptbahnhof.
  await clickLine(516);
  await fireEvent.click(station("Weinheim, Hauptbahnhof"));
  await waitFor(() => {
    expect(title()).toBe("4 best connections pass all 2");
  });
  // 10:17 → 12:26: the S5 to Weinheim, the RNV 5 to Heidelberg, Stadtwerke, the walk.
  const row = rows().find((r) => r.textContent.includes("10:17 CET → 12:26 CET"));
  if (!row) throw new Error("10:17 → 12:26 not listed");
  await fireEvent.click(row);
  const link = new URLSearchParams(location.search);
  expect(link.getAll("pick")).toEqual([
    JSON.stringify(["walk", "Heidelberg, Stadtwerke", "2026-12-05T11:21Z", "Heidelberg Hbf"]),
    JSON.stringify(["station", "Weinheim, Hauptbahnhof"]),
  ]);
  expect(link.get("select")).toBe(viaWeinheim);
  const picked = picksShown();
  const timeline = legs();

  const opened = await reopen();
  await waitFor(() => {
    expect(title()).toBe("Selected connection");
  });
  expect([picksShown(), legs(), location.pathname + location.search]).toEqual([picked, timeline, opened]);
  // Back: the picks' list, the link without the selection.
  await fireEvent.click(screen.getByRole("button", { name: "← all 4 connections" }));
  expect(new URLSearchParams(location.search).get("select")).toBeNull();
  expect(new URLSearchParams(location.search).getAll("pick")).toHaveLength(2);
  // The S5 from Worms Hbf at 10:17 picked too: one connection left, selected by itself, and in the link.
  await clickLine(14);
  await waitFor(() => {
    expect(title()).toBe("Selected connection");
  });
  expect(new URLSearchParams(location.search).getAll("pick")[2]).toBe(
    JSON.stringify([
      "ride",
      "Worms Hbf",
      "2026-12-05T09:17Z",
      "S5 (38507) → Bensheim",
      "Bobenheim, Bahnhof",
      "2026-12-05T09:21Z",
    ]),
  );
  expect(new URLSearchParams(location.search).get("select")).toBe(viaWeinheim);
  // Escape: nothing picked, nothing in the link but what is drawn; the list as without picks.
  await fireEvent.keyDown(document, { key: "Escape" });
  expect(location.search).toBe("?show=all");
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
  });
  expect(location.search).toBe("?show=all");
});

// Origin: partly recorded, partly invented. Recorded: the Worms Hbf → Heidelberg Hbf plot (Sat 5 Dec 2026 09:00,
// Transitous + EFA + DB, testdata/web/plot-worms-heidelberg.json), its moment at Hofheim, Bahnhof (10:25:32.824Z,
// where a click halfway along that wait lands at 800 px) and its 10:17 → 12:26 connection. Invented: the link's
// other picks, as no recorded link names what its plot lacks: the S5 (38507) a day later (as if the search, run
// again, found other trains), a pick cut short (as a chat app cuts a long link), one cut to a station without its
// time (a moment at Weinheim, Hauptbahnhof), and a second moment on the Hofheim wait (10:25:40Z, as a hand-edited
// or merged link may hold; hunter's review of PR #161). Point: what the plot doesn't have is left out, of the page
// and the link, nothing is picked as another kind or twice, and a selection not among the picks' connections goes too.
test("a link naming picks the plot doesn't have, or a connection the picks don't list, opens without them", async () => {
  const stay = JSON.stringify(["stay", "Hofheim, Bahnhof", "2026-12-05T10:25:32.824Z"]);
  const link = new URLSearchParams([
    [
      "pick",
      JSON.stringify([
        "ride",
        "Worms Hbf",
        "2026-12-06T09:17Z",
        "S5 (38507) → Bensheim",
        "Weinheim, Hauptbahnhof",
        "2026-12-06T10:16Z",
      ]),
    ],
    ["pick", stay],
    ["pick", '["stay","Hofheim, Bahn'],
    ["pick", JSON.stringify(["stay", "Weinheim, Hauptbahnhof"])],
    ["pick", JSON.stringify(["stay", "Hofheim, Bahnhof", "2026-12-05T10:25:40Z"])],
    ["select", viaWeinheim],
  ]);
  history.replaceState(null, "", `/search?${link.toString()}`);
  worker.holding.add("picks");
  await load();
  // The moment at Hofheim is picked again, to the millisecond (its connections are the three through it); the
  // link's selection waits for the picks' list.
  await waitFor(() => {
    expect(picksShown()).toEqual([expect.stringMatching(/^at Hofheim, Bahnhof · 11:25 .* · waiting · standing: RB63/)]);
  });
  expect(new URLSearchParams(location.search).getAll("pick")).toEqual([stay]);
  expect(new URLSearchParams(location.search).get("select")).toBe(viaWeinheim);
  release("picks");
  await waitFor(() => {
    expect(title()).toBe("3 best connections pass it");
  });
  expect(location.search).toBe(`?${new URLSearchParams([["pick", stay]]).toString()}`);
});

const metricSelect = (): HTMLSelectElement =>
  document.querySelector<HTMLSelectElement>("#metric") ?? fail("no #metric");
function fail(why: string): never {
  throw new Error(why);
}
/** The station names drawn as `name`, top to bottom. */
const stationNamed = (name: string): Element[] =>
  [...document.querySelectorAll("#plot > svg .station-name")].filter((t) => t.textContent === name);

// Origin: partly recorded, partly invented. Recorded: the Worms Hbf → Heidelberg Hbf plot (Sat 5 Dec 2026 09:00,
// Transitous + EFA + DB, testdata/web/plot-worms-heidelberg.json). Invented: Weinheim, Hauptbahnhof without a height
// in the plot's own metric (remaining-time), as no recorded plot (the four here, seven live searches of 8 Dec 2026)
// has a drawn station that one metric gives a row and another not; a station without coordinates has none in the
// geometric metrics. Review finding (hunter on #171): a pick made after switching the metric went into the link
// without the metric, so the link, opened, dropped it; and (a later round) a pick carried into a metric where it has
// no row stayed on the page and in the link but was dropped when the link was opened. Point: the metric is in the
// link, and a pick only another metric draws is picked again either way.
test("the metric goes into the link, so a station only it gives a row is picked again", async () => {
  const plot = object(parseJson(data), "plot");
  const weinheim = field(plot, "names", array(string), "plot").indexOf("Weinheim, Hauptbahnhof");
  const [own, ...others] = field(plot, "metrics", array(object), "plot");
  if (!own) throw new Error("no metrics");
  const heights: Json[] = field(own, "heights", array(nullable(number)), "metric").map((h, i) =>
    i === weinheim ? null : h,
  );
  const without = JSON.stringify({ ...plot, metrics: [{ ...own, heights }, ...others] });
  document.body.innerHTML = page(without);
  room = { width: 800, height: 500 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
  });
  expect(stationNamed("Weinheim, Hauptbahnhof")).toEqual([]);
  await fireEvent.change(metricSelect(), { target: { value: "2" } });
  await fireEvent.click(item(stationNamed("Weinheim, Hauptbahnhof"), 0));
  const link = new URLSearchParams(location.search);
  expect([link.get("metric"), link.getAll("pick")]).toEqual([
    "hyperbolic",
    [JSON.stringify(["station", "Weinheim, Hauptbahnhof"])],
  ]);
  const picked = picksShown();

  const opened = await reopen(without);
  await waitFor(() => {
    expect(picksShown()).toEqual(picked);
  });
  expect([metricSelect().value, location.pathname + location.search]).toEqual(["2", opened]);
  // Back to the plot's own metric: the metric out of the link, the pick (without a row there) kept, as on the page.
  await fireEvent.change(metricSelect(), { target: { value: "0" } });
  const back = new URLSearchParams(location.search);
  expect([back.get("metric"), back.getAll("pick")]).toEqual([
    null,
    [JSON.stringify(["station", "Weinheim, Hauptbahnhof"])],
  ]);
  const listed = title();
  const again = await reopen(without);
  await waitFor(() => {
    expect([picksShown(), title()]).toEqual([picked, listed]);
  });
  expect([metricSelect().value, location.pathname + location.search]).toEqual(["0", again]);
});

// Origin: partly recorded, partly invented. Recorded: the Worms Hbf → Heidelberg Hbf plot (Sat 5 Dec 2026 09:00,
// Transitous + EFA + DB, testdata/web/plot-worms-heidelberg.json). Invented: Bürstadt, Bahnhof renamed to Weinheim,
// Hauptbahnhof's name, as no recorded plot has two stations of one name, which the server keeps apart when their
// EVA numbers differ (Timetable::intern). Review finding (hunter on #171): a station's row was named by its name
// alone and picked the first of that name. Point: the link says which of them, and picks that one again. Moved onto
// the rows of the shown connections (the user's request of 15 Dec 2026): Bürstadt is renamed (Hofheim before, which
// has no row now), as both it and Weinheim have a row at load.
test("of two stations of one name, the link picks the one picked", async () => {
  const plot = object(parseJson(data), "plot");
  const names = field(plot, "names", array(string), "plot").map((n) =>
    n === "Bürstadt, Bahnhof" ? "Weinheim, Hauptbahnhof" : n,
  );
  const twins = JSON.stringify({ ...plot, names });
  document.body.innerHTML = page(twins);
  room = { width: 800, height: 500 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
  });
  expect(stationNamed("Weinheim, Hauptbahnhof")).toHaveLength(2);
  // Each of the two picked, the link opened again: that one picked again.
  const keys: (string | null)[] = [];
  for (const k of [0, 1]) {
    const t = item(stationNamed("Weinheim, Hauptbahnhof"), k);
    await fireEvent.click(t);
    const key = new URLSearchParams(location.search).get("pick");
    keys.push(key);
    await reopen(twins);
    await waitFor(() => {
      expect(picksShown()).toHaveLength(1);
    });
    expect(new URLSearchParams(location.search).get("pick")).toBe(key);
    await fireEvent.keyDown(document, { key: "Escape" });
  }
  expect(new Set(keys).size).toBe(2);
});

// Origin: partly recorded, partly invented. Recorded: the Worms Hbf → Heidelberg Hbf plot (Sat 5 Dec 2026 09:00,
// Transitous + EFA + DB, testdata/web/plot-worms-heidelberg.json), where Bobenheim, Bahnhof and Hofheim, Bahnhof
// both have a wait at 10:25:32.824Z (Hofheim's: standing RB63). Invented: Bobenheim renamed to Hofheim, Bahnhof, as no
// recorded plot has two stations of one name. Review finding (hunter on #171): waits and walks named their station by
// name alone, so a wait at the second of two stations of one name was picked again at the first. Point: every
// station in the link says which of its name, so each wait comes back where it was picked.
test("of two stations of one name with a wait at one moment, the link picks the wait picked", async () => {
  const plot = object(parseJson(data), "plot");
  const names = field(plot, "names", array(string), "plot").map((n) =>
    n === "Bobenheim, Bahnhof" ? "Hofheim, Bahnhof" : n,
  );
  const twins = JSON.stringify({ ...plot, names });
  const shown: string[][] = [];
  for (const n of [1, 2]) {
    const key = JSON.stringify(["stay", ["Hofheim, Bahnhof", n], "2026-12-05T10:25:32.824Z"]);
    history.replaceState(null, "", `/search?${new URLSearchParams([["pick", key]]).toString()}`);
    await reopen(twins);
    await waitFor(() => {
      expect(picksShown()).toHaveLength(1);
    });
    expect(new URLSearchParams(location.search).get("pick")).toBe(key);
    shown.push(picksShown());
  }
  expect(item(shown, 1)).toEqual([expect.stringMatching(/^at Hofheim, Bahnhof · 11:25 .* · standing: RB63/)]);
  expect(item(shown, 0)).not.toEqual(item(shown, 1));
});

// Origin: partly recorded, partly invented. Recorded: the Worms Hbf → Heidelberg Hbf plot (Sat 5 Dec 2026 09:00,
// Transitous + EFA + DB, testdata/web/plot-worms-heidelberg.json) and its S5 (38507) from Mannheim, Hauptbahnhof at
// 10:57 CET. Invented: Weinheim, Hauptbahnhof without a height in the plot's own metric, as in the metric test above.
// Review finding (hunter on #171): a ride's key left out where it is left, so the S5 to Weinheim picked at the
// hyperbolic heights and carried to the plot's own came back there as the S5 on to Bensheim (5 connections became
// 0). Point: the key names the ride's end, so the link brings back the stretch picked.
test("a ride carried into another metric comes back as the stretch picked", async () => {
  const plot = object(parseJson(data), "plot");
  const weinheim = field(plot, "names", array(string), "plot").indexOf("Weinheim, Hauptbahnhof");
  const [own, ...others] = field(plot, "metrics", array(object), "plot");
  if (!own) throw new Error("no metrics");
  const heights: Json[] = field(own, "heights", array(nullable(number)), "metric").map((h, i) =>
    i === weinheim ? null : h,
  );
  const without = JSON.stringify({ ...plot, metrics: [{ ...own, heights }, ...others] });
  const ride = JSON.stringify([
    "ride",
    "Mannheim, Hauptbahnhof",
    "2026-12-05T09:57Z",
    "S5 (38507) → Bensheim",
    "Weinheim, Hauptbahnhof",
    "2026-12-05T10:16Z",
  ]);
  history.replaceState(
    null,
    "",
    `/search?${new URLSearchParams([
      ["metric", "hyperbolic"],
      ["pick", ride],
    ]).toString()}`,
  );
  room = { width: 800, height: 500 };
  await reopen(without);
  await waitFor(() => {
    expect(title()).toMatch(/pass it$/);
  });
  const picked = picksShown();
  const listed = title();
  await fireEvent.change(metricSelect(), { target: { value: "0" } });
  expect(new URLSearchParams(location.search).getAll("pick")).toEqual([ride]);
  await reopen(without);
  await waitFor(() => {
    expect([picksShown(), title()]).toEqual([picked, listed]);
  });
  expect(new URLSearchParams(location.search).getAll("pick")).toEqual([ride]);
});

const showSelect = (): HTMLSelectElement => document.querySelector<HTMLSelectElement>("#show") ?? fail("no #show");
/** The train stretches drawn, and the rows. */
const drawn = (): [rides: number, rows: number] => [
  document.querySelectorAll("#plot > svg .base polyline.ride").length,
  rowHeights().length,
];

// Origin: recorded — Worms Hbf → Heidelberg Hbf, Sat 5 Dec 2026 09:00, Transitous + EFA + DB, searched 5 Dec 2026
// (testdata/web/plot-worms-heidelberg.json); feature — how much the plot draws, the user's request of 14 Dec 2026
// (crowded plots zoom and pan slowly), this commit. Point: the default draws the listed connections and the first
// fallback of each of their changes (found for all of them in one search), each setting draws more than the one before,
// the last as much as the whole network, and the link keeps the setting.
test("by default the best connections are drawn with the first fallback of each change; the setting draws less or more, and goes into the link", async () => {
  history.replaceState(null, "", "/search");
  room = { width: 800, height: 500 };
  await load();
  await waitFor(() => {
    expect([title(), busy()]).toEqual(["64 best connections", "false"]);
  });
  expect([showSelect().value, asked("fallbacks")]).toEqual(["fallbacks-1", 1]);
  // The choices as the header offers them (an empty label, CI's Stryker on #173, went unnoticed).
  expect([...showSelect().options].map((o) => o.textContent)).toEqual([
    "Best connections",
    "Best + 1 fallback per change",
    "Best + 2 fallbacks per change",
    "Best + 3 fallbacks per change",
    "Best + all fallbacks",
    "Everything searched",
  ]);
  const at: Record<string, [number, number]> = { "fallbacks-1": drawn() };
  for (const id of ["best", "fallbacks-2", "fallbacks-3", "fallbacks", "all"]) {
    await fireEvent.change(showSelect(), { target: { value: id } });
    expect(new URLSearchParams(location.search).get("show")).toBe(id);
    at[id] = drawn();
  }
  // No more searches: the fallbacks found for the first one are all of them.
  expect(asked("fallbacks")).toBe(1);
  const settings = ["best", "fallbacks-1", "fallbacks-2", "fallbacks-3", "fallbacks", "all"];
  const rides = settings.map((id) => at[id]?.[0] ?? 0),
    rowsAt = settings.map((id) => at[id]?.[1] ?? 0);
  // Each draws more stretches than the one before (142, 215, 254, 272, 386, 744). Up to all fallbacks, each has no
  // fewer rows (9, 9, 12, 12, 14: the first fallbacks change where the best do, the next ones also at Neu-Edingen,
  // then Hemsbach and Wieblingen), and more with all of them than with none; everything has the rows of the list only
  // (9), as the best connections alone.
  expect([new Set(rides).size, rides]).toEqual([settings.length, rides.toSorted((a, b) => a - b)]);
  const upToFallbacks = rowsAt.slice(0, -1);
  expect(upToFallbacks).toEqual(upToFallbacks.toSorted((a, b) => a - b));
  expect(item(rowsAt, 4)).toBeGreaterThan(item(rowsAt, 0));
  expect(at["all"]?.[1]).toBe(at["best"]?.[1]);
  await fireEvent.change(showSelect(), { target: { value: "fallbacks-1" } });
  expect([location.search, drawn()]).toEqual(["", at["fallbacks-1"]]);
  // Everything: as the page drew it before the setting, the whole network.
  history.replaceState(null, "", "/search?show=all");
  await reopen();
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
  });
  expect(drawn()).toEqual(at["all"]);
});

// Origin: recorded — the Worms Hbf → Heidelberg Hbf plot (testdata/web/plot-worms-heidelberg.json), as above;
// feature — how much the plot draws, this commit. Point: drawing only the best connections asks for no fallbacks,
// draws the selection's once it is selected and not after, and the hover highlight keeps to what is drawn.
test("drawing the best connections only, the selection's fallbacks are drawn too, and the highlight keeps to what is drawn", async () => {
  history.replaceState(null, "", "/search?show=best");
  room = { width: 800, height: 500 };
  await load();
  await waitFor(() => {
    expect([title(), busy()]).toEqual(["64 best connections", "false"]);
  });
  expect(asked("fallbacks")).toBe(0);
  const best = drawn();
  const highlighted = async (): Promise<number> => {
    await fireEvent.pointerMove(item(stationNamed("Worms Hbf"), 0));
    const n = document.querySelectorAll("#plot > svg .overlay polyline").length;
    await fireEvent.pointerLeave(item(stationNamed("Worms Hbf"), 0));
    return n;
  };
  const reached = await highlighted();
  const [first] = rows();
  if (!first) throw new Error("nothing listed");
  await fireEvent.click(first);
  await waitFor(async () => {
    expect(await fallbacks()).not.toEqual(["Finding the fallbacks…"]);
  });
  expect(drawn()[0]).toBeGreaterThan(best[0]);
  await fireEvent.click(screen.getByRole("button", { name: "← all 64 connections" }));
  expect(drawn()).toEqual(best);
  await fireEvent.change(showSelect(), { target: { value: "all" } });
  expect(await highlighted()).toBeGreaterThan(reached);
});

// Origin: recorded — the Worms Hbf → Heidelberg Hbf plot (testdata/web/plot-worms-heidelberg.json), as above;
// feature — how much the plot draws, this commit. The failure is made up (the worker throws), as no recorded search
// fails. Point: the panel says the fallbacks drawn are left out and why, only at settings drawing fallbacks of the
// connections drawn (review of PR #173: the message stayed at "best" and "everything"); the next fallbacks found (the
// selection's) ask for the rest again.
test("the drawn fallbacks' search failing says so in the panel, and they are asked for again once others are found", async () => {
  history.replaceState(null, "", "/search");
  worker.failing.add("fallbacks");
  await load();
  const failed = (): string | null => document.querySelector(".panel > .status.failed")?.textContent ?? null;
  const message = "The plot's fallbacks are left out, their search failed: out of memory";
  await waitFor(() => {
    expect(failed()).toBe(message);
  });
  expect(busy()).toBe("false");
  const said: (string | null)[] = [];
  for (const id of ["best", "all", "fallbacks-1"]) {
    await fireEvent.change(showSelect(), { target: { value: id } });
    said.push(failed());
  }
  expect(said).toEqual([null, null, message]);
  const [first] = rows();
  if (!first) throw new Error("nothing listed");
  await fireEvent.click(first);
  // The selection's own, then the other drawn ones' again.
  await waitFor(() => {
    expect([asked("fallbacks"), busy(), document.querySelector(".panel > .status.failed")]).toEqual([3, "false", null]);
  });
});

// Origin: recorded — the Worms Hbf → Heidelberg Hbf plot (testdata/web/plot-worms-heidelberg.json), as above, and its
// walk from Heidelberg, Stadtwerke to Heidelberg Hbf at 12:21 (none of the 58 best connections walks: the picks' do);
// review of PR #173 (hunter): below "everything" a walk's pick was named by the drawn connection's own piece, so a
// walk picked with everything drawn wasn't the walk drawn after switching, and clicking it picked it twice. Point: a
// walk is the same pick whichever piece draws it.
test("a walk picked with everything drawn is unpicked by clicking it once less is drawn", async () => {
  room = { width: 800, height: 500 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
  });
  await clickLine(516);
  await waitFor(() => {
    expect([title().endsWith("pass it"), busy()]).toEqual([true, "false"]);
  });
  await fireEvent.change(showSelect(), { target: { value: "fallbacks-1" } });
  await waitFor(() => {
    expect(busy()).toBe("false");
  });
  const picked = document.querySelector("#plot > svg .picked-piece")?.getAttribute("points");
  const hit = [...document.querySelectorAll<SVGElement>("#plot > svg .hit[data-t]")].find(
    (h) => h.getAttribute("points") === picked,
  );
  await clickLine(Number(hit?.dataset["t"] ?? fail("the walk picked is not drawn")));
  expect(picksShown()).toEqual([]);
});

// Origin: recorded — the Worms Hbf → Heidelberg Hbf plot (testdata/web/plot-worms-heidelberg.json), as above; review
// of PR #173 (hunter, second round): the fallbacks' search failing for the picks' connections, its message stayed once
// the picks went, although every connection drawn then had its fallbacks. The failure is made up (the worker throws).
// Point: the message goes once nothing drawn lacks fallbacks.
test("the drawn fallbacks' failure goes once every connection drawn has its fallbacks", async () => {
  history.replaceState(null, "", "/search");
  room = { width: 800, height: 500 };
  await load();
  await waitFor(() => {
    expect([title(), busy()]).toEqual(["64 best connections", "false"]);
  });
  const failed = (): string | null => document.querySelector(".panel > .status.failed")?.textContent ?? null;
  worker.failing.add("fallbacks");
  await fireEvent.click(item(stationNamed("Weinheim, Hauptbahnhof"), 0));
  await waitFor(() => {
    expect([busy(), failed()]).toEqual([
      "false",
      "The plot's fallbacks are left out, their search failed: out of memory",
    ]);
  });
  await fireEvent.keyDown(document, { key: "Escape" });
  expect(failed()).toBeNull();
});

// Origin: recorded — the Worms Hbf → Heidelberg Hbf plot (testdata/web/plot-worms-heidelberg.json), as above, where
// the best connections alone wait at Frankenthal, Hauptbahnhof in several runs (from 08:27, 08:50, …) that the whole
// network merges into one; review of PR #173 (hunter, second and fourth rounds): a stay's pick was named by the start
// of its run, so a stay picked with less drawn wasn't the stay drawn with everything, and clicking it picked it twice;
// and a run starting with the merged one picked, but not holding its moment, took its name, so clicking it unpicked
// it; and (fifth round) a run holding two picked moments took the first pick's name wherever clicked. Point: a run
// holding a picked moment is that pick, the nearest of several, another run is another pick.
test("a stay picked at one setting is the run holding its moment at another, and no other run", async () => {
  history.replaceState(null, "", "/search?show=best");
  room = { width: 800, height: 500 };
  await load();
  await waitFor(() => {
    expect([title(), busy()]).toEqual(["64 best connections", "false"]);
  });
  /** The stays' hit lines at Frankenthal, left to right: their target indices and x ranges. */
  const runs = async (): Promise<{ t: number; x0: number; x1: number }[]> => {
    const found: { t: number; x0: number; x1: number }[] = [];
    for (const h of document.querySelectorAll<SVGElement>("#plot > svg .hit[data-t]")) {
      const pts = (h.getAttribute("points") ?? "").split(" ").map((p) => p.split(",").map(Number));
      const [a, b] = [pts[0], pts[pts.length - 1]];
      if (!a || !b || a[1] !== b[1] || a[0] === b[0]) continue;
      const t = Number(h.dataset["t"]);
      const { hit, at } = atLine(t);
      await fireEvent.pointerMove(hit, { pointerType: "mouse", ...at });
      if (tipped()?.includes("at Frankenthal, Hauptbahnhof")) found.push({ t, x0: a[0] ?? 0, x1: b[0] ?? 0 });
    }
    return found.sort((p, q) => p.x0 - q.x0);
  };
  const [, second] = await runs();
  if (!second) throw new Error("Frankenthal waits in one run only");
  await clickLine(second.t);
  expect(picksShown()).toHaveLength(1);
  await fireEvent.change(showSelect(), { target: { value: "all" } });
  const xs = (document.querySelector("#plot > svg .picked-piece")?.getAttribute("points") ?? "")
    .split(" ")
    .map((p) => Number(p.split(",")[0]));
  const x = ((xs[0] ?? 0) + (xs[xs.length - 1] ?? 0)) / 2;
  const run = (await runs()).find((r) => r.x0 <= x && x <= r.x1);
  if (!run) throw new Error("the stay picked is not drawn");
  expect(run.x0).toBeLessThan(second.x0);
  await clickLine(run.t);
  expect(picksShown()).toEqual([]);
  // Picked on the merged run, at its middle: the first of the best connections' runs starts with it, but ends before.
  await clickLine(run.t);
  await fireEvent.change(showSelect(), { target: { value: "best" } });
  const [first] = await runs();
  if (!first) throw new Error("Frankenthal not drawn");
  await clickLine(first.t);
  expect(picksShown()).toHaveLength(2);
  // Everything drawn again, both in one run: clicked at the second, the second goes.
  const kept = picksShown();
  await fireEvent.change(showSelect(), { target: { value: "all" } });
  const second2 = [...document.querySelectorAll("#plot > svg .picked-piece")][1]?.getAttribute("points") ?? "";
  const sx = second2.split(" ").map((p) => Number(p.split(",")[0]));
  const x2 = ((sx[0] ?? 0) + (sx[sx.length - 1] ?? 0)) / 2;
  const both = (await runs()).find((r) => r.x0 <= x2 && x2 <= r.x1);
  if (!both) throw new Error("the second stay picked is not drawn");
  const { hit, at } = atLine(both.t);
  await fireEvent.click(hit, { ...at, clientX: x2 });
  expect(picksShown()).toEqual([kept[0]]);
});

// Origin: recorded — the Worms Hbf → Heidelberg Hbf plot (testdata/web/plot-worms-heidelberg.json), as above; review
// of PR #173 (hunter, third and fourth rounds): below "everything" the plot drew nothing while there was no list, so
// there was nothing to hover or pick. The failures and the empty list are made up (the worker throws, doesn't start,
// or finds nothing; with the restrictions on, a network the server built without them may hold no connection the
// list keeps). Point: without a list the whole network is drawn, as everything is. Moved onto the rows of the shown
// connections (the user's request of 15 Dec 2026): everything drawn with the list has the list's rows only (9), so
// the stretches are compared, and without a list every station with a height has a row (51).
test("with the list's search failed, the worker not started, or no connection found, the whole network is drawn", async () => {
  room = { width: 800, height: 500 };
  await load();
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
  });
  const [everything] = drawn();
  // The plot's stations with a height in its own metric.
  const plot = object(parseJson(data), "plot");
  const [own] = field(plot, "metrics", array(object), "plot");
  if (!own) throw new Error("no metrics");
  const heights = field(own, "heights", array(nullable(number)), "metric");
  const stations = field(plot, "stations", array(number), "plot").filter((s) => (heights[s] ?? null) !== null).length;
  const cases: [() => void, RegExp][] = [
    [() => worker.failing.add("best"), /^The search failed/],
    [() => (worker.dead = true), /^The search failed/],
    [() => worker.nothing.add("best"), /^0 best connections$/],
  ];
  for (const [fails, said] of cases) {
    history.replaceState(null, "", "/search");
    worker.dead = false;
    fails();
    await reopen();
    await waitFor(() => {
      expect(title()).toMatch(said);
    });
    expect(drawn()).toEqual([everything, stations]);
  }
  // Review of PR #175 (hunter round 1068): at "everything", no connection found left only origin and destination a
  // row, and switching Show kept that. Every station has its row at either setting.
  history.replaceState(null, "", "/search?show=all");
  worker.nothing.add("best");
  await reopen();
  await waitFor(() => {
    expect(title()).toBe("0 best connections");
  });
  expect(drawn()).toEqual([everything, stations]);
  await fireEvent.change(showSelect(), { target: { value: "fallbacks-1" } });
  expect(drawn()).toEqual([everything, stations]);
});

// Origin: review of PR #175 (hunter round 1068) on the recorded Worms Hbf → Heidelberg Hbf plot
// (testdata/web/plot-worms-heidelberg.json): a hovered line's reach drew the stays at stations without a row (30 at
// show=all), as bars where no row is. Point: the highlight draws stays only where the drawing under it does.
test("a hovered line's reach draws stays only at stations with a row", async () => {
  room = { width: 800, height: 500 };
  history.replaceState(null, "", "/search?show=all");
  await load();
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
  });
  const { hit, at } = atLine(258);
  await fireEvent.pointerMove(hit, { pointerType: "mouse", ...at });
  const rowsAt = new Set(rowHeights().map((y) => y.toFixed(1)));
  const stays = [...document.querySelectorAll("#plot > svg .overlay polyline.wait")].map(
    (e) => (e.getAttribute("points") ?? "").split(" ")[0]?.split(",")[1] ?? "",
  );
  expect(stays.length).toBeGreaterThan(0);
  expect(stays.filter((y) => !rowsAt.has(Number(y).toFixed(1)))).toEqual([]);
});

// Origin: recorded — Hamburg-Altona → Hamburg Bf. Harburg (testdata/web/plot-altona-harburg.json, as the switch's
// tests above: 28 connections with the restrictions, 49 without); review of PR #173 (hunter, sixth round): flipping
// the switch to a setting whose list wasn't found yet blanked the plot until it was. Point: meanwhile the other
// setting's list stays drawn, and the new one is drawn once found.
test("flipping the switch, the plot keeps the list drawn until the new one is found", async () => {
  room = { width: 800, height: 500 };
  await loadAltona(searchLink);
  await waitFor(() => {
    expect([title(), busy()]).toEqual(["30 best connections", "false"]);
  });
  const before = drawn();
  worker.holding.add("list");
  await fireEvent.click(restrictions());
  expect(drawn()).toEqual(before);
  release("list");
  await waitFor(() => {
    expect([title(), busy()]).toEqual(["49 best connections", "false"]);
  });
  expect(drawn()[0]).toBeGreaterThan(before[0]);
});

// Origin: recorded — Worms Hbf → Heidelberg Hbf, Sat 5 Dec 2026 09:00, Transitous + EFA + DB, searched 5 Dec 2026
// (testdata/web/plot-worms-heidelberg.json); feature — the list's order chosen, in the link (the user's request of
// 15 Dec 2026). By arrival the 09:20 → 10:32 comes first; by most buffer the 09:44 → 11:56 (1h34: 1h30 or more
// is enough, and of those it leaves first).
test("the list's order follows the link, and choosing another reorders the list and rewrites the link without a new search", async () => {
  history.replaceState(null, "", "/search?order=arrival");
  await load();
  await waitFor(() => {
    expect(title()).toBe("64 best connections");
  });
  const top = (): string => rows()[0]?.querySelector(".top")?.textContent.replace(/\s+/g, " ").trim() ?? "";
  const menu = screen.getByRole<HTMLSelectElement>("combobox", { name: "Order by" });
  expect(menu.value).toBe("arrival");
  expect(top()).toBe("09:20 → 10:32 CET 1h12 1 change min 5m ≈ 55 %");
  await fireEvent.change(menu, { target: { value: "buffer" } });
  expect(location.search).toBe("?order=buffer");
  await waitFor(() => {
    expect(top()).toBe("09:18 → 11:56 CET 2h38 1 change min 1h53 ≈ 97 %");
  });
  await fireEvent.change(menu, { target: { value: "departure" } });
  expect(location.search).toBe("");
  await waitFor(() => {
    expect(top()).toBe("09:18 → 10:37 CET 1h19 1 change min 33m ≈ 86 %");
  });
  // The missed ones stay last, after their divider.
  expect(rows().at(-1)?.querySelector(".top")?.textContent).toMatch(/missed/);
  expect(asked("best")).toBe(1);
});

// Origin: review of PR #175 (hunter round 1070) on the recorded Worms Hbf → Heidelberg Hbf plot
// (testdata/web/plot-worms-heidelberg.json): when the picks' search failed or found nothing (both made up: the worker
// throws, or finds none), the rows collapsed to origin, destination and the pick while the best connections stayed
// drawn. Point: the rows then follow the best list, which is drawn.
test("the picks' search failing or finding nothing leaves the rows of the best list drawn", async () => {
  room = { width: 800, height: 500 };
  for (const [fails, said] of [
    [() => worker.failing.add("best"), /^The search failed/],
    [() => worker.nothing.add("best"), /^0 best connections pass it$/],
  ] as const) {
    history.replaceState(null, "", "/search");
    await reopen();
    await waitFor(() => {
      expect([title(), busy()]).toEqual(["64 best connections", "false"]);
    });
    const before = drawn();
    const mannheim = [...document.querySelectorAll("#plot > svg .station-name")].find(
      (t) => t.textContent === "Mannheim, Hauptbahnhof",
    );
    if (!mannheim) throw new Error("Mannheim, Hauptbahnhof not named");
    fails();
    await fireEvent.click(mannheim);
    await waitFor(() => {
      expect([title(), busy()]).toEqual([expect.stringMatching(said), "false"]);
    });
    expect(drawn()).toEqual(before);
  }
});

// Origin: review of PR #175 (hunter round 1073) on the recorded Worms Hbf → Heidelberg Hbf plot
// (testdata/web/plot-worms-heidelberg.json): zoomed in, the stays at the shown connections' stations outside the
// view weren't drawn, so a pan (which moves the drawing before drawing it anew) showed their connections without
// them. Point: those stays are drawn, in view or not.
test("zoomed in, the stays at the shown connections' stations out of view are drawn, for a pan to bring in", async () => {
  room = { width: 800, height: 500 };
  await load();
  await waitFor(() => {
    expect([title(), busy()]).toEqual(["64 best connections", "false"]);
  });
  const before = rowHeights();
  await fireEvent.wheel(plot(), { deltaY: -800, altKey: true, clientX: 400, clientY: 20 });
  await waitFor(() => {
    expect(rowHeights()).not.toEqual(before);
  });
  // Below the plot area (500 px less the bottom margin, 28 px).
  const below = [...document.querySelectorAll("#plot > svg .base polyline.wait")].filter(
    (e) => Number((e.getAttribute("points") ?? "").split(" ")[0]?.split(",")[1]) > 472,
  );
  expect(below.length).toBeGreaterThan(0);
});
