import type { Line } from "./types.ts";

const most = 20_000;

/** Joins two parts of the log, in either order and perhaps overlapping. A new run of the game counts from 1 again and replaces the old. */
export function join(old: Line[], more: Line[]): Line[] {
  if (!more.length) return old;
  if (!old.length) return more;
  const [oldFirst, oldLast] = [old[0]!, old.at(-1)!];
  const [first, last] = [more[0]!, more.at(-1)!];

  if (first.n <= oldLast.n) {
    const same = more.find((l) => l.n >= oldFirst.n);
    const other = same && old.find((l) => l.n === same.n);
    const anotherRun = other ? other.time !== same.time || other.text !== same.text : last.time > oldLast.time;
    if (anotherRun) return last.time >= oldLast.time ? more : old;
  }
  // Lines are missing in between. The newest matter most, and the older ones can be fetched again.
  if (first.n > oldLast.n + 1) return more;
  const next = [...more.filter((l) => l.n < oldFirst.n), ...old, ...more.filter((l) => l.n > oldLast.n)];
  return next.length > most ? next.slice(-most) : next;
}
