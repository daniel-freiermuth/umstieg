// decode.ts
var DecodeError = class extends Error {};
function fail(path, expected) {
	throw new DecodeError(`${path}: expected ${expected}`);
}
function toJson(value) {
	if (value === null || typeof value === "string" || typeof value === "number" || typeof value === "boolean") return value;
	if (Array.isArray(value)) return value.map((x) => toJson(x));
	if (typeof value === "object") return Object.fromEntries(Object.entries(value).map(([key, x]) => [key, toJson(x)]));
	return fail("$", "JSON");
}
function parseJson(text) {
	return toJson(JSON.parse(text));
}
var isArray = (value) => Array.isArray(value);
var isObject = (value) => typeof value === "object" && value !== null && !isArray(value);
var string = (v, path) => typeof v === "string" ? v : fail(path, "a string");
var boolean = (v, path) => typeof v === "boolean" ? v : fail(path, "a boolean");
var nullable = (decode) => (v, path) => v === null ? null : decode(v, path);
var array = (decode) => (v, path) => isArray(v) ? v.map((x, i) => decode(x, `${path}[${String(i)}]`)) : fail(path, "an array");
var oneOf = (...options) => (v, path) => options.find((o) => o === v) ?? fail(path, `one of ${options.join(", ")}`);
/** A JSON object, to read fields from with `field`. */
var object = (v, path) => isObject(v) ? v : fail(path, "an object");
/** Field `name` of an object, decoded; missing fields fail (inherited members are none). */
function field(o, name, decode, path) {
	const v = Object.hasOwn(o, name) ? o[name] : void 0;
	return v === void 0 ? fail(`${path}.${name}`, "a value") : decode(v, `${path}.${name}`);
}
/** Every value of a JSON object, decoded. */
var record = (decode) => (v, path) => {
	const o = object(v, path);
	return Object.fromEntries(Object.entries(o).map(([key, x]) => [key, decode(x, `${path}.${key}`)]));
};
// dom.ts
function byId(id, type) {
	const element = document.getElementById(id);
	if (!(element instanceof type)) throw new Error(`#${id} missing`);
	return element;
}
// util.ts
/** Element i, which the data guarantees to exist. */
function item(xs, i) {
	const x = xs[i];
	if (x === void 0) throw new Error(`index ${String(i)} out of range`);
	return x;
}
// fields.ts
var kinds = [
	"text",
	"number",
	"flag",
	"choice",
	"time",
	"zone",
	"station",
	"stations"
];
var decodeField = (v, path) => {
	const o = object(v, path);
	return {
		name: field(o, "name", string, path),
		help: field(o, "help", string, path),
		kind: field(o, "kind", oneOf(...kinds), path),
		default: field(o, "default", string, path),
		choices: field(o, "choices", array(string), path),
		advanced: field(o, "advanced", boolean, path)
	};
};
var decodeSpec = (v, path) => {
	const o = object(v, path);
	return {
		fields: field(o, "fields", array(decodeField), path),
		values: field(o, "values", record(string), path),
		error: field(o, "error", nullable(string), path)
	};
};
/** Option name as a label: "max_changes" → "Max changes". */
var label = (name) => name.replace(/_/g, " ").replace(/^./, (c) => c.toUpperCase());
/** The value given in the URL, if any (own keys only: "constructor" is no value). */
var given = (values, name) => Object.hasOwn(values, name) ? values[name] : void 0;
/** `d`'s wall time in `zone` as a datetime-local input value: "2026-10-25T08:05". */
function wallTime(d, zone) {
	return new Intl.DateTimeFormat("sv-SE", {
		timeZone: zone,
		year: "numeric",
		month: "2-digit",
		day: "2-digit",
		hour: "2-digit",
		minute: "2-digit",
		hourCycle: "h23"
	}).format(d).replace(" ", "T");
}
/** The zone the form's time is in: the one in the URL (a repeated search), else the user's. */
var zoneOf = (values, userZone) => given(values, "time_zone") ?? userZone;
/**
* What a field starts with: a flag is set only if given (its default is
* irrelevant), the zone is the given one or the user's, a time not given is
* `now` in that zone, one given with an offset (a link dated in the second of
* a repeated hour: "2026-10-25T02:30+01:00", which a datetime-local input
* would drop) is its wall time there, anything else is the given value or the
* default. In a given zone the browser doesn't know (a typo in a link, under
* the server's error) there is no wall time to show: a time not given is left
* empty, which the server reads as now, and one with an offset is its wall
* time as written (the link's zone's, if the server dated it).
*/
function initial(f, values, now, userZone) {
	const value = given(values, f.name);
	if (f.kind === "flag") return value !== void 0;
	if (f.kind === "zone") return zoneOf(values, userZone);
	if (f.kind === "time") {
		const zone = zoneOf(values, userZone);
		try {
			return value === void 0 ? wallTime(now, zone) : shown(value, zone);
		} catch {
			return value === void 0 ? "" : value.replace(/[+-]\d\d:\d\d$/, "");
		}
	}
	return value ?? f.default;
}
/** A given time as a datetime-local value: one with an offset as its wall time in `zone`. */
function shown(value, zone) {
	const moment = /[+-]\d\d:\d\d$/.test(value) ? new Date(value) : void 0;
	return moment && !Number.isNaN(moment.getTime()) ? wallTime(moment, zone) : value;
}
/** `zone`'s offset at `d` in minutes: 60 for "+01:00". */
function offsetAt(d, zone) {
	const minute = d.getTime() - d.getTime() % 6e4;
	return (Date.parse(`${wallTime(d, zone)}Z`) - minute) / 6e4;
}
/** An offset in minutes the ISO way: "+01:00", "-05:00", "+10:30". */
function offsetName(minutes) {
	const two = (n) => String(n).padStart(2, "0");
	const abs = Math.abs(minutes);
	return `${minutes < 0 ? "-" : "+"}${two(Math.floor(abs / 60))}:${two(abs % 60)}`;
}
/**
* `d` the way the server dates "now" (`dated_at`): its wall time in `zone`,
* with the offset only in the second of a repeated hour, which the wall time
* alone names the first of: "2026-10-25T02:30+01:00".
*/
function dated(d, zone) {
	const wall = wallTime(d, zone);
	const offset = offsetAt(d, zone);
	const back = offsetAt(/* @__PURE__ */ new Date(d.getTime() - 108e5), zone) - offset;
	return back > 0 && wallTime(/* @__PURE__ */ new Date(d.getTime() - back * 6e4), zone) === wall ? `${wall}${offsetName(offset)}` : wall;
}
/**
* The time a search is sent with: the given one, or else `now` (when the form
* was loaded), with its offset (the exact moment, not the first of a repeated
* hour) while the field still shows it in `zone`, else what the field shows.
*/
function sentTime(field, value, now, zone) {
	try {
		const moment = value ?? dated(now, zone);
		return shown(moment, zone) === field ? moment : field;
	} catch {
		return field;
	}
}
var TRIP = [
	"from",
	"to",
	"at"
];
var PLACED = [
	...TRIP,
	"time_zone",
	"via"
];
/** Fields by section: the trip in its fixed order, then options and advanced ones in spec order. */
function sections(fields) {
	const first = (name) => fields.find((f) => f.name === name);
	const trip = TRIP.flatMap((name) => fields.filter((f) => f.name === name).slice(0, 1));
	const rest = fields.filter((f) => !PLACED.includes(f.name));
	return {
		trip,
		zone: first("time_zone"),
		via: first("via"),
		options: rest.filter((f) => !f.advanced),
		advanced: rest.filter((f) => f.advanced)
	};
}
/** How many of `fields` the URL sets to something else than the default: their fold opens. */
var changed = (fields, values) => fields.filter((f) => {
	const value = given(values, f.name);
	return value !== void 0 && value !== "" && value !== f.default;
}).length;
/**
* Whether a field's value is left out of the submitted search: only what
* differs from the default is sent (shorter links, same search). Flags and
* required stations are always sent as they are.
*/
var omitted = (f, value) => f.kind !== "flag" && f.kind !== "station" && value === f.default;
var decodeStop = (v, path) => {
	const o = object(v, path);
	return {
		name: field(o, "name", string, path),
		id: field(o, "id", string, path)
	};
};
var decodeSuggestion = (v, path) => {
	const o = object(v, path);
	return {
		...decodeStop(v, path),
		area: field(o, "area", nullable(string), path)
	};
};
/** The server's suggestions for a station input. */
var decodeSuggestions = array(decodeSuggestion);
/**
* The suggestion highlighted after moving `by` (±1) from `current` among
* `count`, wrapping around; -1 (none) before the first move.
*/
function nextIndex(current, count, by) {
	if (count === 0) return -1;
	if (current < 0) return by === 1 ? 0 : count - 1;
	return (current + by + count) % count;
}
/** What to look up for a station input: the trimmed text, null below 3 characters. */
function stationSearch(text) {
	const q = text.trim();
	return q.length < 3 ? null : q;
}
var split = (list) => list.split(";").map((s) => s.trim()).filter(Boolean);
/**
* Stations already picked, from the URL (a repeated or changed search): the
* names of `name` with their ids from `name_id`, ";"-separated for lists.
* Names without matching ids aren't picked yet.
*/
function picked(values, name) {
	const names = split(given(values, name) ?? "");
	const ids = split(given(values, `${name}_id`) ?? "");
	if (names.length !== ids.length) return [];
	return names.map((n, i) => ({
		name: n,
		id: item(ids, i)
	}));
}
/** Names given in the URL without ids: to look up and pick if the name matches exactly. */
function unpicked(values, name) {
	return picked(values, name).length > 0 ? [] : split(given(values, name) ?? "");
}
// form.ts
var SPEC = decodeSpec(parseJson(byId("spec", HTMLScriptElement).text), "spec");
var form = byId("form", HTMLFormElement);
if (SPEC.error !== null) Object.assign(byId("error", HTMLDivElement), {
	textContent: SPEC.error,
	hidden: false
});
var NOT_PICKED = "Choose a station from the suggestions";
var element = (tag, props = {}) => Object.assign(document.createElement(tag), props);
/** Every station suggested so far, by name: typing or choosing a name exactly picks it. */
var known = /* @__PURE__ */ new Map();
async function lookup(q) {
	const response = await fetch(`/stops?q=${encodeURIComponent(q)}`);
	if (!response.ok) return [];
	const stops = decodeSuggestions(parseJson(await response.text()), "stops");
	for (const s of stops) if (!known.has(s.name)) known.set(s.name, s.id);
	return stops;
}
var pickedNow = (text) => {
	const id = known.get(text);
	return id === void 0 ? null : {
		name: text,
		id
	};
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
var lists = 0;
function stationText(id, typed, chosen) {
	const list = element("ul", {
		className: "suggestions",
		id: `stops-${String(lists++)}`,
		hidden: true
	});
	list.setAttribute("role", "listbox");
	const input = element("input", {
		type: "text",
		id,
		autocomplete: "off"
	});
	input.setAttribute("role", "combobox");
	input.setAttribute("aria-autocomplete", "list");
	input.setAttribute("aria-controls", list.id);
	input.setAttribute("aria-expanded", "false");
	let shown = [];
	let active = -1;
	const highlight = (i) => {
		active = i;
		[...list.children].forEach((li, k) => li.classList.toggle("active", k === i));
		if (i < 0) input.removeAttribute("aria-activedescendant");
		else input.setAttribute("aria-activedescendant", `${list.id}-${String(i)}`);
	};
	const open = (yes) => {
		list.hidden = !yes;
		input.setAttribute("aria-expanded", String(yes));
		highlight(-1);
	};
	const choose = (s) => {
		known.set(s.name, s.id);
		input.value = s.name;
		open(false);
		chosen({
			name: s.name,
			id: s.id
		});
	};
	const show = (stops) => {
		shown = stops;
		list.replaceChildren(...stops.map((s, i) => {
			const li = element("li", { id: `${list.id}-${String(i)}` });
			li.setAttribute("role", "option");
			li.append(element("span", {
				className: "name",
				textContent: s.name
			}));
			if (s.area !== null) li.append(element("span", {
				className: "area",
				textContent: s.area
			}));
			li.addEventListener("pointerdown", (e) => {
				e.preventDefault();
				choose(s);
			});
			return li;
		}));
		open(stops.length > 0 && document.activeElement === input);
	};
	input.addEventListener("keydown", (e) => {
		if (list.hidden) return;
		if (e.key === "ArrowDown" || e.key === "ArrowUp") {
			e.preventDefault();
			highlight(nextIndex(active, shown.length, e.key === "ArrowDown" ? 1 : -1));
		} else if (e.key === "Enter") {
			const s = shown[active];
			if (s !== void 0) {
				e.preventDefault();
				choose(s);
			}
		} else if (e.key === "Escape") open(false);
	});
	input.addEventListener("blur", () => {
		open(false);
	});
	let timer;
	input.addEventListener("input", () => {
		typed(pickedNow(input.value));
		clearTimeout(timer);
		const q = stationSearch(input.value);
		if (q === null) {
			open(false);
			return;
		}
		timer = setTimeout(() => {
			lookup(q).then((stops) => {
				if (stationSearch(input.value) !== q) return;
				typed(pickedNow(input.value));
				show(stops);
			});
		}, 250);
	});
	return {
		input,
		list
	};
}
var hidden = (name) => element("input", {
	type: "hidden",
	name
});
/** Origin or destination: required, and only a picked station counts. */
function stationField(f, id) {
	const box = element("div", { className: "station" });
	const stationId = hidden(`${f.name}_id`);
	const status = element("div", { className: "status" });
	const show = (stop) => {
		stationId.value = stop?.id ?? "";
		input.classList.toggle("picked", stop !== null);
		const blank = input.value.trim() === "";
		input.setCustomValidity(stop !== null || blank ? "" : NOT_PICKED);
		status.textContent = stop !== null || blank ? "" : NOT_PICKED;
	};
	const { input, list } = stationText(id, show, show);
	Object.assign(input, {
		name: f.name,
		required: true,
		placeholder: "Station"
	});
	box.append(input, list, stationId, status);
	const [given] = picked(SPEC.values, f.name);
	if (given !== void 0) known.set(given.name, given.id);
	input.value = given?.name ?? unpicked(SPEC.values, f.name).join("; ");
	show(given ?? null);
	const q = given === void 0 ? stationSearch(input.value) : null;
	if (q !== null) lookup(q).then(() => {
		show(pickedNow(input.value));
	});
	return {
		box,
		input,
		refresh: () => {
			show(pickedNow(input.value));
		}
	};
}
/** Stations to route through: each picked one becomes a removable chip. */
function viaField(f, id) {
	const box = element("div", { className: "station" });
	const chips = element("div", { className: "chips" });
	const names = hidden(f.name);
	const ids = hidden(`${f.name}_id`);
	const stops = [...picked(SPEC.values, f.name)];
	const render = () => {
		names.value = stops.map((s) => s.name).join(";");
		ids.value = stops.map((s) => s.id).join(";");
		chips.replaceChildren(...stops.map((s, i) => {
			const chip = element("span", {
				className: "chip",
				textContent: s.name
			});
			const remove = element("button", {
				type: "button",
				textContent: "×",
				title: `Remove ${s.name}`
			});
			remove.addEventListener("click", () => {
				stops.splice(i, 1);
				render();
			});
			chip.append(remove);
			return chip;
		}));
	};
	const check = () => {
		input.setCustomValidity(input.value.trim() === "" ? "" : `${NOT_PICKED}, or clear the field`);
	};
	const { input, list } = stationText(id, check, (stop) => {
		stops.push(stop);
		input.value = "";
		render();
		check();
	});
	input.placeholder = "Add a station";
	box.append(chips, input, list, names, ids);
	render();
	const listed = unpicked(SPEC.values, f.name);
	const text = listed.join("; ");
	input.value = text;
	check();
	const lookups = listed.map((name) => {
		const q = stationSearch(name);
		return q === null ? Promise.resolve([]) : lookup(q);
	});
	if (listed.length > 0) Promise.all(lookups).then(() => {
		stops.unshift(...listed.map(pickedNow).filter((s) => s !== null));
		render();
		if (input.value === text) input.value = listed.filter((name) => pickedNow(name) === null).join("; ");
		check();
	});
	return box;
}
/** The user's time zone, as the browser knows it: "Europe/Berlin". */
var USER_ZONE = Intl.DateTimeFormat().resolvedOptions().timeZone;
/** "Now" for a time not given: when the form was loaded. */
var LOADED = /* @__PURE__ */ new Date();
/** A row: the label (unless the fold says it), the control, and the option's help below if `help`. */
function row(f, control, id, help = true) {
	const box = element("div", { className: `field ${f.kind}` });
	const l = element("label", {
		htmlFor: id,
		textContent: f.kind === "time" ? "Departure" : label(f.name)
	});
	if (f.kind === "flag") box.append(control, l);
	else if (f.kind === "stations") box.append(control);
	else box.append(l, control);
	if (help && f.help !== "") box.append(element("div", {
		className: "help",
		textContent: f.help
	}));
	return box;
}
/** An option's input, filled with its initial value. */
function control(f, id) {
	const value = initial(f, SPEC.values, LOADED, USER_ZONE);
	if (typeof value === "boolean") return element("input", {
		type: "checkbox",
		checked: value,
		id,
		name: f.name
	});
	if (f.kind === "choice") {
		const select = element("select", {
			id,
			name: f.name
		});
		for (const c of f.choices) select.append(new Option(c, c, false, c === value));
		return select;
	}
	const text = element("input", {
		id,
		name: f.name,
		value
	});
	text.type = f.kind === "number" ? "number" : f.kind === "time" ? "datetime-local" : "text";
	if (f.kind === "number") text.step = "any";
	return text;
}
var optionRow = (f) => row(f, control(f, `f-${f.name}`), `f-${f.name}`);
/** A fold; `count` values changed inside open it and show in its title. */
function fold(title, count, className) {
	const details = element("details", {
		className: `fold ${className}`,
		open: count > 0
	});
	const summary = element("summary", { textContent: title });
	if (count > 0) summary.append(element("span", {
		className: "badge",
		textContent: String(count)
	}));
	details.append(summary);
	return details;
}
/** The time, its zone below it: a fold to change it, open if not the user's own. */
function timeRow(f, zoneField) {
	const box = row(f, control(f, "f-at"), "f-at", false);
	if (zoneField === void 0) return box;
	const zone = element("input", {
		id: "f-time_zone",
		name: zoneField.name,
		value: zoneOf(SPEC.values, USER_ZONE),
		required: true
	});
	const list = element("datalist", { id: "zones" });
	list.append(...Intl.supportedValuesOf("timeZone").map((z) => new Option(z)));
	document.body.append(list);
	zone.setAttribute("list", list.id);
	const shown = element("span", {
		className: "zone-name",
		textContent: zone.value
	});
	zone.addEventListener("input", () => {
		shown.textContent = zone.value.trim();
	});
	const summary = element("summary");
	summary.append("Times in ", shown);
	const details = element("details", {
		className: "zone",
		open: zone.value !== USER_ZONE
	});
	details.append(summary, zone, element("div", {
		className: "help",
		textContent: zoneField.help
	}));
	box.append(details);
	return box;
}
var placed = sections(SPEC.fields);
var [fromField, toField, atField] = placed.trip;
var trip = element("div", { className: "trip" });
if (fromField !== void 0 && toField !== void 0) {
	const from = stationField(fromField, "f-from");
	const to = stationField(toField, "f-to");
	const swap = element("button", {
		type: "button",
		className: "swap",
		textContent: "⇅",
		title: "Swap"
	});
	swap.addEventListener("click", () => {
		[from.input.value, to.input.value] = [to.input.value, from.input.value];
		from.refresh();
		to.refresh();
	});
	trip.append(row(fromField, from.box, "f-from", false), swap, row(toField, to.box, "f-to", false));
}
if (atField !== void 0) trip.append(timeRow(atField, placed.zone));
var more = element("div", { className: "more" });
if (placed.via !== void 0) {
	const via = fold("Via", picked(SPEC.values, "via").length + unpicked(SPEC.values, "via").length, "via");
	via.append(row(placed.via, viaField(placed.via, "f-via"), "f-via"));
	more.append(via);
}
var advanced = fold("Advanced", changed(placed.advanced, SPEC.values), "advanced");
advanced.append(...placed.advanced.map(optionRow));
var fresh = element("button", {
	type: "submit",
	name: "fresh",
	value: "1",
	className: "fresh",
	textContent: "Search again without cached answers"
});
var freshHelp = element("div", {
	className: "help",
	textContent: "Ignores a kept result of the same search and the planners' answers from the last 10 minutes. Slower, and more requests to the services."
});
var freshRow = element("div", { className: "field fresh-row" });
freshRow.append(fresh, freshHelp);
advanced.append(freshRow);
var options = fold("Options", changed([...placed.options, ...placed.advanced], SPEC.values), "options");
options.append(...placed.options.map(optionRow), advanced);
more.append(options);
form.append(trip, element("button", {
	type: "submit",
	className: "go",
	textContent: "Search"
}), more);
form.addEventListener("submit", () => {
	for (const f of SPEC.fields) {
		const input = form.elements.namedItem(f.name);
		if ((input instanceof HTMLInputElement || input instanceof HTMLSelectElement) && omitted(f, input.value)) input.disabled = true;
	}
	for (const input of form.elements) if (input instanceof HTMLInputElement && input.name.endsWith("_id") && input.value === "") input.disabled = true;
	const sent = [];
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
		for (const input of form.elements) if (input instanceof HTMLInputElement || input instanceof HTMLSelectElement) input.disabled = false;
		for (const moment of sent) moment.remove();
	});
});
