// Kōrero 1.59: is this library already on disk? Opening Meetings used to write the
// whole library back within half a second, edits or not, and each write replaced the
// one copy kept beside it with the same thing.

export interface SaveGate {
  /** The library as read from disk. Never call it for a list that came from anywhere else. */
  loaded(json: string): void;
  needsSave(json: string): boolean;
  /** Handed to the save queue. */
  queued(json: string): void;
  /** That save did not reach the disk: the same content needs saving again. */
  failed(json: string): void;
}

export function createSaveGate(): SaveGate {
  let last: string | null = null;
  return {
    loaded: (json) => void (last = json),
    needsSave: (json) => json !== last,
    queued: (json) => void (last = json),
    failed: (json) => {
      if (last === json) last = null;
    },
  };
}
