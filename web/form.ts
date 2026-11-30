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
  omitted,
  picked,
  sections,
  sentTime,
  stationSearch,
  unpicked,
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
const known = new Map<string, string>();

async function lookup(q: string): Promise<Suggestion[]> {
  const response = await fetch(`/stops?q=${encodeURIComponent(q)}`);
  if (!response.ok) return [];
  const stops = decodeSuggestions(parseJson(await response.text()), "stops");
  for (const s of stops) if (!known.has(s.name)) known.set(s.name, s.id);
  return stops;
}

const pickedNow = (text: string): Stop | null => {
  const id = known.get(text);
  return id === undefined ? null : { name: text, id };
};

/**
 * A text input suggesting stations from Transitous as one types, each with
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
  let active = -1;
  const highlight = (i: number): void => {
    active = i;
    [...list.children].forEach((li, k) => li.classList.toggle("active", k === i));
    if (i < 0) input.removeAttribute("aria-activedescendant");
    else input.setAttribute("aria-activedescendant", `${list.id}-${String(i)}`);
  };
  const open = (yes: boolean): void => {
    list.hidden = !yes;
    input.setAttribute("aria-expanded", String(yes));
    highlight(-1);
  };
  const choose = (s: Suggestion): void => {
    // The one chosen, also where another stop has the same name.
    known.set(s.name, s.id);
    input.value = s.name;
    open(false);
    chosen({ name: s.name, id: s.id });
  };
  const show = (stops: Suggestion[]): void => {
    shown = stops;
    list.replaceChildren(
      ...stops.map((s, i) => {
        const li = element("li", { id: `${list.id}-${String(i)}` });
        li.setAttribute("role", "option");
        li.append(element("span", { className: "name", textContent: s.name }));
        if (s.area !== null) li.append(element("span", { className: "area", textContent: s.area }));
        // Before the input loses focus, which closes the list.
        li.addEventListener("pointerdown", (e) => {
          e.preventDefault();
          choose(s);
        });
        return li;
      }),
    );
    open(stops.length > 0 && document.activeElement === input);
  };
  input.addEventListener("keydown", (e) => {
    if (list.hidden) return;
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
    if (q === null) {
      open(false);
      return;
    }
    timer = setTimeout(() => {
      void lookup(q).then((stops) => {
        // Only if the text is still what was asked about.
        if (stationSearch(input.value) !== q) return;
        // The text may name a suggestion exactly by now.
        typed(pickedNow(input.value));
        show(stops);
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
  const [given] = picked(SPEC.values, f.name);
  if (given !== undefined) known.set(given.name, given.id);
  input.value = given?.name ?? unpicked(SPEC.values, f.name).join("; ");
  show(given ?? null);
  // A name without its id (an older link): picked if Transitous suggests exactly it.
  const q = given === undefined ? stationSearch(input.value) : null;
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

/** Stations to route through: each picked one becomes a removable chip. */
function viaField(f: Field, id: string): HTMLElement {
  const box = element("div", { className: "station" });
  const chips = element("div", { className: "chips" });
  const names = hidden(f.name);
  const ids = hidden(`${f.name}_id`);
  const stops: Stop[] = [...picked(SPEC.values, f.name)];
  const render = (): void => {
    names.value = stops.map((s) => s.name).join(";");
    ids.value = stops.map((s) => s.id).join(";");
    chips.replaceChildren(
      ...stops.map((s, i) => {
        const chip = element("span", { className: "chip", textContent: s.name });
        const remove = element("button", { type: "button", textContent: "×", title: `Remove ${s.name}` });
        remove.addEventListener("click", () => {
          stops.splice(i, 1);
          render();
        });
        chip.append(remove);
        return chip;
      }),
    );
  };
  // Text that names no station would be lost: it must be picked or cleared.
  const check = (): void => {
    input.setCustomValidity(input.value.trim() === "" ? "" : `${NOT_PICKED}, or clear the field`);
  };
  // Only a station chosen from the list becomes a chip: typing "Lund C" on
  // the way to "Lund Centralstation" adds nothing.
  const { input, list } = stationText(id, check, (stop) => {
    stops.push(stop);
    input.value = "";
    render();
    check();
  });
  input.placeholder = "Add a station";
  box.append(chips, input, list, names, ids);
  render();
  // Names without their ids (an older link): picked, in their order, once every
  // lookup is back, if Transitous suggests exactly them; the others stay as text,
  // to pick or clear.
  const listed = unpicked(SPEC.values, f.name);
  const text = listed.join("; ");
  input.value = text;
  check();
  const lookups = listed.map((name) => {
    const q = stationSearch(name);
    return q === null ? Promise.resolve([]) : lookup(q);
  });
  if (listed.length > 0)
    void Promise.all(lookups).then(() => {
      // Before any the user added meanwhile: the link's come first.
      stops.unshift(...listed.map(pickedNow).filter((s) => s !== null));
      render();
      if (input.value === text) input.value = listed.filter((name) => pickedNow(name) === null).join("; ");
      check();
    });
  return box;
}

/** The user's time zone, as the browser knows it: "Europe/Berlin". */
const USER_ZONE = Intl.DateTimeFormat().resolvedOptions().timeZone;

/** "Now" for a time not given: when the form was loaded. */
const LOADED = new Date();

/** A row: the label (unless the fold says it), the control, and the option's help below if `help`. */
function row(f: Field, control: HTMLElement, id: string, help = true): HTMLDivElement {
  const box = element("div", { className: `field ${f.kind}` });
  const l = element("label", { htmlFor: id, textContent: f.kind === "time" ? "Departure" : label(f.name) });
  if (f.kind === "flag") box.append(control, l);
  else if (f.kind === "stations") box.append(control);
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

/** The time, its zone below it: a fold to change it, open if not the user's own. */
function timeRow(f: Field, zoneField: Field | undefined): HTMLDivElement {
  const box = row(f, control(f, "f-at"), "f-at", false);
  if (zoneField === undefined) return box;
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
  return box;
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
}
if (atField !== undefined) trip.append(timeRow(atField, placed.zone));

const more = element("div", { className: "more" });
if (placed.via !== undefined) {
  const via = fold("Via", picked(SPEC.values, "via").length + unpicked(SPEC.values, "via").length, "via");
  via.append(row(placed.via, viaField(placed.via, "f-via"), "f-via"));
  more.append(via);
}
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
