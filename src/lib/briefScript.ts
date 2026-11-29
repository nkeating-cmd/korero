// Kōrero 1.44: turning text into a script the voice engine can read whole.
//
// The voice engine renders a script in one generation and stops after about
// 330 words, without saying so. The Audio Brief page always drafted a short
// spoken script first; the Meetings "Audio brief" button sent the raw notes
// (Markdown, up to ~1,000 words) instead, so a fixed engine would have read
// part of them, headings and all. Both now go through `draftSpokenScript`.
//
// Pure apart from the injected `post` call, so it can be unit-tested.

/** Keep in step with `MAX_BRIEF_WORDS` in src-tauri/src/meeting.rs. */
export const MAX_BRIEF_WORDS = 330;

export const SHORTEN_PROMPT =
  "Shorten the spoken script below to under 250 words. Keep the most important points and the closing line; " +
  "keep it written for the ear (numbers as words, no headings, lists or symbols). Return ONLY the script text.";

export const scriptWords = (s: string): number => s.split(/\s+/).filter(Boolean).length;

/** The backend's message when no voice engine is set up. */
export const isEngineMissing = (msg: string): boolean =>
  /voice engine not found|no voice is set up/i.test(msg);

type Post = (text: string, prompt: string) => Promise<{ status: "ok"; data: string } | { status: "error"; error: string }>;

/**
 * Draft a spoken script from `text` with `prompt`; if the draft is too long
 * to render whole, ask once for a shorter one. Throws with a plain message if
 * it is still too long, so nothing is ever rendered cut off.
 */
export async function draftSpokenScript(text: string, prompt: string, post: Post): Promise<string> {
  const first = await post(text, prompt);
  if (first.status !== "ok") throw new Error(first.error);
  let script = first.data.trim();
  if (scriptWords(script) > MAX_BRIEF_WORDS) {
    const shorter = await post(script, SHORTEN_PROMPT);
    if (shorter.status !== "ok") throw new Error(shorter.error);
    script = shorter.data.trim();
  }
  const n = scriptWords(script);
  if (!script) throw new Error("The model returned an empty script.");
  if (n > MAX_BRIEF_WORDS) {
    throw new Error(
      `The script came out at ${n} words, and the voice engine stops after about ${MAX_BRIEF_WORDS}. ` +
        "Open Audio Brief to shorten it, then render.",
    );
  }
  return script;
}

// ---------------------------------------------------------------------------
// Kōrero 1.54: the Audio Brief page's own prompt, and Markdown read aloud.

/** How long a drafted brief should be. Words at about 150 a minute. */
export const LENGTHS: { id: string; label: string; words: number }[] = [
  { id: "short", label: "Short (about 1 minute)", words: 150 },
  { id: "standard", label: "Standard (about 2 minutes)", words: 280 },
  { id: "long", label: "Long (about 5 minutes)", words: 700 },
];

/** Rules every drafted script obeys (audio is linear; write for the ear). */
export const SPOKEN_RULES =
  " Write numbers as words (e.g. three hundred and eighty-three dollars); expand abbreviations on first use; remove URLs, reference codes, IDs and emoji; short one-idea sentences; NZ English; no titles, headings, or speaker labels. Return ONLY the script text.";

/**
 * The drafting prompt: the format's instruction (or the user's own), a target
 * length, and any extra instructions, then the spoken-script rules.
 */
export function buildBriefPrompt(instruction: string, words: number, extra: string): string {
  const base = instruction.trim() || "Rewrite the text below as a short spoken audio brief.";
  const more = extra.trim() ? ` Also follow these instructions: ${extra.trim()}` : "";
  return `${base} Aim for about ${words} words.${more}${SPOKEN_RULES}`;
}

/** Minutes of speech for a script, at about 150 words a minute (never below 0.1). */
export const spokenMinutes = (script: string): number =>
  Math.max(0.1, Math.round((scriptWords(script) / 150) * 10) / 10);

/**
 * Remove HTML-like tags. One pass can leave a tag behind from nested input such as
 * `<scr<script>ipt>`, so repeat until nothing changes, then drop stray brackets: the result
 * is spoken, never rendered, and speech needs no angle brackets (CodeQL, PR #34).
 */
function stripTags(text: string): string {
  let out = text;
  let before: string;
  do {
    before = out;
    out = out.replace(/<[^<>]*>/g, "");
  } while (out !== before);
  return out.replace(/[<>]/g, "");
}

/**
 * Markdown (an imported document, or notes) made ready to read aloud as it is:
 * symbols out, headings and list items end with a full stop so the voice pauses,
 * table rows read as comma-separated cells, links keep their words.
 */
export function markdownToSpeech(md: string): string {
  const lines = md.replace(/\r\n/g, "\n").split("\n");
  const out: string[] = [];
  let inCode = false;
  for (const raw of lines) {
    let line = raw.trim();
    if (line.startsWith("```")) {
      inCode = !inCode;
      continue;
    }
    if (inCode) continue;
    if (/^\|?\s*:?-{3,}/.test(line)) continue; // table separator row
    const isTable = line.startsWith("|") && line.endsWith("|");
    if (isTable) {
      line = line
        .slice(1, -1)
        .split(/(?<!\\)\|/)
        .map((c) => c.trim())
        .filter(Boolean)
        .join(", ");
    }
    const isHeading = /^#{1,6}\s/.test(line);
    const isItem = /^([-*+]|\d+[.)])\s/.test(line);
    line = line
      .replace(/^#{1,6}\s+/, "")
      .replace(/^>\s?/, "")
      .replace(/^([-*+]|\d+[.)])\s+/, "")
      .replace(/!\[([^\]]*)\]\([^)]*\)/g, "$1")
      .replace(/\[([^\]]+)\]\([^)]*\)/g, "$1")
      .replace(/https?:\/\/\S+/g, "");
    line = stripTags(line)
      .replace(/(\*\*|__|\*|_|`|~~)/g, "")
      .replace(/\\\|/g, "|")
      .replace(/\s+/g, " ")
      .trim();
    if (!line) {
      out.push("");
      continue;
    }
    if ((isHeading || isItem || isTable) && !/[.!?:;]$/.test(line)) line += ".";
    out.push(line);
  }
  return out
    .join("\n")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
}
