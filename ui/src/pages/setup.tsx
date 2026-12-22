import { useEffect, useRef, useState } from "preact/hooks";
import { post } from "../api.ts";
import { grouped } from "../format.ts";
import { Alert, Button, CodeInput, CopyButton, ErrorText, Field, Password, useFocus } from "../parts.tsx";
import { qr } from "../qr.ts";
import { checkAuth, useAction } from "../state.ts";
import type { Totp } from "../types.ts";
import { Gate } from "./login.tsx";

const kept = "setup-code";
function codeFromLink(): string {
  const found = /^#setup=(.+)$/.exec(location.hash)?.[1];
  if (found) {
    // It must not stay in the address bar, but a reload should not lose it.
    sessionStorage.setItem(kept, decodeURIComponent(found));
    history.replaceState(history.state, "", location.pathname + location.search);
  }
  return sessionStorage.getItem(kept) ?? "";
}

export function Setup({ done }: { done: () => void }) {
  const [code, setCode] = useState(codeFromLink);
  const [fromLink, setFromLink] = useState(code !== "");
  const [password, setPassword] = useState("");
  const [again, setAgain] = useState("");
  const [totp, setTotp] = useState<Totp | null>(null);
  const [recovery, setRecovery] = useState<string[] | null>(null);

  // The link may be opened in a tab that is here already, which does not load the page again.
  useEffect(() => {
    const read = () => {
      const code = codeFromLink();
      setCode(code);
      setFromLink(code !== "");
    };
    addEventListener("hashchange", read);
    return () => removeEventListener("hashchange", read);
  }, []);

  const begin = useAction(async () => {
    if (password.length < 10) throw new Error("Use at least 10 characters for the password.");
    if (password !== again) throw new Error("The two passwords are not the same.");
    setTotp(await post<Totp>("/api/auth/setup/begin", { code: code.trim(), password }));
  });

  if (recovery)
    return (
      <Gate title="Save your recovery codes" step="Step 3 of 3">
        <RecoveryCodes codes={recovery} done={async () => {
          await checkAuth();
          done();
        }} />
      </Gate>
    );
  if (totp)
    return (
      <Gate title="Add an authenticator app" step="Step 2 of 3">
        <AppSetup totp={totp} submit="Continue" back={() => setTotp(null)}
          finish={async (value) => {
            const { recoveryCodes } = await post<{ recoveryCodes: string[] }>("/api/auth/setup/finish", { code: code.trim(), totp: value });
            sessionStorage.removeItem(kept);
            setRecovery(recoveryCodes);
          }} />
      </Gate>
    );
  return (
    <Gate title="Welcome" step="Step 1 of 3">
      <p>Whoever signs in here controls your game and your Minecraft account. Protect it with a password and an authenticator app.</p>
      <form onSubmit={(e) => (e.preventDefault(), void begin.run())}>
        <input class="sr" tabIndex={-1} aria-hidden="true" autocomplete="username" value="owner" readOnly />
        {fromLink ? (
          <p class="taken">Setup code taken from your link. <button type="button" class="text-button" onClick={() => setFromLink(false)}>Change</button></p>
        ) : (
          <Field label="Setup code" hint="Web Launcher prints it on the server when it starts. It shows that the server is yours.">
            {(ids) => <input {...ids} ref={useFocus()} class="mono" value={code} required autocomplete="off" autocapitalize="none" spellcheck={false} onInput={(e) => setCode(e.currentTarget.value)} />}
          </Field>
        )}
        <Password label="New password" value={password} onInput={setPassword} hint="At least 10 characters. A few random words are good." fresh autoFocus={fromLink} />
        <Password label="Password again" value={again} onInput={setAgain} fresh />
        <ErrorText>{begin.error}</ErrorText>
        <Button type="submit" kind="primary" pending={begin.pending}>Continue</Button>
      </form>
    </Gate>
  );
}

export function QrCode({ text }: { text: string }) {
  const grid = qr(text);
  const size = grid.length + 8;
  const path = grid.flatMap((row, y) => row.map((dark, x) => (dark ? `M${x + 4} ${y + 4}h1v1h-1z` : ""))).join("");
  return (
    <svg class="qr" viewBox={`0 0 ${size} ${size}`} shape-rendering="crispEdges" role="img" aria-label="QR code for your authenticator app. The key below holds the same.">
      <path class="qr-light" d={`M0 0h${size}v${size}H0z`} />
      <path class="qr-dark" d={path} />
    </svg>
  );
}

/** Shows the secret and asks for the first code. Security uses it too, and asks for the password as well. */
export function AppSetup({ totp, finish, submit, back, needPassword }: { totp: Totp; finish: (code: string, password: string) => Promise<unknown>; submit: string; back: () => void; needPassword?: boolean }) {
  const [code, setCode] = useState("");
  const [password, setPassword] = useState("");
  const send = useAction(finish);
  return (
    <div class="stack">
      <p>Scan this with an authenticator app, such as Aegis, Google Authenticator or your password manager.</p>
      <QrCode text={totp.totpUri} />
      <div class="secret">
        <div>
          <span class="note">Or type this key into the app</span>
          <code>{grouped(totp.totpSecret)}</code>
        </div>
        <CopyButton text={totp.totpSecret} />
      </div>
      <a class="same-device" href={totp.totpUri}>Open in an app on this device</a>
      <form onSubmit={(e) => (e.preventDefault(), void send.run(code, password))}>
        <CodeInput label="Code from the app" value={code} onInput={setCode} hint="It changes every 30 seconds." />
        {needPassword && <Password label="Your password" value={password} onInput={setPassword} />}
        <ErrorText>{send.error}</ErrorText>
        <div class="actions end">
          <Button onClick={back}>Back</Button>
          <Button type="submit" kind="primary" pending={send.pending}>{submit}</Button>
        </div>
      </form>
    </div>
  );
}

export function RecoveryCodes({ codes, done }: { codes: string[]; done: () => void | Promise<void> }) {
  const [saved, setSaved] = useState(false);
  const heading = useRef<HTMLParagraphElement>(null);
  useEffect(() => heading.current?.focus(), []);
  useEffect(() => {
    const warn = (e: BeforeUnloadEvent) => e.preventDefault();
    addEventListener("beforeunload", warn);
    return () => removeEventListener("beforeunload", warn);
  }, []);
  const text = `Web Launcher recovery codes for ${location.host}\nEach code works once, in place of a code from your app.\n\n${codes.join("\n")}\n`;
  const download = () => {
    const url = URL.createObjectURL(new Blob([text], { type: "text/plain" }));
    const a = Object.assign(document.createElement("a"), { href: url, download: "web-launcher-recovery-codes.txt" });
    a.click();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  };
  return (
    <div class="stack">
      <p ref={heading} tabIndex={-1}>If you lose your phone, one of these codes gets you in instead. Each works once.</p>
      <ul class="codes" aria-label="Recovery codes">
        {codes.map((c) => <li key={c}><code>{c}</code></li>)}
      </ul>
      <div class="actions">
        <CopyButton text={text} label="Copy all" />
        <Button icon="download" onClick={download}>Download</Button>
      </div>
      <Alert kind="warn">They are shown only now. Keep them somewhere other than your phone, for example in a password manager.</Alert>
      <label class="check"><input type="checkbox" checked={saved} onChange={(e) => setSaved(e.currentTarget.checked)} /> I have saved these codes</label>
      <div><Button kind="primary" disabled={!saved} onClick={() => void done()}>Finish</Button></div>
    </div>
  );
}
