import { beforeEach, describe, expect, test } from "bun:test";

// Minimal stand-ins for the browser globals background.ts touches.
const store = new Map<string, string>();
const html = { dataset: {} as Record<string, string | undefined> };
(globalThis as Record<string, unknown>).localStorage = {
  getItem: (k: string) => store.get(k) ?? null,
  setItem: (k: string, v: string) => void store.set(k, v),
};
(globalThis as Record<string, unknown>).document = { documentElement: html };

const { BACKGROUNDS, isBackground, readBackground, setBackground } =
  await import("../src/lib/background");

describe("background", () => {
  beforeEach(() => {
    store.clear();
    delete html.dataset.bg;
  });

  test("defaults to plain, and keeps the 1.55 gradient choice", () => {
    expect(readBackground()).toBe("plain");
    store.set("korero.background", "gradient");
    expect(readBackground()).toBe("gradient");
  });

  test("an unknown stored value falls back to plain", () => {
    store.set("korero.background", "rainbow");
    expect(readBackground()).toBe("plain");
    expect(isBackground("rainbow")).toBe(false);
  });

  test("every preset round-trips and sets data-bg; plain clears it", () => {
    for (const bg of BACKGROUNDS) {
      setBackground(bg);
      expect(readBackground()).toBe(bg);
      expect(html.dataset.bg).toBe(bg === "plain" ? undefined : bg);
    }
  });
});
