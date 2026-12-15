import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";

// Kōrero 1.54: in-app playback (Audio briefs, voice previews, meeting audio,
// dictation history) loads files through the asset protocol. On Windows the
// webview asks for http://asset.localhost/..., and $APPDATA is already the
// app's own folder (...\Roaming\com.kyt.korero). Both were wrong from v1.28 to
// 1.53.92, so nothing played. These checks fail if either regresses.
const conf = JSON.parse(readFileSync(join(import.meta.dir, "..", "src-tauri", "tauri.conf.json"), "utf8"));
const csp: string = conf.app.security.csp;
const scope: string[] = conf.app.security.assetProtocol.scope.allow;
const directive = (name: string) => csp.split(";").map((s) => s.trim()).find((s) => s.startsWith(name + " ")) ?? "";

describe("asset protocol playback", () => {
  test("media-src and img-src allow the Windows asset origin", () => {
    expect(directive("media-src").split(/\s+/)).toContain("http://asset.localhost");
    expect(directive("img-src").split(/\s+/)).toContain("http://asset.localhost");
  });
  test("the scope names the audio folders inside the app's own data folder", () => {
    expect(scope).toContain("$APPDATA/meetings/**");
    expect(scope).toContain("$APPDATA/recordings/**");
    expect(scope.some((s) => s.includes("com.kyt.korero"))).toBe(false);
    expect(scope).not.toContain("$APPDATA/**");
  });
  // Kōrero 1.58: whole user folders are never in the static scope. The custom
  // recording folder and imported files are allowed one by one at run time
  // (src-tauri/src/asset_scope.rs).
  test("the scope never names whole user folders", () => {
    for (const s of scope) {
      expect(s.startsWith("$APPDATA/")).toBe(true);
      expect(s).not.toMatch(/^\$(AUDIO|DOCUMENT|DOWNLOAD|HOME|DESKTOP|PICTURE|VIDEO|PUBLIC)\b/);
    }
    expect(scope).toEqual(["$APPDATA/meetings/**", "$APPDATA/recordings/**"]);
  });
});
