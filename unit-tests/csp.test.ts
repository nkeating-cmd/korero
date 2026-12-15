// Kōrero 1.58: the webview talks only to the Rust side. Every LLM, update and
// download request goes through Rust commands, so connect-src names IPC only.
// Run with `bun test unit-tests`.

import { describe, expect, test } from "bun:test";
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join } from "node:path";

const root = join(import.meta.dir, "..");
const conf = JSON.parse(
  readFileSync(join(root, "src-tauri", "tauri.conf.json"), "utf8"),
);
const csp: string = conf.app.security.csp;
const directive = (name: string) =>
  csp
    .split(";")
    .map((s) => s.trim())
    .find((s) => s.startsWith(name + " ")) ?? "";

function files(dir: string): string[] {
  return readdirSync(dir).flatMap((f) => {
    const p = join(dir, f);
    return statSync(p).isDirectory()
      ? files(p)
      : /\.(ts|tsx)$/.test(f)
        ? [p]
        : [];
  });
}

describe("content security policy", () => {
  test("connect-src is exactly the app and its IPC", () => {
    expect(directive("connect-src")).toBe(
      "connect-src 'self' ipc: http://ipc.localhost tauri:",
    );
  });

  test("the frontend makes no network requests of its own", () => {
    for (const f of files(join(root, "src"))) {
      if (f.endsWith("bindings.ts")) continue;
      const text = readFileSync(f, "utf8");
      expect(text, f).not.toMatch(
        /\bfetch\(|\baxios\b|XMLHttpRequest|new WebSocket\(|new EventSource\(/,
      );
    }
  });
});
