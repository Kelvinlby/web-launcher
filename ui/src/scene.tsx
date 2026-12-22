/** Rings of light behind Home. Still and cool while the game is off, a wave going out while it starts, warm while it runs. */
export function Scene({ state }: { state: "stopped" | "starting" | "running" }) {
  return (
    <div class={`scene ${state}`} aria-hidden="true">
      <span class="glow cool" />
      <span class="glow warm" />
      <span class="ring" />
      <span class="ring" />
      <span class="ring" />
      <span class="ring" />
    </div>
  );
}
