# The daemon's web interface

One Rust process serves everything on `127.0.0.1:8770`. JSON in and out, UTF-8, field names in camelCase. Times are
Unix milliseconds. Errors have a fitting 4xx/5xx status and the body `{"error": "sentence for the user"}`: say what went wrong and
what to do, never a stack trace. Every changing request is POST/PUT/PATCH/DELETE with a JSON body (or a raw file), and is
refused (403) unless `Origin` equals the host it was sent to. Everything under `/api` except the `auth` part marked (open),
and `/stream` and `/up`, needs a full login and answers 401 without one.

Crates: `crates/auth` (this file's Auth part), `crates/launcher` (all the rest of `/api`), `daemon` (joins them, serves the
interface from `ui/dist`, and the game picture: `/play`, `/stream`, `/up`). `ui` is the interface.

Data lives in one folder (default `~/.local/share/web-launcher`, mode 0700): `config/` (JSON, files 0600, written to a
temporary file and renamed), `minecraft/` (versions, libraries, assets, java), `game/` (the game's own folder: `mods/`,
`saves/`, `options.txt`, `logs/`, `crash-reports/`).

## Auth

Two factors: password, then a TOTP code or a passkey. Session: cookie `wl_session`, 256 random bits, HttpOnly, SameSite=Strict, Path=/,
Secure when served over https; only its hash is stored; 30 days, sliding. A session that passed only the password can do nothing but
finish. Attempts are rate-limited at both steps, per process, with a growing delay (429 and `Retry-After`).

- `GET /api/auth/state` (open) -> `{"setup": bool, "step": "setup"|"password"|"second"|"done", "methods": ["totp","passkey"]}`.
  `setup` is true until the owner exists. `methods`: what the owner can use for the second step.
- `POST /api/auth/setup/begin` (open, only while no owner exists) `{"code", "password"}` -> `{"totpSecret", "totpUri"}`.
  `code` is the setup code that the daemon prints at start as `http://localhost:8770/#setup=CODE`, so that no other user of the server can
  claim it first. Password: at least 10 characters.
- `POST /api/auth/setup/finish` (open, same) `{"code", "totp"}` -> `{"recoveryCodes": ["xxxx-xxxx", ... 10]}`, and logs in. Nothing
  is saved before this succeeds, so a half-done setup starts again. The code from an authenticator app is
  always set up first; passkeys are added afterwards.
- `POST /api/auth/password` (open) `{"password"}` -> state. - `POST /api/auth/totp` `{"code"}` -> state; also takes a recovery code, which then is used up.
- `POST /api/auth/passkey/begin` -> options for `navigator.credentials.get` (binary fields base64url). `POST /api/auth/passkey/finish` (its result) -> state.
- `POST /api/auth/logout` -> state.
- `GET /api/auth/security` -> `{"passkeys": [{"id","name","created","lastUsed"}], "recoveryCodesLeft": n, "sessions": [{"id","created","lastUsed","browser","current"}]}`
- `POST /api/auth/passkeys/begin` -> options for `navigator.credentials.create`; `POST /api/auth/passkeys/finish` `{"name", "credential"}`; `DELETE /api/auth/passkeys/{id}`
- `POST /api/auth/password/change` `{"current","next"}` (ends other sessions); `POST /api/auth/totp/begin` -> `{"totpSecret","totpUri"}`, `POST /api/auth/totp/finish` `{"password","totp"}`;
  `POST /api/auth/recovery` `{"password"}` -> new codes; `DELETE /api/auth/sessions/{id}`
- On the server itself, `weblauncher reset-login` removes the owner, so that setup starts again. Everything else stays.

## Status

`GET /api/status` -> the object below. `GET /api/events` is a server-sent event stream: `event: status` with the same object whenever it changes
(at most 5 a second, and once at the start), and `event: log` with `{"lines": [Line]}`.

    {
      "version": "26.3", "loader": "0.20.1",
      "install": {"state": "missing"|"running"|"ready"|"failed", "updating": bool, "step": "Downloading assets", "doneBytes": 0, "totalBytes": 0, "error": null},
      "game": {"state": "stopped"|"starting"|"running"|"stopping"|"crashed", "since": ms, "memoryBytes": 0, "watched": bool,
               "crash": null | {"title": "…", "advice": "…", "mod": null|"id", "report": "text of the crash report or the last log lines"}},
      "update": {"waiting": bool, "checked": ms|null, "error": null|"…"},
      "account": null | Account,          // the selected one
      "offlineOnly": bool,                // started with --offline-only
      "restartNeeded": bool,              // mods or settings changed since the running game started
      "machine": {"cpu": "…", "cores": n, "memoryBytes": n}
    }

- **Updates:** Mojang sometimes changes the files of a version without a new version number, to fix them. The daemon asks when it starts, every hour, and before
  each start of the game, with `If-None-Match`, so that "unchanged" costs no download. If something changed, only the files that differ are fetched
  (`install.updating`), at once when no game runs, or at the next start (`update.waiting`). The game starts without the update if Mojang cannot be reached or
  the download fails. The loader stays the same; only a repair takes a newer one. A new Minecraft version is never installed by itself.
- `POST /api/install` starts installing or repairing; progress comes through the status. `POST /api/install/cancel`. Interrupted downloads resume.
- `POST /api/game/start` (409 with a reason if not installed, no account, or already running), `POST /api/game/stop` (asks the game to save and close; kills after 30 s), `POST /api/game/kill`.
- `GET /api/log?before=N&limit=500` -> `{"lines": [{"n": 1, "time": ms, "level": "info"|"warn"|"error", "text": "…"}]}`, newest run only. Never contains tokens.

## Accounts

Account: `{"id", "name", "uuid", "kind": "microsoft"|"offline"|"test", "selected": bool, "problem": null|"Sign in again"}`

- `GET /api/accounts` -> `{"accounts": [...], "offlineAllowed": bool, "microsoftReady": bool, "offlineOnly": bool}`.
  `offlineAllowed`: a Microsoft account that owns the game has signed in here, or `--offline-only` is set.
  `microsoftReady`: a client ID is set (and `--offline-only` is not set), in the settings or preset with `--microsoft-client-id` (then it is the default in `/api/settings`).
  `offlineOnly`: started with `--offline-only` / `WEB_LAUNCHER_OFFLINE_ONLY=1`; disables Microsoft sign-in and client ID configuration so only offline accounts can be added.
- `POST /api/accounts/microsoft/begin` -> `{"code","url","expires"}` (device code flow; 403 in offline-only mode); `GET /api/accounts/microsoft/poll` -> `{"state": "waiting"|"done"|"failed", "error"}`; `POST /api/accounts/microsoft/cancel`
- `POST /api/accounts/offline` `{"name"}` (403 unless offlineAllowed; 1 to 16 printable ASCII characters without spaces, `0x21..=0x7E`); `POST /api/accounts/{id}/select`; `DELETE /api/accounts/{id}`

The `test` account exists only when the daemon runs with `--test-account`, for development: it plays singleplayer only (`--disableMultiplayer`).

## Mods

Mod: `{"file", "id", "name", "version", "description", "authors": [], "enabled", "icon": null|"/api/mods/{file}/icon", "source": null|{"project","slug","versionId"}, "update": null|{"versionId","version"}, "problem": null|"Needs fabric-api"}`

- `GET /api/mods` -> `{"mods": [...]}`. - `POST /api/mods/upload?name=x.jar` with the jar as the body (max 200 MB) -> Mod.
- `PATCH /api/mods/{file}` `{"enabled": bool}`; `DELETE /api/mods/{file}`
- `GET /api/modrinth/search?q=&category=&sort=relevance|downloads|updated&offset=` -> `{"total", "hits": [{"project","slug","title","description","author","icon","downloads","categories":[],"installed": bool}]}`, only 26.3 + Fabric, client-side.
  Icons are passed through `GET /api/modrinth/icon?url=` (cdn.modrinth.com only), so that the browser talks to no other site.
- `GET /api/modrinth/project/{id}` -> `{"project","slug","title","description","body" (markdown),"icon","downloads","license","url","versions":[{"id","name","version","type","published" (ISO 8601),"downloads"}]}`
- `POST /api/modrinth/plan` `{"project","versionId"?}` -> `{"install": [{"project","title","version","size","dependency": bool}], "conflicts": ["…"]}`; `POST /api/modrinth/install` the same body -> `{"mods": [Mod]}`
- `POST /api/mods/check-updates` -> `{"mods": [...]}`; `POST /api/mods/{file}/update` -> Mod

## Settings

- `GET /api/settings` -> `{"values": {"heapMb","viewDistance","simulationDistance","fpsLimit","width","height","javaArgs","microsoftClientId"}, "defaults": {same}, "limits": {"heapMb":[1024,n], ...}, "offlineOnly": bool}`
- `PUT /api/settings` `{values}` -> the same as GET (403 if setting `microsoftClientId` in offline-only mode). View distance, simulation distance and frame limit go to `options.txt` only while the game is stopped, and only when changed here, so that what the player changes in the game stays.

## Picture

- `/play`: the game picture, a page of its own. `/stream?viewer=N` and `/up?viewer=N` are internal to it. The newest page takes over.
