import { signal } from "@preact/signals";

export type Route =
  | { page: "home" | "mods" | "browse" | "accounts" | "settings" | "log" | "security" | "missing" }
  | { page: "project"; id: string };

export function match(path: string): Route {
  let parts: string[];
  try {
    parts = path.split("/").filter(Boolean).map(decodeURIComponent);
  } catch {
    return { page: "missing" };
  }
  const [first, second, third] = parts;
  if (parts.length === 0) return { page: "home" };
  if (parts.length === 1) {
    // The login has no page of its own: it stands in for whatever was asked for.
    if (first === "login" || first === "setup") return { page: "home" };
    if (first === "mods" || first === "accounts" || first === "settings" || first === "log" || first === "security") return { page: first };
  }
  if (first === "mods" && second === "browse") {
    if (parts.length === 2) return { page: "browse" };
    if (parts.length === 3) return { page: "project", id: third! };
  }
  return { page: "missing" };
}

/** Where `?next=` may lead: a path on this site and nothing else. */
export function safeNext(search: string): string | null {
  const next = new URLSearchParams(search).get("next");
  if (!next || !next.startsWith("/")) return null;
  const url = new URL(next, "http://here.invalid");
  return url.origin === "http://here.invalid" ? url.pathname + url.search + url.hash : null;
}

type Place = { path: string; search: string; scroll: number };
const here = (scroll = 0): Place => ({ path: location.pathname, search: location.search, scroll });

export const place = signal<Place>({ path: "/", search: "", scroll: 0 });

export function startRouter() {
  history.scrollRestoration = "manual";
  place.value = here(history.state?.scroll ?? 0);
  addEventListener("popstate", () => (place.value = here(history.state?.scroll ?? 0)));
  let timer = 0;
  addEventListener("scroll", () => {
    clearTimeout(timer);
    timer = window.setTimeout(() => history.replaceState({ scroll: scrollY }, ""), 100);
  }, { passive: true });
}

export function go(to: string, options: { replace?: boolean } = {}) {
  history[options.replace ? "replaceState" : "pushState"]({ scroll: options.replace ? scrollY : 0 }, "", to);
  place.value = here(options.replace ? scrollY : 0);
}
