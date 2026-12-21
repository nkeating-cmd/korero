import { describe, expect, test } from "bun:test";
import { createSaveGate } from "../src/stores/saveGate";
import { LIBRARY_DAMAGED } from "../src/stores/meetingsBridge";

describe("saveGate", () => {
  test("a library that was only opened is not written back", () => {
    const g = createSaveGate();
    g.loaded("[1]");
    expect(g.needsSave("[1]")).toBe(false);
    expect(g.needsSave("[1,2]")).toBe(true);
  });

  test("a list that did not come from disk is saved, even an empty one", () => {
    expect(createSaveGate().needsSave("[]")).toBe(true);
  });

  test("an edit undone after its save is saved again", () => {
    const g = createSaveGate();
    g.loaded("[1]");
    g.queued("[1,2]");
    expect(g.needsSave("[1,2]")).toBe(false);
    expect(g.needsSave("[1]")).toBe(true);
  });

  test("closing while a save is still in the queue saves again", () => {
    const g = createSaveGate();
    g.loaded("[1]");
    expect(g.needsFinalSave("[1]")).toBe(false);
    g.queued("[2]");
    expect(g.needsFinalSave("[2]")).toBe(true);
    g.landed("[2]");
    expect(g.needsFinalSave("[2]")).toBe(false);
  });

  test("an edit undone while its save is in the queue: closing puts the old one back", () => {
    const g = createSaveGate();
    g.loaded("[1]");
    g.queued("[2]");
    expect(g.needsFinalSave("[1]")).toBe(true);
  });

  test("a failed save is tried again, unless a newer one is queued", () => {
    const g = createSaveGate();
    g.queued("[1]");
    g.failed("[1]");
    expect(g.needsSave("[1]")).toBe(true);
    g.queued("[1]");
    g.queued("[2]");
    g.failed("[1]");
    expect(g.needsSave("[2]")).toBe(false);
  });
});

test("the frontend knows a damaged library by the backend's exact words", async () => {
  const rust = await Bun.file(`${import.meta.dir}/../src-tauri/src/meeting_library.rs`).text();
  expect(rust).toContain(`pub const DAMAGED: &str = "${LIBRARY_DAMAGED}";`);
});
