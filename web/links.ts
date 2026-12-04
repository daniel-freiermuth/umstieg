// Web addresses in plain text, for showing them as links.

/** A run of text, a web address if `url` is set (to the same text). */
export interface Part {
  text: string;
  url?: string;
}

/** `text` cut into plain runs and the https addresses in it, a trailing `.`, `,` or `)` left out of an address. */
export function linkParts(text: string): Part[] {
  const parts: Part[] = [];
  let at = 0;
  for (const m of text.matchAll(/https:\/\/[^\s<]+[^\s<.,)]/g)) {
    if (m.index > at) parts.push({ text: text.slice(at, m.index) });
    parts.push({ text: m[0], url: m[0] });
    at = m.index + m[0].length;
  }
  if (at < text.length) parts.push({ text: text.slice(at) });
  return parts;
}
