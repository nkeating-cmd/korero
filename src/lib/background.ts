/**
 * Kōrero 1.55: the window background, "plain" (the default) or "gradient".
 * A look-only preference for this computer, so it lives in localStorage, not
 * in the settings store the Rust side reads.
 */
export type Background = "plain" | "gradient";

const KEY = "korero.background";

export function readBackground(): Background {
  try {
    return localStorage.getItem(KEY) === "gradient" ? "gradient" : "plain";
  } catch {
    return "plain";
  }
}

export function applyBackground(bg: Background): void {
  if (bg === "gradient") document.documentElement.dataset.bg = "gradient";
  else delete document.documentElement.dataset.bg;
}

export function setBackground(bg: Background): void {
  try {
    localStorage.setItem(KEY, bg);
  } catch {
    // Private storage unavailable: the choice still applies until restart.
  }
  applyBackground(bg);
}
