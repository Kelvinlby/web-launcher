import { computed, effect, signal, type Signal } from "@preact/signals";
import { useEffect, useRef, useState } from "preact/hooks";
import { get, messageOf, onUnauthorized, post } from "./api.ts";
import { addSample, type Sample } from "./format.ts";
import { stageOf } from "./stage.ts";
import type { Accounts, AuthState, Line, Mod, Security, Settings, Status, Values } from "./types.ts";

export const auth = signal<AuthState | null>(null);
export const authError = signal<string | null>(null);

export async function checkAuth() {
  try {
    auth.value = await get<AuthState>("/api/auth/state");
    authError.value = null;
  } catch (error) {
    authError.value = messageOf(error);
  }
}
onUnauthorized(() => void checkAuth());

// ---- Data that several pages share. It stays while pages change, and is refreshed whenever one opens. ----

export type Resource<T> = { data: Signal<T | null>; error: Signal<string | null>; load: () => Promise<void> };
function resource<T>(path: string): Resource<T> {
  const data = signal<T | null>(null);
  const error = signal<string | null>(null);
  let newest = 0;
  const load = async () => {
    const mine = ++newest;
    try {
      const next = await get<T>(path);
      if (mine === newest) [data.value, error.value] = [next, null];
    } catch (e) {
      if (mine === newest) error.value = messageOf(e);
    }
  };
  return { data, error, load };
}

export const mods = resource<{ mods: Mod[] }>("/api/mods");
export const accounts = resource<Accounts>("/api/accounts");
export const settings = resource<Settings>("/api/settings");
export const security = resource<Security>("/api/auth/security");

export function useResource<T>(r: Resource<T>): T | null {
  useEffect(() => {
    void r.load();
    const again = () => document.visibilityState === "visible" && void r.load();
    document.addEventListener("visibilitychange", again);
    return () => document.removeEventListener("visibilitychange", again);
  }, [r]);
  return r.data.value;
}

/** Settings not saved yet. Kept here so that looking at another page, or signing in again, does not lose them. */
export const draft = signal<Partial<Values>>({});
export const unsaved = computed(() => {
  const saved = settings.data.value;
  return saved ? Object.entries(draft.value).filter(([key, value]) => saved.values[key as keyof Values] !== value).length : 0;
});

// ---- Live state ----

export const status = signal<Status | null>(null);
export const connected = signal(true);
export const samples = signal<Sample[]>([]);
export const stage = computed(() => (status.value ? stageOf(status.value) : null));

export const logLines = new Set<(lines: Line[]) => void>();
/** Counts connections, so that the log can fetch what it missed. */
export const connections = signal(0);

let source: EventSource | null = null;
let retry = 0;
let delay = 1000;

function connect() {
  clearTimeout(retry);
  source?.close();
  const mine = (source = new EventSource("/api/events"));
  mine.onopen = () => {
    connected.value = true;
    connections.value++;
    delay = 1000;
  };
  mine.addEventListener("status", (e) => {
    const next: Status = JSON.parse(e.data);
    status.value = next;
    samples.value = next.install.state === "running" ? addSample(samples.value, { time: Date.now(), bytes: next.install.doneBytes }) : [];
  });
  mine.addEventListener("log", (e) => {
    const { lines } = JSON.parse(e.data) as { lines: Line[] };
    for (const listener of logLines) listener(lines);
  });
  mine.onerror = () => {
    if (mine !== source) return;
    // EventSource does not tell a lost network from a lost login. Asking does.
    disconnect();
    connected.value = false;
    void checkAuth();
    retry = window.setTimeout(connect, delay);
    delay = Math.min(delay * 1.7, 10_000);
  };
}
function disconnect() {
  clearTimeout(retry);
  source?.close();
  source = null;
}
export function reconnect() {
  delay = 1000;
  connect();
}

export function startLive() {
  // Browsers allow six connections to a server over HTTP/1.1, and the picture needs some. Tabs in the background give theirs back.
  let hide = 0;
  // A restart is steered from here, so it must see the game stop.
  const release = () => (restarting.value ? (hide = window.setTimeout(release, 5000)) : disconnect());
  document.addEventListener("visibilitychange", () => {
    clearTimeout(hide);
    if (auth.value?.step !== "done") return;
    if (document.hidden) hide = window.setTimeout(release, 20_000);
    else if (!source) reconnect();
  });
  addEventListener("online", () => !source && auth.value?.step === "done" && reconnect());

  const done = computed(() => auth.value?.step === "done");
  effect(() => {
    if (done.value) return reconnect();
    disconnect();
    connected.value = true;
    status.value = null;
    for (const r of [mods, accounts, settings, security]) r.data.value = r.error.value = null;
  });
}

// ---- Actions ----

/** Runs something once at a time and remembers how it went. */
export function useAction<A extends unknown[]>(action: (...args: A) => Promise<unknown>) {
  const [state, setState] = useState<{ pending: boolean; error: unknown }>({ pending: false, error: null });
  const busy = useRef(false);
  return {
    pending: state.pending,
    error: state.error === null ? null : messageOf(state.error),
    raw: state.error,
    clear: () => setState({ pending: false, error: null }),
    run: async (...args: A): Promise<boolean> => {
      if (busy.current) return false;
      busy.current = true;
      setState({ pending: true, error: null });
      try {
        await action(...args);
        setState({ pending: false, error: null });
        return true;
      } catch (error) {
        setState({ pending: false, error });
        return false;
      } finally {
        busy.current = false;
      }
    },
  };
}

export type Toast = { id: number; text: string; bad: boolean };
export const toasts = signal<Toast[]>([]);
let toastId = 0;
export function toast(text: string, bad = false) {
  const id = ++toastId;
  toasts.value = [...toasts.value.slice(-2), { id, text, bad }];
  setTimeout(() => dismiss(id), bad ? 10_000 : 5000);
}
export const dismiss = (id: number) => (toasts.value = toasts.value.filter((t) => t.id !== id));

export const restarting = signal(false);
export async function restartGame() {
  restarting.value = true;
  try {
    await post("/api/game/stop");
    await new Promise<void>((resolve, reject) => {
      const timer = setTimeout(() => {
        stop();
        reject(new Error("The game is taking too long to close. Look at Home."));
      }, 45_000);
      const stop = status.subscribe((s) => {
        if (s?.game.state !== "stopped" && s?.game.state !== "crashed") return;
        clearTimeout(timer);
        queueMicrotask(() => stop());
        resolve();
      });
    });
    await post("/api/game/start");
  } finally {
    restarting.value = false;
  }
}

export async function copy(text: string): Promise<void> {
  if (navigator.clipboard) return navigator.clipboard.writeText(text);
  // Without https there is no clipboard API.
  const area = document.createElement("textarea");
  area.value = text;
  const root = document.querySelector("dialog[open]") ?? document.body;
  root.append(area);
  area.select();
  const done = document.execCommand("copy");
  area.remove();
  if (!done) throw new Error("Could not copy. Select the text and copy it yourself.");
}
