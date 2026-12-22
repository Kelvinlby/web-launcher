import { useEffect, useId, useLayoutEffect, useRef, useState } from "preact/hooks";
import { Icon } from "./icons.tsx";
import { placed, press, type Choice, type Step } from "./listbox.ts";

type Props = {
  choices: Choice[];
  value: string;
  onChange: (value: string) => void;
  /** Shown while no choice has this value. */
  placeholder?: string;
  disabled?: boolean;
  pending?: boolean;
  class?: string;
  id?: string;
  "aria-label"?: string;
  "aria-describedby"?: string;
  "aria-invalid"?: boolean;
};

// Cuts an entry in half, which tells that there is more.
const tallest = 392;

/** One choice from a list. The focus stays on the button, and the list is drawn above everything, so nothing cuts it off. */
export function Select({ choices, value, onChange, placeholder = "Choose", disabled, pending, class: extra = "", ...rest }: Props) {
  const own = useId();
  const id = rest.id ?? own;
  const button = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const typing = useRef({ text: "", timer: 0 });
  // Where the pointer last was: a list that scrolls under a resting pointer must not move the choice.
  const pointer = useRef("");
  const [open, setOpen] = useState(false);
  const [active, setActive] = useState(-1);
  const selected = choices.findIndex((c) => c.value === value);
  const shown = open && !disabled && !pending;

  const forget = () => {
    clearTimeout(typing.current.timer);
    typing.current.text = "";
  };
  const close = () => {
    forget();
    setOpen(false);
  };
  const choose = (n: number) => {
    close();
    const choice = choices[n];
    if (choice && choice.value !== value) onChange(choice.value);
  };
  const follow = (step: Step) => {
    if (step.choose) return choose(step.active);
    if (!step.open) return close();
    forget();
    if (step.typed) {
      typing.current.text = step.typed;
      typing.current.timer = window.setTimeout(forget, 600);
    }
    setActive(step.active);
    setOpen(true);
  };

  useEffect(() => forget, []);
  useLayoutEffect(() => {
    if (!shown) return;
    const el = list.current!;
    const place = () => {
      const at = button.current!.getBoundingClientRect();
      if (at.bottom < 0 || at.top > innerHeight) return close();
      const kept = el.scrollTop;
      el.style.width = el.style.height = "auto";
      const height = Math.min(el.offsetHeight, tallest);
      const view = { width: document.documentElement.clientWidth, height: innerHeight };
      const width = Math.ceil(el.getBoundingClientRect().width);
      let to = placed(at, { width, height }, view);
      el.style.height = `${to.height}px`;
      // A scrollbar takes its room from the entries.
      const bar = el.offsetWidth - el.clientWidth - 2 * el.clientLeft;
      if (bar > 0) to = placed(at, { width: width + bar, height }, view);
      for (const side of ["top", "left", "width", "height"] as const) el.style[side] = `${to[side]}px`;
      el.dataset.up = String(to.up);
      el.scrollTop = kept;
    };
    el.showPopover?.();
    place();
    const scrolled = (e: Event) => e.target !== el && place();
    const outside = (e: Event) => !el.contains(e.target as Node) && !button.current!.contains(e.target as Node) && close();
    addEventListener("scroll", scrolled, true);
    addEventListener("resize", place);
    addEventListener("pointerdown", outside, true);
    return () => {
      el.hidePopover?.();
      removeEventListener("scroll", scrolled, true);
      removeEventListener("resize", place);
      removeEventListener("pointerdown", outside, true);
    };
  }, [shown]);
  useLayoutEffect(() => {
    const el = list.current;
    const entry = el?.children[active] as HTMLElement | undefined;
    if (!shown || !el || !entry) return;
    const room = 6;
    if (entry.offsetTop < el.scrollTop + room) el.scrollTop = entry.offsetTop - room;
    else if (entry.offsetTop + entry.offsetHeight > el.scrollTop + el.clientHeight - room) el.scrollTop = entry.offsetTop + entry.offsetHeight - el.clientHeight + room;
  }, [shown, active]);

  return (
    <div class={`select ${extra}`}>
      <button {...rest} ref={button} id={id} type="button" role="combobox" aria-haspopup="listbox" aria-expanded={shown} aria-controls={`${id}-list`}
        aria-activedescendant={shown && active >= 0 ? `${id}-${active}` : undefined}
        disabled={disabled} aria-disabled={pending || undefined} aria-busy={pending || undefined}
        onBlur={close}
        onClick={() => {
          if (pending) return;
          // Safari does not focus a button that is clicked.
          button.current!.focus();
          if (shown) close();
          else follow({ open: true, active: Math.max(0, selected) });
        }}
        onKeyDown={(e) => {
          if (pending) return;
          const step = press(e, { open: shown, active }, choices.map((c) => c.label), selected, typing.current.text);
          if (!step) return;
          if (e.key !== "Tab") e.preventDefault();
          follow(step);
        }}>
        <span class="select-value">
          <span class={selected < 0 ? "none" : undefined}>{choices[selected]?.label ?? placeholder}</span>
          {/* As wide as the longest entry, so that choosing moves nothing. */}
          <span class="select-size" aria-hidden="true">{choices.map((c) => <span key={c.value}>{c.label}</span>)}</span>
        </span>
        {pending ? <span class="spinner" aria-hidden="true" /> : <Icon name="chevron" />}
      </button>
      {/* Always there, because aria-controls names it. */}
      <div ref={list} id={`${id}-list`} class="options" role="listbox" aria-label={rest["aria-label"] ?? "Choices"} popover="manual" hidden={!shown} onMouseDown={(e) => e.preventDefault()}>
        {shown && choices.map((c, i) => (
          <div key={c.value} id={`${id}-${i}`} role="option" class={i === active ? "option active" : "option"} aria-selected={i === selected}
            onClick={() => choose(i)}
            onPointerMove={(e) => {
              const at = `${e.clientX},${e.clientY}`;
              if (at !== pointer.current) setActive(i);
              pointer.current = at;
            }}>
            <span>{c.label}{c.note && <small> {c.note}</small>}</span>
            <Icon name="check" />
          </div>
        ))}
      </div>
    </div>
  );
}
