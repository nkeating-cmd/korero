// Kōrero 1.58: a notes or clean-up run whose Ollama model isn't downloaded.
// The backend says "<model> isn't downloaded in Ollama" (cleanup_failure.rs
// NOT_DOWNLOADED); the app offers "Download it" and "Choose another model".

export const NOT_DOWNLOADED = "isn't downloaded in Ollama";

/** The missing model's name, or null when the error is about something else. */
export function missingOllamaModel(error: unknown): string | null {
  const text = (
    error instanceof Error ? error.message : String(error ?? "")
  ).trim();
  if (!text.endsWith(NOT_DOWNLOADED)) return null;
  const model = text.slice(0, -NOT_DOWNLOADED.length).trim();
  return model.length > 0 && !/\s/.test(model) ? model : null;
}
