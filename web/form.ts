// Search form of `umstieg serve`, built from the field descriptions the server
// derives from the command-line options: the trip up front, the rest folded.

import { parseJson } from "./decode";
import { byId } from "./dom";
import {
  type Field,
  type Stop,
  type Suggestion,
  changed,
  decodeSpec,
  decodeSuggestions,
  given,
  initial,
  label,
  nextIndex,
  offered,
  omitted,
  picked,
  recalled,
  remembered,
  sections,
  sentTime,
  stationSearch,
  zoneOf,
} from "./fields";

const SPEC = decodeSpec(parseJson(byId("spec", HTMLScriptElement).text), "spec");
const form = byId("form", HTMLFormElement);
if (SPEC.error !== null) Object.assign(byId("error", HTMLDivElement), { textContent: SPEC.error, hidden: false });

const NOT_PICKED = "Choose a station from the suggestions";

const element = <K extends keyof HTMLElementTagNameMap>(
  tag: K,
  props: Partial<HTMLElementTagNameMap[K]> = {},
): HTMLElementTagNameMap[K] => Object.assign(document.createElement(tag), props);

/** Every station suggested so far, by name: typing or choosing a name exactly picks it. */
const known = new Map<string, Suggestion>();

/** The stations of the last searches, kept in this browser. */
const RECENT = "umstieg.stations";
function recent(): Suggestion[] {
  try {
    return decodeSuggestions(parseJson(localStorage.getItem(RECENT) ?? "[]"), RECENT);
  } catch {
    // Storage refused (private windows, policies) or written by another version: none.
    return [];
  }
}
function remember(used: readonly Suggestion[]): void {
  try {
    localStorage.setItem(RECENT, JSON.stringify(remembered(recent(), used)));
  } catch {
    // Not remembered.
  }
}

async function lookup(q: string): Promise<Suggestion[]> {
  const response = await fetch(`/stops?q=${encodeURIComponent(q)}`);
  if (!response.ok) return [];
  const stops = decodeSuggestions(parseJson(await response.text()), "stops");
  // One from a link is known without its area.
  for (const s of stops) if ((known.get(s.name)?.id ?? s.id) === s.id) known.set(s.name, s);
  return stops;
}

const pickedNow = (text: string): Suggestion | null => known.get(text) ?? null;

/** The ids of the stations picked in the form, empty where none is. */
const picks: HTMLInputElement[] = [];

/**
 * A text input offering the stations of the last searches when entered, and
 * as one types those matching, then Transitous's suggestions, each with
 * where it lies; `typed` runs on every change with the station the text
 * names exactly, if any, `chosen` with one chosen from the list. The list
 * stays while the text names one exactly: "Markaryd" is a bus stop in
 * Ödeshög, the town's is "Markaryd station". The list is our own, not a datalist: browsers match
 * the typed text against an option's label too, and Firefox shows only the
 * label, so "Markaryd st" found nothing and "Markaryd" three municipalities.
 */
let lists = 0;
function stationText(
  id: string,
  typed: (stop: Stop | null) => void,
  chosen: (stop: Stop) => void,
): { input: HTMLInputElement; list: HTMLUListElement } {
  const list = element("ul", { className: "suggestions", id: `stops-${String(lists++)}`, hidden: true });
  list.setAttribute("role", "listbox");
  const input = element("input", { type: "text", id, autocomplete: "off" });
  input.setAttribute("role", "combobox");
  input.setAttribute("aria-autocomplete", "list");
  input.setAttribute("aria-controls", list.id);
  input.setAttribute("aria-expanded", "false");
  let shown: Suggestion[] = [];
  /** Transitous's last answer, shown until the next while typing on. */
  let answered: Suggestion[] = [];
  let active = -1;
  const highlight = (i: number): void => {
    active = i;
    list.children[i]?.scrollIntoView({ block: "nearest" });
    [...list.children].forEach((li, k) => li.classList.toggle("active", k === i));
    if (i < 0) input.removeAttribute("aria-activedescendant");
    else input.setAttribute("aria-activedescendant", `${list.id}-${String(i)}`);
  };
  const open = (yes: boolean): void => {
    list.hidden = !yes;
    if (!yes) answered = [];
    input.setAttribute("aria-expanded", String(yes));
    highlight(-1);
  };
  const choose = (s: Suggestion): void => {
    // The one chosen, also where another stop has the same name.
    known.set(s.name, s);
    input.value = s.name;
    open(false);
    chosen(s);
  };
  const show = (stops: Suggestion[]): void => {
    const highlighted = shown[active]?.id;
    shown = stops;
    list.replaceChildren(
      ...stops.map((s, i) => {
        const li = element("li", { id: `${list.id}-${String(i)}` });
        li.setAttribute("role", "option");
        li.append(element("span", { className: "name", textContent: s.name }));
        if (s.area !== null) li.append(element("span", { className: "area", textContent: s.area }));
        // Not on click: an answer coming in meanwhile replaces the row pressed.
        // A touch scrolling the list presses no mouse button, a tap does.
        li.addEventListener("mousedown", (e) => {
          if (e.button === 0) choose(s);
        });
        return li;
      }),
    );
    open(stops.length > 0 && document.activeElement === input);
    // An answer coming in keeps the one highlighted.
    highlight(stops.findIndex((s) => s.id === highlighted));
  };
  // The input keeps the focus, whose loss closes the list, also while scrolling the list.
  list.addEventListener("mousedown", (e) => {
    e.preventDefault();
  });
  const offer = (text: string): void => {
    const taken = picks.map((p) => p.value);
    show(offered(recalled(recent(), text, taken), answered));
  };
  /** The remembered stations, if nothing is listed: over a picked one all others, to change it. */
  const recall = (): void => {
    if (list.hidden) offer(pickedNow(input.value) === null ? input.value : "");
  };
  input.addEventListener("focus", recall);
  input.addEventListener("click", recall);
  input.addEventListener("keydown", (e) => {
    if (list.hidden) {
      if (e.key === "ArrowDown") {
        e.preventDefault();
        recall();
      }
      return;
    }
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      highlight(nextIndex(active, shown.length, e.key === "ArrowDown" ? 1 : -1));
    } else if (e.key === "Enter") {
      const s = shown[active];
      if (s !== undefined) {
        e.preventDefault();
        choose(s);
      }
    } else if (e.key === "Escape") open(false);
  });
  input.addEventListener("blur", () => {
    open(false);
  });
  let timer: number | undefined;
  input.addEventListener("input", () => {
    typed(pickedNow(input.value));
    clearTimeout(timer);
    const q = stationSearch(input.value);
    if (q === null) answered = [];
    offer(input.value);
    if (q === null) return;
    timer = setTimeout(() => {
      void lookup(q).then((stops) => {
        // Only if the text is still what was asked about.
        if (stationSearch(input.value) !== q) return;
        // The text may name a suggestion exactly by now.
        typed(pickedNow(input.value));
        answered = stops;
        offer(input.value);
      });
    }, 250);
  });
  return { input, list };
}

const hidden = (name: string): HTMLInputElement => element("input", { type: "hidden", name });

interface StationField {
  box: HTMLElement;
  input: HTMLInputElement;
  /** Shows whether the text names a picked station, after it was set from outside. */
  refresh: () => void;
}

/** Origin or destination: required, and only a picked station counts. */
function stationField(f: Field, id: string): StationField {
  const box = element("div", { className: "station" });
  const stationId = hidden(`${f.name}_id`);
  picks.push(stationId);
  const status = element("div", { className: "status" });
  const show = (stop: Stop | null): void => {
    stationId.value = stop?.id ?? "";
    input.classList.toggle("picked", stop !== null);
    const blank = input.value.trim() === "";
    input.setCustomValidity(stop !== null || blank ? "" : NOT_PICKED);
    status.textContent = stop !== null || blank ? "" : NOT_PICKED;
  };
  const { input, list } = stationText(id, show, show);
  Object.assign(input, { name: f.name, required: true, placeholder: "Station" });
  box.append(input, list, stationId, status);
  const stop = picked(SPEC.values, f.name);
  if (stop !== null) known.set(stop.name, { ...stop, area: null });
  input.value = stop?.name ?? given(SPEC.values, f.name)?.trim() ?? "";
  show(stop);
  // A name without its id (an older link): picked if Transitous suggests exactly it.
  const q = stop === null ? stationSearch(input.value) : null;
  if (q !== null)
    void lookup(q).then(() => {
      show(pickedNow(input.value));
    });
  return {
    box,
    input,
    refresh: () => {
      show(pickedNow(input.value));
    },
  };
}

/** The user's time zone, as the browser knows it: "Europe/Berlin". */
const USER_ZONE = Intl.DateTimeFormat().resolvedOptions().timeZone;

/** "Now" for a time not given: when the form was loaded. */
const LOADED = new Date();

/** A row: the label (unless the fold says it), the control, and the option's help below if `help`. */
function row(f: Field, control: HTMLElement, id: string, help = true): HTMLDivElement {
  const box = element("div", { className: `field ${f.kind}` });
  const l = element("label", { htmlFor: id, textContent: label(f.name) });
  if (f.kind === "flag") box.append(control, l);
  else box.append(l, control);
  if (help && f.help !== "") box.append(element("div", { className: "help", textContent: f.help }));
  return box;
}

/** An option's input, filled with its initial value. */
function control(f: Field, id: string): HTMLElement {
  const value = initial(f, SPEC.values, LOADED, USER_ZONE);
  if (typeof value === "boolean") return element("input", { type: "checkbox", checked: value, id, name: f.name });
  if (f.kind === "choice") {
    const select = element("select", { id, name: f.name });
    for (const c of f.choices) select.append(new Option(c, c, false, c === value));
    return select;
  }
  const text = element("input", { id, name: f.name, value });
  text.type = f.kind === "number" ? "number" : f.kind === "time" ? "datetime-local" : "text";
  if (f.kind === "number") text.step = "any";
  return text;
}

const optionRow = (f: Field): HTMLDivElement => row(f, control(f, `f-${f.name}`), `f-${f.name}`);

/** A fold; `count` values changed inside open it and show in its title. */
function fold(title: string, count: number, className: string): HTMLDetailsElement {
  const details = element("details", { className: `fold ${className}`, open: count > 0 });
  const summary = element("summary", { textContent: title });
  if (count > 0) summary.append(element("span", { className: "badge", textContent: String(count) }));
  details.append(summary);
  return details;
}

/**
 * The time, its zone below it: a fold to change it, open if not the user's
 * own. The label says what the time means, which depends on where it stands.
 */
function timeRow(f: Field, zoneField: Field | undefined): { box: HTMLDivElement; label: HTMLLabelElement } {
  const box = element("div", { className: `field ${f.kind}` });
  const l = element("label", { htmlFor: "f-at" });
  box.append(l, control(f, "f-at"));
  if (zoneField === undefined) return { box, label: l };
  const zone = element("input", {
    id: "f-time_zone",
    name: zoneField.name,
    value: zoneOf(SPEC.values, USER_ZONE),
    required: true,
  });
  const list = element("datalist", { id: "zones" });
  list.append(...Intl.supportedValuesOf("timeZone").map((z) => new Option(z)));
  document.body.append(list);
  zone.setAttribute("list", list.id);
  const shown = element("span", { className: "zone-name", textContent: zone.value });
  zone.addEventListener("input", () => {
    shown.textContent = zone.value.trim();
  });
  const summary = element("summary");
  summary.append("Times in ", shown);
  const details = element("details", { className: "zone", open: zone.value !== USER_ZONE });
  details.append(summary, zone, element("div", { className: "help", textContent: zoneField.help }));
  box.append(details);
  return { box, label: l };
}

const placed = sections(SPEC.fields);
const [fromField, toField, atField] = placed.trip;
const trip = element("div", { className: "trip" });
if (fromField !== undefined && toField !== undefined) {
  const from = stationField(fromField, "f-from");
  const to = stationField(toField, "f-to");
  const swap = element("button", { type: "button", className: "swap", textContent: "⇅", title: "Swap" });
  swap.addEventListener("click", () => {
    [from.input.value, to.input.value] = [to.input.value, from.input.value];
    from.refresh();
    to.refresh();
  });
  trip.append(row(fromField, from.box, "f-from", false), swap, row(toField, to.box, "f-to", false));
  form.addEventListener("submit", () => {
    remember([from, to].flatMap(({ input }) => pickedNow(input.value) ?? []));
  });
}
// A departure time stands above the origin, an arrival time below the
// destination; the other end offers to move it there.
if (atField !== undefined) {
  const time = timeRow(atField, placed.zone);
  const leaving = (): void => {
    time.label.textContent = "Leave at or after";
    trip.prepend(time.box);
  };
  const arriveBy = placed.arriveBy;
  if (arriveBy === undefined) leaving();
  else {
    // In the form only while arriving: a flag is on whenever it is sent.
    const flag = hidden(arriveBy.name);
    flag.value = "on";
    const other = element("button", { type: "button", className: "other-end" });
    const show = (arriving: boolean): void => {
      if (arriving) {
        time.label.textContent = "Arrive at or before";
        other.textContent = "Leave after a time instead";
        time.box.append(flag);
        trip.prepend(other);
        trip.append(time.box);
      } else {
        leaving();
        other.textContent = "Arrive by a time instead";
        flag.remove();
        trip.append(other);
      }
    };
    let arriving = initial(arriveBy, SPEC.values, LOADED, USER_ZONE) === true;
    show(arriving);
    other.addEventListener("click", () => {
      arriving = !arriving;
      show(arriving);
      byId("f-at", HTMLInputElement).focus();
    });
  }
}

const more = element("div", { className: "more" });
const advanced = fold("Advanced", changed(placed.advanced, SPEC.values), "advanced");
advanced.append(...placed.advanced.map(optionRow));
// The search's second mode: run it again although a recent result is kept,
// asking every planner anew (`fresh=1`, sent only by this button).
const fresh = element("button", {
  type: "submit",
  name: "fresh",
  value: "1",
  className: "fresh",
  textContent: "Search again without cached answers",
});
const freshHelp = element("div", {
  className: "help",
  textContent:
    "Ignores a kept result of the same search and the planners' answers from the last 10 minutes. Slower, and more requests to the services.",
});
const freshRow = element("div", { className: "field fresh-row" });
freshRow.append(fresh, freshHelp);
advanced.append(freshRow);
const options = fold("Options", changed([...placed.options, ...placed.advanced], SPEC.values), "options");
options.append(...placed.options.map(optionRow), advanced);
more.append(options);
form.append(trip, element("button", { type: "submit", className: "go", textContent: "Search" }), more);

// Only send what differs from the defaults: shorter links, same search.
form.addEventListener("submit", () => {
  for (const f of SPEC.fields) {
    const input = form.elements.namedItem(f.name);
    if ((input instanceof HTMLInputElement || input instanceof HTMLSelectElement) && omitted(f, input.value)) {
      input.disabled = true;
    }
  }
  for (const input of form.elements) {
    if (input instanceof HTMLInputElement && input.name.endsWith("_id") && input.value === "") {
      input.disabled = true;
    }
  }
  // A datetime-local input holds no offset: while it still shows the moment a
  // link was dated with, or the form's "now", that moment is sent in its place.
  const sent: HTMLInputElement[] = [];
  const zone = form.elements.namedItem("time_zone");
  for (const f of SPEC.fields.filter((f) => f.kind === "time")) {
    const input = form.elements.namedItem(f.name);
    if (!(input instanceof HTMLInputElement) || input.disabled) continue;
    const shownZone = zone instanceof HTMLInputElement ? zone.value.trim() : zoneOf(SPEC.values, USER_ZONE);
    const value = sentTime(input.value, given(SPEC.values, f.name), LOADED, shownZone);
    if (value === input.value) continue;
    input.disabled = true;
    const moment = hidden(f.name);
    moment.value = value;
    sent.push(moment);
  }
  form.append(...sent);
  setTimeout(() => {
    for (const input of form.elements) {
      if (input instanceof HTMLInputElement || input instanceof HTMLSelectElement) input.disabled = false;
    }
    for (const moment of sent) moment.remove();
  });
});
