import type { ComponentChildren } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import { ApiError, post } from "../api.ts";
import { Logo } from "../icons.tsx";
import { Button, CodeInput, ErrorText, Field, Password, useFocus } from "../parts.tsx";
import { auth, useAction } from "../state.ts";
import type { AuthState } from "../types.ts";
import { passkeyProblem, usePasskey } from "../webauthn.ts";

export function Gate({ title, children, step }: { title: string; children: ComponentChildren; step?: string }) {
  const heading = useRef<HTMLHeadingElement>(null);
  useEffect(() => {
    document.title = `${title} · Web Launcher`;
    // The next step replaced what had the focus.
    if (document.activeElement === document.body) heading.current?.focus();
  }, [title]);
  return (
    <main class="gate">
      <div class="gate-box">
        <p class="brand"><Logo /> Web Launcher</p>
        {step && <p class="gate-step">{step}</p>}
        <h1 ref={heading} tabIndex={-1}>{title}</h1>
        {children}
      </div>
    </main>
  );
}

/** Seconds left of a 429, so that the button says when to try again. */
function useWait(error: unknown): number {
  const [left, setLeft] = useState(0);
  useEffect(() => {
    if (!(error instanceof ApiError) || !error.retryAfter) return setLeft(0);
    const until = Date.now() + error.retryAfter * 1000;
    const tick = () => setLeft(Math.max(0, Math.ceil((until - Date.now()) / 1000)));
    tick();
    const timer = setInterval(tick, 500);
    return () => clearInterval(timer);
  }, [error]);
  return left;
}

export function Login() {
  return auth.value?.step === "second" ? <Second methods={auth.value.methods} /> : <First />;
}

function First() {
  const [password, setPassword] = useState("");
  const enter = useAction(async () => (auth.value = await post<AuthState>("/api/auth/password", { password })));
  const wait = useWait(enter.raw);
  return (
    <Gate title="Sign in">
      <form onSubmit={(e) => (e.preventDefault(), wait || void enter.run())}>
        {/* Password managers file a password under a name. */}
        <input class="sr" tabIndex={-1} aria-hidden="true" autocomplete="username" value="owner" readOnly />
        <Password label="Password" value={password} onInput={setPassword} autoFocus />
        <ErrorText>{enter.error}</ErrorText>
        <Button type="submit" kind="primary" pending={enter.pending} disabled={wait > 0}>{wait ? `Wait ${wait} s` : "Continue"}</Button>
      </form>
      <details class="help">
        <summary>Forgot your password?</summary>
        <p>On the server, run <code>weblauncher reset-login</code>, then set up a new login. Your worlds, mods and accounts stay.</p>
      </details>
    </Gate>
  );
}

function Second({ methods }: { methods: AuthState["methods"] }) {
  const canPasskey = methods.includes("passkey") && !passkeyProblem();
  const [way, setWay] = useState<"passkey" | "totp" | "recovery">(canPasskey ? "passkey" : "totp");
  const [code, setCode] = useState("");
  const change = (to: typeof way) => {
    setWay(to);
    setCode("");
    enter.clear();
    passkey.clear();
  };
  const enter = useAction(async (value: string) => {
    try {
      auth.value = await post<AuthState>("/api/auth/totp", { code: value });
    } catch (error) {
      setCode("");
      throw error;
    }
  });
  const passkey = useAction(async () => {
    const credential = await usePasskey(await post("/api/auth/passkey/begin"));
    auth.value = await post<AuthState>("/api/auth/passkey/finish", credential);
  });
  const wait = useWait(way === "passkey" ? passkey.raw : enter.raw);
  const recovery = useFocus(false);
  useEffect(() => {
    if (way === "recovery") recovery.current?.focus();
  }, [way]);

  return (
    <Gate title="Confirm it's you" step="Password accepted">
      {way === "passkey" ? (
        <div class="stack">
          <p>Use the passkey saved on this device, your phone or a security key.</p>
          <ErrorText>{passkey.error}</ErrorText>
          <Button kind="primary" icon="key" pending={passkey.pending} disabled={wait > 0} onClick={() => void passkey.run()}>{wait ? `Wait ${wait} s` : "Use a passkey"}</Button>
        </div>
      ) : (
        <form onSubmit={(e) => (e.preventDefault(), wait || void enter.run(code))}>
          {way === "totp" ? (
            <CodeInput key="totp" value={code} autoFocus hint="From your authenticator app."
              onInput={(value) => {
                setCode(value);
                if (value.length === 6 && !wait) void enter.run(value);
              }} />
          ) : (
            <Field label="Recovery code" hint="Each code works once.">
              {(ids) => <input {...ids} ref={recovery} class="code small" value={code} required autocomplete="off" autocapitalize="none" spellcheck={false} placeholder="xxxx-xxxx" onInput={(e) => setCode(e.currentTarget.value.trim())} />}
            </Field>
          )}
          <ErrorText>{enter.error}</ErrorText>
          <Button type="submit" kind="primary" pending={enter.pending} disabled={wait > 0}>{wait ? `Wait ${wait} s` : "Sign in"}</Button>
        </form>
      )}
      <div class="other-ways">
        {canPasskey && way !== "passkey" && <Button kind="quiet" onClick={() => change("passkey")}>Use a passkey</Button>}
        {way !== "totp" && <Button kind="quiet" onClick={() => change("totp")}>Use a code from your app</Button>}
        {way !== "recovery" && <Button kind="quiet" onClick={() => change("recovery")}>Use a recovery code</Button>}
        <Button kind="quiet" onClick={async () => (auth.value = await post<AuthState>("/api/auth/logout"))}>Start over</Button>
      </div>
      {methods.includes("passkey") && passkeyProblem() && <p class="note">Your passkeys cannot be used here. {passkeyProblem()}</p>}
    </Gate>
  );
}
