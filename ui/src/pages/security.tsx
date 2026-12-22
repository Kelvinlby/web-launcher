import { useState } from "preact/hooks";
import { del, post } from "../api.ts";
import { signOut } from "../app.tsx";
import { ago } from "../format.ts";
import { Icon } from "../icons.tsx";
import { Alert, Button, Confirm, Dialog, Empty, ErrorText, Field, Loading, Page, Password, Section, useFocus } from "../parts.tsx";
import { security, toast, useAction, useResource } from "../state.ts";
import type { Security as Data, Totp } from "../types.ts";
import { createPasskey, passkeyProblem } from "../webauthn.ts";
import { AppSetup, RecoveryCodes } from "./setup.tsx";

type Open = "passkey" | "password" | "app" | "recovery" | { passkey: Data["passkeys"][number] } | { session: Data["sessions"][number] } | null;

export function Security() {
  const data = useResource(security);
  const [open, setOpen] = useState<Open>(null);
  const close = () => setOpen(null);
  const leave = useAction(signOut);
  if (!data) return <Page title="Security"><Loading error={security.error.value} retry={() => void security.load()} /></Page>;
  const problem = passkeyProblem();
  const few = data.recoveryCodesLeft <= 3;

  return (
    <Page title="Security" lead="Signing in takes your password, and then a passkey or a code." actions={<Button class="phone-only" icon="exit" pending={leave.pending} onClick={() => void leave.run()}>Sign out</Button>}>
      <Section title="Passkeys" note="Sign in with your fingerprint, face or a security key in place of a code. Each works only at the address where you added it."
        actions={<Button icon="plus" disabled={!!problem} onClick={() => setOpen("passkey")}>Add a passkey</Button>}>
        {problem && <Alert kind="info">You cannot add one here. {problem}</Alert>}
        {data.passkeys.length ? (
          <ul class="list">
            {data.passkeys.map((p) => (
              <li class="row" key={p.id}>
                <span class="tile plain"><Icon name="key" /></span>
                <div class="row-main"><strong>{p.name}</strong><small>{p.domain && p.domain !== location.hostname ? `Only for ${p.domain}. ` : ""}Added {ago(p.created)}. {p.lastUsed ? `Last used ${ago(p.lastUsed)}` : "Never used"}</small></div>
                <div class="row-end"><Button aria-label={`Remove ${p.name}`} onClick={() => setOpen({ passkey: p })}>Remove</Button></div>
              </li>
            ))}
          </ul>
        ) : !problem && <Empty icon="key" title="No passkeys">They are quicker than codes, and nobody can trick you out of them.</Empty>}
      </Section>

      <Section title="Signed in" note="Browsers that can use Web Launcher now. End any you do not know, and change your password.">
        <ul class="list">
          {[...data.sessions].sort((a, b) => Number(b.current) - Number(a.current) || b.lastUsed - a.lastUsed).map((s) => (
            <li class="row" key={s.id}>
              <span class="tile plain"><Icon name="device" /></span>
              <div class="row-main"><strong>{s.browser}</strong><small>{s.current ? "This browser" : `Last used ${ago(s.lastUsed)}`}. Signed in {ago(s.created)}</small></div>
              <div class="row-end">{s.current ? <span class="installed"><Icon name="check" /> This one</span> : <Button aria-label={`End the session of ${s.browser}`} onClick={() => setOpen({ session: s })}>End</Button>}</div>
            </li>
          ))}
        </ul>
      </Section>

      <Section title="Password and codes">
        <ul class="list">
          <li class="row"><div class="row-main"><strong>Password</strong><small>Changing it signs out every other browser</small></div><div class="row-end"><Button onClick={() => setOpen("password")}>Change</Button></div></li>
          <li class="row"><div class="row-main"><strong>Authenticator app</strong><small>Move to a new phone or another app</small></div><div class="row-end"><Button onClick={() => setOpen("app")}>Change</Button></div></li>
          <li class="row">
            <div class="row-main"><strong>Recovery codes</strong>{few ? <span class="problem"><Icon name="warning" /> {data.recoveryCodesLeft === 0 ? "None left. Make new ones now" : `Only ${data.recoveryCodesLeft} left`}</span> : <small>{data.recoveryCodesLeft} left</small>}</div>
            <div class="row-end"><Button onClick={() => setOpen("recovery")}>Make new ones</Button></div>
          </li>
        </ul>
      </Section>
      <ErrorText>{leave.error}</ErrorText>

      {open === "passkey" && <AddPasskey onClose={close} />}
      {open === "password" && <ChangePassword onClose={close} />}
      {open === "app" && <ChangeApp onClose={close} />}
      {open === "recovery" && <NewCodes onClose={close} />}
      {open && typeof open === "object" && "passkey" in open && (
        <Confirm title={`Remove ${open.passkey.name}?`} yes="Remove" danger onClose={close} action={async () => {
          await del(`/api/auth/passkeys/${encodeURIComponent(open.passkey.id)}`);
          await security.load();
          toast("Passkey removed.");
        }}>
          <p>It can no longer sign in here. Your device may go on offering it until you delete it there too.</p>
        </Confirm>
      )}
      {open && typeof open === "object" && "session" in open && (
        <Confirm title="End this session?" yes="End session" danger onClose={close} action={async () => {
          await del(`/api/auth/sessions/${encodeURIComponent(open.session.id)}`);
          await security.load();
          toast("Session ended.");
        }}>
          <p>{open.session.browser} has to sign in again.</p>
        </Confirm>
      )}
    </Page>
  );
}

function AddPasskey({ onClose }: { onClose: () => void }) {
  const [name, setName] = useState("");
  const add = useAction(async () => {
    const credential = await createPasskey(await post("/api/auth/passkeys/begin"));
    await post("/api/auth/passkeys/finish", { name: name.trim(), credential });
    await security.load();
    toast(`${name.trim()} can sign in now.`);
    onClose();
  });
  return (
    <Dialog title="Add a passkey" onClose={onClose}>
      <form class="stack" onSubmit={(e) => (e.preventDefault(), void add.run())}>
        <Field label="Name" hint="So that you recognise it later. For example: My phone.">
          {(ids) => <input {...ids} ref={useFocus()} value={name} required maxLength={60} pattern=".*\S.*" autocomplete="off" onInput={(e) => setName(e.currentTarget.value)} />}
        </Field>
        <ErrorText>{add.error}</ErrorText>
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="primary" icon="key" pending={add.pending}>Continue</Button></footer>
      </form>
    </Dialog>
  );
}

function ChangePassword({ onClose }: { onClose: () => void }) {
  const [current, setCurrent] = useState("");
  const [next, setNext] = useState("");
  const [again, setAgain] = useState("");
  const change = useAction(async () => {
    if (next.length < 10) throw new Error("Use at least 10 characters for the new password.");
    if (next !== again) throw new Error("The two new passwords are not the same.");
    await post("/api/auth/password/change", { current, next });
    await security.load();
    toast("Password changed. Other browsers are signed out.");
    onClose();
  });
  return (
    <Dialog title="Change password" onClose={onClose}>
      <form class="stack" onSubmit={(e) => (e.preventDefault(), void change.run())}>
        <input class="sr" tabIndex={-1} aria-hidden="true" autocomplete="username" value="owner" readOnly />
        <Password label="Current password" value={current} onInput={setCurrent} autoFocus />
        <Password label="New password" value={next} onInput={setNext} hint="At least 10 characters." fresh />
        <Password label="New password again" value={again} onInput={setAgain} fresh />
        <ErrorText>{change.error}</ErrorText>
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="primary" pending={change.pending}>Change password</Button></footer>
      </form>
    </Dialog>
  );
}

function ChangeApp({ onClose }: { onClose: () => void }) {
  const [totp, setTotp] = useState<Totp | null>(null);
  const begin = useAction(async () => setTotp(await post<Totp>("/api/auth/totp/begin")));
  return (
    <Dialog title="Change authenticator app" onClose={onClose}>
      {totp ? (
        <AppSetup totp={totp} needPassword submit="Use this app" back={onClose} finish={async (code, password) => {
          await post("/api/auth/totp/finish", { password, totp: code });
          toast("Codes now come from the new app.");
          onClose();
        }} />
      ) : (
        <>
          <p>You get a new QR code to scan. The old app keeps working until the new one is confirmed.</p>
          <ErrorText>{begin.error}</ErrorText>
          <footer><Button onClick={onClose}>Cancel</Button><Button kind="primary" pending={begin.pending} onClick={() => void begin.run()}>Show the QR code</Button></footer>
        </>
      )}
    </Dialog>
  );
}

function NewCodes({ onClose }: { onClose: () => void }) {
  const [password, setPassword] = useState("");
  const [codes, setCodes] = useState<string[] | null>(null);
  const make = useAction(async () => {
    const answer = await post<{ recoveryCodes: string[] } | string[]>("/api/auth/recovery", { password });
    setCodes(Array.isArray(answer) ? answer : answer.recoveryCodes);
    await security.load();
  });
  // The old codes are gone by now, so closing by accident would leave none.
  if (codes) return <Dialog title="Your new recovery codes"><RecoveryCodes codes={codes} done={onClose} /></Dialog>;
  return (
    <Dialog title="Make new recovery codes" onClose={onClose}>
      <form class="stack" onSubmit={(e) => (e.preventDefault(), void make.run())}>
        <p>The old codes stop working at once.</p>
        <Password label="Your password" value={password} onInput={setPassword} autoFocus />
        <ErrorText>{make.error}</ErrorText>
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="primary" pending={make.pending}>Make new codes</Button></footer>
      </form>
    </Dialog>
  );
}
