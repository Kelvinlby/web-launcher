import { useEffect, useRef, useState } from "preact/hooks";
import { del, get, post, put } from "../api.ts";
import { Icon } from "../icons.tsx";
import { Alert, Button, Confirm, CopyButton, Empty, ErrorText, Field, Loading, Page, Section, Spinner, Tile, useNow } from "../parts.tsx";
import { accounts, settings, status, toast, useAction, useResource } from "../state.ts";
import type { Account, Settings } from "../types.ts";

export function Accounts() {
  const data = useResource(accounts);
  const alive = status.value?.game.state === "running" || status.value?.game.state === "starting";
  return (
    <Page title="Accounts" lead="The account you choose here is the one the game starts with.">
      {!data ? <Loading error={accounts.error.value} retry={() => void accounts.load()} rows={2} /> : (
        <>
          {data.accounts.length === 0 ? (
            <Empty icon="accounts" title="No accounts yet">{data.offlineOnly ? "Add an offline account below." : data.microsoftReady ? "Sign in with the Microsoft account that owns Minecraft." : "Enter a client ID below, then sign in."}</Empty>
          ) : (
            <ul class="list" aria-label="Accounts">{data.accounts.map((a) => <AccountRow key={a.id} account={a} />)}</ul>
          )}
          {alive && data.accounts.length > 1 && <p class="note">The game is running. Another account is used from the next start.</p>}
          {!data.offlineOnly && (data.microsoftReady ? <Microsoft /> : <ClientId />)}
          <Offline allowed={data.offlineAllowed} offlineOnly={data.offlineOnly} />
        </>
      )}
    </Page>
  );
}

const kinds = { microsoft: "Microsoft account", offline: "Offline. For singleplayer and servers that do not check accounts", test: "Test account. Singleplayer only" };

function AccountRow({ account }: { account: Account }) {
  const [removing, setRemoving] = useState(false);
  const select = useAction(async () => {
    await post(`/api/accounts/${encodeURIComponent(account.id)}/select`);
    await accounts.load();
  });
  return (
    <li class="row">
      <Tile name={account.name} />
      <div class="row-main">
        <div class="row-title"><strong>{account.name}</strong></div>
        <small>{kinds[account.kind]}</small>
        {account.problem && <span class="problem"><Icon name="warning" /> {account.problem}</span>}
        {select.error && <span class="problem" role="alert"><Icon name="warning" /> {select.error}</span>}
      </div>
      <div class="row-end">
        {account.selected ? <span class="installed"><Icon name="check" /> In use</span> : <Button pending={select.pending} aria-label={`Use ${account.name}`} onClick={() => void select.run()}>Use</Button>}
        <button type="button" class="btn quiet square" aria-label={`Remove ${account.name}`} title="Remove" onClick={() => setRemoving(true)}><Icon name="trash" /></button>
      </div>
      {removing && (
        <Confirm title={`Remove ${account.name}?`} yes="Remove" danger onClose={() => setRemoving(false)} action={async () => {
          await del(`/api/accounts/${encodeURIComponent(account.id)}`);
          toast(`${account.name} removed.`);
          await accounts.load();
        }}>
          <p>{account.kind === "microsoft" ? "Its saved login is deleted from this server. Your Microsoft account itself does not change, and you can sign in again at any time." : "Your worlds stay. An account with the same name gets the same player back."}</p>
        </Confirm>
      )}
    </li>
  );
}

function Microsoft() {
  const [flow, setFlow] = useState<{ code: string; url: string; expires: number } | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  const begin = useAction(async () => {
    setFailed(null);
    setFlow(await post("/api/accounts/microsoft/begin"));
  });
  const waiting = useRef(false);
  waiting.current = flow !== null;
  // Leaving the page gives up. Nobody would see how it ended.
  useEffect(() => () => void (waiting.current && post("/api/accounts/microsoft/cancel").catch(() => {})), []);

  useEffect(() => {
    if (!flow) return;
    let timer = 0;
    let stopped = false;
    const end = (error: string | null) => {
      setFlow(null);
      setFailed(error);
    };
    const poll = async () => {
      try {
        const answer = await get<{ state: "waiting" | "done" | "failed"; error: string | null }>("/api/accounts/microsoft/poll");
        if (stopped) return;
        if (answer.state === "done") {
          end(null);
          await accounts.load();
          return toast("Account added.");
        }
        if (answer.state === "failed") return end(answer.error ?? "Microsoft did not accept the sign-in. Try again.");
      } catch {
        // A lost connection says so at the top of the page. The code stays valid meanwhile.
      }
      if (!stopped) timer = window.setTimeout(poll, 2500);
    };
    timer = window.setTimeout(poll, 2500);
    return () => {
      stopped = true;
      clearTimeout(timer);
    };
  }, [flow]);

  return (
    <Section title="Add a Microsoft account" note="It must own Minecraft: Java Edition. You sign in on Microsoft's own page, so this server never sees your password.">
      {flow ? <DeviceCode {...flow} onCancel={() => {
        setFlow(null);
        void post("/api/accounts/microsoft/cancel").catch(() => {});
      }} /> : (
        <div class="stack">
          <ErrorText>{failed ?? begin.error}</ErrorText>
          <div><Button kind="primary" icon="plus" pending={begin.pending} onClick={() => void begin.run()}>{failed ? "Try again" : "Sign in with Microsoft"}</Button></div>
        </div>
      )}
    </Section>
  );
}

function DeviceCode({ code, url, expires, onCancel }: { code: string; url: string; expires: number; onCancel: () => void }) {
  const left = Math.max(0, Math.ceil((expires - useNow()) / 1000));
  return (
    <div class="device">
      <ol>
        <li>
          <span>Copy this code</span>
          <div class="device-code"><code aria-label={`Code ${[...code].join(" ")}`}>{code}</code><CopyButton text={code} /></div>
        </li>
        <li>
          <span>Open Microsoft's page, enter it and sign in</span>
          <div>{/^https:\/\//.test(url) && <a class="btn primary" href={url} target="_blank" rel="noopener noreferrer">Open {url.replace(/^https:\/\/(www\.)?/, "")} <Icon name="open" /></a>}</div>
        </li>
      </ol>
      <div class="device-wait">
        <p role="status">{left ? <><Spinner /> Waiting for you to finish there</> : "The code has expired. Cancel and start again."}</p>
        {left > 0 && <span class="note">{Math.floor(left / 60)}:{String(left % 60).padStart(2, "0")} left</span>}
        <Button onClick={onCancel}>Cancel</Button>
      </div>
    </div>
  );
}

function ClientId() {
  const current = useResource(settings);
  const [id, setId] = useState("");
  const save = useAction(async () => {
    const value = id.trim();
    if (!/^[\da-f]{8}(-[\da-f]{4}){3}-[\da-f]{12}$/i.test(value)) throw new Error("A client ID looks like 00000000-0000-0000-0000-000000000000. Copy the one called Application (client) ID.");
    const base = current ?? (await get<Settings>("/api/settings"));
    settings.data.value = await put<Settings>("/api/settings", { values: { ...base.values, microsoftClientId: value } });
    await accounts.load();
    toast("Client ID saved. You can sign in now.");
  });
  return (
    <Section title="Microsoft sign-in is not set up here" note="It needs a client ID, which says which launcher is signing in. If a group or a friend runs this launcher for you, ask them for theirs.">
      <div class="stack">
        <form class="inline-form" onSubmit={(e) => (e.preventDefault(), void save.run())}>
          <Field label="Client ID">{(ids) => <input {...ids} class="mono" value={id} required autocomplete="off" spellcheck={false} placeholder="00000000-0000-0000-0000-000000000000" onInput={(e) => setId(e.currentTarget.value)} />}</Field>
          <Button type="submit" kind="primary" pending={save.pending}>Save</Button>
        </form>
        <ErrorText>{save.error}</ErrorText>
        <details class="help">
          <summary>I run this launcher myself and have none</summary>
          <p>You can register your own once, for free. Mojang has to approve it, which can take days.</p>
          <ol class="how">
            <li>Open <a href="https://entra.microsoft.com/#view/Microsoft_AAD_RegisteredApps/ApplicationsListBlade" target="_blank" rel="noopener noreferrer">App registrations at Microsoft <Icon name="open" /></a> and make a new registration for <strong>personal Microsoft accounts only</strong>.</li>
            <li>Under Authentication, turn on <strong>Allow public client flows</strong>.</li>
            <li>Ask Mojang to approve it with <a href="https://aka.ms/mce-reviewappid" target="_blank" rel="noopener noreferrer">their form <Icon name="open" /></a>. Until then, signing in ends with an error.</li>
            <li>Paste the Application (client) ID above. It is not a secret.</li>
          </ol>
        </details>
      </div>
    </Section>
  );
}

function Offline({ allowed, offlineOnly }: { allowed: boolean; offlineOnly: boolean }) {
  const [name, setName] = useState("");
  const add = useAction(async () => {
    await post("/api/accounts/offline", { name });
    await accounts.load();
    toast(`${name} added.`);
    setName("");
  });
  const wrong = name && !/^[!-~]*$/.test(name) ? "Use printable ASCII characters without spaces." : null;
  const note = offlineOnly
    ? "A player name of your choice, for singleplayer and for servers that do not check accounts. This server runs in offline-only mode, so only offline accounts can be added."
    : "A player name of your choice, for singleplayer and for servers that do not check accounts.";
  return (
    <Section title="Add an offline account" note={note}>
      {!allowed ? (
        <Alert kind="info" title="Needs a Microsoft account">Available while a Microsoft account that owns Minecraft is signed in here.</Alert>
      ) : (
        <form class="stack" onSubmit={(e) => (e.preventDefault(), void add.run())}>
          <div class="inline-form">
            <Field label="Player name" hint="1 to 16 printable ASCII characters, no spaces" error={wrong}>
              {(ids) => <input {...ids} name="name" value={name} required minLength={1} maxLength={16} pattern="[!-~]{1,16}" title="1 to 16 printable ASCII characters, no spaces" autocomplete="off" autocorrect="off" autocapitalize="none" spellcheck={false} enterKeyHint="done" onInput={(e) => setName(e.currentTarget.value)} />}
            </Field>
            <Button type="submit" kind={offlineOnly ? "primary" : undefined} pending={add.pending} icon="plus">Add</Button>
          </div>
          <ErrorText>{add.error}</ErrorText>
        </form>
      )}
    </Section>
  );
}
