// Kōrero 1.58.1: the live "Change device" menus only show once the device
// list is loaded. In 1.58.0 only the pre-meeting pickers loaded it, so a
// meeting started from Today, the tray or a shortcut had no menu at all.
// These checks read the source, because the store needs a running app.
// Run with `bun test unit-tests`.

import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";

const src = (...p: string[]) =>
  readFileSync(join(import.meta.dir, "..", "src", ...p), "utf8");

/** The body of a store action, from its name to the next action. */
const action = (code: string, name: string) => {
  const start = code.indexOf(`    ${name}: async`);
  expect(start).toBeGreaterThan(-1);
  const next = code.slice(start + 1).search(/\n    [a-zA-Z]+: (async )?\(/);
  return code.slice(start, next === -1 ? undefined : start + 1 + next);
};

describe("live meeting device menu", () => {
  const store = src("stores", "recorderStore.ts");

  test("starting a meeting loads the device list", () => {
    expect(action(store, "start")).toContain("loadDeviceOptions()");
  });

  test("reopening the app mid-meeting loads the device list", () => {
    expect(action(store, "restore")).toContain("loadDeviceOptions()");
  });

  test("the live view loads the list if it is still missing", () => {
    const view = src("components", "meetings", "LiveMeetingView.tsx");
    expect(view).toMatch(
      /if \(recording && !deviceOptions\) void useRecorder\.getState\(\)\.loadDeviceOptions\(\)/,
    );
  });
});
