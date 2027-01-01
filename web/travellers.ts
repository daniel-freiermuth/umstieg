// Who travels: the panel's setting the links to bahn.de are priced for, kept
// in localStorage (for every plot). bahn.de's search takes it as
// "r=<traveller>:<card>:<class of the card>:<how many>,…", further cards of one
// traveller in brackets after the first ("13:17:KLASSE_2[21:KLASSENLOS]:1"),
// "kl" (the class travelled in) and "dltv" (they hold a Deutschland-Ticket).
// The codes are those of bahn.de's /web/api/angebote/stammdaten, the brackets
// and the most cards those of its own scripts (read 2 Jan 2027).

import { type Decoder, array, boolean, field, object, oneOf, parseJson } from "./decode";

/** Travellers by age as bahn.de's search asks: its code, the name in the menu, one and more in the summary. */
const AGE = {
  adult: { code: 13, name: "Adult (27–64)", one: "adult", more: "adults" },
  youth: { code: 9, name: "Youth (15–26)", one: "youth", more: "youths" },
  senior: { code: 12, name: "Senior (65+)", one: "senior", more: "seniors" },
  child: { code: 11, name: "Child (6–14)", one: "child", more: "children" },
  infant: { code: 8, name: "Child (0–5)", one: "small child", more: "small children" },
  dog: { code: 14, name: "Dog", one: "dog", more: "dogs" },
} as const;
export type Age = keyof typeof AGE;
export const AGES: readonly Age[] = ["adult", "youth", "senior", "child", "infant", "dog"];
export const ageName = (age: Age): string => AGE[age].name;
/** Small children and dogs have no cards. */
export const takesCards = (age: Age): boolean => age !== "infant" && age !== "dog";

/** bahn.de's code for a traveller without a card. */
const NO_CARD = "16:KLASSENLOS";
/** Discount cards: bahn.de's code with the card's class, and the name. */
const CARD = {
  bc25: { code: "17:KLASSE_2", name: "BahnCard 25" },
  bc25first: { code: "17:KLASSE_1", name: "BahnCard 25, 1st class" },
  bc50: { code: "23:KLASSE_2", name: "BahnCard 50" },
  bc50first: { code: "23:KLASSE_1", name: "BahnCard 50, 1st class" },
  bc100: { code: "24:KLASSE_2", name: "BahnCard 100" },
  bc100first: { code: "24:KLASSE_1", name: "BahnCard 100, 1st class" },
  business25: { code: "19:KLASSE_2", name: "BahnCard Business 25" },
  business25first: { code: "19:KLASSE_1", name: "BahnCard Business 25, 1st class" },
  business50: { code: "18:KLASSE_2", name: "BahnCard Business 50" },
  business50first: { code: "18:KLASSE_1", name: "BahnCard Business 50, 1st class" },
  vorteilscard: { code: "20:KLASSENLOS", name: "Vorteilscard (Austria)" },
  klimaticket: { code: "7:KLASSE_2", name: "KlimaTicket (Austria)" },
  halbtax: { code: "21:KLASSENLOS", name: "Halbtax (Switzerland)" },
  ga: { code: "1:KLASSE_2", name: "GA (Switzerland)" },
  gafirst: { code: "1:KLASSE_1", name: "GA (Switzerland), 1st class" },
  nl40: { code: "22:KLASSENLOS", name: "40% discount (Netherlands)" },
} as const;
export type Card = keyof typeof CARD;
export const CARDS: readonly Card[] = [
  "bc25",
  "bc25first",
  "bc50",
  "bc50first",
  "bc100",
  "bc100first",
  "business25",
  "business25first",
  "business50",
  "business50first",
  "vorteilscard",
  "klimaticket",
  "halbtax",
  "ga",
  "gafirst",
  "nl40",
];
export const cardName = (card: Card): string => CARD[card].name;

export interface Traveller {
  age: Age;
  cards: readonly Card[];
}
/** Those travelling together, on one booking. */
export interface Party {
  travellers: readonly Traveller[];
  /** They travel 1st class. */
  first: boolean;
  /** They hold a Deutschland-Ticket: only what it doesn't cover is priced. */
  deutschlandTicket: boolean;
}
/** Unless set: one adult without a card, 2nd class. */
export const ALONE: Party = { travellers: [{ age: "adult", cards: [] }], first: false, deutschlandTicket: false };
/** The most bahn.de books together online. */
export const MAX_TRAVELLERS = 5;
/** The most discount cards bahn.de takes for one traveller. */
export const MAX_CARDS = 4;

/** The setting's key in localStorage. */
export const PARTY_KEY = "umstieg.travellers";

const traveller: Decoder<Traveller> = (v, path) => {
  const o = object(v, path);
  return { age: field(o, "age", oneOf(...AGES), path), cards: field(o, "cards", array(oneOf(...CARDS)), path) };
};
/** The party in `text` (the stored), `ALONE` where there is none or it isn't one. */
export function partyIn(text: string | null): Party {
  if (text === null) return ALONE;
  try {
    const o = object(parseJson(text), "party");
    const travellers = field(o, "travellers", array(traveller), "party");
    if (travellers.length === 0 || travellers.length > MAX_TRAVELLERS) return ALONE;
    if (travellers.some((t) => t.cards.length > MAX_CARDS)) return ALONE;
    return {
      travellers,
      first: field(o, "first", boolean, "party"),
      deutschlandTicket: field(o, "deutschlandTicket", boolean, "party"),
    };
  } catch {
    return ALONE;
  }
}

/** Alike travellers together, in the order they first come, each with how many there are; their cards as in `CARDS`. */
function groups(party: Party): { age: Age; cards: Card[]; count: number }[] {
  const alike = new Map<string, { age: Age; cards: Card[]; count: number }>();
  for (const { age, cards: held } of party.travellers) {
    const cards = CARDS.filter((c) => held.includes(c));
    const key = [age, ...cards].join();
    const group = alike.get(key);
    if (group) group.count++;
    else alike.set(key, { age, cards, count: 1 });
  }
  return [...alike.values()];
}

/** The party as parameters of bahn.de's search. */
export function partyParams(party: Party): string[] {
  const travellers = groups(party).map(({ age, cards, count }) => {
    const [first = NO_CARD, ...more] = cards.map((c) => CARD[c].code);
    return `${String(AGE[age].code)}:${first}${more.length > 0 ? `[${more.join("|")}]` : ""}:${String(count)}`;
  });
  return [
    `kl=${party.first ? "1" : "2"}`,
    `r=${travellers.join(",")}`,
    ...(party.deutschlandTicket ? ["dltv=true"] : []),
  ];
}

/** "2 adults with BahnCard 25 + Halbtax (Switzerland), 1 child · 1st class". */
export function partySummary(party: Party): string {
  const travellers = groups(party).map(({ age, cards, count }) => {
    const who = `${String(count)} ${count === 1 ? AGE[age].one : AGE[age].more}`;
    return cards.length > 0 ? `${who} with ${cards.map(cardName).join(" + ")}` : who;
  });
  return [
    travellers.join(", "),
    ...(party.first ? ["1st class"] : []),
    ...(party.deutschlandTicket ? ["Deutschland-Ticket"] : []),
  ].join(" · ");
}
