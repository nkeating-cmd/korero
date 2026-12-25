import type { ModelInfo } from "@/bindings";

/**
 * Kōrero 1.61 (B4): the advice at the top of Speech models, worked out from
 * the catalogue rather than written once. The picks follow the catalogue's own
 * descriptions and scores: Transcribe 2 Nano is the quickest and accurate,
 * Transcribe 2 the most accurate; Whisper is the only family that lists te reo
 * Māori and the only one given your custom words while it listens.
 */
export const PICKS = {
  english: "cohere-transcribe-2-nano-int8",
  englishBest: "cohere-transcribe-2-int8",
  reo: "turbo",
  reoBest: "large",
} as const;

export interface Advice {
  inUse: ModelInfo | null;
  english: ModelInfo | null;
  englishBest: ModelInfo | null;
  reo: ModelInfo | null;
  reoBest: ModelInfo | null;
  /** Every model here that lists te reo Māori. */
  reoModels: ModelInfo[];
  /** True when only Whisper models list te reo Māori. */
  reoOnlyWhisper: boolean;
}

/** A model's name without its date, for use in a sentence. */
export const shortName = (m: ModelInfo): string =>
  m.name.replace(/\s*\([^)]*\)\s*$/, "");

export const adviceFor = (models: ModelInfo[], current: string): Advice => {
  const find = (id: string) => models.find((m) => m.id === id) ?? null;
  const reoModels = models.filter((m) => m.supported_languages.includes("mi"));
  return {
    inUse: find(current),
    english: find(PICKS.english),
    englishBest: find(PICKS.englishBest),
    reo: find(PICKS.reo) ?? reoModels[0] ?? null,
    reoBest: find(PICKS.reoBest),
    reoModels,
    reoOnlyWhisper:
      reoModels.length > 0 &&
      reoModels.every((m) => m.engine_type === "Whisper"),
  };
};
