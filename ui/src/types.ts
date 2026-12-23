// The shapes of docs/API.md.

export type AuthState = {
  setup: boolean;
  step: "setup" | "password" | "second" | "done";
  methods: ("totp" | "passkey")[];
};

export type Totp = { totpSecret: string; totpUri: string };

export type Security = {
  passkeys: { id: string; name: string; /** Where it works. */ domain?: string; created: number; lastUsed: number | null }[];
  recoveryCodesLeft: number;
  sessions: { id: string; created: number; lastUsed: number; browser: string; current: boolean }[];
};

export type Crash = { title: string; advice: string; mod: string | null; report: string };

export type Status = {
  version: string;
  /** Null until the first installation has chosen one. */
  loader: string | null;
  install: {
    state: "missing" | "running" | "ready" | "failed";
    /** It takes over what Mojang changed in this version, not a first installation. */
    updating: boolean;
    step: string | null;
    doneBytes: number;
    totalBytes: number;
    error: string | null;
  };
  game: {
    state: "stopped" | "starting" | "running" | "stopping" | "crashed";
    since: number;
    memoryBytes: number;
    watched: boolean;
    crash: Crash | null;
  };
  /** Mojang's changes to this version. `waiting`: they come with the next start. */
  update: { waiting: boolean; checked: number | null; error: string | null };
  account: Account | null;
  offlineOnly: boolean;
  restartNeeded: boolean;
  machine: { cpu: string; cores: number; memoryBytes: number };
};

export type Line = { n: number; time: number; level: "info" | "warn" | "error"; text: string };

export type Account = {
  id: string;
  name: string;
  uuid: string;
  kind: "microsoft" | "offline" | "test";
  selected: boolean;
  problem: string | null;
};
export type Accounts = { accounts: Account[]; offlineAllowed: boolean; microsoftReady: boolean; offlineOnly: boolean };

export type Mod = {
  file: string;
  id: string;
  name: string;
  version: string;
  description: string;
  authors: string[];
  enabled: boolean;
  icon: string | null;
  source: { project: string; slug: string; versionId: string } | null;
  update: { versionId: string; version: string } | null;
  problem: string | null;
};

export type Hit = {
  project: string;
  slug: string;
  title: string;
  description: string;
  author: string;
  icon: string | null;
  downloads: number;
  categories: string[];
  installed: boolean;
};
export type SearchResult = { total: number; hits: Hit[] };

export type Project = {
  project: string;
  slug: string;
  title: string;
  description: string;
  body: string;
  icon: string | null;
  downloads: number;
  license: string | null;
  url: string;
  versions: { id: string; name: string; version: string; type: string; published: number | string; downloads: number }[];
};

export type Plan = {
  install: { project: string; title: string; version: string; size: number; dependency: boolean }[];
  conflicts: string[];
};

export type Values = {
  heapMb: number;
  viewDistance: number;
  simulationDistance: number;
  fpsLimit: number;
  width: number;
  height: number;
  javaArgs: string;
  microsoftClientId: string;
};
export type NumberKey = "heapMb" | "viewDistance" | "simulationDistance" | "fpsLimit" | "width" | "height";
export type Settings = { values: Values; defaults: Values; limits: Partial<Record<NumberKey, [number, number]>>; offlineOnly: boolean };
