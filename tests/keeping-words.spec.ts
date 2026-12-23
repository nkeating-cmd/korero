import { test, expect, type Page } from "@playwright/test";
import {
  argsOf,
  installTauriMock,
  invoked,
  SETTINGS,
} from "./support/tauriMock";

/**
 * Kōrero 1.60: words that outlive their recording, note dictations that couldn't be
 * written out, and what the pill says. Invented data only.
 */
const entry = (id: number, text: string, has_audio: boolean) => ({
  id,
  file_name: `handy-${id}.wav`,
  timestamp: 1763600000 + id,
  saved: false,
  title: "",
  transcription_text: text,
  post_processed_text: null,
  post_process_prompt: null,
  post_process_requested: false,
  post_process_failure: null,
  has_audio,
});
const entries = [
  entry(2, "Send Mere the agenda for Thursday", true),
  entry(1, "Book the room in Ōtaki", false),
];
const notAsked = {
  ...SETTINGS,
  history_words_days: null,
  history_words_asked: false,
};
const asked = {
  ...SETTINGS,
  history_words_days: 90,
  history_words_asked: true,
};

const openHistory = async (page: Page) => {
  await page.goto("/");
  await page.getByRole("button", { name: "Dictation history" }).click();
};

let errors: string[];
test.beforeEach(({ page }) => {
  errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
});
test.afterEach(() => {
  expect(errors, "uncaught errors on the page").toEqual([]);
});

test("History asks once before it keeps words for longer", async ({ page }) => {
  await installTauriMock(page, [], {
    get_app_settings: notAsked,
    get_history_entries: { entries, has_more: false },
  });
  await openHistory(page);
  await page.getByRole("button", { name: "Keep words for 90 days" }).click();
  await expect
    .poll(() => argsOf(page, "set_history_words_days"))
    .toEqual({ days: 90 });
});

test("saying no is remembered too", async ({ page }) => {
  await installTauriMock(page, [], {
    get_app_settings: notAsked,
    get_history_entries: { entries, has_more: false },
  });
  await openHistory(page);
  await page.getByRole("button", { name: "Leave it as it is" }).click();
  await expect
    .poll(() => argsOf(page, "set_history_words_days"))
    .toEqual({ days: null });
});

test("a dictation without its recording keeps its words, and search finds it", async ({
  page,
}) => {
  await installTauriMock(page, [], {
    get_app_settings: asked,
    get_history_entries: { entries, has_more: false },
    search_history_entries: [entries[1]],
  });
  await openHistory(page);
  await expect(page.getByText("Keep your words for longer?")).toHaveCount(0);
  await expect(page.getByText("Book the room in Ōtaki")).toBeVisible();
  await expect(
    page.getByText("The recording has been deleted. The words are kept."),
  ).toHaveCount(1);
  await page.getByPlaceholder("Search your dictations").fill("otaki");
  await expect(page.getByText("Send Mere the agenda")).toHaveCount(0);
  await expect(page.getByText("Book the room in Ōtaki")).toBeVisible();
});

test.describe("History by day", () => {
  // The dictations' day depends on the time zone; Kōrero's people are in New Zealand.
  test.use({ timezoneId: "Pacific/Auckland" });
  test("History shows words first, by day, and opens the player only on Play (1.61)", async ({
    page,
  }) => {
    await installTauriMock(page, [], {
      get_app_settings: asked,
      get_history_entries: { entries, has_more: false },
      get_audio_file_path: "/recordings/handy-2.wav",
    });
    await openHistory(page);
    // Both are from 20 November 2025, so they sit under one dated heading.
    await expect(
      page.getByRole("heading", { name: /20 November 2025/ }),
    ).toHaveCount(1);
    await expect(
      page.getByText("Send Mere the agenda for Thursday"),
    ).toBeVisible();
    await expect(page.locator("audio")).toHaveCount(0);
    // Only the dictation that still has its recording can be played.
    await expect(page.getByTitle("Play the recording")).toHaveCount(1);
    await page.getByTitle("Play the recording").click();
    await expect
      .poll(() => argsOf(page, "get_audio_file_path"))
      .toEqual({ fileName: "handy-2.wav" });
    await expect(page.locator("audio")).toHaveCount(1);
    await page.getByTitle("Close the player").click();
    await expect(page.locator("audio")).toHaveCount(0);
  });
});

const left = { name: "note-1763600000000.wav", at: 1763600000000, seconds: 75 };
const openNotes = async (page: Page) => {
  await page.goto("/");
  await page.getByRole("button", { name: "Notes", exact: true }).click();
};
const noteText = (page: Page) =>
  page.evaluate(() => localStorage.getItem("korero.notes.v1") ?? "");

test("a left-over dictation goes into the note before its recording is deleted", async ({
  page,
}) => {
  await installTauriMock(page, [], {
    note_recordings: [left],
    note_retry_recording: "The figures are due on Friday",
  });
  await openNotes(page);
  await page.getByRole("button", { name: "Add to this note" }).click();
  await expect
    .poll(() => argsOf(page, "note_delete_recording"))
    .toEqual({ name: left.name });
  expect(await noteText(page)).toContain("The figures are due on Friday");
  await expect(
    page.getByRole("button", { name: "Add to this note" }),
  ).toHaveCount(0);
});

test("a recording stays when the note can't be saved", async ({ page }) => {
  await installTauriMock(page, [], {
    note_recordings: [left],
    note_retry_recording: "The figures are due on Friday",
  });
  await page.addInitScript(() => {
    const set = Storage.prototype.setItem;
    Storage.prototype.setItem = function (k: string, v: string) {
      if (k === "korero.notes.v1") throw new Error("storage full");
      set.call(this, k, v);
    };
  });
  await openNotes(page);
  await page.getByRole("button", { name: "Add to this note" }).click();
  await expect.poll(() => invoked(page)).toContain("note_retry_recording");
  await expect(
    page.getByRole("button", { name: "Add to this note" }),
  ).toBeEnabled();
  expect(await invoked(page)).not.toContain("note_delete_recording");
});

/** Hold one command's answer until `release` is called on the page. */
const hold = (page: Page, cmd: string) =>
  page.addInitScript((cmd) => {
    const w = window as unknown as {
      release: () => void;
      __TAURI_INTERNALS__: {
        invoke: (c: string, a: unknown) => Promise<unknown>;
      };
    };
    const gate = new Promise<void>((r) => (w.release = r));
    const invoke = w.__TAURI_INTERNALS__.invoke;
    w.__TAURI_INTERNALS__.invoke = async (c, a) => {
      const answer = await invoke(c, a);
      if (c === cmd) await gate;
      return answer;
    };
  }, cmd);
const release = (page: Page) =>
  page.evaluate(() => (window as unknown as { release: () => void }).release());
const editor = (page: Page) => page.locator("textarea").first();
// 1.61: clean-up is a choice in Dictate's menu.
const cleanUpNotes = async (page: Page) => {
  await page.getByRole("button", { name: "Dictation options" }).click();
  await page
    .getByRole("menuitemradio", { name: /^Transcribe \+ clean up/ })
    .click();
};

test("a note can't be processed while a left-over dictation is on its way in", async ({
  page,
}) => {
  await installTauriMock(page, [], {
    note_recordings: [left],
    note_retry_recording: "Rescued words",
  });
  await hold(page, "note_retry_recording");
  await openNotes(page);
  await cleanUpNotes(page);
  await editor(page).fill("Old text");
  const process = page.getByRole("button", { name: "Process note" });
  await expect(process).toBeEnabled();
  await page.getByRole("button", { name: "Add to this note" }).click();
  await expect(process).toBeDisabled();
  await release(page);
  await expect(editor(page)).toHaveValue(/Old text.*Rescued words/);
  await expect(process).toBeEnabled();
});

test("a note is locked while it is processed, and Undo brings it back", async ({
  page,
}) => {
  await installTauriMock(page, [], { note_post_process: "Cleaned" });
  await hold(page, "note_post_process");
  await openNotes(page);
  await cleanUpNotes(page);
  await editor(page).fill("Old text");
  await page.getByRole("button", { name: "Process note" }).click();
  await expect(editor(page)).not.toBeEditable();
  await release(page);
  await expect(editor(page)).toHaveValue("Cleaned");
  await page.getByRole("button", { name: "Undo" }).click();
  await expect(editor(page)).toHaveValue("Old text");
});

test("a note's controls fit on one line, with its settings one click away", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  await installTauriMock(page);
  await openNotes(page);
  const editorCard = page.getByRole("region", { name: "Note editor" });
  const bar = await editorCard
    .getByRole("toolbar", { name: "Note" })
    .boundingBox();
  expect(bar?.height).toBeLessThan(48);
  await expect(
    editorCard.getByText("Speech model", { exact: true }),
  ).toHaveCount(0);

  const settings = page.getByRole("button", { name: "Note settings" });
  await settings.click();
  const panel = page.getByRole("dialog", { name: "Note settings" });
  await expect(panel.getByText("Speech model", { exact: true })).toBeVisible();
  await expect(panel.getByText("AI model", { exact: true })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(panel).toBeHidden();
  await expect(settings).toBeFocused();

  // Clean-up is a choice in Dictate's menu, and Dictate says when it is on.
  await cleanUpNotes(page);
  await expect(
    page.getByRole("button", { name: "Dictate + clean up" }),
  ).toBeVisible();
});

test("keeping words for a shorter time asks first", async ({ page }) => {
  await installTauriMock(page, [], { get_app_settings: asked });
  await page.goto("/");
  await page.getByRole("button", { name: "Advanced" }).click();
  const choose = async (from: string, to: string) => {
    await page.getByRole("button", { name: from }).click();
    await page.getByRole("option", { name: to }).click();
  };
  await choose("90 days", "30 days");
  await expect(page.getByText("Delete older words now?")).toBeVisible();
  expect(await invoked(page)).not.toContain("set_history_words_days");
  await page.getByRole("button", { name: "Delete older words" }).click();
  await expect
    .poll(() => argsOf(page, "set_history_words_days"))
    .toEqual({ days: 30 });
});

test("a note dictation that fails is offered again", async ({ page }) => {
  await installTauriMock(page, [], {
    note_start_dictation: null,
    note_stop_dictation: {
      text: "",
      recording: left.name,
      error: "The model stopped",
      mic_lost: false,
    },
    note_recordings: [left],
  });
  await openNotes(page);
  await page.getByRole("button", { name: "Dictate", exact: true }).click();
  await page.getByRole("button", { name: /^Stop/ }).click();
  await expect(page.getByText("The recording is kept")).toBeVisible();
  await expect(
    page.getByRole("button", { name: "Add to this note" }),
  ).toBeVisible();
  expect(await invoked(page)).not.toContain("note_delete_recording");
});

/** Send the pill an event, as the Rust side does. */
const tell = (page: Page, event: string, payload: unknown) =>
  page.evaluate(
    ({ event, payload }) => {
      const w = window as unknown as Record<string, unknown> & {
        __koreroCalls: { cmd: string; args: unknown }[];
      };
      for (const c of w.__koreroCalls) {
        const a = c.args as { event?: string; handler?: number };
        if (c.cmd === "plugin:event|listen" && a.event === event)
          (w["_" + a.handler] as (e: unknown) => void)({
            event,
            id: 1,
            payload,
          });
      }
    },
    { event, payload },
  );

test.describe("the pill", () => {
  test.use({ viewport: { width: 336, height: 96 } });
  test.beforeEach(async ({ page }) => {
    await installTauriMock(page, []);
    await page.goto("/src/overlay/index.html");
    await expect
      .poll(() =>
        page.evaluate(() => document.querySelector(".korero-overlay") !== null),
      )
      .toBe(true);
    await expect.poll(() => invoked(page)).toContain("plugin:event|listen");
    await page.waitForTimeout(200);
  });

  test("a cancelled dictation can be brought back", async ({ page }) => {
    await tell(page, "show-overlay", "notice-cancelled");
    await page.getByRole("button", { name: "Undo" }).click();
    await expect.poll(() => invoked(page)).toContain("undo_cancel_dictation");
  });

  test("a stand-in microphone is named, hands-free too, and Stop stays", async ({
    page,
  }) => {
    await tell(page, "show-overlay", "recording");
    await tell(page, "overlay-microphone", "Microphone (Realtek Audio)");
    await expect(page.getByText("Using Realtek Audio")).toBeVisible();
    await tell(page, "show-overlay", "recording-latched");
    await expect(page.getByText("Using Realtek Audio")).toBeVisible();
    await expect(page.getByRole("button", { name: "Stop" })).toBeVisible();
    // 1.61: "Hands-free" (it was "Locked on"), once the microphone sends sound.
    await tell(page, "mic-level", Array(16).fill(0.4));
    await expect(page.getByText("Hands-free")).toBeVisible({ timeout: 8000 });
  });

  test("it says Starting until the microphone sends sound (1.61)", async ({
    page,
  }) => {
    await tell(page, "show-overlay", "recording");
    await expect(page.getByText("Starting")).toBeVisible();
    await expect(page.locator(".bar")).toHaveCount(0);
    await tell(page, "mic-level", Array(16).fill(0.4));
    await expect(page.getByText("Starting")).toBeHidden();
    await expect(page.locator(".bar")).toHaveCount(9);
    // Going hands-free keeps the sound level, beside the clock.
    await tell(page, "show-overlay", "recording-latched");
    await expect(page.getByText("Hands-free")).toBeVisible();
    await expect(page.locator(".bar")).toHaveCount(5);
    // The next dictation starts at Starting again.
    await tell(page, "hide-overlay", null);
    await tell(page, "show-overlay", "recording-latched");
    await expect(page.getByText("Starting")).toBeVisible();
  });

  test("it says Getting ready while the speech model loads (1.61)", async ({
    page,
  }) => {
    await tell(page, "overlay-model-loading", true);
    await tell(page, "show-overlay", "transcribing");
    await expect(page.getByText("Getting ready")).toBeVisible();
    await tell(page, "model-state-changed", {
      event_type: "loading_completed",
    });
    await expect(page.getByText("Transcribing")).toBeVisible();
  });

  test("a tick says how many words went in (1.61)", async ({ page }) => {
    await tell(page, "overlay-words", 42);
    await tell(page, "show-overlay", "done");
    await expect(page.getByRole("status")).toHaveText("42 words");
    await tell(page, "overlay-words", 1);
    await expect(page.getByRole("status")).toHaveText("1 word");
  });

  test("a microphone that didn't start is said, with a Fix", async ({
    page,
  }) => {
    await tell(page, "show-overlay", "notice-no-start");
    await expect(page.getByText("Microphone didn't start")).toBeVisible();
    await expect(page.getByRole("button", { name: "Fix" })).toBeVisible();
  });
});
