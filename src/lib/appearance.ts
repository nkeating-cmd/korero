/**
 * Kōrero 1.56: how the window looks, in one place (Settings → Appearance).
 *
 * Four choices, all look-only and all for this computer, so they live in
 * localStorage, not in the settings store the Rust side reads:
 *   - mode:       dark (the default), light, or follow Windows ("system");
 *   - background: plain or a still preset (moved here from Advanced, 1.55);
 *   - material:   solid surfaces, or "glass": translucent, lit-edge surfaces
 *                 that let the background through;
 *   - neon:       the lit blue edges added in 1.55, on (default) or off.
 *
 * Migration: each choice keeps its own key, and the background keeps the key
 * 1.55 used (`korero.background`), so a background picked under Advanced
 * carries over untouched, and going back to 1.55 keeps it too.
 *
 * Applied as attributes on <html> before first paint (main.tsx), which the
 * stylesheets read: data-theme, data-bg, data-material, data-neon.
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

export interface Appearance {
  mode: ThemeMode;
  background: Background;
  material: Material;
  neon: boolean;
}

export const DEFAULT_APPEARANCE: Appearance = {
  mode: "dark",
  background: "plain",
  material: "solid",
  neon: true,
};

export const KEYS = {
  mode: "korero.theme",
  background: "korero.background",
  material: "korero.material",
  neon: "korero.neon",
} as const;

const oneOf =
  <T extends string>(list: readonly T[]) =>
  (value: unknown): value is T =>
    typeof value === "string" && (list as readonly string[]).includes(value);

export const isThemeMode = oneOf(THEME_MODES);
export const isBackground = oneOf(BACKGROUNDS);
export const isMaterial = oneOf(MATERIALS);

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

export function readAppearance(): Appearance {
  const mode = read(KEYS.mode);
  const background = read(KEYS.background);
  const material = read(KEYS.material);
  const neon = read(KEYS.neon);
  return {
    mode: isThemeMode(mode) ? mode : DEFAULT_APPEARANCE.mode,
    background: isBackground(background)
      ? background
      : DEFAULT_APPEARANCE.background,
    material: isMaterial(material) ? material : DEFAULT_APPEARANCE.material,
    neon: neon === null ? DEFAULT_APPEARANCE.neon : neon !== "0",
  };
}

const darkQuery = (): MediaQueryList | null => {
  try {
    return window.matchMedia("(prefers-color-scheme: dark)");
  } catch {
    return null;
  }
};

/** What Windows is set to; dark when it cannot be read. */
export function systemTheme(): ResolvedTheme {
  const q = darkQuery();
  return q && !q.matches ? "light" : "dark";
}

export function resolveTheme(mode: ThemeMode): ResolvedTheme {
  return mode === "system" ? systemTheme() : mode;
}

/** Sets the <html> attributes the stylesheets read. Cheap; safe to repeat. */
export function applyAppearance(a: Appearance): void {
  const root = document.documentElement;
  const theme = resolveTheme(a.mode);
  root.dataset.theme = theme;
  if (a.background === "plain") delete root.dataset.bg;
  else root.dataset.bg = a.background;
  root.dataset.material = a.material;
  root.dataset.neon = a.neon ? "on" : "off";
  syncWindowTheme(a.mode);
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
  write(KEYS.neon, a.neon ? "1" : "0");
};

/**
 * Reads the saved look, applies it, and keeps it applied: follows Windows
 * when the mode is "system", and follows changes made in another Kōrero
 * window (the pop-out recorder shares this storage).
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
  window.addEventListener("storage", (e) => {
    if (e.key && !(Object.values(KEYS) as string[]).includes(e.key)) return;
    current = readAppearance();
    applyAppearance(current);
    emit();
  });
  return current;
}

/** Cross-fades the whole window when the look changes (not with reduced motion). */
function withTransition(change: () => void): void {
  const doc = document as Document & {
    startViewTransition?: (cb: () => void) => unknown;
  };
  const reduced = (() => {
    try {
      return window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    } catch {
      return true;
    }
  })();
  if (doc.startViewTransition && !reduced) {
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
  const themeChanged =
    resolveTheme(next.mode) !== resolveTheme(current.mode) ||
    next.background !== current.background ||
    next.material !== current.material;
  current = next;
  persist(next);
  if (themeChanged) withTransition(() => applyAppearance(next));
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

/** The current look, and the theme it resolves to right now. */
export function useAppearance(): Appearance & { resolved: ResolvedTheme } {
  const a = useSyncExternalStore(subscribe, () => current);
  // The resolved theme is read from the page, so "system" re-renders too.
  const resolved = useSyncExternalStore(subscribe, () =>
    document.documentElement.dataset.theme === "light" ? "light" : "dark",
  );
  return { ...a, resolved };
}
