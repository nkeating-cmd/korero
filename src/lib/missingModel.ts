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

// Kōrero 1.58 (L-031): Ollama answered but listed no models at all, so it
// has lost its model folder (cleanup_failure.rs NO_MODELS_SEEN). Downloading
// the model again would not help; the app links to the fix steps instead.
export const NO_MODELS_SEEN = "Ollama can't see its models";

/** The fix steps, opened in the default browser. */
export const MODEL_FOLDER_HELP =
  "https://github.com/nkeating-cmd/korero/blob/main/docs/ollama-model-folder.md";

/** True when the error says Ollama lists no models. */
export function ollamaSeesNoModels(error: unknown): boolean {
  const text = (
    error instanceof Error ? error.message : String(error ?? "")
  ).trim();
  return text.startsWith(NO_MODELS_SEEN);
}
