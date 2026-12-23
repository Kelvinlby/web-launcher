import type { ComponentChildren } from "preact";
import { useEffect, useId, useState } from "preact/hooks";
import { post, put } from "../api.ts";
import { ago, megabytes } from "../format.ts";
import { Alert, Button, Confirm, ErrorText, Field, Loading, Page, Section } from "../parts.tsx";
import { Select } from "../select.tsx";
import { changed, invalid, limitOf, names } from "../settings.ts";
import { draft, settings, stage, status, toast, unsaved, useAction, useResource } from "../state.ts";
import type { NumberKey, Settings as Data, Values } from "../types.ts";

const set = (values: Partial<Values>) => (draft.value = { ...draft.value, ...values });

export function Settings() {
  const data = useResource(settings);
  const errors = data ? invalid(data, draft.value) : {};
  const save = useAction(async () => {
    const first = Object.values(errors)[0];
    if (first) throw new Error(first);
    settings.data.value = await put<Data>("/api/settings", { values: { ...data!.values, ...draft.value } });
    draft.value = {};
    toast("Settings saved.");
  });
  const discard = () => {
    draft.value = {};
    save.clear();
  };
  useEffect(() => {
    // Other pages of the interface keep the changes. Closing the tab does not.
    const warn = (e: BeforeUnloadEvent) => unsaved.value > 0 && e.preventDefault();
    addEventListener("beforeunload", warn);
    return () => removeEventListener("beforeunload", warn);
  }, []);

  if (!data) return <Page title="Settings"><Loading error={settings.error.value} retry={() => void settings.load()} /></Page>;
  const values = { ...data.values, ...draft.value };
  const game = status.value?.game.state;
  const alive = game === "running" || game === "starting";
  const n = changed(data, draft.value).length;

  return (
    <Page title="Settings" lead={alive ? "The game is running. What you change here is used when it starts again." : "Used the next time the game starts."}>
      <form class="settings" noValidate onSubmit={(e) => (e.preventDefault(), void save.run())}>
        <Section title="Performance">
          <Memory data={data} value={values.heapMb} error={errors.heapMb} />
          <Slider data={data} k="viewDistance" value={values.viewDistance} unit="chunks" error={errors.viewDistance}>
            How far you see. It is the biggest load on the server's processor and on your connection. 8 to 12 suits most servers.
          </Slider>
          <Slider data={data} k="simulationDistance" value={values.simulationDistance} unit="chunks" error={errors.simulationDistance}>
            How far away mobs move and crops grow, in your own worlds. Lower is easier on the processor.
          </Slider>
          <Slider data={data} k="fpsLimit" value={values.fpsLimit} step={5} unit="fps" error={errors.fpsLimit}>
            Frames a second, at most. 60 looks smooth. 30 halves the work on a slow server or connection.
          </Slider>
          <p class="note">You can change these three inside the game too. The newest change counts.</p>
        </Section>
        <Section title="Picture">
          <PictureSize data={data} values={values} errors={errors} />
        </Section>
        <Section title="Advanced">
          <Row name="Java arguments" label={(id) => <label for={id}>Java arguments</label>} reset={values.javaArgs !== data.defaults.javaArgs ? { text: data.defaults.javaArgs || "none", to: { javaArgs: data.defaults.javaArgs } } : null}
            hint="Extra options for Java. A wrong one can keep the game from starting. Memory is set above, not here.">
            {(ids) => <textarea {...ids} class="mono" rows={2} value={values.javaArgs} spellcheck={false} autocomplete="off" autocapitalize="none" placeholder="None" onInput={(e) => set({ javaArgs: e.currentTarget.value })} />}
          </Row>
          {!data.offlineOnly && (
            <Row name="Microsoft client ID" label={(id) => <label for={id}>Microsoft client ID</label>}
              reset={data.defaults.microsoftClientId && values.microsoftClientId !== data.defaults.microsoftClientId ? { text: "the one set up for this server", to: { microsoftClientId: data.defaults.microsoftClientId } } : null}
              hint="Says which launcher is signing in to Microsoft. Your group may have one.">
              {(ids) => <input {...ids} class="mono" value={values.microsoftClientId} spellcheck={false} autocomplete="off" placeholder="None" onInput={(e) => set({ microsoftClientId: e.currentTarget.value.trim() })} />}
            </Row>
          )}
          <Repair />
        </Section>
        <ErrorText>{save.error}</ErrorText>
        <div class="save-bar" data-open={n > 0} inert={n === 0}>
          <p role="status">{n > 0 ? `${n} unsaved ${n === 1 ? "change" : "changes"}` : ""}</p>
          <Button onClick={discard}>Discard</Button>
          <Button type="submit" kind="primary" pending={save.pending} disabled={Object.keys(errors).length > 0}>Save</Button>
        </div>
      </form>
    </Page>
  );
}

type Reset = { text: string; to: Partial<Values> } | null;
function Row({ name, label, hint, error, reset, children }: { name: string; label: (id: string) => ComponentChildren; hint: ComponentChildren; error?: string; reset: Reset; children: (ids: { id: string; "aria-describedby": string; "aria-invalid": boolean }) => ComponentChildren }) {
  const id = useId();
  return (
    <div class="setting">
      <div class="setting-text">
        {label(id)}
        <p id={`${id}-hint`} class="hint">{hint}</p>
        {reset && <p class="hint">Default: {reset.text}. <button type="button" class="text-button" aria-label={`Reset ${name} to ${reset.text}`} onClick={() => set(reset.to)}>Reset</button></p>}
      </div>
      <div class="setting-control">
        {children({ id, "aria-describedby": `${id}-hint`, "aria-invalid": !!error })}
        {error && <p class="hint bad" role="alert">{error}</p>}
      </div>
    </div>
  );
}

function Slider({ data, k, value, step = 1, unit, error, children, format = String }: { data: Data; k: NumberKey; value: number; step?: number; unit: string; error?: string; children: ComponentChildren; format?: (n: number) => string }) {
  const [min, max] = limitOf(data, k);
  const change = (text: string) => set({ [k]: text === "" ? NaN : Number(text) });
  return (
    <Row name={names[k]} label={(id) => <label for={id}>{names[k]}</label>} hint={children} error={error}
      reset={value !== data.defaults[k] ? { text: `${format(data.defaults[k])}${format === String ? ` ${unit}` : ""}`, to: { [k]: data.defaults[k] } } : null}>
      {(ids) => (
        <div class="slider">
          <input type="range" aria-label={`${names[k]}, slider`} min={min} max={max} step={step} value={Number.isNaN(value) ? min : value} aria-valuetext={`${format(value)} ${format === String ? unit : ""}`}
            style={{ "--part": `${((Math.min(max, Math.max(min, value || min)) - min) / (max - min || 1)) * 100}%` }} onInput={(e) => change(e.currentTarget.value)} />
          <span class="with-unit" data-unit={unit}>
            <input {...ids} type="number" inputMode="numeric" min={min} max={max} value={Number.isNaN(value) ? "" : value} onInput={(e) => change(e.currentTarget.value)} />
          </span>
        </div>
      )}
    </Row>
  );
}

function Memory({ data, value, error }: { data: Data; value: number; error?: string }) {
  const machine = status.value?.machine.memoryBytes;
  const total = machine ? Math.round(machine / 1024 / 1024) : null;
  const [, max] = limitOf(data, "heapMb");
  return (
    <>
      <Slider data={data} k="heapMb" value={value} step={256} unit="MB" error={error} format={megabytes}>
        What the game may use for itself. 2 GB is right for most worlds, 3 to 4 GB for many mods. More than it needs does not make it faster.
        {total && ` The most here is ${megabytes(max)}, because the server has ${megabytes(total)} and other programs need some too.`}
      </Slider>
      {total && !error && value > total * 0.6 && <Alert kind="warn">Java needs up to 1 GB on top of this. With so much, the server may run out of memory and close the game.</Alert>}
      {!error && value < 1536 && <Alert kind="warn">This is little. The game may stutter or close in big worlds or with many mods.</Alert>}
    </>
  );
}

const sizes = [[1280, 720], [1600, 900], [1920, 1080], [2560, 1440], [3840, 2160]] as const;
function PictureSize({ data, values, errors }: { data: Data; values: Values; errors: Partial<Record<NumberKey, string>> }) {
  const fits = sizes.filter(([w, h]) => w <= limitOf(data, "width")[1] && h <= limitOf(data, "height")[1]);
  const known = fits.some(([w, h]) => w === values.width && h === values.height);
  const [custom, setCustom] = useState(!known);
  const showCustom = custom || !known;
  const { width, height } = data.defaults;
  const number = (k: "width" | "height") => (
    <Field label={names[k]} error={errors[k]}>
      {(ids) => <input {...ids} type="number" inputMode="numeric" min={limitOf(data, k)[0]} max={limitOf(data, k)[1]} value={Number.isNaN(values[k]) ? "" : values[k]} onInput={(e) => set({ [k]: e.currentTarget.value === "" ? NaN : Number(e.currentTarget.value) })} />}
    </Field>
  );
  return (
    <Row name="picture size" label={(id) => <label for={id}>Picture size</label>} hint="Your own computer draws the picture, so a bigger one hardly loads the server."
      reset={values.width !== width || values.height !== height ? { text: `${width} × ${height}`, to: { width, height } } : null}>
      {(ids) => (
        <>
          <Select {...ids} value={showCustom ? "custom" : `${values.width}x${values.height}`} choices={[...fits.map(([w, h]) => ({ value: `${w}x${h}`, label: `${w} × ${h}` })), { value: "custom", label: "Another size" }]}
            onChange={(to) => {
              const chosen = fits.find(([w, h]) => `${w}x${h}` === to);
              setCustom(!chosen);
              if (chosen) set({ width: chosen[0], height: chosen[1] });
            }} />
          {showCustom && <div class="two-fields">{number("width")}{number("height")}</div>}
        </>
      )}
    </Row>
  );
}

function Repair() {
  const update = status.value?.update;
  const [asking, setAsking] = useState(false);
  const at = stage.value;
  const alive = at === "running" || at === "starting" || at === "stopping";
  return (
    <div class="setting">
      <div class="setting-text">
        <strong>Repair the installation</strong>
        <p class="hint">Checks every file of the game and downloads what is missing or damaged. Worlds, mods and settings stay. You do not need this for updates: when Mojang changes files of this version, only those are downloaded, by themselves.</p>
        {update && <p class="hint">{update.waiting ? "An update is installed the next time the game starts."
          : update.error ? `The last look for updates did not work: ${update.error}`
          : update.checked ? `Up to date. Last checked ${ago(update.checked)}.` : "Not checked for updates yet."}</p>}
      </div>
      <div class="setting-control">
        <div><Button icon="repair" disabled={alive || at === "installing" || at === null} onClick={() => setAsking(true)}>Repair</Button></div>
        {alive && <p class="hint">Stop the game first.</p>}
        {at === "installing" && <p class="hint">Working on it. Home shows the progress.</p>}
      </div>
      {asking && (
        <Confirm title="Repair the installation?" yes="Repair" onClose={() => setAsking(false)} action={async () => {
          await post("/api/install");
          toast("Repair started. Home shows the progress.");
        }}>
          <p>This takes a minute or more. You cannot play meanwhile.</p>
        </Confirm>
      )}
    </div>
  );
}
