// Kōrero 1.59: is this library already on disk? Opening Meetings used to write the
// whole library back within half a second, edits or not, and each write replaced the
// one copy kept beside it with the same thing.

export interface SaveGate {
  /** The library as read from disk. Never call it for a list that came from anywhere else. */
  loaded(json: string): void;
  needsSave(json: string): boolean;
  /** For the last save before the view goes: true until that content is known to be on disk,
   *  because nobody is left to try again if a save still in the queue fails. */
  needsFinalSave(json: string): boolean;
  /** Handed to the save queue. */
  queued(json: string): void;
  /** That save reached the disk. */
  landed(json: string): void;
  /** That save did not reach the disk: the same content needs saving again. */
  failed(json: string): void;
}

export function createSaveGate(): SaveGate {
  let last: string | null = null;
  let onDisk: string | null = null;
  return {
    loaded: (json) => void (last = onDisk = json),
    needsSave: (json) => json !== last,
    // Not what is on disk, or something else is still on its way there.
    needsFinalSave: (json) => json !== onDisk || json !== last,
    landed: (json) => void (onDisk = json),
    queued: (json) => void (last = json),
    failed: (json) => {
      if (last === json) last = null;
    },
  };
}
