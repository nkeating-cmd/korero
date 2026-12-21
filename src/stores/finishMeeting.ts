// Kōrero 1.59: what happens to a meeting after Stop has saved it, for calls and
// room meetings alike: rebuild the transcript from the recording, and if that can't
// be done, write the notes from the live transcript. Until 1.59 only calls had the
// second half: a room rebuild that failed left a meeting with no notes.
//
// Free of Tauri and React on purpose, so the rules are unit-tested.

import type { CallRebuildOutcome } from "./meetingJobsStore";

export interface FinishSteps {
  /** Rebuild the transcript (and, inside, write the notes from it). Null: nothing to rebuild from. */
  rebuild: (() => Promise<CallRebuildOutcome>) | null;
  /** Write the notes from the live transcript ("busy": another job got in first, nothing was
   *  tried). Null: notes are off, or there is no live text. */
  notesFromLive: (() => Promise<"busy" | "done">) | null;
  /** Resolves true once nothing else is running, false if that took too long. */
  whenIdle: () => Promise<boolean>;
  /** The meeting was left as it is; say why. */
  skipped: (why: string) => void;
}

export async function finishMeeting(a: FinishSteps): Promise<void> {
  let outcome: CallRebuildOutcome | "none" = "none";
  if (a.rebuild) {
    // Someone may start a job in the moment between "idle" and the claim: wait again.
    for (let attempt = 0; attempt < 3; attempt++) {
      outcome = await a.rebuild();
      if (outcome !== "busy" || !(await a.whenIdle())) break;
    }
  }
  if (outcome === "busy") {
    a.skipped("Other work kept starting first.");
    return;
  }
  // "landed": the rebuild wrote the notes. "missing": the meeting was deleted meanwhile.
  if (outcome === "landed" || outcome === "missing" || !a.notesFromLive) return;
  for (let attempt = 0; attempt < 3; attempt++) {
    if (!(await a.whenIdle())) break;
    if ((await a.notesFromLive()) !== "busy") return;
  }
  a.skipped("The notes were not written: Kōrero was busy with other work for too long.");
}
