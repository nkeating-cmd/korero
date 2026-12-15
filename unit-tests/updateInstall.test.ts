// Kōrero 1.58: the Install button never restarts Kōrero mid-meeting.
// Run with `bun test unit-tests`.

import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import {
  INSTALL_BUSY,
  installDisabled,
  isInstallBusy,
} from "../src/lib/updateInstall";

describe("update install while busy", () => {
  test("the frontend matches the backend's busy error exactly", () => {
    const rust = readFileSync(
      join(import.meta.dir, "..", "src-tauri", "src", "update_check.rs"),
      "utf8",
    );
    expect(rust).toContain(`pub const INSTALL_BUSY: &str = "${INSTALL_BUSY}";`);
    expect(isInstallBusy(INSTALL_BUSY)).toBe(true);
    expect(isInstallBusy(new Error(INSTALL_BUSY))).toBe(true);
    expect(isInstallBusy("download: timed out")).toBe(false);
  });

  test("the Install button is off while a meeting records or an install runs", () => {
    expect(installDisabled(true, false)).toBe(true);
    expect(installDisabled(false, true)).toBe(true);
    expect(installDisabled(false, false)).toBe(false);
  });

  test("the webview may only check for updates; installs go through install_update", () => {
    const cap = JSON.parse(
      readFileSync(
        join(
          import.meta.dir,
          "..",
          "src-tauri",
          "capabilities",
          "default.json",
        ),
        "utf8",
      ),
    );
    const perms: unknown[] = cap.permissions;
    expect(perms).toContain("updater:allow-check");
    expect(perms).not.toContain("updater:default");
    expect(
      perms.some(
        (p) =>
          typeof p === "string" && /^updater:allow-(download|install)/.test(p),
      ),
    ).toBe(false);
  });
});
