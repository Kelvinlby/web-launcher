import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "preact/hooks";
import { get } from "../api.ts";
import { clock } from "../format.ts";
import { Button, CopyButton, Empty, ErrorText, Page, SearchField, Spinner } from "../parts.tsx";
import { join } from "../loglines.ts";
import { Select } from "../select.tsx";
import { connections, logLines, status, useAction } from "../state.ts";
import type { Line } from "../types.ts";

const levels = [
  { value: "info", label: "Everything" },
  { value: "warn", label: "Warnings and errors" },
  { value: "error", label: "Errors" },
];
type Level = Line["level"];
const weight = { info: 0, warn: 1, error: 2 };
const page = 500;

export function Log() {
  const [lines, setLines] = useState<Line[] | null>(null);
  const [level, setLevel] = useState<Level>("info");
  const [find, setFind] = useState("");
  const [follow, setFollow] = useState(true);
  const [oldest, setOldest] = useState(0);
  const box = useRef<HTMLDivElement>(null);
  // Lines added above must not move the ones being read.
  const keep = useRef<number | null>(null);

  const load = useAction(async () => {
    const answer = await get<{ lines: Line[] }>(`/api/log?limit=${page}`);
    setLines((old) => join(old ?? [], answer.lines));
  });
  const older = useAction(async () => {
    const answer = await get<{ lines: Line[] }>(`/api/log?before=${lines![0]!.n}&limit=${page}`);
    if (!answer.lines.length) return setOldest(lines![0]!.n);
    keep.current = box.current!.scrollHeight - box.current!.scrollTop;
    setLines((now) => join(now ?? [], answer.lines));
  });

  // On opening, and again after a lost connection.
  useEffect(() => void load.run(), [connections.value]);
  useEffect(() => {
    // The game can write hundreds of lines at once: draw them together.
    let waiting: Line[] = [];
    let timer = 0;
    const add = (more: Line[]) => {
      waiting.push(...more);
      timer ||= window.setTimeout(() => {
        const batch = waiting;
        waiting = [];
        timer = 0;
        setLines((old) => join(old ?? [], batch));
      }, 100);
    };
    logLines.add(add);
    return () => {
      logLines.delete(add);
      clearTimeout(timer);
    };
  }, []);

  const wanted = find.trim().toLowerCase();
  const shown = useMemo(() => (lines ?? []).filter((l) => weight[l.level] >= weight[level] && l.text.toLowerCase().includes(wanted)), [lines, level, wanted]);

  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    if (keep.current !== null) {
      el.scrollTop = el.scrollHeight - keep.current;
      keep.current = null;
    } else if (follow) el.scrollTop = el.scrollHeight;
  }, [shown, follow]);

  const text = () => shown.map((l) => `${clock(l.time)} ${l.level.toUpperCase().padEnd(5)} ${l.text}`).join("\n");
  const running = status.value?.game.state === "running" || status.value?.game.state === "starting";

  return (
    <Page title="Log" lead={running ? "What the game writes, live." : "What the game wrote the last time it ran."} actions={shown.length > 0 && <CopyButton text={text()} label={shown.length === lines?.length ? "Copy" : "Copy what is shown"} />}>
      <div class="toolbar">
        <SearchField label="Find in the log" value={find} onInput={setFind} />
        <Select aria-label="Show" value={level} onChange={(to) => setLevel(to as Level)} choices={levels} />
        <label class="check"><input type="checkbox" checked={follow} onChange={(e) => setFollow(e.currentTarget.checked)} /> Follow</label>
      </div>
      <ErrorText>{load.error ?? older.error}</ErrorText>
      {!lines ? !load.error && <p class="wait" role="status"><Spinner /> Loading…</p> : lines.length === 0 ? (
        <Empty icon="log" title="Nothing here yet">The log fills when the game starts.</Empty>
      ) : (
        <div class="log-wrap">
          <div class="log" ref={box} tabIndex={0} role="log" aria-live="off" aria-label="Game log"
            onScroll={() => {
              const el = box.current!;
              const end = el.scrollHeight - el.scrollTop - el.clientHeight < 24;
              if (end !== follow) setFollow(end);
            }}>
            {lines[0]!.n > 1 && lines[0]!.n !== oldest && <div class="older"><Button pending={older.pending} onClick={() => void older.run()}>Show older lines</Button></div>}
            {shown.map((l) => (
              <div class={`line ${l.level}`} key={l.n}>
                <time>{clock(l.time)}</time>
                <span class="line-text">{l.level !== "info" && <b>{l.level === "warn" ? "Warning" : "Error"} </b>}<Marked text={l.text} find={wanted} /></span>
              </div>
            ))}
            {shown.length === 0 && <p class="none">No line matches.</p>}
          </div>
          {!follow && <Button class="to-end" icon="down" onClick={() => setFollow(true)}>Newest</Button>}
        </div>
      )}
    </Page>
  );
}

function Marked({ text, find }: { text: string; find: string }) {
  const at = find ? text.toLowerCase().indexOf(find) : -1;
  if (at < 0) return <>{text}</>;
  return <>{text.slice(0, at)}<mark>{text.slice(at, at + find.length)}</mark>{text.slice(at + find.length)}</>;
}
