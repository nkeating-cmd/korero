import { describe, expect, test } from "bun:test";
import type { ModelInfo } from "../src/bindings";
import {
  adviceFor,
  shortName,
} from "../src/components/settings/models/advicePicks";

const model = (
  id: string,
  name: string,
  engine: ModelInfo["engine_type"],
  langs: string[],
): ModelInfo => ({
  id,
  name,
  description: "",
  filename: id,
  url: null,
  sha256: null,
  size_mb: 400,
  is_downloaded: false,
  is_downloading: false,
  partial_size: 0,
  is_directory: true,
  engine_type: engine,
  accuracy_score: 0.8,
  speed_score: 0.8,
  supports_translation: false,
  is_recommended: false,
  supported_languages: langs,
  supports_language_selection: true,
  is_custom: false,
});

const catalogue = [
  model("parakeet-tdt-0.6b-v3", "Parakeet V3", "Parakeet", ["en", "de"]),
  model(
    "cohere-transcribe-2-nano-int8",
    "Cohere Transcribe 2 Nano (Dec 2026)",
    "Cohere2",
    ["en"],
  ),
  model(
    "cohere-transcribe-2-int8",
    "Cohere Transcribe 2 (Dec 2026)",
    "Cohere2",
    ["en"],
  ),
  model("turbo", "Whisper Turbo", "Whisper", ["en", "mi"]),
  model("large", "Whisper Large", "Whisper", ["en", "mi"]),
];

describe("Speech models advice", () => {
  test("picks Transcribe 2 Nano for English and Whisper Turbo for te reo", () => {
    const a = adviceFor(catalogue, "cohere-transcribe-2-nano-int8");
    expect(a.inUse?.id).toBe("cohere-transcribe-2-nano-int8");
    expect(a.english?.id).toBe("cohere-transcribe-2-nano-int8");
    expect(a.englishBest?.id).toBe("cohere-transcribe-2-int8");
    expect(a.reo?.id).toBe("turbo");
    expect(a.reoBest?.id).toBe("large");
    expect(a.reoOnlyWhisper).toBe(true);
  });

  test("never calls Parakeet the default or the pick", () => {
    const a = adviceFor(catalogue, "parakeet-tdt-0.6b-v3");
    expect(a.inUse?.id).toBe("parakeet-tdt-0.6b-v3");
    expect([a.english?.id, a.reo?.id]).not.toContain("parakeet-tdt-0.6b-v3");
  });

  test("works from what is offered: no Turbo, no Cohere", () => {
    const few = [catalogue[0], catalogue[4]];
    const a = adviceFor(few, "");
    expect(a.inUse).toBeNull();
    expect(a.english).toBeNull();
    expect(a.reo?.id).toBe("large");
  });

  test("a model's date stays out of the sentence", () => {
    expect(shortName(catalogue[1])).toBe("Cohere Transcribe 2 Nano");
    expect(shortName(catalogue[3])).toBe("Whisper Turbo");
  });
});
