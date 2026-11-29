// Kōrero 1.44: the Meetings audio brief writes a spoken script first, and never
// sends the engine more than it can read whole. Run with `bun test unit-tests`.

import { describe, expect, test } from "bun:test";
import {
  MAX_BRIEF_WORDS,
  SHORTEN_PROMPT,
  draftSpokenScript,
  isEngineMissing,
  scriptWords,
  buildBriefPrompt,
  markdownToSpeech,
  spokenMinutes,
  LENGTHS,
  SPOKEN_RULES,
} from "../src/lib/briefScript";

const words = (n: number) => Array.from({ length: n }, (_, i) => `w${i}`).join(" ");

/** A fake model: answers each call in turn and records what it was sent. */
function fakePost(answers: string[]) {
  const calls: { text: string; prompt: string }[] = [];
  const post = async (text: string, prompt: string) => {
    calls.push({ text, prompt });
    return { status: "ok" as const, data: answers[calls.length - 1] ?? "" };
  };
  return { post, calls };
}

describe("draftSpokenScript", () => {
  test("meetings-brief-drafts-first: the notes go to the model, not to the engine", async () => {
    const notes = "## Decisions\n- **Ship** 1.44 on 12/10";
    const { post, calls } = fakePost(["Here is the brief. We agreed to ship on the twelfth."]);
    const script = await draftSpokenScript(notes, "Rewrite for the ear.", post);
    expect(calls).toHaveLength(1);
    expect(calls[0]).toEqual({ text: notes, prompt: "Rewrite for the ear." });
    expect(script).toBe("Here is the brief. We agreed to ship on the twelfth.");
  });

  test("a draft over the limit is shortened once", async () => {
    const { post, calls } = fakePost([words(MAX_BRIEF_WORDS + 40), words(240)]);
    const script = await draftSpokenScript("notes", "p", post);
    expect(calls).toHaveLength(2);
    expect(calls[1].prompt).toBe(SHORTEN_PROMPT);
    expect(scriptWords(script)).toBe(240);
  });

  test("brief-word-guard: still too long after shortening is refused, never rendered", async () => {
    const { post } = fakePost([words(500), words(MAX_BRIEF_WORDS + 1)]);
    expect(draftSpokenScript("notes", "p", post)).rejects.toThrow(/stops after about 330/);
  });

  test("a model error is passed on", async () => {
    const post = async () => ({ status: "error" as const, error: "No model is configured" });
    expect(draftSpokenScript("notes", "p", post)).rejects.toThrow("No model is configured");
  });
});

test("isEngineMissing matches the backend's message", () => {
  expect(isEngineMissing("On-device voice engine not found. Choose its folder in Settings → Models")).toBe(true);
  expect(isEngineMissing("TTS engine failed (exit code: 1).")).toBe(false);
  // Kōrero 1.54: the reason sent when no voice model or engine is set up.
  expect(isEngineMissing("No voice is set up yet. Download a voice model in Settings.")).toBe(true);
});

// Kōrero 1.54: the Audio Brief prompt and reading Markdown aloud.
test("buildBriefPrompt puts format, length and extra instructions before the spoken rules", () => {
  const p = buildBriefPrompt("Summarise for the board.", 150, "risks first");
  expect(p.startsWith("Summarise for the board. Aim for about 150 words. Also follow these instructions: risks first")).toBe(true);
  expect(p.endsWith(SPOKEN_RULES)).toBe(true);
  expect(buildBriefPrompt("  ", 280, "")).toContain("spoken audio brief. Aim for about 280 words.");
});

test("every format's standard prompt keeps the length and the rules", () => {
  for (const l of LENGTHS) expect(l.words).toBeGreaterThan(0);
  expect(spokenMinutes("word ".repeat(300))).toBe(2);
  expect(spokenMinutes("")).toBe(0.1);
});

test("markdownToSpeech reads headings, lists, tables and links as plain sentences", () => {
  const md = [
    "# Programme review",
    "",
    "Harbour Rescue Trust confirmed **$42,500** for [training](https://example.com/x).",
    "",
    "- First action",
    "  - *Detail*",
    "",
    "| Owner | Due |",
    "| --- | --- |",
    "| Mere \\| Tuhoe | 28 Feb |",
    "",
    "```",
    "code is skipped",
    "```",
    "See https://example.com for more.",
  ].join("\n");
  const s = markdownToSpeech(md);
  expect(s).toContain("Programme review.");
  expect(s).toContain("Harbour Rescue Trust confirmed $42,500 for training.");
  // Nested tags cannot leave a tag behind (CodeQL, PR #34).
  expect(markdownToSpeech("Before <scr<script>ipt>alert(1)</script> after")).not.toMatch(/[<>]/);
  expect(s).toContain("First action.\nDetail.");
  expect(s).toContain("Owner, Due.\nMere | Tuhoe, 28 Feb.");
  expect(s).not.toContain("code is skipped");
  expect(s).not.toContain("http");
  expect(s).not.toMatch(/[#*`]/);
});
