import { Component, type ComponentChildren } from "preact";
import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import { messageOf, post } from "./api.ts";
import { duration } from "./format.ts";
import { Icon, Logo, type IconName } from "./icons.tsx";
import { Accounts } from "./pages/accounts.tsx";
import { Browse } from "./pages/browse.tsx";
import { Home } from "./pages/home.tsx";
import { Log } from "./pages/log.tsx";
import { Login } from "./pages/login.tsx";
import { Mods } from "./pages/mods.tsx";
import { ProjectPage } from "./pages/project.tsx";
import { Security } from "./pages/security.tsx";
import { Settings } from "./pages/settings.tsx";
import { Setup } from "./pages/setup.tsx";
import { Button, Empty, Link, Page, Spinner, useNow } from "./parts.tsx";
import { go, match, place, safeNext, type Route } from "./router.ts";
import { auth, authError, checkAuth, connected, dismiss, draft, reconnect, restartGame, restarting, status, toast, toasts, unsaved, useAction } from "./state.ts";

const nav: { href: string; text: string; icon: IconName; pages: Route["page"][] }[] = [
  { href: "/", text: "Home", icon: "home", pages: ["home"] },
  { href: "/mods", text: "Mods", icon: "mods", pages: ["mods", "browse", "project"] },
  { href: "/accounts", text: "Accounts", icon: "accounts", pages: ["accounts"] },
  { href: "/settings", text: "Settings", icon: "settings", pages: ["settings"] },
  { href: "/log", text: "Log", icon: "log", pages: ["log"] },
  { href: "/security", text: "Security", icon: "security", pages: ["security"] },
];

export function App() {
  // The step after setup is "done" already, but the recovery codes are still to be read.
  const [settingUp, setSettingUp] = useState(false);
  const step = auth.value?.step;
  useEffect(() => {
    if (step === "setup") setSettingUp(true);
  }, [step]);
  useEffect(() => {
    if (step !== "done" || settingUp) return;
    if (location.pathname !== "/login" && location.pathname !== "/setup") return;
    const next = safeNext(location.search) ?? "/";
    // The picture is another page, not part of this one.
    if (/^\/play\b/.test(next)) location.replace(next);
    else go(next, { replace: true });
  }, [step, settingUp]);

  return (
    <>
      {!auth.value ? <Start /> : step === "setup" || settingUp ? <Setup done={() => setSettingUp(false)} /> : step === "done" ? <Shell /> : <Login />}
      <Toasts />
    </>
  );
}

function Start() {
  if (!authError.value) return <div class="center" role="status" aria-label="Loading"><Spinner /></div>;
  return (
    <main class="center">
      <Empty icon="warning" title="Web Launcher is not answering" action={<Button icon="update" onClick={() => void checkAuth()}>Try again</Button>}>
        {authError.value}
      </Empty>
    </main>
  );
}

const states = { stopped: "Not running", starting: "Starting", running: "Running", stopping: "Closing", crashed: "Crashed" };

function GameState() {
  const now = useNow(10_000);
  const game = status.value?.game;
  if (!game) return null;
  return (
    <span class={`game-state ${connected.value ? game.state : "unknown"}`}>
      <span class="lamp" aria-hidden="true" />
      <span>
        {connected.value ? states[game.state] : "Not connected"}
        {connected.value && game.state === "running" && <small>{duration(now - game.since)}</small>}
      </span>
    </span>
  );
}

export async function signOut() {
  auth.value = await post("/api/auth/logout");
  draft.value = {};
}

function Shell() {
  const route = match(place.value.path);
  const main = useRef<HTMLElement>(null);
  const first = useRef(true);
  const leave = useAction(signOut);
  const key = route.page === "project" ? `project ${route.id}` : route.page;

  useLayoutEffect(() => {
    const heading = main.current?.querySelector("h1");
    document.title = heading && route.page !== "home" ? `${heading.textContent} · Web Launcher` : "Web Launcher";
    // A screen reader reads the new page's name, as it would after a real page load.
    if (!first.current) heading?.focus({ preventScroll: true });
    first.current = false;
    scrollTo(0, place.value.scroll);
  }, [key]);

  useEffect(() => {
    if (leave.error) toast(leave.error, true);
  }, [leave.error]);

  return (
    <div class="shell">
      <a class="skip" href="#main" onClick={(e) => (e.preventDefault(), main.current?.focus())}>Skip to the page</a>
      <aside>
        <Link href="/" class="brand">
          <Logo />
          Web Launcher
        </Link>
        <nav aria-label="Pages">
          {nav.map((item) => (
            <Link key={item.href} href={item.href} aria-current={item.pages.includes(route.page) ? "page" : undefined}>
              <Icon name={item.icon} />
              <span>{item.text}</span>
              {item.href === "/settings" && unsaved.value > 0 && <span class="dot" role="img" aria-label="unsaved changes" title="Unsaved changes" />}
            </Link>
          ))}
        </nav>
        <div class="aside-end">
          <GameState />
          <Button kind="quiet" icon="exit" class="sign-out" pending={leave.pending} onClick={() => void leave.run()}>Sign out</Button>
        </div>
      </aside>
      <div class="content">
        <Banners />
        <main id="main" ref={main} tabIndex={-1} key={key}>
          <Fallback><Body route={route} /></Fallback>
        </main>
      </div>
    </div>
  );
}

/** A page that fails to draw must say so, and leave the rest usable. */
class Fallback extends Component<{ children: ComponentChildren }, { error: unknown }> {
  static override getDerivedStateFromError(error: unknown) {
    return { error };
  }
  override componentDidCatch(error: unknown) {
    console.error(error);
  }
  override render() {
    if (!this.state.error) return this.props.children;
    return (
      <Page title="This page broke">
        <Empty icon="warning" title="Something here could not be shown" action={<Button icon="update" onClick={() => location.reload()}>Reload</Button>}>
          This is a mistake in Web Launcher. The game is not affected. {messageOf(this.state.error)}
        </Empty>
      </Page>
    );
  }
}

function Body({ route }: { route: Route }) {
  switch (route.page) {
    case "home": return <Home />;
    case "mods": return <Mods />;
    case "browse": return <Browse />;
    case "project": return <ProjectPage id={route.id} />;
    case "accounts": return <Accounts />;
    case "settings": return <Settings />;
    case "log": return <Log />;
    case "security": return <Security />;
    case "missing":
      return (
        <Page title="Nothing here">
          <Empty icon="search" title="This page does not exist" action={<Link class="btn primary" href="/">Go to Home</Link>}>The address may be mistyped.</Empty>
        </Page>
      );
  }
}

function Banners() {
  // Short interruptions are not worth a word.
  const [lost, setLost] = useState(false);
  const online = connected.value;
  useEffect(() => {
    if (online) return setLost(false);
    const timer = setTimeout(() => setLost(true), 1200);
    return () => clearTimeout(timer);
  }, [online]);
  const restart = useAction(restartGame);
  const game = status.value?.game.state;

  return (
    <div class="banners" aria-live="polite">
      {lost && (
        <div class="banner lost">
          <Spinner />
          <p><strong>Connection lost.</strong> What you see may be out of date. The game is not affected. Trying again…</p>
          <Button onClick={reconnect}>Try now</Button>
        </div>
      )}
      {!lost && (restarting.value || (status.value?.restartNeeded && (game === "running" || game === "starting"))) && (
        <div class="banner">
          <Icon name="update" />
          <p>
            {restart.error ?? (restarting.value ? <><strong>Restarting the game.</strong> Keep this page open until it is back.</> : <><strong>Restart needed.</strong> Your changes take effect when the game starts again.</>)}
          </p>
          <Button pending={restarting.value} onClick={() => void restart.run()}>Restart game</Button>
        </div>
      )}
    </div>
  );
}

function Toasts() {
  return (
    <div class="toasts" role="status">
      {toasts.value.map((t) => (
        <div class={t.bad ? "toast bad" : "toast"} key={t.id}>
          <Icon name={t.bad ? "warning" : "check"} />
          <p>{t.text}</p>
          <button type="button" class="btn quiet square" aria-label="Dismiss" onClick={() => dismiss(t.id)}><Icon name="close" /></button>
        </div>
      ))}
    </div>
  );
}
