// Kōrero 1.58: notes or clean-up with an Ollama model that isn't downloaded.
// Run with `bun test unit-tests`.

import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import {
  NOT_DOWNLOADED,
  NO_MODELS_SEEN,
  MODEL_FOLDER_HELP,
  missingOllamaModel,
  ollamaSeesNoModels,
} from "../src/lib/missingModel";

const root = join(import.meta.dir, "..");
const en = JSON.parse(
  readFileSync(
    join(root, "src", "i18n", "locales", "en", "translation.json"),
    "utf8",
  ),
);

describe("missing Ollama model", () => {
  test("the backend and the frontend use the same words", () => {
    const rust = readFileSync(
      join(root, "src-tauri", "src", "cleanup_failure.rs"),
      "utf8",
    );
    expect(rust).toContain(
      `pub const NOT_DOWNLOADED: &str = "${NOT_DOWNLOADED}";`,
    );
    expect(en.ollama.modelMissing).toBe("{{model}} isn't downloaded in Ollama");
    expect(en.ollama.downloadIt).toBe("Download it");
    expect(en.ollama.chooseAnother).toBe("Choose another model");
  });

  test("the model name is read from the error", () => {
    expect(missingOllamaModel("gemma4:12b isn't downloaded in Ollama")).toBe(
      "gemma4:12b",
    );
    expect(
      missingOllamaModel(new Error("qwen3.5:4b isn't downloaded in Ollama")),
    ).toBe("qwen3.5:4b");
  });

  test("other errors are left alone", () => {
    expect(
      missingOllamaModel(
        "Ollama returned HTTP 500: llama runner process has terminated",
      ),
    ).toBeNull();
    expect(missingOllamaModel("Couldn't reach Ollama")).toBeNull();
    expect(missingOllamaModel(" isn't downloaded in Ollama")).toBeNull();
  });

  test("the notes job and the Today card both offer the fix", () => {
    const jobs = readFileSync(
      join(root, "src", "stores", "meetingJobsStore.ts"),
      "utf8",
    );
    expect(jobs).toContain("missingOllamaModel(e)");
    expect(jobs).toContain('i18n.t("ollama.downloadIt")');
    expect(jobs).toContain('i18n.t("ollama.chooseAnother")');
    const health = readFileSync(
      join(root, "src", "components", "today", "HealthPanel.tsx"),
      "utf8",
    );
    expect(health).toContain(
      "commands\n      .ollamaModelPresent(".replaceAll(
        "\n",
        health.includes("\r\n") ? "\r\n" : "\n",
      ),
    );
    expect(health).toContain('t("ollama.modelMissing"');
  });
});

// Kōrero 1.58 (L-031): Ollama answers but lists no models, as after the
// 15 Dec 2026 update that stopped it reading its model folder.
describe("Ollama can't see its models", () => {
  test("the backend and the frontend use the same words", () => {
    const rust = readFileSync(
      join(root, "src-tauri", "src", "cleanup_failure.rs"),
      "utf8",
    );
    expect(rust).toContain(
      `pub const NO_MODELS_SEEN: &str = "${NO_MODELS_SEEN}";`,
    );
    expect(en.ollama.noModelsSeen).toBe(
      "Ollama can't see its models. Its model folder may have changed after an update.",
    );
    expect(en.ollama.howToFix).toBe("How to fix");
  });

  test("the error is recognised, and is not read as one missing model", () => {
    const err =
      "Ollama can't see its models. Its model folder may have changed after an update.";
    expect(ollamaSeesNoModels(err)).toBe(true);
    expect(ollamaSeesNoModels(new Error(err))).toBe(true);
    expect(missingOllamaModel(err)).toBeNull();
    expect(ollamaSeesNoModels("gemma4:12b isn't downloaded in Ollama")).toBe(
      false,
    );
  });

  test("the fix steps are an https page in this repo", () => {
    expect(MODEL_FOLDER_HELP).toMatch(
      /^https:\/\/github\.com\/nkeating-cmd\/korero\/blob\/main\/docs\//,
    );
    const doc = MODEL_FOLDER_HELP.split("/blob/main/")[1];
    expect(readFileSync(join(root, doc), "utf8")).toContain("Model location");
  });

  test("the notes job and the Today card both say so", () => {
    const jobs = readFileSync(
      join(root, "src", "stores", "meetingJobsStore.ts"),
      "utf8",
    );
    expect(jobs).toContain("ollamaSeesNoModels(e)");
    const health = readFileSync(
      join(root, "src", "components", "today", "HealthPanel.tsx"),
      "utf8",
    );
    expect(health).toContain('modelPresent === "no_models"');
    expect(health).toContain('t("ollama.noModelsSeen")');
  });
});
