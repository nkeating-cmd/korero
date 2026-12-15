// Kōrero 1.58: the one-line health summary. "Ready to go" only when nothing
// needs a look; otherwise just the count, plural-aware through i18next.

export type ReadySummary =
  | { key: "today.ready.ready"; count?: undefined }
  | { key: "today.ready.toLookAt"; count: number };

export function readySummary(warnings: number): ReadySummary {
  const n = Math.max(0, Math.floor(warnings));
  return n === 0
    ? { key: "today.ready.ready" }
    : { key: "today.ready.toLookAt", count: n };
}
