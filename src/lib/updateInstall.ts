// Kōrero 1.58: the Install button and the update toasts share these rules.

/** The exact error `install_update` returns while a meeting or other work is running. */
export const INSTALL_BUSY = "Finish your meeting first";

/** True when the install was refused because Kōrero is busy, not because it failed. */
export function isInstallBusy(error: unknown): boolean {
  const text = error instanceof Error ? error.message : String(error ?? "");
  return text.trim() === INSTALL_BUSY;
}

/** The Install button can't be used while a meeting is being recorded. */
export function installDisabled(
  recording: boolean,
  installing: boolean,
): boolean {
  return recording || installing;
}
