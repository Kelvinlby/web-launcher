import type { AnchorHTMLAttributes, ButtonHTMLAttributes, ComponentChildren } from "preact";
import { useEffect, useId, useRef, useState } from "preact/hooks";
import { Icon, type IconName } from "./icons.tsx";
import { go } from "./router.ts";
import { copy, toast, useAction } from "./state.ts";

export function Link({ href, ...rest }: AnchorHTMLAttributes<HTMLAnchorElement> & { href: string }) {
  const click = (e: MouseEvent) => {
    if (e.button || e.ctrlKey || e.metaKey || e.shiftKey || e.altKey) return;
    e.preventDefault();
    go(href);
  };
  return <a href={href} onClick={click} {...rest} />;
}

type ButtonProps = Omit<ButtonHTMLAttributes<HTMLButtonElement>, "icon" | "kind"> & {
  kind?: "primary" | "danger" | "quiet";
  icon?: IconName;
  pending?: boolean;
};
export function Button({ kind, icon, pending, children, class: extra = "", type = "button", disabled, onClick, ...rest }: ButtonProps) {
  // aria-disabled while it works, because a button that turns disabled loses the keyboard focus.
  return (
    <button type={type} class={`btn ${kind ?? ""} ${extra}`} disabled={disabled} aria-disabled={pending || undefined} aria-busy={pending || undefined}
      onClick={(e) => (pending ? e.preventDefault() : onClick?.(e))} {...rest}>
      {pending ? <Spinner /> : icon && <Icon name={icon} />}
      {children}
    </button>
  );
}

export const Spinner = () => <span class="spinner" aria-hidden="true" />;

export function Alert({ kind = "bad", title, children }: { kind?: "bad" | "warn" | "info"; title?: string; children: ComponentChildren }) {
  return (
    <div class={`alert ${kind}`} role={kind === "bad" ? "alert" : undefined}>
      <Icon name={kind === "info" ? "info" : "warning"} />
      <div>
        {title && <strong>{title}</strong>}
        <div>{children}</div>
      </div>
    </div>
  );
}
export const ErrorText = ({ children }: { children: string | null }) => (children ? <Alert>{children}</Alert> : null);

export function CopyButton({ text, label = "Copy", kind }: { text: string; label?: string; kind?: "quiet" }) {
  const [done, setDone] = useState(false);
  useEffect(() => {
    if (!done) return;
    const timer = setTimeout(() => setDone(false), 2000);
    return () => clearTimeout(timer);
  }, [done]);
  const run = () => copy(text).then(() => setDone(true), (e: Error) => toast(e.message, true));
  return (
    <Button kind={kind} icon={done ? "check" : "copy"} onClick={run}>
      <span aria-live="polite">{done ? "Copied" : label}</span>
    </Button>
  );
}

export function Page({ title, lead, actions, children, back }: { title: string; lead?: ComponentChildren; actions?: ComponentChildren; children: ComponentChildren; back?: { href: string; text: string } }) {
  return (
    <div class="page">
      {back && (
        <Link class="back" href={back.href}>
          <Icon name="back" /> {back.text}
        </Link>
      )}
      <header class="page-head">
        <div>
          <h1 tabIndex={-1}>{title}</h1>
          {lead && <p class="lead">{lead}</p>}
        </div>
        {actions && <div class="actions">{actions}</div>}
      </header>
      {children}
    </div>
  );
}

export function Section({ title, note, children, actions }: { title: string; note?: ComponentChildren; children: ComponentChildren; actions?: ComponentChildren }) {
  const id = useId();
  return (
    <section class="section" aria-labelledby={id}>
      <div class="section-head">
        <div>
          <h2 id={id}>{title}</h2>
          {note && <p class="note">{note}</p>}
        </div>
        {actions && <div class="actions">{actions}</div>}
      </div>
      {children}
    </section>
  );
}

export function Empty({ icon, title, children, action }: { icon: IconName; title: string; children?: ComponentChildren; action?: ComponentChildren }) {
  return (
    <div class="empty">
      <Icon name={icon} />
      <h3>{title}</h3>
      {children && <p>{children}</p>}
      {action && <div class="actions">{action}</div>}
    </div>
  );
}

/** What a page shows before its data came: rows in the shape of a list, or why there are none. */
export function Loading({ error, retry, rows = 4 }: { error: string | null; retry: () => void; rows?: number }) {
  if (error)
    return (
      <Empty icon="warning" title="This did not load" action={<Button icon="update" onClick={retry}>Try again</Button>}>
        {error}
      </Empty>
    );
  return (
    <div class="list skeleton" role="status" aria-label="Loading">
      {Array.from({ length: rows }, (_, i) => (
        <div class="row" key={i}>
          <span class="tile" />
          <span class="bone" />
        </div>
      ))}
    </div>
  );
}

export function Field({ label, hint, error, children }: { label: string; hint?: ComponentChildren; error?: string | null; children: (ids: { id: string; "aria-describedby": string; "aria-invalid": boolean }) => ComponentChildren }) {
  const id = useId();
  // What the browser would say in a bubble of its own when the form is sent.
  const [refused, setRefused] = useState<string | null>(null);
  const wrong = error || refused;
  const refuse = (e: Event) => {
    const input = e.target as HTMLInputElement;
    e.preventDefault();
    setRefused(input.validity.valueMissing ? "Fill this in." : input.title ? `${input.title}.` : input.validationMessage);
    if (input.form?.querySelector("input:invalid") === input) input.focus();
  };
  return (
    <div class="field" onInvalidCapture={refuse} onInput={() => refused && setRefused(null)}>
      <label for={id}>{label}</label>
      {children({ id, "aria-describedby": `${id}-hint`, "aria-invalid": !!wrong })}
      <p id={`${id}-hint`} class={wrong ? "hint bad" : "hint"}>
        {wrong || hint}
      </p>
    </div>
  );
}

/** A search with our own button to empty it. */
export function SearchField({ label, value, onInput }: { label: string; value: string; onInput: (v: string) => void }) {
  const input = useRef<HTMLInputElement>(null);
  return (
    <div class="search">
      <Icon name="search" />
      <input ref={input} type="search" aria-label={label} placeholder={label} value={value} onInput={(e) => onInput(e.currentTarget.value)} />
      {value && (
        <button type="button" aria-label="Clear the search" onClick={() => {
          onInput("");
          input.current!.focus();
        }}>
          <Icon name="close" />
        </button>
      )}
    </div>
  );
}

export function Password({ label, value, onInput, hint, error, fresh, autoFocus }: { label: string; value: string; onInput: (v: string) => void; hint?: string; error?: string | null; fresh?: boolean; autoFocus?: boolean }) {
  const [shown, setShown] = useState(false);
  return (
    <Field label={label} hint={hint} error={error}>
      {(ids) => (
        <div class="joined">
          <input {...ids} ref={useFocus(autoFocus)} type={(shown ? "text" : "password") as "password"} value={value} required autocomplete={fresh ? "new-password" : "current-password"} onInput={(e) => onInput(e.currentTarget.value)} />
          <button type="button" class="btn" aria-pressed={shown} aria-label="Show password" onClick={() => setShown(!shown)}>
            {shown ? "Hide" : "Show"}
          </button>
        </div>
      )}
    </Field>
  );
}

export function CodeInput({ value, onInput, label = "6-digit code", hint, autoFocus }: { value: string; onInput: (v: string) => void; label?: string; hint?: ComponentChildren; autoFocus?: boolean }) {
  return (
    <Field label={label} hint={hint}>
      {(ids) => (
        <input {...ids} ref={useFocus(autoFocus)} class="code" value={value} required inputMode="numeric" autocomplete="one-time-code" pattern="[0-9]{6}" maxLength={7} title="Six digits"
          onInput={(e) => onInput((e.currentTarget.value = e.currentTarget.value.replace(/\D/g, "").slice(0, 6)))} />
      )}
    </Field>
  );
}

export function useFocus(wanted = true) {
  const ref = useRef<any>(null);
  useEffect(() => {
    if (wanted) ref.current?.focus();
  }, []);
  return ref;
}

export function Switch({ checked, onChange, label, pending }: { checked: boolean; onChange: (on: boolean) => void; label: string; pending?: boolean }) {
  return (
    <input type="checkbox" role="switch" class="switch" checked={checked} aria-label={label} aria-busy={pending || undefined}
      onClick={(e) => {
        // The server decides what it shows.
        e.preventDefault();
        if (!pending) onChange(!checked);
      }} />
  );
}

/** Without onClose, only what is inside can close it. */
export function Dialog({ title, onClose, children }: { title: string; onClose?: () => void; children: ComponentChildren }) {
  const ref = useRef<HTMLDialogElement>(null);
  const id = useId();
  useEffect(() => {
    const before = document.activeElement as HTMLElement | null;
    ref.current!.showModal();
    return () => before?.focus();
  }, []);
  return (
    <dialog ref={ref} aria-labelledby={id}
      onCancel={(e) => {
        e.preventDefault();
        onClose?.();
      }}
      onMouseDown={(e) => e.target === ref.current && onClose?.()}>
      <div class="dialog">
        <header>
          <h2 id={id}>{title}</h2>
          {onClose && (
            <button type="button" class="btn quiet square" aria-label="Close" onClick={onClose}>
              <Icon name="close" />
            </button>
          )}
        </header>
        {children}
      </div>
    </dialog>
  );
}

export function Confirm({ title, children, yes, danger, action, onClose }: { title: string; children: ComponentChildren; yes: string; danger?: boolean; action: () => Promise<unknown>; onClose: () => void }) {
  const run = useAction(action);
  return (
    <Dialog title={title} onClose={onClose}>
      <div class="stack">{children}</div>
      <ErrorText>{run.error}</ErrorText>
      <footer>
        <Button onClick={onClose}>Cancel</Button>
        <Button kind={danger ? "danger" : "primary"} pending={run.pending} onClick={async () => (await run.run()) && onClose()}>
          {yes}
        </Button>
      </footer>
    </Dialog>
  );
}

export function Meter({ value, max, label }: { value: number; max: number; label: string }) {
  const part = max > 0 ? Math.min(1, value / max) : 0;
  return (
    <div class="meter" role="meter" aria-label={label} aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round(part * 100)}>
      <span style={{ transform: `scaleX(${part})` }} />
    </div>
  );
}

export function Progress({ part, label }: { part: number | null; label: string }) {
  return (
    <div class={part === null ? "progress unknown" : "progress"} role="progressbar" aria-label={label} aria-valuemin={0} aria-valuemax={100}
      aria-valuenow={part === null ? undefined : Math.floor(part * 100)}>
      <span style={part === null ? {} : { transform: `scaleX(${part})` }} />
    </div>
  );
}

/** An icon, or the first letter where there is none. */
export function Tile({ name, icon, big }: { name: string; icon?: string | null; big?: boolean }) {
  const [failed, setFailed] = useState(false);
  let hue = 0;
  for (const c of name) hue = (hue * 31 + c.codePointAt(0)!) % 6;
  return (
    <span class={`tile hue${hue} ${big ? "big" : ""}`} aria-hidden="true">
      {icon && !failed ? <img src={icon} alt="" loading="lazy" onError={() => setFailed(true)} /> : [...name.trim()][0]?.toUpperCase() ?? "?"}
    </span>
  );
}

/** Now, ticking, for ages and countdowns. */
export function useNow(every = 1000): number {
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), every);
    return () => clearInterval(timer);
  }, [every]);
  return now;
}
