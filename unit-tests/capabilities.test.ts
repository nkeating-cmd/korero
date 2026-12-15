// Kōrero 1.58: what each window's webview may ask Tauri for.
// Run with `bun test unit-tests`.

import { describe, expect, test } from "bun:test";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";

const dir = join(import.meta.dir, "..", "src-tauri", "capabilities");
type Cap = {
  identifier: string;
  windows: string[];
  platforms?: string[];
  permissions: unknown[];
};
const caps: Cap[] = readdirSync(dir)
  .filter((f) => f.endsWith(".json"))
  .map((f) => JSON.parse(readFileSync(join(dir, f), "utf8")));
const byId = (id: string) => caps.find((c) => c.identifier === id)!;
const names = (c: Cap) =>
  c.permissions.map((p) =>
    typeof p === "string" ? p : (p as { identifier: string }).identifier,
  );

describe("capabilities", () => {
  test("the unused proposal file is gone", () => {
    expect(existsSync(join(dir, "narrow.json"))).toBe(false);
  });

  test("no path names the app folder twice ($APPDATA is already com.kyt.korero)", () => {
    for (const f of readdirSync(dir))
      expect(readFileSync(join(dir, f), "utf8")).not.toContain(
        "$APPDATA/com.kyt.korero",
      );
  });

  test("the main window has no store, process or fs plugin access", () => {
    const main = byId("default");
    expect(main.windows).toEqual(["main"]);
    for (const n of names(main)) expect(n).not.toMatch(/^(store|process|fs):/);
  });

  test("the overlay has its own capability with events only", () => {
    const overlay = byId("overlay");
    expect(overlay.windows).toEqual(["recording_overlay"]);
    expect(names(overlay)).toEqual(["core:event:default"]);
    for (const c of caps)
      if (c.identifier !== "overlay")
        expect(c.windows).not.toContain("recording_overlay");
  });

  test("fs is Linux-only and limited to dictation recordings", () => {
    const fsCaps = caps.filter((c) =>
      names(c).some((n) => n.startsWith("fs:")),
    );
    expect(fsCaps.map((c) => c.identifier)).toEqual(["linux-history-audio"]);
    expect(fsCaps[0].platforms).toEqual(["linux"]);
  });
});
