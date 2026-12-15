// Kōrero 1.58: notes or clean-up with an Ollama model that isn't downloaded.
// Run with `bun test unit-tests`.

import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { NOT_DOWNLOADED, missingOllamaModel } from "../src/lib/missingModel";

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
      "commands\n      .ollamaModelPresent(".replace(
        "\n",
        health.includes("\r\n") ? "\r\n" : "\n",
      ),
    );
    expect(health).toContain('t("ollama.modelMissing"');
  });
});
