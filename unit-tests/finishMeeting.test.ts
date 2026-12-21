import { describe, expect, test } from "bun:test";
import { finishMeeting } from "../src/stores/finishMeeting";
import type { CallRebuildOutcome } from "../src/stores/meetingJobsStore";

const run = async (outcomes: CallRebuildOutcome[] | null, idle = [true, true, true, true], notes = true) => {
  const did: string[] = [];
  let i = 0;
  await finishMeeting({
    rebuild: outcomes && (async () => { did.push("rebuild"); return outcomes[Math.min(i++, outcomes.length - 1)]; }),
    notesFromLive: notes ? async () => void did.push("notes") : null,
    whenIdle: async () => idle.shift() ?? true,
    skipped: (why) => void did.push(`skipped: ${why}`),
  });
  return did;
};

describe("finishing a meeting after Stop", () => {
  test("a failed rebuild still gets notes, from the live transcript", async () => {
    expect(await run(["failed"])).toEqual(["rebuild", "notes"]);
  });
  test("nothing to rebuild from: notes from the live transcript", async () => {
    expect(await run(null)).toEqual(["notes"]);
  });
  test("a rebuild that landed wrote its own notes; a deleted meeting gets none", async () => {
    expect(await run(["landed"])).toEqual(["rebuild"]);
    expect(await run(["missing"])).toEqual(["rebuild"]);
  });
  test("busy is tried again, three times at most", async () => {
    expect(await run(["busy", "landed"])).toEqual(["rebuild", "rebuild"]);
    expect(await run(["busy"])).toEqual(["rebuild", "rebuild", "rebuild", "skipped: Other work kept starting first."]);
  });
  test("notes that are off stay off, whatever the rebuild did", async () => {
    expect(await run(["failed"], undefined, false)).toEqual(["rebuild"]);
  });
  test("waiting too long for the notes is said, not silent", async () => {
    // One wait after the failed rebuild, before the notes.
    const did = await run(["failed"], [false]);
    expect(did[1]).toStartWith("skipped: The notes were not written");
  });
});
