/**
 * Kōrero window background: "plain" (the default) or one of a few static
 * presets. Added in 1.55 with "gradient"; more presets added after Nic asked
 * for more choice (8 Dec 2026). A look-only preference for this computer, so
 * it lives in localStorage, not in the settings store the Rust side reads.
 */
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

const KEY = "korero.background";

export function isBackground(value: unknown): value is Background {
  return (
    typeof value === "string" &&
    (BACKGROUNDS as readonly string[]).includes(value)
  );
}

export function readBackground(): Background {
  try {
    const stored = localStorage.getItem(KEY);
    return isBackground(stored) ? stored : "plain";
  } catch {
    return "plain";
  }
}

export function applyBackground(bg: Background): void {
  if (bg === "plain") delete document.documentElement.dataset.bg;
  else document.documentElement.dataset.bg = bg;
}

export function setBackground(bg: Background): void {
  try {
    localStorage.setItem(KEY, bg);
  } catch {
    // Private storage unavailable: the choice still applies until restart.
  }
  applyBackground(bg);
}
