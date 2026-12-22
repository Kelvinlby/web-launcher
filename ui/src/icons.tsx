// Icons from Lucide, ISC License: ui/THIRD_PARTY.md. vite.config.ts puts the notice into the build.
import { ArrowDown, ArrowLeft, Check, ChevronDown, Copy, Download, ExternalLink, House, Info, KeyRound, LogOut, MonitorSmartphone, Package, Play, Plus, RefreshCw, ScrollText, Search, ShieldCheck, SlidersHorizontal, Square, Trash2, TriangleAlert, Upload, UserRound, Wrench, X } from "lucide";
import { h } from "preact";
import { useId } from "preact/hooks";

const icons = {
  home: House,
  mods: Package,
  accounts: UserRound,
  settings: SlidersHorizontal,
  log: ScrollText,
  security: ShieldCheck,
  play: Play,
  stop: Square,
  open: ExternalLink,
  download: Download,
  upload: Upload,
  search: Search,
  trash: Trash2,
  copy: Copy,
  check: Check,
  close: X,
  warning: TriangleAlert,
  info: Info,
  back: ArrowLeft,
  update: RefreshCw,
  repair: Wrench,
  key: KeyRound,
  device: MonitorSmartphone,
  exit: LogOut,
  plus: Plus,
  down: ArrowDown,
  chevron: ChevronDown,
};

export type IconName = keyof typeof icons;

export function Icon({ name }: { name: IconName }) {
  return (
    <svg class={`icon icon-${name}`} viewBox="0 0 24 24" aria-hidden="true">
      {icons[name].map(([tag, attributes], i) => h(tag, { key: i, ...attributes }))}
    </svg>
  );
}

/** The sign of Web Launcher: a W of two overlapping bands of light. The same drawing is in index.html, as the icon of the tab. */
export function Logo() {
  const id = useId();
  return (
    <svg class="logo" viewBox="0 0 32 32" aria-hidden="true">
      <defs>
        <linearGradient id={id} x1="0" y1="0" x2="1" y2="1">
          <stop stop-color="#1f8577" />
          <stop offset="1" stop-color="#0b3b40" />
        </linearGradient>
      </defs>
      <rect width="32" height="32" rx="7.5" fill={`url(#${id})`} />
      <g fill="none" stroke-width="4" stroke-linecap="round" stroke-linejoin="round">
        <path d="m16 10 5 12 5-12" stroke="#7bd8c6" stroke-opacity=".8" />
        <path d="m6 10 5 12 5-12" stroke="#fff" />
      </g>
    </svg>
  );
}
