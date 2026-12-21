import { describe, expect, test } from "bun:test";
import { finishMeeting } from "../src/stores/finishMeeting";
import type { CallRebuildOutcome } from "../src/stores/meetingJobsStore";

const run = async (outcomes: CallRebuildOutcome[] | null, idle = [true, true, true, true], notes = true, answers: ("busy" | "done")[] = []) => {
  const did: string[] = [];
  let i = 0;
  await finishMeeting({
    rebuild: outcomes && (async () => { did.push("rebuild"); return outcomes[Math.min(i++, outcomes.length - 1)]; }),
    notesFromLive: notes ? async () => { did.push("notes"); return answers.shift() ?? "done"; } : null,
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
  test("another job getting in first does not lose the notes", async () => {
    expect(await run(["failed"], undefined, true, ["busy"])).toEqual(["rebuild", "notes", "notes"]);
    const did = await run(["failed"], undefined, true, ["busy", "busy", "busy"]);
    expect(did.slice(0, 4)).toEqual(["rebuild", "notes", "notes", "notes"]);
    expect(did[4]).toStartWith("skipped: The notes were not written");
  });
  test("waiting too long for the notes is said, not silent", async () => {
    // One wait after the failed rebuild, before the notes.
    const did = await run(["failed"], [false]);
    expect(did[1]).toStartWith("skipped: The notes were not written");
  });
});
