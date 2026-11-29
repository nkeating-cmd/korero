// Kōrero 1.54 UAT: Audio briefs, voice preview, playback and documents to Markdown, on the real
// build (not the stand-in backend). Needs a portable test copy started by launch.ps1 with a
// Kokoro voice model in its Data folder (docs/TESTING.md item 12). All data is invented.
// Writes: preview and brief WAVs in the test copy's own Data\meetings, and one temporary WAV in
// this user's Downloads folder (the portable Data folder is outside the asset scope, Downloads
// is inside it), removed at the end. Never run against the installed app.
// Exit 0 = every claim held, 1 = a claim failed, 2 = harness.
//   node scripts/uat-windows/audio-brief.mjs
import { chromium } from "playwright-core";
import { copyFileSync, existsSync, rmSync, statSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

console.log("SCRIPT=audio-brief.mjs");
const FIX = fileURLToPath(new URL("./fixtures/", import.meta.url));
const claims = [];
const claim = (name, ok, detail = "") => {
  claims.push(ok);
  console.log(`${ok ? "PASS" : "FAIL"}  ${name}${detail ? "  " + detail : ""}`);
};

let browser;
let tempWav = null;
try {
  browser = await chromium.connectOverCDP("http://127.0.0.1:9333");
  const pages = browser.contexts().flatMap((c) => c.pages());
  const page = pages.find((p) => !p.url().includes("overlay")) ?? pages[0];
  const pageErrors = [];
  page.on("pageerror", (e) => pageErrors.push(e.message));
  await page.evaluate(() => {
    window.__csp = [];
    document.addEventListener("securitypolicyviolation", (e) => window.__csp.push(`${e.violatedDirective} ${e.blockedURI}`));
  });
  /** Call a backend command; returns {ok, data} or {ok:false, error}. */
  const call = (cmd, args = {}) =>
    page.evaluate(
      async ([c, a]) => {
        try {
          return { ok: true, data: await window.__TAURI_INTERNALS__.invoke(c, a) };
        } catch (e) {
          return { ok: false, error: String(e) };
        }
      },
      [cmd, args],
    );

  const st = await call("tts_status");
  if (!st.ok || !st.data.ready) throw new Error(`no voice model in the test copy: ${st.error ?? st.data.reason}`);
  console.log(`ENGINE ${st.data.engine}; voices ${st.data.voices.length}`);

  // Documents to Markdown (Rust, through the real command).
  const docx = await call("document_to_markdown", { path: join(FIX, "board-update.docx") });
  const md = docx.ok ? docx.data.markdown : "";
  claim("Word: title and headings become # and ##", docx.ok && md.startsWith("# Harbour Bridge Cycleway") && md.includes("\n## Decisions needed"), docx.error ?? "");
  claim("Word: nested list keeps its level", md.includes("- Confirm the opening date\n  - Agree the media plan"));
  claim("Word: bold run and & entity survive", md.includes("**Weather is the main schedule risk.**") && md.includes("opening & within budget"));
  claim("Word: table becomes a Markdown table", md.includes("| Item | Status |\n| --- | --- |\n| Decking | Done |"));
  // PDF is held out of 1.54 (D-018): refused with a way forward, never parsed.
  const pdf = await call("document_to_markdown", { path: join(FIX, "field-report.pdf") });
  claim("a PDF is refused with a way forward", !pdf.ok && pdf.error.includes("PDF files can't be imported yet"), pdf.error ?? "converted");
  const missing = await call("document_to_markdown", { path: join(FIX, "does-not-exist.docx") });
  claim("a missing file is a clear error, not a crash", !missing.ok && /could not open/i.test(missing.error), missing.error ?? "");
  const legacy = await call("document_to_markdown", { path: join(FIX, "legacy.doc") });
  claim("an old .doc file is refused with a reason", !legacy.ok && legacy.error.length > 20, legacy.error ?? "");

  // Voice preview, then playback through the asset protocol (the 1.53.92 fault).
  const pv = await call("tts_preview", { voice: "bm_george", text: "Kia ora, I'm George. This is a short preview." });
  const pvPath = pv.ok ? pv.data.path : "";
  claim("preview makes a WAV with sound in it", pv.ok && existsSync(pvPath) && statSync(pvPath).size > 44_000, pv.error ?? pvPath);
  const dl = await call("plugin:path|resolve_directory", { directory: 7 });
  if (!dl.ok) throw new Error(`could not resolve Downloads: ${dl.error}`);
  tempWav = join(dl.data, `korero-uat-${Date.now()}.wav`);
  copyFileSync(pvPath, tempWav);
  const played = await page.evaluate(
    (p) =>
      new Promise((res) => {
        const a = new Audio();
        const t = setTimeout(() => res("timeout"), 8000);
        a.addEventListener("loadedmetadata", () => { clearTimeout(t); res(`ok ${a.duration.toFixed(2)}`); });
        a.addEventListener("error", () => { clearTimeout(t); res(`error ${a.error?.code}`); });
        a.src = window.__TAURI_INTERNALS__.convertFileSrc(p, "asset");
      }),
    tempWav,
  );
  claim("the player loads a WAV through the asset protocol", played.startsWith("ok "), played);

  // The page itself.
  await page.locator('[aria-label="Audio briefs"]').first().click();
  await page.getByTestId("brief-source").waitFor({ timeout: 8000 });
  const ids = ["brief-source", "brief-format", "brief-voice", "brief-preview-voice", "brief-privacy"];
  const present = [];
  for (const id of ids) present.push((await page.getByTestId(id).count()) > 0);
  claim("Source, Script, Voice, Preview and the privacy line are all on the page", present.every(Boolean), JSON.stringify(present));
  const local = await call("meeting_provider_is_local");
  const badgeEl = page.getByTestId("brief-privacy");
  const badge = (await badgeEl.count()) ? (await badgeEl.innerText()).trim() : "(no privacy line)";
  const saysStays = badge.includes("nothing leaves your machine");
  claim("the privacy line matches where drafting really goes", local.ok && saysStays === (local.data === true), `local=${local.data} badge="${badge}"`);
  claim("with a cloud clean-up service the page says so by the Draft button",
    local.data === true || (await page.getByTestId("brief-draft-disclosure").count()) === 1);
  const fmt = page.getByTestId("brief-format");
  await fmt.getByRole("button").first().click();
  // Wait for the list to open (1.53.96 run: counted before it had, a flaky FAIL).
  const listOpen = await page.getByText("Your own instructions", { exact: true }).last()
    .waitFor({ state: "visible", timeout: 5000 }).then(() => true, () => false);
  const execOpt = listOpen ? await page.getByText("Executive summary", { exact: true }).count() : 0;
  const ownOpt = listOpen ? 1 : 0;
  await page.keyboard.press("Escape");
  claim("the formats include Executive summary and your own instructions", execOpt > 0 && ownOpt > 0);
  const voice = page.getByTestId("brief-voice");
  await voice.getByRole("button", { name: "Hear every voice" }).click();
  const gallery = page.getByTestId("brief-voice-gallery");
  await gallery.waitFor({ timeout: 5000 });
  const rows = await gallery.getByRole("button").count();
  claim("Hear every voice offers every voice", rows >= st.data.voices.length, `${rows} buttons for ${st.data.voices.length} voices`);
  await voice.getByTestId("brief-preview-voice").click();
  await page.getByTestId("brief-voice-audio").waitFor({ timeout: 20000 });
  claim("Preview voice puts a clip in the player", !!(await page.getByTestId("brief-voice-audio").getAttribute("src")));

  // Read a document as it is: Markdown symbols are not spoken.
  await page.getByLabel("Source text").fill(md);
  await page.getByRole("button", { name: "Use the text as it is" }).click();
  const spoken = await page.getByLabel("Spoken script").inputValue();
  claim("Use the text as it is drops Markdown symbols", spoken.includes("Harbour Bridge Cycleway") && !/[#|*]/.test(spoken), spoken.slice(0, 80));

  const csp = await page.evaluate(() => window.__csp);
  claim("no security-policy blocks and no page errors", csp.length === 0 && pageErrors.length === 0, JSON.stringify([...csp, ...pageErrors]));
} catch (e) {
  console.log("HARNESS", e.message.split("\n")[0]);
  process.exitCode = 2;
} finally {
  if (tempWav) rmSync(tempWav, { force: true });
}
if (process.exitCode !== 2) {
  const failed = claims.filter((c) => !c).length;
  console.log(failed ? `RESULT ${failed} failed EXIT=1` : `RESULT all ${claims.length} passed EXIT=0`);
  process.exitCode = failed ? 1 : 0;
}
process.exit();
