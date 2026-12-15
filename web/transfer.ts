// The time needed to change trains: the panel's setting, in whole minutes,
// kept in localStorage (one traveller's pace, for every plot). Changes shorter
// are flagged, and a change's chance (odds.ts) counts from it.

/** The setting's key in localStorage. */
export const TRANSFER_KEY = "umstieg.transfer";
/** Minutes unless set. */
export const DEFAULT_TRANSFER = 5;
/** The most minutes the setting takes. */
export const MAX_TRANSFER = 60;

/** Whole minutes from 0 to `MAX_TRANSFER` in `text` (the input's, the stored), else null. */
export function transferIn(text: string | null): number | null {
  if (text === null || text.trim() === "") return null;
  const minutes = Number(text);
  return Number.isInteger(minutes) && minutes >= 0 && minutes <= MAX_TRANSFER ? minutes : null;
}
