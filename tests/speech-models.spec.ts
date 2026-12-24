import { test, expect } from "@playwright/test";
import { installTauriMock, argsOf } from "./support/tauriMock";

/**
 * Kōrero 1.61 (B4): the advice at the top of Speech models comes from the
 * models offered and says which one is in use. All data is invented.
 */

const model = (
  id: string,
  name: string,
  engine: string,
  languages: string[],
  downloaded: boolean,
  size: number,
) => ({
  id,
  name,
  description: "",
  filename: id,
  url: null,
  sha256: null,
  size_mb: size,
  is_downloaded: downloaded,
  is_downloading: false,
  partial_size: 0,
  is_directory: true,
  engine_type: engine,
  accuracy_score: 0.8,
  speed_score: 0.8,
  supports_translation: false,
  is_recommended: id.startsWith("parakeet"),
  supported_languages: languages,
  supports_language_selection: true,
  is_custom: false,
});

const catalogue = [
  model(
    "parakeet-tdt-0.6b-v3",
    "Parakeet V3",
    "Parakeet",
    ["en", "de"],
    true,
    456,
  ),
  model(
    "cohere-transcribe-2-nano-int8",
    "Cohere Transcribe 2 Nano (Dec 2026)",
    "Cohere2",
    ["en"],
    true,
    417,
  ),
  model(
    "cohere-transcribe-2-int8",
    "Cohere Transcribe 2 (Dec 2026)",
    "Cohere2",
    ["en"],
    false,
    1873,
  ),
  model("turbo", "Whisper Turbo", "Whisper", ["en", "mi"], false, 1549),
  model("large", "Whisper Large", "Whisper", ["en", "mi"], false, 1031),
];

test("Speech models says which model to use, from the models offered", async ({
  page,
}) => {
  await installTauriMock(page, [], {
    get_available_models: catalogue,
    get_current_model: "parakeet-tdt-0.6b-v3",
  });
  await page.goto("/");
  await page
    .getByRole("button", { name: "Speech models", exact: true })
    .click();
  const advice = page.getByRole("region", { name: "Choosing a model" });
  await expect(advice).toContainText("In use: Parakeet V3");
  await expect(advice.getByText("In use", { exact: true })).toHaveCount(0);
  await expect(advice).not.toContainText("the default");
  await expect(advice).toContainText("Te reo Māori");
  await expect(
    advice.getByRole("button", { name: "Download Whisper Turbo" }),
  ).toBeVisible();
  await advice
    .getByRole("button", { name: "Use Cohere Transcribe 2 Nano" })
    .click();
  expect(await argsOf(page, "set_active_model")).toEqual({
    modelId: "cohere-transcribe-2-nano-int8",
  });
});

test("Use says why when it can't switch", async ({ page }) => {
  await installTauriMock(page, [], {
    get_available_models: catalogue,
    get_current_model: "parakeet-tdt-0.6b-v3",
    set_active_model: {
      __reject: "Another speech model is still loading. Try again in a minute.",
    },
  });
  await page.goto("/");
  await page
    .getByRole("button", { name: "Speech models", exact: true })
    .click();
  await page
    .getByRole("region", { name: "Choosing a model" })
    .getByRole("button", { name: "Use Cohere Transcribe 2 Nano" })
    .click();
  await expect(
    page.getByText(
      "Couldn't switch to Cohere Transcribe 2 Nano (Dec 2026). Another speech model is still loading. Try again in a minute.",
    ),
  ).toBeVisible();
});
