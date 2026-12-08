import { afterAll, beforeEach, describe, expect, test } from "bun:test";

// Minimal stand-ins for the browser globals appearance.ts touches.
const store = new Map<string, string>();
const html = {
  dataset: {} as Record<string, string | undefined>,
  style: { setProperty: () => {} },
};
let osDark = true;
let osStill = false;
(globalThis as Record<string, unknown>).localStorage = {
  getItem: (k: string) => store.get(k) ?? null,
  setItem: (k: string, v: string) => void store.set(k, v),
};
(globalThis as Record<string, unknown>).document = { documentElement: html };
(globalThis as Record<string, unknown>).window = {
  matchMedia: (q: string) => ({
    matches: q.includes("dark")
      ? osDark
      : q.includes("reduced-motion")
        ? osStill
        : false,
    addEventListener: () => {},
  }),
  addEventListener: () => {},
  removeEventListener: () => {},
};

const {
  BACKGROUNDS,
  DEFAULT_APPEARANCE,
  applyAppearance,
  readAppearance,
  resolveTheme,
  setAppearance,
  startAppearance,
} = await import("../src/lib/appearance");

// Leave no browser stand-ins behind for the test files that run after this one.
afterAll(() => {
  const g = globalThis as Record<string, unknown>;
  delete g.window;
  delete g.document;
  delete g.localStorage;
});

describe("appearance", () => {
  beforeEach(() => {
    store.clear();
    osDark = true;
    osStill = false;
    for (const k of Object.keys(html.dataset)) delete html.dataset[k];
  });

  test("nothing saved: the default look, dark and plain with neon on", () => {
    expect(readAppearance()).toEqual(DEFAULT_APPEARANCE);
    startAppearance();
    expect(html.dataset).toEqual({
      theme: "dark",
      material: "solid",
      neon: "on",
      motion: "smooth",
      glassLight: "off",
    });
  });

  test("a background picked in 1.55 carries over, with the rest at default", () => {
    store.set("korero.background", "gradient");
    expect(readAppearance()).toEqual({
      ...DEFAULT_APPEARANCE,
      background: "gradient",
    });
    startAppearance();
    expect(html.dataset.bg).toBe("gradient");
  });

  test("unknown stored values fall back to the defaults", () => {
    store.set("korero.theme", "sepia");
    store.set("korero.background", "rainbow");
    store.set("korero.material", "wood");
    expect(readAppearance()).toEqual(DEFAULT_APPEARANCE);
  });

  test("system follows Windows; light and dark do not", () => {
    osDark = false;
    expect(resolveTheme("system")).toBe("light");
    expect(resolveTheme("dark")).toBe("dark");
    osDark = true;
    expect(resolveTheme("system")).toBe("dark");
    expect(resolveTheme("light")).toBe("light");
  });

  test("every choice round-trips through storage and the page", () => {
    startAppearance();
    for (const bg of BACKGROUNDS) {
      setAppearance({ background: bg });
      expect(readAppearance().background).toBe(bg);
      expect(html.dataset.bg).toBe(bg === "plain" ? undefined : bg);
    }
    setAppearance({ mode: "light", material: "glass", neon: false });
    expect(store.get("korero.theme")).toBe("light");
    expect(store.get("korero.material")).toBe("glass");
    expect(store.get("korero.neon")).toBe("0");
    expect(html.dataset.theme).toBe("light");
    expect(html.dataset.material).toBe("glass");
    expect(html.dataset.neon).toBe("off");
    // The background key stays the one 1.55 used, so going back keeps it.
    setAppearance({ background: "dusk" });
    expect(store.get("korero.background")).toBe("dusk");
  });

  test("motion: Windows asking for less always means minimal", () => {
    startAppearance();
    setAppearance({ motion: "fast" });
    expect(html.dataset.motion).toBe("fast");
    osStill = true;
    setAppearance({ motion: "smooth" });
    expect(html.dataset.motion).toBe("minimal");
    // The choice itself is kept for when animations are back on.
    expect(store.get("korero.motion")).toBe("smooth");
  });

  test("glass light only runs with glass, the light on and motion allowed", () => {
    startAppearance();
    setAppearance({ material: "glass", glassLight: true, motion: "smooth" });
    expect(html.dataset.glassLight).toBe("on");
    setAppearance({ motion: "minimal" });
    expect(html.dataset.glassLight).toBe("off");
    setAppearance({ motion: "smooth", glassLight: false });
    expect(html.dataset.glassLight).toBe("off");
    setAppearance({ glassLight: true, material: "solid" });
    expect(html.dataset.glassLight).toBe("off");
  });

  test("clarity is kept between 0 and 100", () => {
    startAppearance();
    setAppearance({ glassClarity: 140 });
    expect(readAppearance().glassClarity).toBe(100);
    store.set("korero.glassClarity", "nonsense");
    expect(readAppearance().glassClarity).toBe(50);
  });

  test("applying is safe to repeat", () => {
    const look = { ...DEFAULT_APPEARANCE, mode: "light" as const };
    applyAppearance(look);
    applyAppearance(look);
    expect(html.dataset.theme).toBe("light");
  });
});
