/**
 * Kōrero 1.56: how the window looks and moves, in one place
 * (Settings → Appearance). All look-only and all for this computer, so they
 * live in localStorage, not in the settings store the Rust side reads:
 *   - mode:         dark (the default), light, or follow Windows ("system");
 *   - background:   plain or a still preset (moved here from Advanced, 1.55);
 *   - material:     solid surfaces, or "glass": translucent, lit-edge panes;
 *   - glassClarity: 0 (frosted) to 100 (clear), how much shows through glass;
 *   - glassLight:   glass edges and faces catch a light that follows the
 *                   pointer;
 *   - motion:       smooth (default), fast, or minimal. Windows' "show
 *                   animations" off always wins and means minimal;
 *   - neon:         the lit blue edges added in 1.55, on (default) or off.
 *
 * Migration: each choice keeps its own key, and the background keeps the key
 * 1.55 used (`korero.background`), so a background picked under Advanced
 * carries over untouched, and going back to 1.55 keeps it too.
 *
 * Applied as attributes on <html> before first paint (main.tsx), which the
 * stylesheets read: data-theme, data-bg, data-material, data-glass-light,
 * data-motion, data-neon, and the --kx-clarity custom property.
 */
import { useSyncExternalStore } from "react";

export const THEME_MODES = ["dark", "light", "system"] as const;
export type ThemeMode = (typeof THEME_MODES)[number];
export type ResolvedTheme = "dark" | "light";

export const BACKGROUNDS = [
  "plain",
  "gradient",
  "midnight",
  "aurora",
  "dusk",
  "ember",
  "grid",
] as const;
export type Background = (typeof BACKGROUNDS)[number];

export const MATERIALS = ["solid", "glass"] as const;
export type Material = (typeof MATERIALS)[number];

export const MOTIONS = ["smooth", "fast", "minimal"] as const;
export type Motion = (typeof MOTIONS)[number];

export interface Appearance {
  mode: ThemeMode;
  background: Background;
  material: Material;
  glassClarity: number;
  glassLight: boolean;
  motion: Motion;
  neon: boolean;
}

export const DEFAULT_APPEARANCE: Appearance = {
  mode: "dark",
  background: "plain",
  material: "solid",
  glassClarity: 50,
  glassLight: true,
  motion: "smooth",
  neon: true,
};

export const KEYS = {
  mode: "korero.theme",
  background: "korero.background",
  material: "korero.material",
  glassClarity: "korero.glassClarity",
  glassLight: "korero.glassLight",
  motion: "korero.motion",
  neon: "korero.neon",
} as const;

const oneOf =
  <T extends string>(list: readonly T[]) =>
  (value: unknown): value is T =>
    typeof value === "string" && (list as readonly string[]).includes(value);

export const isThemeMode = oneOf(THEME_MODES);
export const isBackground = oneOf(BACKGROUNDS);
export const isMaterial = oneOf(MATERIALS);
export const isMotion = oneOf(MOTIONS);

const read = (key: string): string | null => {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
};

const write = (key: string, value: string): void => {
  try {
    localStorage.setItem(key, value);
  } catch {
    // Private storage unavailable: the choice still applies until restart.
  }
};

const readFlag = (key: string, fallback: boolean): boolean => {
  const v = read(key);
  return v === null ? fallback : v !== "0";
};

const clampClarity = (n: number): number =>
  Number.isFinite(n) ? Math.min(100, Math.max(0, Math.round(n))) : 50;

export function readAppearance(): Appearance {
  const d = DEFAULT_APPEARANCE;
  const mode = read(KEYS.mode);
  const background = read(KEYS.background);
  const material = read(KEYS.material);
  const motion = read(KEYS.motion);
  const clarity = read(KEYS.glassClarity);
  return {
    mode: isThemeMode(mode) ? mode : d.mode,
    background: isBackground(background) ? background : d.background,
    material: isMaterial(material) ? material : d.material,
    glassClarity:
      clarity === null ? d.glassClarity : clampClarity(Number(clarity)),
    glassLight: readFlag(KEYS.glassLight, d.glassLight),
    motion: isMotion(motion) ? motion : d.motion,
    neon: readFlag(KEYS.neon, d.neon),
  };
}

const query = (q: string): MediaQueryList | null => {
  try {
    return window.matchMedia(q);
  } catch {
    return null;
  }
};
const darkQuery = () => query("(prefers-color-scheme: dark)");
const reducedQuery = () => query("(prefers-reduced-motion: reduce)");

/** What Windows is set to; dark when it cannot be read. */
export function systemTheme(): ResolvedTheme {
  const q = darkQuery();
  return q && !q.matches ? "light" : "dark";
}

/** Whether Windows has "Animation effects" turned off. */
export function systemReducesMotion(): boolean {
  return reducedQuery()?.matches ?? false;
}

export function resolveTheme(mode: ThemeMode): ResolvedTheme {
  return mode === "system" ? systemTheme() : mode;
}

/** The motion in force: Windows asking for less always wins. */
export function resolveMotion(motion: Motion): Motion {
  return systemReducesMotion() ? "minimal" : motion;
}

/** Sets the <html> attributes the stylesheets read. Cheap; safe to repeat. */
export function applyAppearance(a: Appearance): void {
  const root = document.documentElement;
  root.dataset.theme = resolveTheme(a.mode);
  if (a.background === "plain") delete root.dataset.bg;
  else root.dataset.bg = a.background;
  root.dataset.material = a.material;
  root.dataset.neon = a.neon ? "on" : "off";
  const motion = resolveMotion(a.motion);
  root.dataset.motion = motion;
  const light = a.material === "glass" && a.glassLight && motion !== "minimal";
  root.dataset.glassLight = light ? "on" : "off";
  root.style?.setProperty?.("--kx-clarity", String(a.glassClarity / 100));
  pointerLight(light);
  syncWindowTheme(a.mode);
}

/**
 * Glass light: one pointer listener for the whole window, throttled to a
 * frame, writing the pointer position to two custom properties. Each glass
 * surface draws its highlight from a viewport-fixed gradient at that point,
 * so every pane shares one light, and nothing runs while the light is off.
 */
let lightOn = false;
let frame = 0;
let px = 0;
let py = 0;
const onPointer = (e: PointerEvent) => {
  px = e.clientX;
  py = e.clientY;
  if (frame) return;
  frame = requestAnimationFrame(() => {
    frame = 0;
    const s = document.documentElement.style;
    s.setProperty("--kx-px", `${px}px`);
    s.setProperty("--kx-py", `${py}px`);
  });
};
const onLeave = () => {
  const s = document.documentElement.style;
  s.setProperty("--kx-px", "-999px");
  s.setProperty("--kx-py", "-999px");
};
function pointerLight(on: boolean): void {
  if (on === lightOn || typeof window.addEventListener !== "function") return;
  lightOn = on;
  if (on) {
    window.addEventListener("pointermove", onPointer, { passive: true });
    document.documentElement.addEventListener?.("pointerleave", onLeave);
  } else {
    window.removeEventListener("pointermove", onPointer);
    document.documentElement.removeEventListener?.("pointerleave", onLeave);
    onLeave();
  }
}

/**
 * Keeps the Windows title bar in step with the page: light, dark, or the
 * system's own (null). Best effort: outside Tauri, or without the permission,
 * the page still changes and the title bar simply stays as it was.
 */
let lastWindowMode: ThemeMode | null = null;
function syncWindowTheme(mode: ThemeMode): void {
  if (mode === lastWindowMode) return;
  lastWindowMode = mode;
  const w = window as unknown as { __TAURI_INTERNALS__?: unknown };
  if (!w.__TAURI_INTERNALS__) return;
  import("@tauri-apps/api/window")
    .then(({ getCurrentWindow }) =>
      getCurrentWindow().setTheme(mode === "system" ? null : mode),
    )
    .catch(() => {
      // Not allowed or not available: nothing to do.
    });
}

// ---- A tiny store, so every window and component sees one state ----------

let current: Appearance = DEFAULT_APPEARANCE;
let started = false;
const listeners = new Set<() => void>();

const emit = () => listeners.forEach((l) => l());

const persist = (a: Appearance) => {
  write(KEYS.mode, a.mode);
  write(KEYS.background, a.background);
  write(KEYS.material, a.material);
  write(KEYS.glassClarity, String(a.glassClarity));
  write(KEYS.glassLight, a.glassLight ? "1" : "0");
  write(KEYS.motion, a.motion);
  write(KEYS.neon, a.neon ? "1" : "0");
};

/**
 * Reads the saved look, applies it, and keeps it applied: follows Windows
 * (light or dark, and animation effects), and follows changes made in
 * another Kōrero window (the pop-out recorder shares this storage).
 */
export function startAppearance(): Appearance {
  current = readAppearance();
  applyAppearance(current);
  if (started) return current;
  started = true;
  darkQuery()?.addEventListener("change", () => {
    if (current.mode === "system") {
      withTransition(() => applyAppearance(current));
      emit();
    }
  });
  reducedQuery()?.addEventListener("change", () => {
    applyAppearance(current);
    emit();
  });
  window.addEventListener("storage", (e) => {
    if (e.key && !(Object.values(KEYS) as string[]).includes(e.key)) return;
    current = readAppearance();
    applyAppearance(current);
    emit();
  });
  return current;
}

/** Cross-fades the whole window when the look changes (not with minimal motion). */
function withTransition(change: () => void): void {
  const doc = document as Document & {
    startViewTransition?: (cb: () => void) => unknown;
  };
  const still =
    resolveMotion(current.motion) === "minimal" ||
    document.documentElement.dataset.motion === "minimal";
  if (doc.startViewTransition && !still) {
    try {
      doc.startViewTransition(change);
      return;
    } catch {
      // Fall through to an instant change.
    }
  }
  change();
}

export function setAppearance(patch: Partial<Appearance>): void {
  const next = { ...current, ...patch };
  if (patch.glassClarity !== undefined)
    next.glassClarity = clampClarity(patch.glassClarity);
  const looksDifferent =
    resolveTheme(next.mode) !== resolveTheme(current.mode) ||
    next.background !== current.background ||
    next.material !== current.material;
  current = next;
  persist(next);
  // The transition runs its callback a frame later: apply whatever is
  // current then, so a change made in between is not undone by a stale copy.
  if (looksDifferent) withTransition(() => applyAppearance(current));
  else applyAppearance(next);
  emit();
}

export function resetAppearance(): void {
  setAppearance(DEFAULT_APPEARANCE);
}

const subscribe = (l: () => void) => {
  listeners.add(l);
  return () => {
    listeners.delete(l);
  };
};

/** The current look, plus what it resolves to right now. */
export function useAppearance(): Appearance & {
  resolved: ResolvedTheme;
  motionNow: Motion;
} {
  const a = useSyncExternalStore(subscribe, () => current);
  // Read from the page, so changes made by Windows re-render too.
  const resolved = useSyncExternalStore(subscribe, () =>
    document.documentElement.dataset.theme === "light" ? "light" : "dark",
  );
  const motionNow = useSyncExternalStore(subscribe, () => {
    const m = document.documentElement.dataset.motion;
    return isMotion(m) ? m : "smooth";
  });
  return { ...a, resolved, motionNow };
}
