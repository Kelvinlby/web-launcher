import type { NumberKey, Settings, Values } from "./types.ts";

const fallbackLimits: Record<NumberKey, [number, number]> = {
  heapMb: [1024, 32768],
  viewDistance: [2, 32],
  simulationDistance: [5, 32],
  fpsLimit: [10, 260],
  width: [640, 3840],
  height: [360, 2160],
};
export const limitOf = (settings: Settings, key: NumberKey) => settings.limits[key] ?? fallbackLimits[key];

export const names: Record<NumberKey, string> = {
  heapMb: "Memory",
  viewDistance: "View distance",
  simulationDistance: "Simulation distance",
  fpsLimit: "Frame limit",
  width: "Width",
  height: "Height",
};

export function changed(settings: Settings, draft: Partial<Values>): (keyof Values)[] {
  return (Object.keys(draft) as (keyof Values)[]).filter((key) => draft[key] !== settings.values[key]);
}

export function invalid(settings: Settings, draft: Partial<Values>): Partial<Record<NumberKey, string>> {
  const errors: Partial<Record<NumberKey, string>> = {};
  for (const key of Object.keys(names) as NumberKey[]) {
    const value = draft[key];
    if (value === undefined) continue;
    const [min, max] = limitOf(settings, key);
    if (!Number.isInteger(value) || value < min || value > max) errors[key] = `${names[key]} must be a whole number from ${min} to ${max}.`;
  }
  return errors;
}
