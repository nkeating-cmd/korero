// Kōrero 1.58: which optional rows the Today health card shows.

/** The Version row appears only while an update is waiting to be installed. */
export function showVersionRow(
  update: { version: string } | null | undefined,
): boolean {
  return !!update && update.version.trim().length > 0;
}
