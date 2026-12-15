// Kōrero 1.58: small UX rules on Today, the In use panel, the transcript and
// AI-written notes. Run with `bun test unit-tests`.

import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import i18next from "i18next";
import { readySummary } from "../src/lib/readySummary";
import { showVersionRow } from "../src/lib/healthRows";
import { safeExternalLink } from "../src/lib/links";
import { cleanupState } from "../src/components/shell/inUseModel";
import { showOthersChip } from "../src/components/meetings/model";

const en = JSON.parse(
  readFileSync(
    join(
      import.meta.dir,
      "..",
      "src",
      "i18n",
      "locales",
      "en",
      "translation.json",
    ),
    "utf8",
  ),
);
const i18n = i18next.createInstance();
await i18n.init({ lng: "en", resources: { en: { translation: en } } });
const say = (warnings: number) => {
  const s = readySummary(warnings);
  return i18n.t(s.key, { count: s.count });
};

describe("health summary", () => {
  test("'Ready to go' only when nothing needs a look", () => {
    expect(say(0)).toBe("Ready to go");
    expect(say(1)).toBe("1 thing to look at");
    expect(say(3)).toBe("3 things to look at");
    expect(say(2)).not.toContain("Ready to go");
  });
  test("the Today card uses the shared summary", () => {
    const src = readFileSync(
      join(
        import.meta.dir,
        "..",
        "src",
        "components",
        "today",
        "HealthPanel.tsx",
      ),
      "utf8",
    );
    expect(src).toContain("readySummary(");
    expect(src).not.toContain("to look at`");
  });
  test("the Version row shows only while an update waits", () => {
    expect(showVersionRow(null)).toBe(false);
    expect(showVersionRow(undefined)).toBe(false);
    expect(showVersionRow({ version: "1.58.0" })).toBe(true);
  });
});

describe("clean-up with no prompt", () => {
  const ollama = {
    id: "ollama",
    label: "Ollama",
    base_url: "http://127.0.0.1:11434/v1",
    is_local_provider: true,
  };
  const base = {
    enabled: true,
    provider: ollama,
    model: "gemma4:12b",
    promptName: null,
    routingOn: false,
    ollamaUp: true,
  };
  test("warns and offers to choose a prompt", () => {
    expect(cleanupState(base)).toMatchObject({
      level: "warn",
      action: "choose_prompt",
      detail: "No prompt chosen",
    });
    expect(en.inUse.choosePrompt).toBe("Choose a prompt");
  });
  test("a chosen prompt is fine; clean-up off never asks", () => {
    expect(
      cleanupState({ ...base, promptName: "Clean transcript" }).action,
    ).toBeUndefined();
    expect(cleanupState({ ...base, enabled: false }).action).toBeUndefined();
  });
});

describe("Others chip", () => {
  test("hidden once callers have names", () => {
    expect(
      showOthersChip({
        mode: "call",
        callersFound: 2,
        callerNames: ["Aroha", ""],
      }),
    ).toBe(false);
  });
  test("shown while callers are unnamed or not split", () => {
    expect(
      showOthersChip({ mode: "call", callersFound: 2, callerNames: ["", " "] }),
    ).toBe(true);
    expect(
      showOthersChip({ mode: "call", callersFound: 1, callerNames: ["Aroha"] }),
    ).toBe(true);
    expect(showOthersChip({ mode: "call" })).toBe(true);
  });
  test("never in the room", () =>
    expect(showOthersChip({ mode: "room" })).toBe(false));
});

describe("links in AI notes", () => {
  test("https links open", () => {
    expect(safeExternalLink("https://www.govt.nz/x?y=1")).toBe(
      "https://www.govt.nz/x?y=1",
    );
  });
  test("anything else is not clickable", () => {
    for (const bad of [
      "http://example.com",
      "javascript:alert(1)",
      "file:///C:/Windows/win.ini",
      "\\\\server\\share",
      "https://user:pw@example.com",
      "/relative",
      "",
      null,
      undefined,
    ]) {
      expect(safeExternalLink(bad)).toBeNull();
    }
  });
  test("the renderer opens links through the opener plugin", () => {
    const src = readFileSync(
      join(
        import.meta.dir,
        "..",
        "src",
        "components",
        "ui",
        "MarkdownInner.tsx",
      ),
      "utf8",
    );
    expect(src).toContain("safeExternalLink(href)");
    expect(src).toContain("openUrl(url)");
    expect(src).toContain("e.preventDefault()");
  });
});
