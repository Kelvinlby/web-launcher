import { signal } from "@preact/signals";
import { useEffect, useRef, useState } from "preact/hooks";
import { del, messageOf, patch, post, upload } from "../api.ts";
import { bytes } from "../format.ts";
import { Icon } from "../icons.tsx";
import { Button, Confirm, Empty, Link, Loading, Page, Progress, SearchField, Switch, Tile } from "../parts.tsx";
import { mods, toast, useAction, useResource } from "../state.ts";
import type { Mod } from "../types.ts";

const api = (mod: Mod) => `/api/mods/${encodeURIComponent(mod.file)}`;

type Upload = { id: number; name: string; part: number; error: string | null; stop: AbortController };
// Outside the page, so that uploads go on while looking at another one.
const uploads = signal<Upload[]>([]);
let uploadId = 0;
const maxSize = 200 * 1024 * 1024;

async function send(files: File[]) {
  const queue = files.map((file) => {
    const error = !/\.jar$/i.test(file.name) ? "This is not a mod. Mods are .jar files." : file.size > maxSize ? `This file is ${bytes(file.size)}. The most is 200 MB.` : null;
    const item: Upload = { id: ++uploadId, name: file.name, part: 0, error, stop: new AbortController() };
    return { file, item };
  });
  uploads.value = [...uploads.value.filter((u) => !u.error), ...queue.map((q) => q.item)];
  const change = (id: number, to: Partial<Upload> | null) => (uploads.value = uploads.value.flatMap((u) => (u.id !== id ? [u] : to ? [{ ...u, ...to }] : [])));
  for (const { file, item } of queue) {
    if (item.error || item.stop.signal.aborted) continue;
    try {
      const mod = await upload<Mod>(`/api/mods/upload?name=${encodeURIComponent(file.name)}`, file, (part) => change(item.id, { part }), item.stop.signal);
      change(item.id, null);
      toast(`${mod.name} ${mod.version} added.`);
    } catch (error) {
      change(item.id, item.stop.signal.aborted ? null : { error: messageOf(error) });
    }
    await mods.load();
  }
}

export function Mods() {
  const data = useResource(mods);
  const picker = useRef<HTMLInputElement>(null);
  const [filter, setFilter] = useState("");
  const [updating, setUpdating] = useState<string | null>(null);
  const over = useDrop(send);
  const check = useAction(async () => {
    const next = await post<{ mods: Mod[] }>("/api/mods/check-updates");
    mods.data.value = next;
    const n = next.mods.filter((m) => m.update).length;
    toast(n ? `${n} ${n === 1 ? "update" : "updates"} found.` : "Everything is up to date.");
  });
  const updateAll = useAction(async () => {
    const waiting = mods.data.value?.mods.filter((m) => m.update) ?? [];
    try {
      for (const mod of waiting) {
        setUpdating(mod.name);
        await post(`${api(mod)}/update`);
      }
      toast(`${waiting.length} ${waiting.length === 1 ? "mod" : "mods"} updated.`);
    } finally {
      setUpdating(null);
      await mods.load();
    }
  });
  useEffect(() => {
    const error = check.error ?? updateAll.error;
    if (error) toast(error, true);
  }, [check.error, updateAll.error]);

  const list = data?.mods ?? [];
  const wanted = filter.trim().toLowerCase();
  const shown = list.filter((m) => `${m.name} ${m.id} ${m.authors.join(" ")}`.toLowerCase().includes(wanted)).sort((a, b) => a.name.localeCompare(b.name));
  const updates = list.filter((m) => m.update).length;
  const pick = () => picker.current?.click();

  return (
    <Page title="Mods" lead={list.length ? `${list.filter((m) => m.enabled).length} of ${list.length} turned on` : "Mods add things to the game. They run on your server."}
      actions={<>
        <Button icon="upload" onClick={pick}>Upload</Button>
        <Link class="btn primary" href="/mods/browse"><Icon name="search" /> Browse mods</Link>
      </>}>
      <input ref={picker} type="file" accept=".jar" multiple hidden aria-label="Mod files" onChange={(e) => {
        void send([...(e.currentTarget.files ?? [])]);
        e.currentTarget.value = "";
      }} />
      {over && <div class="drop"><div><Icon name="upload" /><strong>Drop to add these mods</strong><span>.jar files, up to 200 MB each</span></div></div>}

      {uploads.value.length > 0 && (
        <ul class="list uploads" aria-label="Uploads">
          {uploads.value.map((u) => (
            <li class="row" key={u.id}>
              <Tile name={u.name} />
              <div class="row-main">
                <strong>{u.name}</strong>
                {u.error ? <span class="problem"><Icon name="warning" /> {u.error}</span> : <Progress part={u.part >= 1 ? null : u.part} label={`Upload of ${u.name}`} />}
                {!u.error && <small>{u.part >= 1 ? "Checking the file…" : u.part ? `${Math.floor(u.part * 100)}%` : "Waiting…"}</small>}
              </div>
              <Button kind="quiet" onClick={() => {
                u.stop.abort();
                uploads.value = uploads.value.filter((x) => x.id !== u.id);
              }}>{u.error ? "Dismiss" : "Cancel"}</Button>
            </li>
          ))}
        </ul>
      )}

      {!data ? <Loading error={mods.error.value} retry={() => void mods.load()} /> : list.length === 0 ? (
        <Empty icon="mods" title="No mods yet" action={<>
          <Link class="btn primary" href="/mods/browse">Browse mods</Link>
          <Button onClick={pick}>Upload a .jar</Button>
        </>}>Find some on Modrinth, or drop .jar files anywhere on this page. Good first ones are Fabric API, which many mods need, and Sodium.</Empty>
      ) : (
        <>
          <div class="toolbar">
            <SearchField label="Filter your mods" value={filter} onInput={setFilter} />
            {updates > 0 && <Button icon="download" pending={updateAll.pending} onClick={() => void updateAll.run()}>{updating ? `Updating ${updating}` : `Update ${updates === 1 ? "1 mod" : `all ${updates}`}`}</Button>}
            <Button icon="update" pending={check.pending} onClick={() => void check.run()}>Check for updates</Button>
          </div>
          {shown.length ? <ul class="list mods">{shown.map((mod) => <ModRow key={mod.file} mod={mod} />)}</ul> : <Empty icon="search" title="No mod matches" action={<Button onClick={() => setFilter("")}>Show all</Button>} />}
        </>
      )}
    </Page>
  );
}

function ModRow({ mod }: { mod: Mod }) {
  const [removing, setRemoving] = useState(false);
  const toggle = useAction(async (enabled: boolean) => {
    await patch(api(mod), { enabled });
    await mods.load();
  });
  const update = useAction(async () => {
    const next = await post<Mod>(`${api(mod)}/update`);
    await mods.load();
    toast(`${next.name} is now version ${next.version}.`);
  });
  const error = toggle.error ?? update.error;
  return (
    <li class={mod.enabled ? "row" : "row off"}>
      <Tile name={mod.name} icon={mod.icon} />
      <div class="row-main">
        <div class="row-title">
          {mod.source ? <Link href={`/mods/browse/${encodeURIComponent(mod.source.slug)}`}>{mod.name}</Link> : <strong>{mod.name}</strong>}
          <small>{mod.version}</small>
          {!mod.source && <small class="tag">Uploaded</small>}
        </div>
        <p class="clip">{mod.description || (mod.authors.length ? `By ${mod.authors.join(", ")}` : mod.file)}</p>
        {mod.problem && <span class="problem"><Icon name="warning" /> {mod.problem}</span>}
        {error && <span class="problem" role="alert"><Icon name="warning" /> {error}</span>}
      </div>
      <div class="row-end">
        {mod.update && <Button pending={update.pending} onClick={() => void update.run()} aria-label={`Update ${mod.name} to ${mod.update.version}`}>Update <span class="to-version">to {mod.update.version}</span></Button>}
        <button type="button" class="btn quiet square" aria-label={`Remove ${mod.name}`} title="Remove" onClick={() => setRemoving(true)}><Icon name="trash" /></button>
        <Switch checked={mod.enabled} pending={toggle.pending} label={mod.name} onChange={(on) => void toggle.run(on)} />
      </div>
      {removing && (
        <Confirm title={`Remove ${mod.name}?`} yes="Remove" danger onClose={() => setRemoving(false)} action={async () => {
          await del(api(mod));
          toast(`${mod.name} removed.`);
          await mods.load();
        }}>
          <p>The file <code>{mod.file}</code> is deleted from the server. {mod.source ? "You can install it again from Modrinth." : "You uploaded this one, so keep a copy if you may want it back."}</p>
          <p>To stop using it for a while, turn it off instead.</p>
        </Confirm>
      )}
    </li>
  );
}

/** Files may be dropped anywhere on the page. */
function useDrop(onFiles: (files: File[]) => void): boolean {
  const [over, setOver] = useState(false);
  useEffect(() => {
    // Moving onto a child leaves its parent, so entering and leaving are counted.
    let depth = 0;
    const files = (e: DragEvent) => e.dataTransfer?.types.includes("Files");
    const enter = (e: DragEvent) => {
      if (files(e) && ++depth === 1) setOver(true);
    };
    const leave = (e: DragEvent) => {
      if (files(e) && --depth === 0) setOver(false);
    };
    const drop = (e: DragEvent) => {
      depth = 0;
      setOver(false);
      if (e.dataTransfer?.files.length) onFiles([...e.dataTransfer.files]);
    };
    addEventListener("dragenter", enter);
    addEventListener("dragleave", leave);
    addEventListener("drop", drop);
    return () => {
      removeEventListener("dragenter", enter);
      removeEventListener("dragleave", leave);
      removeEventListener("drop", drop);
    };
  }, []);
  return over;
}
