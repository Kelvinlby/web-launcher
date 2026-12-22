# The management interface

Preact and TypeScript, built by Vite into `dist/index.html`, `dist/app.js` and `dist/app.css`, which the daemon embeds. It speaks `docs/API.md` and nothing else, and loads nothing from other sites.

    npm ci
    npm run build
    npm test
    npm run mock        # http://localhost:8801, no daemon or game needed

The mock keeps the whole API in memory. Choose a situation at `/__mock` (first run, installing, running, crashed and so on). Password `correct horse`, code `123456`, setup code `K7QF-2MXD`. `npm run watch` beside it rebuilds on every change.

- `src/state.ts`: login, live status, shared data, actions. `src/api.ts`: requests and their errors.
- `src/pages/`: one file per page. `src/parts.tsx`: buttons, fields, dialogs. `src/style.css`: every colour is at the top.
- `src/select.tsx`: the dropdown. Its keyboard and placing are in `src/listbox.ts`, with tests. `src/icons.tsx`: the icons, from Lucide (`THIRD_PARTY.md`), and the sign.
- `src/markdown.ts`: descriptions from Modrinth. They are written by strangers, so they become chosen elements, never HTML.
- The login has no address of its own: it stands in for the page that was asked for. Only for other pages there is `/login?next=/play`.
- Amber is kept for the game itself: its button, its lamp, the light behind Home.
