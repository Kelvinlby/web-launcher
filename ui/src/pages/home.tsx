import type { ComponentChildren } from "preact";
import { useEffect, useState } from "preact/hooks";
import { patch, post } from "../api.ts";
import { bytes, duration, megabytes, speed } from "../format.ts";
import { Icon } from "../icons.tsx";
import { Alert, Button, Confirm, CopyButton, ErrorText, Link, Meter, Progress, Spinner, Tile, useNow } from "../parts.tsx";
import { Scene } from "../scene.tsx";
import { Select } from "../select.tsx";
import type { Stage } from "../stage.ts";
import { accounts, connected, mods, restarting, samples, settings, stage, status, toast, unsaved, useAction, useResource } from "../state.ts";
import type { Crash, Status } from "../types.ts";

export function Home() {
  const s = status.value;
  const at = stage.value;
  if (!s || !at)
    return (
      <div class="page home">
        <h1 class="sr" tabIndex={-1}>Home</h1>
        <div class="hero" role="status">
          <Scene state="stopped" />
          <div class="hero-text"><p class="wait"><Spinner /> {connected.value ? "Loading…" : "Waiting for the server…"}</p></div>
        </div>
      </div>
    );
  return (
    <div class="page home">
      <Hero s={s} at={at} />
      {s.game.state === "crashed" && s.game.crash && <CrashCard crash={s.game.crash} />}
      {(at === "install" || (at === "installing" && !s.install.updating) || at === "installFailed" || at === "account") && <Steps at={at} hasAccount={!!s.account} />}
      <Facts s={s} />
    </div>
  );
}

const titles: Record<Stage, string> = {
  install: "Let's set up the game",
  installing: "Installing Minecraft",
  installFailed: "The installation stopped",
  account: "Who is playing?",
  signInAgain: "Sign in again to play",
  ready: "Ready to play",
  starting: "Starting the game",
  running: "The game is running",
  stopping: "Saving and closing",
  crashed: "The game crashed",
};

function Hero({ s, at }: { s: Status; at: Stage }) {
  const now = useNow();
  const install = useAction(() => post("/api/install"));
  const cancel = useAction(() => post("/api/install/cancel"));
  const start = useAction(() => post("/api/game/start"));
  const stop = useAction(() => post("/api/game/stop"));
  const [killing, setKilling] = useState(false);
  const { game } = s;
  // The start of a stage clears what went wrong in the one before.
  useEffect(() => [install, cancel, start, stop].forEach((a) => a.clear()), [at]);
  const error = install.error ?? cancel.error ?? start.error ?? stop.error;

  let text: ComponentChildren;
  let buttons: ComponentChildren;
  const open = (
    // A real link to another page, so that opening it in a new tab works too.
    <a class="btn primary big" href="/play"><Icon name="play" /> Open the game</a>
  );
  const force = <Button kind="quiet" onClick={() => setKilling(true)}>Force it to close</Button>;
  const play = (label: string) => (
    <Button kind="primary" class="big" icon="play" pending={start.pending || restarting.value} onClick={() => void start.run()}>{label}</Button>
  );

  switch (at) {
    case "install":
      text = <>Web Launcher downloads Minecraft {s.version} and Fabric from their official servers to this server. Nothing is installed on your own computer.</>;
      buttons = <Button kind="primary" class="big" icon="download" pending={install.pending} onClick={() => void install.run()}>Install Minecraft</Button>;
      break;
    case "installing":
      text = <InstallProgress s={s} />;
      buttons = <Button pending={cancel.pending} onClick={() => void cancel.run()}>Cancel</Button>;
      break;
    case "installFailed":
      text = <>{s.install.error ?? "Something went wrong."} What is already downloaded is kept.</>;
      buttons = <Button kind="primary" class="big" icon="download" pending={install.pending} onClick={() => void install.run()}>Continue installing</Button>;
      break;
    case "account":
      text = s.offlineOnly
        ? "The game is installed. Add an offline account to play."
        : "The game is installed. Add a Microsoft account that owns Minecraft, or choose one you added before.";
      buttons = <Link class="btn primary big" href="/accounts"><Icon name="accounts" /> Choose an account</Link>;
      break;
    case "signInAgain":
      text = <>Microsoft no longer accepts the saved login of {s.account?.name}.</>;
      buttons = <Link class="btn primary big" href="/accounts"><Icon name="accounts" /> Go to Accounts</Link>;
      break;
    case "ready":
      text = <>The game runs on your server and keeps running when you close this page.</>;
      buttons = play("Play");
      break;
    case "crashed":
      text = game.crash ? "What went wrong is explained below." : "The log may tell why.";
      buttons = <>{play("Play again")}{!game.crash && <Link class="btn big" href="/log">Open the log</Link>}</>;
      break;
    case "starting":
      text = s.install.state === "running"
        ? <><Spinner /> Mojang has changed Minecraft {s.version}. Updating it first, which takes a moment.</>
        : <><Spinner /> {duration(now - game.since)} so far. You can open it now and watch it load.</>;
      buttons = <>{open}<Button class="big" icon="stop" pending={stop.pending} onClick={() => void stop.run()}>Stop</Button></>;
      break;
    case "running":
      text = game.watched
        ? "The picture is open in a browser. Opening it here takes it over."
        : "Nobody is watching. It keeps running until you stop it, even with every page closed.";
      buttons = <>{open}<Button class="big" icon="stop" pending={stop.pending || restarting.value} onClick={() => void stop.run()}>Stop</Button></>;
      break;
    case "stopping":
      text = <><Spinner /> The world is being saved. This can take up to 30 seconds.</>;
      buttons = force;
      break;
  }

  return (
    <section class="hero" aria-label="Game">
      <Scene state={at === "running" || at === "starting" ? at : "stopped"} />
      <div class="hero-text">
        <p class="kicker">Minecraft {s.version} <span>Fabric {s.loader ?? ""}</span></p>
        <h1 tabIndex={-1}>{at === "installing" && s.install.updating ? "Updating Minecraft" : titles[at]}</h1>
        <div class="hero-body">{text}</div>
        <ErrorText>{error}</ErrorText>
        <div class="actions">{buttons}</div>
        {at === "running" && s.update.waiting && <p class="hero-note">Mojang has changed Minecraft {s.version}. The update is installed the next time the game starts.</p>}
        {at === "ready" && unsaved.value > 0 && <p class="hero-note">You have <Link href="/settings">settings that are not saved</Link>. The game starts without them.</p>}
      </div>
      {killing && (
        <Confirm title="Force the game to close?" yes="Force it to close" danger onClose={() => setKilling(false)} action={() => post("/api/game/kill")}>
          <p>What happened in the world since the last save is lost. The game saves by itself every few minutes, and is saving now.</p>
        </Confirm>
      )}
    </section>
  );
}

function InstallProgress({ s }: { s: Status }) {
  const { doneBytes, totalBytes, step } = s.install;
  const rate = speed(samples.value);
  const part = totalBytes > 0 ? Math.min(1, doneBytes / totalBytes) : null;
  const left = rate && part !== null ? ((totalBytes - doneBytes) / rate) * 1000 : null;
  return (
    <div class="install">
      <p class="install-step">
        <span>{step || "Preparing"}…</span>
        {part !== null && <strong>{Math.floor(part * 100)}%</strong>}
      </p>
      <Progress part={part} label="Installation" />
      <p class="install-more">
        {part === null ? "Working out what to download" : `${bytes(doneBytes)} of ${bytes(totalBytes)}`}
        {rate ? ` · ${bytes(rate)}/s` : ""}
        {left !== null && left > 1000 ? ` · about ${duration(left)} left` : ""}
      </p>
      <p>You can close this page. The installation goes on.</p>
    </div>
  );
}

function Steps({ at, hasAccount }: { at: Stage; hasAccount: boolean }) {
  const installed = at === "account";
  const steps = [
    { text: "Install the game", done: installed, now: !installed },
    { text: "Choose an account", done: hasAccount, now: installed, href: "/accounts" },
    { text: "Play", done: false, now: false },
  ];
  return (
    <ol class="steps" aria-label="Getting started">
      {steps.map((step, i) => (
        <li key={i} class={step.done ? "done" : step.now ? "now" : ""} aria-current={step.now ? "step" : undefined}>
          <span class="number">{step.done ? <Icon name="check" /> : i + 1}</span>
          {step.href && !step.done ? <Link href={step.href}>{step.text}</Link> : step.text}
          {step.done && <span class="sr">done</span>}
        </li>
      ))}
    </ol>
  );
}

function CrashCard({ crash }: { crash: Crash }) {
  const list = useResource(mods)?.mods;
  const mod = crash.mod ? list?.find((m) => m.id === crash.mod) : undefined;
  const disable = useAction(async () => {
    await patch(`/api/mods/${encodeURIComponent(mod!.file)}`, { enabled: false });
    await mods.load();
    toast(`${mod!.name} is off. Play again to see if that helped.`);
  });
  return (
    <section class="crash" aria-labelledby="crash-title">
      <Icon name="warning" />
      <div class="stack">
        <div>
          <h2 id="crash-title">{crash.title}</h2>
          <p>{crash.advice}</p>
        </div>
        {crash.mod && (
          <div class="crash-mod">
            <Tile name={mod?.name ?? crash.mod} icon={mod?.icon} />
            <div>
              <strong>{mod?.name ?? crash.mod}</strong>
              <small>{!mod ? "Not in your mods any more" : mod.enabled ? `Version ${mod.version}, probably the cause` : "Turned off"}</small>
            </div>
            {mod?.enabled && <Button pending={disable.pending} onClick={() => void disable.run()}>Turn off this mod</Button>}
            {mod?.update && <Link class="btn" href="/mods">See update</Link>}
          </div>
        )}
        <ErrorText>{disable.error}</ErrorText>
        <details>
          <summary><Icon name="chevron" /> Report</summary>
          <pre tabIndex={0}>{crash.report}</pre>
        </details>
        <div class="actions">
          <CopyButton text={crash.report} label="Copy report" />
          <Link class="btn quiet" href="/log">Open the log</Link>
        </div>
      </div>
    </section>
  );
}

function Facts({ s }: { s: Status }) {
  const now = useNow(5000);
  const list = useResource(accounts)?.accounts ?? [];
  const installed = useResource(mods)?.mods;
  const heap = useResource(settings)?.values.heapMb;
  const select = useAction(async (id: string) => {
    await post(`/api/accounts/${encodeURIComponent(id)}/select`);
    await accounts.load();
  });
  const { game, account, machine } = s;
  const alive = game.state === "running" || game.state === "starting" || game.state === "stopping";
  const on = installed?.filter((m) => m.enabled).length ?? 0;
  const problems = installed?.filter((m) => m.enabled && m.problem).length ?? 0;
  const updates = installed?.filter((m) => m.update).length ?? 0;

  return (
    <div class="facts">
      <section class="fact" aria-labelledby="fact-account">
        <h2 id="fact-account">{alive ? "Playing as" : "Account"}</h2>
        {account ? (
          <div class="who">
            <Tile name={account.name} />
            <div>
              <strong>{account.name}</strong>
              <small>{account.problem ?? { microsoft: "Microsoft account", offline: "Offline account", test: "Test account" }[account.kind]}</small>
            </div>
          </div>
        ) : (
          <p class="none">No account chosen</p>
        )}
        {!alive && list.length > 1 ? (
          <Select aria-label="Change account" value={list.find((a) => a.selected)?.id ?? ""} placeholder="Choose an account" pending={select.pending} onChange={(id) => void select.run(id)}
            choices={list.map((a) => ({ value: a.id, label: a.name, note: a.kind[0]!.toUpperCase() + a.kind.slice(1) }))} />
        ) : (
          <Link href="/accounts">{account ? "Manage accounts" : "Add an account"}</Link>
        )}
        <ErrorText>{select.error}</ErrorText>
      </section>

      <section class="fact" aria-labelledby="fact-memory">
        <h2 id="fact-memory">Memory</h2>
        {alive ? (
          <>
            <p class="figure">{bytes(game.memoryBytes)} <small>of {bytes(machine.memoryBytes)} on this server</small></p>
            <Meter value={game.memoryBytes} max={machine.memoryBytes} label="Memory used by the game" />
            <small>Running for {duration(now - game.since)}</small>
          </>
        ) : (
          <>
            <p class="figure">{bytes(machine.memoryBytes)} <small>on this server</small></p>
            <small>{heap && <>{megabytes(heap)} of it set aside for the game<br /></>}{machine.cpu}, {machine.cores} {machine.cores === 1 ? "core" : "cores"}</small>
            <Link href="/settings">Change memory</Link>
          </>
        )}
      </section>

      <section class="fact" aria-labelledby="fact-mods">
        <h2 id="fact-mods">Mods</h2>
        {!installed ? <p class="none">{mods.error.value ?? "Loading…"}</p> : installed.length === 0 ? (
          <p class="none">None yet. The game works without any.</p>
        ) : (
          <>
            <p class="figure">{on} <small>{on === installed.length ? "installed" : `on, ${installed.length - on} off`}</small></p>
            {problems > 0 && <small class="bad">{problems} {problems === 1 ? "has a problem" : "have problems"}</small>}
            {problems === 0 && <small>{updates ? `${updates} ${updates === 1 ? "update" : "updates"} available` : "No known problems"}</small>}
          </>
        )}
        <Link href={installed?.length ? "/mods" : "/mods/browse"}>{installed?.length ? "Manage mods" : "Browse mods"}</Link>
      </section>
      {!connected.value && <Alert kind="warn">These figures are from before the connection was lost.</Alert>}
    </div>
  );
}
