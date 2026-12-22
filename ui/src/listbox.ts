/** The keyboard and the placing of the Select, apart from the page so that they can be tested. */

export type Choice = { value: string; label: string; note?: string };
/** `active` is the entry the keyboard is at. -1 when there is none. */
export type At = { open: boolean; active: number };
export type Step = At & { choose?: boolean; typed?: string };
type Key = { key: string; altKey?: boolean; ctrlKey?: boolean; metaKey?: boolean };

/**
 * What a key does, after the select-only combobox of the ARIA Authoring Practices. Null when the key is not ours.
 * `typed` holds the letters typed so far, `labels` the entries, `selected` the chosen one.
 */
export function press({ key, altKey, ctrlKey, metaKey }: Key, at: At, labels: string[], selected: number, typed = ""): Step | null {
  if (ctrlKey || metaKey) return null;
  const last = labels.length - 1;
  const start = Math.max(0, selected);
  const to = (active: number): Step => ({ open: true, active: Math.max(0, Math.min(last, active)) });

  if (key.length === 1 && !altKey && (key !== " " || typed)) {
    const text = typed + key;
    const found = search(labels, text, at.open ? at.active : selected);
    return { open: true, active: found < 0 ? (at.open ? at.active : start) : found, typed: text };
  }
  if (!at.open) {
    if (key === "ArrowDown" || key === "ArrowUp" || key === "Enter" || key === " ") return to(start);
    if (key === "Home") return to(0);
    if (key === "End") return to(last);
    return null;
  }
  switch (key) {
    case "ArrowDown": return altKey ? null : to(at.active + 1);
    case "ArrowUp": return altKey ? { ...at, open: false, choose: true } : to(at.active - 1);
    case "PageDown": return to(at.active + 10);
    case "PageUp": return to(at.active - 10);
    case "Home": return to(0);
    case "End": return to(last);
    case "Enter": case " ": case "Tab": return { ...at, open: false, choose: true };
    case "Escape": return { ...at, open: false };
  }
  return null;
}

/** The entry that begins with what was typed, from `from` on and then from the top. One letter again and again walks through its entries. */
export function search(labels: string[], typed: string, from: number): number {
  const text = typed.toLowerCase();
  const walk = [...text].every((c) => c === text[0]);
  const at = Math.max(0, from);
  const find = (wanted: string, first: number) => {
    for (let i = 0; i < labels.length; i++) {
      const n = (first + i) % labels.length;
      if (labels[n]!.toLowerCase().startsWith(wanted)) return n;
    }
    return -1;
  };
  // More letters narrow the entry down, so it may stay. A single one always moves on.
  const whole = text.length > 1 ? find(text, at) : -1;
  return whole >= 0 || !walk ? whole : find(text[0]!, from + 1);
}

type Box = { left: number; top: number; bottom: number; width: number };
/** Below the button where the list fits, else on the side with more room. Always inside the window. */
export function placed(button: Box, list: { width: number; height: number }, view: { width: number; height: number }, gap = 6, edge = 8) {
  const below = view.height - button.bottom - gap - edge;
  const above = button.top - gap - edge;
  const up = list.height > below && above > below;
  const height = Math.max(0, Math.min(list.height, up ? above : below));
  const width = Math.min(Math.max(list.width, button.width), view.width - 2 * edge);
  return {
    up, height, width,
    top: up ? button.top - gap - height : button.bottom + gap,
    // In line with the button's other side where it would leave the window.
    left: Math.max(edge, button.left + width > view.width - edge ? Math.min(button.left + button.width, view.width - edge) - width : button.left),
  };
}
