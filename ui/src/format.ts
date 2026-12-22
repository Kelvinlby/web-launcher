export function bytes(n: number): string {
  if (n < 1000) return `${Math.max(0, Math.round(n))} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let value = n / 1024;
  let unit = 0;
  while (value >= 999.5 && unit < units.length - 1) {
    value /= 1024;
    unit++;
  }
  return `${value < 10 ? value.toFixed(1).replace(/\.0$/, "") : Math.round(value)} ${units[unit]}`;
}

export const megabytes = (mb: number) => (mb % 1024 === 0 ? `${mb / 1024} GB` : mb > 1024 ? `${(mb / 1024).toFixed(2).replace(/0$/, "")} GB` : `${mb} MB`);

export function count(n: number): string {
  return new Intl.NumberFormat("en", { notation: "compact", maximumFractionDigits: 1 }).format(n);
}

/** "3 days 4 h", "2 h 14 min", "5 min", "40 s": at most two units. */
export function duration(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  if (s < 60) return `${s} s`;
  const min = Math.floor(s / 60);
  if (min < 60) return `${min} min`;
  const h = Math.floor(min / 60);
  if (h < 24) return min % 60 ? `${h} h ${min % 60} min` : `${h} h`;
  const days = Math.floor(h / 24);
  const text = days === 1 ? "1 day" : `${days} days`;
  return h % 24 ? `${text} ${h % 24} h` : text;
}

/** Takes ISO dates too: Modrinth has them, and may one day pass through unchanged. */
export function ago(when: number | string, now = Date.now()): string {
  const time = new Date(when).getTime();
  if (Number.isNaN(time)) return "at an unknown time";
  const s = Math.round((now - time) / 1000);
  if (s < 60) return "just now";
  const relative = new Intl.RelativeTimeFormat("en", { numeric: "auto" });
  if (s < 3600) return relative.format(-Math.floor(s / 60), "minute");
  if (s < 86400) return relative.format(-Math.floor(s / 3600), "hour");
  if (s < 30 * 86400) return relative.format(-Math.floor(s / 86400), "day");
  return new Intl.DateTimeFormat("en", { day: "numeric", month: "short", year: "numeric" }).format(time);
}

export function clock(time: number): string {
  return new Date(time).toLocaleTimeString("en-GB");
}

export type Sample = { time: number; bytes: number };

/** Adds a sample to the last ten seconds. A download that starts again starts a new window. */
export function addSample(samples: Sample[], next: Sample): Sample[] {
  const last = samples.at(-1);
  if (last && next.bytes < last.bytes) return [next];
  return [...samples.filter((s) => next.time - s.time <= 10_000), next];
}

/** Bytes a second over the samples; null while there is too little to tell. */
export function speed(samples: Sample[]): number | null {
  const first = samples[0];
  const last = samples.at(-1);
  if (!first || !last || last.time - first.time < 1500) return null;
  return ((last.bytes - first.bytes) * 1000) / (last.time - first.time);
}

/** Authenticator secrets are easier to type in groups of four. */
export const grouped = (secret: string) => secret.replace(/\s/g, "").replace(/(.{4})(?=.)/g, "$1 ");
