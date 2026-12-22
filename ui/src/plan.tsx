import { useEffect, useState } from "preact/hooks";
import { post } from "./api.ts";
import { bytes } from "./format.ts";
import { markInstalled } from "./pages/browse.tsx";
import { Alert, Button, Dialog, ErrorText, Spinner, Tile } from "./parts.tsx";
import { mods, toast, useAction } from "./state.ts";
import type { Mod, Plan } from "./types.ts";

/** Shows what an installation brings along before anything is downloaded. */
export function InstallDialog({ project, title, versionId, onClose, onDone }: { project: string; title: string; versionId?: string; onClose: () => void; onDone?: () => void }) {
  const [plan, setPlan] = useState<Plan | null>(null);
  const body = { project, versionId };
  const load = useAction(async () => setPlan(await post<Plan>("/api/modrinth/plan", body)));
  const install = useAction(async () => {
    const done = await post<{ mods: Mod[] }>("/api/modrinth/install", body);
    markInstalled(plan!.install.map((p) => p.project));
    await mods.load();
    const extra = done.mods.length - 1;
    toast(extra > 0 ? `${title} and ${extra} more installed.` : `${title} installed.`);
    onDone?.();
    onClose();
  });
  useEffect(() => void load.run(), []);

  const needed = plan?.install.filter((p) => p.dependency) ?? [];
  const wanted = plan?.install.filter((p) => !p.dependency) ?? [];
  const total = plan?.install.reduce((sum, p) => sum + p.size, 0) ?? 0;
  const list = (items: Plan["install"]) => (
    <ul class="plan">
      {items.map((p) => (
        <li key={p.project}>
          <Tile name={p.title} />
          <div><strong>{p.title}</strong><small>{p.version}</small></div>
          <small>{bytes(p.size)}</small>
        </li>
      ))}
    </ul>
  );

  return (
    <Dialog title={`Install ${title}`} onClose={onClose}>
      {load.error ? (
        <>
          <ErrorText>{load.error}</ErrorText>
          <footer><Button onClick={onClose}>Close</Button><Button kind="primary" onClick={() => void load.run()}>Try again</Button></footer>
        </>
      ) : !plan ? (
        <p class="wait" role="status"><Spinner /> Looking up what it needs…</p>
      ) : (
        <>
          <div class="stack">
            {plan.conflicts.length > 0 && (
              <Alert kind="warn" title="This may not work">
                {plan.conflicts.length === 1 ? plan.conflicts[0] : <ul>{plan.conflicts.map((c) => <li key={c}>{c}</li>)}</ul>}
              </Alert>
            )}
            {plan.install.length === 0 && <p>Everything is installed already.</p>}
            {wanted.length > 0 && list(wanted)}
            {needed.length > 0 && <div><h3>It also needs</h3>{list(needed)}</div>}
            {needed.length === 0 && wanted.length > 0 && <p class="note">It needs no other mods.</p>}
          </div>
          <ErrorText>{install.error}</ErrorText>
          <footer>
            {total > 0 && <span class="total">{bytes(total)} to download</span>}
            <Button onClick={onClose}>Cancel</Button>
            <Button kind="primary" pending={install.pending} disabled={plan.install.length === 0} onClick={() => void install.run()}>
              {install.pending ? "Installing" : plan.conflicts.length ? "Install anyway" : plan.install.length > 1 ? `Install ${plan.install.length} mods` : "Install"}
            </Button>
          </footer>
        </>
      )}
    </Dialog>
  );
}
