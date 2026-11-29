import { test, expect, type Page } from "@playwright/test";
import { installTauriMock, argsOf } from "./support/tauriMock";

/**
 * Kōrero 1.54 (D-017): voice models for audio briefs. Runs the real frontend
 * against the stand-in backend (tests/support/tauriMock.ts). It proves what the
 * pages say and which command a button calls; that Kokoro really speaks is the
 * Windows check in docs/TESTING.md. All data is invented.
 */

const models = (downloaded: boolean, active = downloaded) => [
  { id: "kokoro-small", name: "Kokoro (small)", description: "Quick on any computer.", size_mb: 98, downloaded, active },
  { id: "kokoro-full", name: "Kokoro (full quality)", description: "The full model.", size_mb: 331, downloaded: false, active: false },
];

const status = (ready: boolean) => ({
  engine: ready ? "kokoro" : "none",
  preference: "auto",
  ready,
  reason: ready ? null : "No voice is set up yet. Download a voice model on the Speech models page, under Text-to-speech.",
  models: models(ready),
  voices: [
    { id: "bf_emma", label: "Emma (British, female)" },
    { id: "bm_george", label: "George (British, male)" },
  ],
  voice: "bf_emma",
  external_ready: false,
  external_path: null,
  external_reason: "On-device voice engine not found.",
});

async function open(page: Page, label: string) {
  await page.goto("/");
  await page.getByText(label, { exact: true }).first().click();
}

test.describe("Voice models", () => {
  let pageErrors: string[];
  test.beforeEach(({ page }) => {
    pageErrors = [];
    page.on("pageerror", (e) => pageErrors.push(e.message));
  });
  test.afterEach(() => {
    expect(pageErrors, "uncaught errors on the page").toEqual([]);
  });

  test("with no voice, Models says why and offers the download", async ({ page }) => {
    await installTauriMock(page, [], { tts_status: status(false), tts_download_model: status(true) });
    await open(page, "Speech models");
    const section = page.getByTestId("voice-models");
    await expect(section.getByTestId("tts-not-ready")).toContainText("No voice is set up yet");
    await section.getByTestId("voice-model-kokoro-small").getByRole("button", { name: "Download" }).click();
    expect(await argsOf(page, "tts_download_model")).toEqual({ modelId: "kokoro-small" });
    await expect(section.getByTestId("tts-ready")).toContainText("Kokoro (small)");
  });

  test("a downloaded voice can be previewed and changed", async ({ page }) => {
    await installTauriMock(page, [], {
      tts_status: status(true),
      tts_set_choice: { ...status(true), voice: "bm_george" },
      tts_preview: { path: "C:/x/audio-brief-preview-1.wav", model: "kokoro-small", voice: "bf_emma", chars: 10, chunks: 1, load_ms: 1, phonemes_ms: 1, first_audio_ms: 2, total_ms: 3, audio_ms: 4000 },
    });
    await open(page, "Speech models");
    const section = page.getByTestId("voice-models");
    await section.getByTestId("tts-preview").click();
    expect(await argsOf(page, "tts_preview")).toEqual({ voice: "bf_emma", text: null });
    await expect(section.locator("audio")).toHaveCount(1);
  });

  test("Audio Brief: Render is disabled with the reason when no voice is set up", async ({ page }) => {
    await installTauriMock(page, [], { tts_status: status(false) });
    await open(page, "Audio briefs");
    await page.getByLabel("Source text").fill("Some notes to read.");
    // The stand-in notes model writes the script.
    await page.getByRole("button", { name: "Draft script" }).click();
    const render = page.getByRole("button", { name: "Render audio" });
    await expect(render).toBeDisabled();
    await expect(page.getByTestId("render-blocked")).toContainText("No voice is set up yet");
  });
});

test.describe("Audio briefs page (1.54)", () => {
  let pageErrors: string[];
  test.beforeEach(({ page }) => {
    pageErrors = [];
    page.on("pageerror", (e) => pageErrors.push(e.message));
  });
  test.afterEach(() => {
    expect(pageErrors, "uncaught errors on the page").toEqual([]);
  });

  test("the voice can be chosen and heard before any script exists", async ({ page }) => {
    await installTauriMock(page, [], {
      tts_status: status(true),
      tts_preview: { path: "C:/x/audio-brief-preview-2.wav", model: "kokoro-small", voice: "bm_george", chars: 10, chunks: 1, load_ms: 1, phonemes_ms: 1, first_audio_ms: 2, total_ms: 3, audio_ms: 4000 },
    });
    await open(page, "Audio briefs");
    const voice = page.getByTestId("brief-voice");
    await expect(voice).toContainText("Reads with Kokoro (small) on this computer.");
    await voice.getByTestId("brief-preview-voice").click();
    expect(await argsOf(page, "tts_preview")).toMatchObject({ voice: "bf_emma" });
    await expect(voice.getByTestId("brief-voice-audio")).toHaveCount(1);
    await voice.getByRole("button", { name: "Hear every voice" }).click();
    await expect(voice.getByTestId("brief-voice-gallery")).toContainText("George (British, male)");
  });

  test("your own instructions, length and extra instructions go into the draft prompt", async ({ page }) => {
    await installTauriMock(page, [], { tts_status: status(true) });
    await open(page, "Audio briefs");
    await page.getByLabel("Source text").fill("The quarterly review notes.");
    const fmt = page.getByTestId("brief-format");
    await fmt.getByRole("button", { name: "Standard brief" }).click();
    await page.getByText("Your own instructions", { exact: true }).last().click();
    await page.getByLabel("Your own instructions").fill("A board update, risks first.");
    await page.getByLabel("Extra instructions").fill("leave out names");
    await fmt.getByRole("button", { name: "Draft script" }).click();
    const args = (await argsOf(page, "meeting_post_process")) as { prompt: string };
    expect(args.prompt).toContain("A board update, risks first. Aim for about 280 words. Also follow these instructions: leave out names");
    await expect(page.getByLabel("Spoken script")).not.toHaveValue("");
  });

  test("an imported file becomes Markdown, and can be read as it is", async ({ page }) => {
    await installTauriMock(page, [], {
      tts_status: status(true),
      "plugin:dialog|open": "C:/docs/Programme review.docx",
      document_to_markdown: {
        name: "Programme review.docx",
        kind: "docx",
        markdown: "# Programme review\n\n- First action\n- Second action",
        words: 7,
        notes: ["1 picture(s) or drawing(s) were left out; only text comes across."],
      },
    });
    await open(page, "Audio briefs");
    await page.getByRole("button", { name: /Import a file/ }).click();
    expect(await argsOf(page, "document_to_markdown")).toEqual({ path: "C:/docs/Programme review.docx" });
    await expect(page.getByLabel("Source text")).toHaveValue("# Programme review\n\n- First action\n- Second action");
    await expect(page.getByTestId("brief-imported")).toContainText("Programme review.docx converted to Markdown");
    await page.getByRole("button", { name: "Use the text as it is" }).click();
    await expect(page.getByLabel("Spoken script")).toHaveValue("Programme review.\n\nFirst action.\nSecond action.");
  });

  // 1.54 final review: drafting goes to the AI clean-up provider, which can be a cloud
  // service. The page may say "nothing leaves your machine" only when it is local.
  test("with a cloud clean-up service, the page says drafting leaves this computer", async ({ page }) => {
    await installTauriMock(page, [], { tts_status: status(true), meeting_provider_is_local: false });
    await open(page, "Audio briefs");
    await expect(page.getByTestId("brief-draft-disclosure")).toContainText("Draft script sends the text to your AI clean-up service");
    await expect(page.getByTestId("brief-privacy")).not.toContainText("nothing leaves your machine");
  });

  test("with a local clean-up model, the page says nothing leaves the machine", async ({ page }) => {
    await installTauriMock(page, [], { tts_status: status(true), meeting_provider_is_local: true });
    await open(page, "Audio briefs");
    await expect(page.getByTestId("brief-privacy")).toContainText("On-device · nothing leaves your machine");
    await expect(page.getByTestId("brief-draft-disclosure")).toHaveCount(0);
  });
});
