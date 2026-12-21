// Kōrero (v1.30.2, reworked 2026-09-25): ALL long-running meeting work lives
// here, outside React, so it survives leaving the Meetings tab.
//
// HISTORY. v1.30.2 lifted post-processing (the notes) out of MeetingsSettings,
// because App.tsx unmounts the active section's component on every tab change
// and the notes were being generated into a dead `setState`. It left three
// things behind, and those are what "it doesn't run in the background" kept
// meaning after v1.30.2:
//
//   - STOP. Turning a stopped recording into a meeting happened inside the
//     view. Leaving the tab while it said "Processing…" meant the meeting was
//     never created; only the WAVs survived, in the Recordings list.
//   - TRANSCRIPTION (Re-transcribe, Transcribe + post-process, Import,
//     Recover). The result was written to disk "because the view is gone" by
//     checking the STARTING view's own mountedRef — so if you had come back in
//     the meantime, the new view saved its older copy over it. See
//     meetingsBridge.ts for that race and its fix.
//   - BUSY STATE. Spinners and progress for all of the above were component
//     state, so coming back mid-run showed idle buttons over running work, and
//     a second click queued a duplicate run.
//
// Now: one job slot for model work (`job`: notes, refine), one for
// transcription work (`task`), and a `stopping` flag for Stop. Every result is
// handed to `meetingsBridge`, which puts it in whichever Meetings view is open,
// or on disk if none is. The view only READS this store to draw its buttons.
//
// Scope stays "one at a time" (task OR job), as before: the transcription
// engine and the local model are both single, shared resources. Stop is never
// refused — it must always be possible to end a meeting.

import { create } from "zustand";
import { listen } from "@tauri-apps/api/event";
import { toast } from "sonner";
import { commands, type DeviceChange } from "@/bindings";
import { logActivity } from "./activityStore";
import i18n from "i18next";
import { useNav } from "./navStore";
import { useOllamaJob } from "./ollamaJobStore";
import { openUrl } from "@tauri-apps/plugin-opener";
import {
  MODEL_FOLDER_HELP,
  missingOllamaModel,
  ollamaSeesNoModels,
} from "../lib/missingModel";
import { cleanTopic, isPlaceholderTitle, TITLE_INPUT_CHARS, TITLE_PROMPT } from "../components/meetings/titles";
import {
  createMeetingsBridge,
  type DeliveryOutcome,
  type MeetingDoc,
} from "./meetingsBridge";

// ---------------------------------------------------------------------------
// The single route to meetings.json (see meetingsBridge.ts).
export const meetingsBridge = createMeetingsBridge({
  load: async () => {
    try {
      const r = await commands.meetingsStoreLoad();
      return r.status === "ok"
        ? { ok: true as const, data: r.data }
        : {
            ok: false as const,
            error: String(r.error ?? "could not read the meetings store"),
          };
    } catch (e) {
      return { ok: false as const, error: errText(e) };
    }
  },
  forget: async (id) => {
    try {
      const r = await commands.meetingsStoreForget(id);
      return r.status === "ok"
        ? { ok: true as const }
        : { ok: false as const, error: String(r.error) };
    } catch (e) {
      return { ok: false as const, error: errText(e) };
    }
  },
  save: async (json) => {
    try {
      const r = await commands.meetingsStoreSave(json);
      return r.status === "ok"
        ? { ok: true as const }
        : { ok: false as const, error: String(r.error) };
    } catch (e) {
      return { ok: false as const, error: errText(e) };
    }
  },
});

// ---------------------------------------------------------------------------
// Types

/** "title" (1.47): the notes model is naming a meeting that has no name yet. */
export type MeetingJobKind = "post" | "both" | "refine" | "title";

export interface MeetingJob {
  meetingId: string;
  /** 1.42: shown in Activity and Today while the job runs. */
  title?: string;
  kind: MeetingJobKind;
  startedAt: number;
  /** Streamed tokens so far — the live preview, kept while the tab is closed. */
  live: string;
  /** 1.44: what a long meeting's notes job is doing before the notes stream
   *  ("Reading part 1 of 2…"). Absent for a meeting read in one pass. */
  phase?: string;
  status: "running";
}

/** 1.44: the backend's `meeting-postprocess-progress` payload. */
export interface NotesProgress {
  stage: "part" | "combine";
  part: number;
  of: number;
}

/** 1.44: the line shown while a long meeting is read in parts. Pure. */
export const phaseLabel = (p: NotesProgress): string =>
  p.stage === "combine"
    ? `Writing the notes from all ${p.of} parts…`
    : `Long meeting: reading part ${p.part} of ${p.of}…`;

export type MeetingTaskKind = "transcribe" | "both" | "import" | "recover" | "speakers";

export interface MeetingTask {
  kind: MeetingTaskKind;
  /** The meeting being re-transcribed; null for an import/recover (it has no
   *  meeting until the transcript exists). */
  meetingId: string | null;
  /** Human label for "Busy with …" when the work is not the meeting on screen. */
  label: string;
  /** The file being recovered (so its row in Recordings can show a spinner). */
  path?: string;
  startedAt: number;
  progress: { window: number; total: number | null } | null;
  /** 1.45 "speakers" task: fetching the models (first use), separating, or
   *  transcribing a room meeting by speaker. */
  stage?: "download" | "separate" | "transcribe";
}

export interface TranscriptSegLike {
  source: string;
  text: string;
  start_ms?: number;
  /** 1.45: set by "Separate speakers" on microphone lines. 1.46: the caller, on
   *  call-audio lines of a call rebuilt from its recordings. */
  speaker?: number | null;
}

/** 1.46: how a call rebuild (1.59: or a room one) ended. "landed": the new transcript is saved. "busy":
 *  another job held the slot, nothing ran. "missing": the meeting was deleted
 *  meanwhile. "failed": it ran and did not produce or save a transcript. */
export type CallRebuildOutcome = "landed" | "busy" | "missing" | "failed";

/** The transcript fields a (re-)transcription produces. */
export interface TranscriptPatch {
  you: string;
  others: string;
  transcript: TranscriptSegLike[];
}

interface MeetingJobsState {
  job: MeetingJob | null;
  task: MeetingTask | null;
  stopping: { startedAt: number } | null;

  /** Generate notes. Resolves false only if the run was REFUSED (busy). */
  start: (args: {
    meetingId: string;
    title?: string;
    kind: "post" | "both";
    text: string;
    prompt: string;
    trimKey: string;
  }) => Promise<boolean>;

  /** 1.47: name a meeting from its notes (or transcript). The meeting takes the name
   *  only while it still has a placeholder. Resolves false if refused (busy). */
  suggestTitle: (args: { meetingId: string; title?: string; text: string }) => Promise<boolean>;

  /** Revise existing notes with the reader's feedback (Undo in the toast).
   *  Resolves true when the refined notes landed. */
  refine: (args: {
    meetingId: string;
    title?: string;
    previous: string;
    feedback: string;
  }) => Promise<boolean>;

  /** Re-transcribe a meeting's audio; with `thenNotes`, generate notes after. */
  transcribe: (args: {
    meetingId: string;
    title: string;
    micPath: string | null;
    systemPath: string | null;
    thenNotes?: {
      /** Pure: builds the model input from the NEW transcript (trim applied). */
      buildText: (t: TranscriptPatch) => string;
      prompt: string;
      trimKey: string;
    };
  }) => Promise<boolean>;

  /** 1.45 (D-007): separate the speakers in a meeting's microphone recording and
   *  label each microphone line. Resolves true when the labels landed. */
  separateSpeakers: (args: {
    meetingId: string;
    title: string;
    micPath: string;
    transcript: TranscriptSegLike[];
  }) => Promise<boolean>;

  /** Transcribe an audio file into a new meeting; optionally generate notes.
   *  `notesPrompt` null = transcript only. */
  importFile: (args: {
    path: string;
    label: string;
    /** Pure: builds the new meeting from the transcript text. */
    makeMeeting: (transcript: string) => MeetingDoc;
    notesPrompt: string | null;
  }) => Promise<boolean>;

  /** Transcribe a WAV from the Recordings list into a new meeting. */
  recover: (args: {
    path: string;
    label: string;
    makeMeeting: (transcript: string) => MeetingDoc;
  }) => Promise<boolean>;

  /** 1.45 (B3): rebuild a room meeting's transcript by speaker from its recording.
   *  1.59: resolves with how it ended, as `callTranscript` does. */
  roomTranscript: (args: {
    meetingId: string;
    title: string;
    micPath: string;
    /** Review M6: the current lines; any no rebuilt piece covers are kept. */
    existing: TranscriptSegLike[];
    /** The automatic run after Stop: "busy" is the caller's to deal with, not a toast. */
    quiet?: boolean;
    /** As for `transcribe`: generate notes from the new transcript after. */
    thenNotes?: {
      buildText: (t: TranscriptPatch) => string;
      prompt: string;
      trimKey: string;
      /** 1.59: asked just before the text goes to the notes model. A run nobody asked
       *  for by hand must check again: the service may have changed during the rebuild. */
      allowed?: () => Promise<boolean>;
    };
  }) => Promise<CallRebuildOutcome>;

  /** 1.46: rebuild a call's transcript from its two recordings: the far end split by
   *  caller, both sides found by the speaker model, not by loudness. Resolves true
   *  when the new transcript landed. `quiet` (the automatic run after Stop) reports
   *  problems to Activity only, since the live transcript is already saved. */
  callTranscript: (args: {
    meetingId: string;
    title: string;
    micPath: string | null;
    systemPath: string | null;
    existing: TranscriptSegLike[];
    quiet?: boolean;
    /** Keep `existing` on the meeting as its live transcript (the run after Stop). */
    keepLive?: boolean;
    thenNotes?: {
      buildText: (t: TranscriptPatch) => string;
      prompt: string;
      trimKey: string;
      /** 1.59: asked just before the text goes to the notes model. A run nobody asked
       *  for by hand must check again: the service may have changed during the rebuild. */
      allowed?: () => Promise<boolean>;
    };
  }) => Promise<CallRebuildOutcome>;

  /** Stop the running meeting and turn it into a meeting entry. */
  stopMeeting: (args: {
    /** 1.45: an "In the room" meeting, whose transcript is rebuilt right after. */
    room?: boolean;
    /** 1.46: a call, whose transcript is rebuilt from its recordings right after. */
    rebuildFollows?: boolean;
    /** Pure: builds the new meeting from the stop result. */
    makeMeeting: (r: {
      you: string;
      others: string;
      segments: TranscriptSegLike[];
      mic_path: string | null;
      system_path: string | null;
      /** 1.42: why a side is empty or was rebuilt, in plain English. */
      warnings: string[];
      /** 1.58 (D2): devices that changed during the meeting. */
      device_changes: DeviceChange[];
    }) => MeetingDoc;
    }) => Promise<"saved" | "store-failed" | "stop-failed" | "nothing">;
}

type SetState = (
  fn: (s: MeetingJobsState) => Partial<MeetingJobsState>,
) => void;

// ---------------------------------------------------------------------------
// Module-level listeners, registered once, so they keep working while the
// Meetings tab is closed.

let deltaListenerAttached = false;
let globalListenersAttached = false;

function attachDeltaListener(set: SetState) {
  if (deltaListenerAttached) return;
  deltaListenerAttached = true;
  // Reset on failure so the next run retries; the preview is cosmetic, the
  // run itself is unaffected (review finding, v1.30.2).
  listen<string>("meeting-postprocess-delta", (e) => {
    set((s) =>
      s.job ? { job: { ...s.job, live: s.job.live + e.payload } } : {},
    );
  }).catch((err) => {
    deltaListenerAttached = false;
    console.error("Could not attach the post-process delta listener:", err);
  });
  // 1.44: a long meeting is read in parts before the notes stream.
  listen<NotesProgress>("meeting-postprocess-progress", (e) => {
    set((s) =>
      s.job ? { job: { ...s.job, phase: phaseLabel(e.payload) } } : {},
    );
  }).catch((err) => {
    console.error("Could not attach the post-process progress listener:", err);
  });
}

function attachGlobalListeners(set: SetState) {
  if (globalListenersAttached) return;
  globalListenersAttached = true;
  // Chunked-transcription progress, for whichever task is running.
  listen<{ id: string; window: number; total: number | null }>(
    "meeting-transcribe-progress",
    (e) => {
      set((s) =>
        s.task
          ? {
              task: {
                ...s.task,
                progress: { window: e.payload.window, total: e.payload.total },
              },
            }
          : {},
      );
    },
  ).catch((err) =>
    console.error("Could not attach the transcription progress listener:", err),
  );
  // 1.45: "Separate speakers" progress (model download on first use, then segments).
  listen<{ stage: "download" | "separate" | "transcribe"; done: number; total: number }>(
    "meeting-speakers-progress",
    (e) => {
      set((s) =>
        s.task && s.task.kind === "speakers"
          ? {
              task: {
                ...s.task,
                stage: e.payload.stage,
                progress: { window: e.payload.done, total: e.payload.total },
              },
            }
          : {},
      );
    },
  ).catch((err) =>
    console.error("Could not attach the speakers progress listener:", err),
  );
  // Capture-health warnings raised DURING a meeting (silent microphone, no
  // system audio). A toast rather than Meetings-page state: the point is to
  // reach the user wherever they are in the app, while they can still fix it.
  listen<string>("meeting-capture-warning", (e) => {
    toast.warning(e.payload, { duration: 30_000 });
    logActivity({
      status: "attention",
      title: "Recording needs a look",
      detail: e.payload,
      target: { section: "meetings", meetingId: "live" },
    });
  }).catch((err) =>
    console.error("Could not attach the capture-warning listener:", err),
  );
}

// ---------------------------------------------------------------------------
// Helpers

/** Kōrero 1.58: the notes model isn't in Ollama: say so, and offer the two fixes. */
function toastMissingModel(model: string) {
  toast.error(i18n.t("ollama.modelMissing", { model }), {
    duration: 15000,
    action: {
      label: i18n.t("ollama.downloadIt"),
      onClick: () => {
        useOllamaJob.getState().start(model);
        useNav.getState().go("postprocessing");
      },
    },
    cancel: {
      label: i18n.t("ollama.chooseAnother"),
      onClick: () => useNav.getState().go("postprocessing"),
    },
  });
}

// Kōrero 1.58 (L-031): Ollama lists no models at all; point at the fix steps.
function toastNoModelsSeen() {
  toast.error(i18n.t("ollama.noModelsSeen"), {
    duration: 20000,
    action: {
      label: i18n.t("ollama.howToFix"),
      onClick: () => {
        openUrl(MODEL_FOLDER_HELP).catch(() => {});
      },
    },
  });
}

function errText(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

/** Automatic notes were planned, but the notes service chosen now may not be used unasked. */
export const notesNoLongerAllowed = (meetingId: string): void =>
  logActivity({
    status: "attention",
    title: "Notes were not written automatically",
    detail: "The notes service chosen now is not set to write notes by itself. Open the meeting and choose Write notes.",
    target: { section: "meetings", meetingId },
  });

/** Say where a result went when it did NOT land on screen. */
function reportLanding(
  outcome: DeliveryOutcome,
  msgs: { done: string; saved: string; what: string },
  meetingId?: string,
  tab?: "notes" | "transcript",
) {
  if (outcome === "shown" || outcome === "view" || outcome === "disk") {
    logActivity({
      status: "done",
      title: msgs.done.replace(/\.$/, ""),
      target: { section: "meetings", meetingId, tab },
    });
  } else {
    logActivity({
      status: "failed",
      title: `${msgs.what} could not be saved`,
      detail:
        outcome === "missing"
          ? "The meeting was deleted while it ran."
          : "The meetings store could not be written.",
    });
  }
  switch (outcome) {
    case "shown":
      return;
    case "view":
      toast.success(msgs.done);
      return;
    case "disk":
      toast.success(msgs.saved);
      return;
    case "missing":
      toast.message(
        `${msgs.what} finished, but that meeting has been deleted.`,
      );
      return;
    case "failed":
      toast.error(
        `${msgs.what} finished, but the meetings store could not be written. Nothing on disk was changed; please try again.`,
      );
      return;
  }
}

const NOTES_MSGS = {
  done: "Meeting notes are ready.",
  saved: "Meeting notes are ready and saved — open Meetings to see them.",
  what: "Post-processing",
};
const SPEAKER_MSGS = {
  done: "Speakers separated.",
  saved: "Speakers separated and saved.",
  what: "Separating speakers",
};
const ROOM_MSGS = {
  done: "The room transcript is ready, sorted by speaker.",
  saved: "The room transcript is ready and saved.",
  what: "Transcribing the room",
};
const CALL_MSGS = {
  done: "The transcript was rebuilt from the recordings.",
  saved: "The transcript was rebuilt from the recordings and saved.",
  what: "Rebuilding the transcript",
};
const TRANSCRIPT_MSGS = {
  done: "Transcription finished.",
  saved: "Transcription finished and was saved.",
  what: "Transcription",
};

/** Re-transcribe recorded WAVs chronologically; non-WAV imports per file. */
async function transcribeAudio(
  micPath: string | null,
  systemPath: string | null,
): Promise<TranscriptPatch> {
  const isWav = (p: string | null) => !!p && /\.wav$/i.test(p);
  if (isWav(micPath) || isWav(systemPath)) {
    const r = await commands.meetingTranscribeMerge(
      isWav(micPath) ? micPath : null,
      isWav(systemPath) ? systemPath : null,
    );
    if (r.status !== "ok") throw new Error(r.error);
    const transcript = r.data as TranscriptSegLike[];
    const join = (src: string) =>
      transcript
        .filter((s) => s.source === src)
        .map((s) => s.text)
        .join(" ");
    return { you: join("you"), others: join("others"), transcript };
  }
  const tx = async (path: string | null) => {
    if (!path) return "";
    const r = await commands.meetingTranscribeFile(path);
    if (r.status === "ok") return r.data;
    throw new Error(r.error);
  };
  const you = await tx(micPath);
  const others = await tx(systemPath);
  return { you, others, transcript: [] };
}

// ---------------------------------------------------------------------------

export const useMeetingJobs = create<MeetingJobsState>((set, get) => {
  attachGlobalListeners(set);

  const isBusy = () => !!get().task || !!get().job;

  const refuse = () => {
    const s = get();
    const what = s.task?.label ?? (s.job ? "generating notes" : "another job");
    toast.message(
      `Busy ${what} — one job at a time. Try again when it finishes.`,
    );
    return false;
  };

  /** Claim the task slot. Returns the claim time (its identity) or null. */
  const claimTask = (t: Omit<MeetingTask, "startedAt" | "progress">) => {
    if (isBusy()) return null;
    const startedAt = Date.now();
    set(() => ({ task: { ...t, startedAt, progress: null } }));
    return startedAt;
  };
  const releaseTask = (startedAt: number) =>
    set((s) =>
      s.task && s.task.startedAt === startedAt ? { task: null } : {},
    );

  /**
   * Run one model job in the single job slot and deliver its patch. Claims the
   * slot SYNCHRONOUSLY (before the first await), so callers can hand over from
   * a task without the buttons flickering idle in between.
   */
  const runJob = async (args: {
    meetingId: string;
    title?: string;
    kind: MeetingJobKind;
    text: string;
    prompt: string;
    patchFor: (result: string) => Record<string, unknown>;
    /** Called with where the result landed; default reports it as notes. */
    onLanded?: (outcome: DeliveryOutcome) => void;
    failLabel: string;
    /** A step nobody asked for by hand: a failure goes to Activity, not a toast. */
    quietFail?: boolean;
  }): Promise<boolean> => {
    if (isBusy()) return false;
    attachDeltaListener(set);
    const startedAt = Date.now();
    set(() => ({
      job: {
        meetingId: args.meetingId,
        title: args.title,
        kind: args.kind,
        startedAt,
        live: "",
        status: "running" as const,
      },
    }));
    try {
      // 1.44: only new notes from a transcript are read in parts; a refine
      // (notes plus feedback) is not a transcript.
      const r = await commands.meetingPostProcess(
        args.text,
        args.prompt,
        args.kind === "post" || args.kind === "both",
      );
      if (r.status !== "ok") throw new Error(r.error);
      const outcome = await meetingsBridge.deliverPatch(
        args.meetingId,
        args.patchFor(r.data),
      );
      (args.onLanded ??
        ((o) => reportLanding(o, NOTES_MSGS, args.meetingId, "notes")))(outcome);
    } catch (e) {
      const missing = missingOllamaModel(e);
      if (!args.quietFail && ollamaSeesNoModels(e)) toastNoModelsSeen();
      else if (!args.quietFail && missing) toastMissingModel(missing);
      else if (!args.quietFail) toast.error(`${args.failLabel} failed: ${errText(e)}`);
      logActivity({
        status: "failed",
        title: `${args.failLabel} failed`,
        detail: errText(e),
        target: { section: "meetings", meetingId: args.meetingId, tab: "notes" },
      });
    } finally {
      set((s) => (s.job && s.job.startedAt === startedAt ? { job: null } : {}));
    }
    return true;
  };

  const notesJob = async (a: {
    meetingId: string;
    title?: string;
    kind: "post" | "both";
    text: string;
    prompt: string;
    trimKey: string;
  }) => {
    let notes = "";
    let landed = false;
    const ran = await runJob({
      meetingId: a.meetingId,
      title: a.title,
      kind: a.kind,
      text: a.text,
      prompt: a.prompt,
      failLabel: "Post-processing",
      patchFor: (processed) => {
        notes = processed;
        return {
          processed,
          processPrompt: a.prompt,
          processedTrimKey: a.trimKey,
        };
      },
      onLanded: (outcome) => {
        landed = outcome !== "missing" && outcome !== "failed";
        reportLanding(outcome, NOTES_MSGS, a.meetingId, "notes");
      },
    });
    // 1.47: a meeting nobody has named is named from its new notes. The notes went to
    // this same model a moment ago, so nothing new leaves the computer. The slot is
    // claimed again before anything else can start (no await in between).
    if (ran && landed && notes.trim() && isPlaceholderTitle(a.title)) {
      await titleJob({ meetingId: a.meetingId, title: a.title, text: notes, quiet: true });
    }
    return ran;
  };

  /** Ask the notes model for a topic and offer it to the meeting as its title. The
   *  meeting takes it only if it still has no name of its own (`applyMeetingPatch`). */
  const titleJob = (a: { meetingId: string; title?: string; text: string; quiet: boolean }) => {
    let usable = false;
    let topic: string | null = null;
    return runJob({
      meetingId: a.meetingId,
      title: a.title,
      kind: "title",
      text: a.text.trim().slice(0, TITLE_INPUT_CHARS),
      prompt: TITLE_PROMPT,
      failLabel: "Naming the meeting",
      quietFail: a.quiet,
      patchFor: (answer) => {
        topic = cleanTopic(answer);
        usable = topic !== null;
        return { titleSuggestion: answer };
      },
      onLanded: (outcome) => {
        if (a.quiet) return;
        if (outcome === "missing" || outcome === "failed") {
          toast.error("The title could not be saved.");
        } else if (usable) {
          // 1.56.1: naming can take minutes on a cold local model, and the person
          // may have moved to another meeting by then, so say where it landed.
          toast.success(`Named “${topic}”.`);
        } else {
          toast.message("No clear topic was found. Type a title, or try again after rewriting the notes.");
        }
      },
    });
  };

  return {
    job: null,
    task: null,
    stopping: null,

    start: async (a) => {
      if (isBusy()) return refuse();
      return notesJob(a);
    },

    suggestTitle: async (a) => {
      if (isBusy()) return refuse();
      return titleJob({ ...a, quiet: false });
    },

    refine: async ({ meetingId, title, previous, feedback }) => {
      if (isBusy()) return refuse();
      const prompt =
        "You are revising EXISTING meeting notes based on the reader's feedback. " +
        "Apply the feedback faithfully, keep the same Markdown structure and headings where still appropriate, " +
        "do not invent facts or add content not supported by the notes, and output ONLY the revised notes " +
        'with no preamble or commentary. Feedback: "' +
        feedback +
        '".';
      let landed = false;
      await runJob({
        meetingId,
        title,
        kind: "refine",
        text: previous.trim(),
        prompt,
        failLabel: "Refine",
        patchFor: (processed) => ({ processed }),
        onLanded: (outcome) => {
          if (outcome === "missing" || outcome === "failed") {
            reportLanding(outcome, {
              ...NOTES_MSGS,
              what: "Refining the notes",
            });
            return;
          }
          landed = true;
          logActivity({
            status: "done",
            title: "Notes refined",
            target: { section: "meetings", meetingId, tab: "notes" },
          });
          toast.success(
            outcome === "disk" ? "Notes refined and saved." : "Notes refined.",
            {
              action: {
                label: "Undo",
                // Through the bridge like everything else, so Undo works whether
                // or not the Meetings view is open when it is clicked.
                onClick: () => {
                  void meetingsBridge
                    .deliverPatch(meetingId, { processed: previous })
                    .then((o) => {
                      if (o === "failed" || o === "missing") {
                        toast.error(
                          "Could not undo — the notes could not be saved.",
                        );
                      }
                    });
                },
              },
            },
          );
        },
      });
      return landed;
    },

    transcribe: async ({
      meetingId,
      title,
      micPath,
      systemPath,
      thenNotes,
    }) => {
      const claim = claimTask({
        kind: thenNotes ? "both" : "transcribe",
        meetingId,
        label: `transcribing “${title}”`,
      });
      if (claim === null) return refuse();
      try {
        const patch = await transcribeAudio(micPath, systemPath);
        const outcome = await meetingsBridge.deliverPatch(meetingId, {
          ...patch,
          // 1.45: the new lines carry no speakers, so the last separation's count is stale.
          speakersFound: undefined,
          // 1.46: likewise the callers and the names given to them.
          callersFound: undefined,
          callerNames: undefined,
        });
        if (outcome === "missing" || outcome === "failed") {
          reportLanding(outcome, TRANSCRIPT_MSGS, meetingId, "transcript");
          return false;
        }
        const empty = !patch.you.trim() && !patch.others.trim();
        if (!thenNotes) {
          if (empty) {
            toast.message("Still no speech found.");
            logActivity({
              status: "attention",
              title: "Re-transcribe found no speech",
              detail: title,
              target: { section: "meetings", meetingId, tab: "audio" },
            });
          } else reportLanding(outcome, TRANSCRIPT_MSGS, meetingId, "transcript");
          return true;
        }
        const text = thenNotes.buildText(patch);
        if (!text.trim()) {
          toast.message("No speech found to post-process.");
          return true;
        }
        // Hand over to the notes job: release the task first (runJob refuses
        // while any task is held); runJob claims its slot synchronously.
        releaseTask(claim);
        void notesJob({
          meetingId,
          title,
          kind: "both",
          text,
          prompt: thenNotes.prompt,
          trimKey: thenNotes.trimKey,
        });
        return true;
      } catch (e) {
        toast.error(
          `${thenNotes ? "Transcribe + post-process" : "Re-transcription"} failed: ${errText(e)}`,
        );
        logActivity({
          status: "failed",
          title: `${thenNotes ? "Transcribe + notes" : "Re-transcription"} failed`,
          detail: errText(e),
          target: { section: "meetings", meetingId, tab: "audio" },
        });
        return false;
      } finally {
        releaseTask(claim);
      }
    },

    separateSpeakers: async ({ meetingId, title, micPath, transcript }) => {
      const claim = claimTask({
        kind: "speakers",
        meetingId,
        label: `separating speakers in “${title}”`,
      });
      if (claim === null) return refuse();
      try {
        const r = await commands.meetingSeparateSpeakers(
          micPath,
          transcript.map((s) => ({
            source: s.source,
            text: s.text,
            start_ms: s.start_ms ?? 0,
            speaker: s.speaker ?? null,
          })),
        );
        if (r.status !== "ok") throw new Error(r.error);
        const { segment_speakers, speakers } = r.data;
        // Microphone lines get their speaker; call-audio lines are left as they were.
        // With one voice there is nothing to separate: lines stay "You", unlabelled.
        const updated = transcript.map((s, i) =>
          s.source === "you"
            ? { ...s, speaker: speakers > 1 ? (segment_speakers[i] ?? null) : null }
            : s,
        );
        const outcome = await meetingsBridge.deliverPatch(meetingId, {
          transcript: updated,
          speakersFound: speakers,
        });
        if (outcome === "missing" || outcome === "failed") {
          reportLanding(outcome, SPEAKER_MSGS, meetingId, "transcript");
          return false;
        }
        if (speakers === 0) {
          toast.message("No speech long enough to recognise a voice was found in this recording.");
        } else if (speakers === 1) {
          toast.message(
            "Only one voice was found in this recording, so the lines were not split between speakers.",
          );
        } else reportLanding(outcome, SPEAKER_MSGS, meetingId, "transcript");
        return true;
      } catch (e) {
        toast.error(`Separating speakers failed: ${errText(e)}`);
        logActivity({
          status: "failed",
          title: "Separating speakers failed",
          detail: errText(e),
          target: { section: "meetings", meetingId, tab: "audio" },
        });
        return false;
      } finally {
        releaseTask(claim);
      }
    },

    roomTranscript: async ({ meetingId, title, micPath, existing, quiet, thenNotes }) => {
      const claim = claimTask({
        kind: "speakers",
        meetingId,
        label: `transcribing the room in “${title}”`,
      });
      if (claim === null) {
        if (!quiet) refuse();
        return "busy";
      }
      try {
        const r = await commands.meetingRoomTranscript(
          micPath,
          existing.map((s) => ({
            source: s.source,
            text: s.text,
            start_ms: s.start_ms ?? 0,
            speaker: s.speaker ?? null,
          })),
        );
        if (r.status !== "ok") throw new Error(r.error);
        const { segments, speakers, failed } = r.data;
        if (segments.length === 0) {
          toast.message("No speech was found in the room recording. The live transcript was kept.");
          return "failed";
        }
        const patch = {
          transcript: segments,
          you: segments.map((s) => s.text).join(" "),
          others: "",
        };
        const outcome = await meetingsBridge.deliverPatch(meetingId, {
          ...patch,
          speakersFound: speakers,
          // The speaker numbers are new, so names given to the old ones no longer apply.
          speakerNames: undefined,
        });
        if (outcome === "missing" || outcome === "failed") {
          reportLanding(outcome, ROOM_MSGS, meetingId, "transcript");
          return outcome;
        }
        if (failed > 0) {
          toast.warning(
            `${failed} part${failed === 1 ? "" : "s"} of the recording could not be transcribed; the live lines for ${failed === 1 ? "it were" : "them were"} kept.`,
          );
        }
        if (!thenNotes) {
          reportLanding(outcome, ROOM_MSGS, meetingId, "transcript");
          return "landed";
        }
        if (thenNotes.allowed && !(await thenNotes.allowed())) {
          reportLanding(outcome, ROOM_MSGS, meetingId, "transcript");
          notesNoLongerAllowed(meetingId);
          return "landed";
        }
        const text = thenNotes.buildText(patch as TranscriptPatch);
        if (!text.trim()) {
          toast.message("No speech found to post-process.");
          return "landed";
        }
        releaseTask(claim);
        void notesJob({
          meetingId,
          title,
          kind: "both",
          text,
          prompt: thenNotes.prompt,
          trimKey: thenNotes.trimKey,
        });
        return "landed";
      } catch (e) {
        toast.error(`Transcribing the room failed: ${errText(e)}. The live transcript was kept.`);
        logActivity({
          status: "failed",
          title: "Transcribing the room failed",
          detail: errText(e),
          target: { section: "meetings", meetingId, tab: "audio" },
        });
        return "failed";
      } finally {
        releaseTask(claim);
      }
    },

    callTranscript: async ({ meetingId, title, micPath, systemPath, existing, quiet, keepLive, thenNotes }) => {
      const claim = claimTask({
        kind: "speakers",
        meetingId,
        label: `rebuilding the transcript of “${title}”`,
      });
      if (claim === null) {
        // The automatic run never interrupts with "busy": the caller decides.
        if (!quiet) refuse();
        return "busy";
      }
      const target = { section: "meetings" as const, meetingId, tab: "transcript" as const };
      try {
        const r = await commands.meetingCallTranscript(
          micPath,
          systemPath,
          existing.map((s) => ({
            source: s.source,
            text: s.text,
            start_ms: s.start_ms ?? 0,
            speaker: s.speaker ?? null,
          })),
        );
        if (r.status !== "ok") throw new Error(r.error);
        const { segments, callers, rebuilt, failed, notes } = r.data;
        const join = (source: string) =>
          segments
            .filter((s) => s.source === source)
            .map((s) => s.text)
            .join(" ");
        const patch: TranscriptPatch = { transcript: segments, you: join("you"), others: join("others") };
        const others = rebuilt.includes("others");
        const outcome = await meetingsBridge.deliverPatch(meetingId, {
          ...patch,
          // Caller numbers are new whenever the call's side was rebuilt, so names
          // given to the old numbers no longer apply. If it was not, they still do.
          ...(others ? { callersFound: callers, callerNames: undefined } : {}),
          // Microphone lines were rebuilt without speaker labels.
          ...(rebuilt.includes("you") ? { speakersFound: undefined, speakerNames: undefined } : {}),
          ...(keepLive ? { liveTranscript: existing } : {}),
        });
        if (outcome === "missing" || outcome === "failed") {
          if (!quiet || outcome === "failed") reportLanding(outcome, CALL_MSGS, meetingId, "transcript");
          return outcome;
        }
        const detail = [
          others && callers > 1 ? `${callers} callers found.` : "",
          failed > 0 ? `${failed} part${failed === 1 ? "" : "s"} could not be transcribed; the live lines there were kept.` : "",
          ...notes,
        ]
          .filter(Boolean)
          .join(" ");
        if (quiet) {
          logActivity({
            status: failed > 0 || notes.length > 0 ? "attention" : "done",
            title: "Transcript rebuilt from the recordings",
            detail: detail || undefined,
            target,
          });
        } else {
          if (failed > 0 || notes.length > 0) toast.warning(detail);
          reportLanding(outcome, CALL_MSGS, meetingId, "transcript");
        }
        if (!thenNotes) return "landed";
        if (thenNotes.allowed && !(await thenNotes.allowed())) {
          notesNoLongerAllowed(meetingId);
          return "landed";
        }
        const text = thenNotes.buildText(patch);
        if (!text.trim()) return "landed";
        releaseTask(claim);
        void notesJob({
          meetingId,
          title,
          kind: "both",
          text,
          prompt: thenNotes.prompt,
          trimKey: thenNotes.trimKey,
        });
        return "landed";
      } catch (e) {
        if (quiet) {
          logActivity({
            status: "attention",
            title: "The transcript was not rebuilt; the live one was kept",
            detail: errText(e),
            target,
          });
        } else {
          toast.error(`Rebuilding the transcript failed: ${errText(e)}. The transcript was left as it was.`);
          logActivity({
            status: "failed",
            title: "Rebuilding the transcript failed",
            detail: errText(e),
            target: { section: "meetings", meetingId, tab: "audio" },
          });
        }
        return "failed";
      } finally {
        releaseTask(claim);
      }
    },

    importFile: async ({ path, label, makeMeeting, notesPrompt }) => {
      const claim = claimTask({
        kind: "import",
        meetingId: null,
        label: `importing ${label}`,
      });
      if (claim === null) return refuse();
      try {
        const r = await commands.meetingTranscribeFile(path);
        if (r.status !== "ok") {
          toast.error(`Transcription failed: ${r.error}`);
          logActivity({ status: "failed", title: "Import failed", detail: r.error });
          return false;
        }
        // Saved the moment a transcript exists, BEFORE any notes (v1.30.2):
        // the worst case is "transcript but no notes yet", never "nothing".
        const m = makeMeeting(r.data);
        const outcome = await meetingsBridge.deliverNew(m, true);
        if (outcome === "failed") {
          toast.error(
            "Transcription finished but the meetings store could not be written. The audio file is untouched; try importing again.",
          );
          return false;
        }
        toast.success(
          outcome === "disk"
            ? "Imported audio transcribed — open Meetings to see it."
            : "Imported audio transcribed.",
        );
        logActivity({
          status: "done",
          title: "Import transcribed",
          detail: label,
          target: { section: "meetings", meetingId: m.id, tab: "transcript" },
        });
        if (notesPrompt !== null && r.data.trim()) {
          releaseTask(claim);
          void notesJob({
            meetingId: m.id,
            // The meeting's own title ("Imported · <file>"), so its notes can name it.
            title: typeof m.title === "string" ? m.title : label,
            kind: "post",
            text: r.data,
            prompt: notesPrompt,
            trimKey: ":",
          });
        }
        return true;
      } catch (e) {
        toast.error(`Import failed: ${errText(e)}`);
        logActivity({ status: "failed", title: "Import failed", detail: errText(e) });
        return false;
      } finally {
        releaseTask(claim);
      }
    },

    recover: async ({ path, label, makeMeeting }) => {
      const claim = claimTask({
        kind: "recover",
        meetingId: null,
        label: `recovering ${label}`,
        path,
      });
      if (claim === null) return refuse();
      try {
        const r = await commands.meetingTranscribeFile(path);
        if (r.status !== "ok") {
          toast.error(`Transcription failed: ${r.error}`);
          return false;
        }
        const outcome = await meetingsBridge.deliverNew(
          makeMeeting(r.data),
          true,
        );
        if (outcome === "failed") {
          toast.error(
            "Transcription finished but the meetings store could not be written. The recording is untouched; try again.",
          );
          return false;
        }
        toast.success(
          outcome === "disk"
            ? "Recording transcribed and added to your meetings — open Meetings to see it."
            : "Recording transcribed and added to your meetings.",
        );
        logActivity({ status: "done", title: "Recording recovered", detail: label });
        return true;
      } catch (e) {
        toast.error(`Transcription failed: ${errText(e)}`);
        return false;
      } finally {
        releaseTask(claim);
      }
    },

    stopMeeting: async ({ makeMeeting, room, rebuildFollows }) => {
      if (get().stopping) return "nothing";
      set(() => ({ stopping: { startedAt: Date.now() } }));
      try {
        const res = await commands.meetingStopCapture();
        if (res.status !== "ok") {
          toast.error(`Meeting stop failed: ${res.error}`);
          logActivity({ status: "failed", title: "Stopping the meeting failed", detail: res.error });
          return "stop-failed";
        }
        const { you, others, segments, mic_path, system_path } = res.data;
        const warnings = res.data.warnings ?? [];
        // Say WHY first (silent mic, no system audio, a side rebuilt from the
        // recording). These used to surface only as an empty transcript.
        for (const w of warnings) toast.warning(w, { duration: 30_000 });
        if (!you.trim() && !others.trim() && !mic_path && !system_path) {
          toast.message("No audio captured.");
          return "nothing";
        }
        const m = makeMeeting({
          you,
          others,
          segments: segments as TranscriptSegLike[],
          mic_path,
          system_path,
          warnings,
          device_changes: res.data.device_changes ?? [],
        });
        const outcome = await meetingsBridge.deliverNew(m, true);
        if (outcome === "failed") {
          toast.error(
            "The meeting was recorded, but the meetings store could not be written. The audio is safe — find it under Recordings and transcribe it from there.",
          );
          return "store-failed";
        }
        if (outcome === "disk") {
          toast.success("Meeting saved — open Meetings to see it.");
        }
        logActivity({
          status: warnings.length > 0 ? "attention" : "done",
          title: warnings.length > 0 ? "Meeting saved — check the capture" : "Meeting saved",
          detail: warnings.length > 0 ? warnings.join(" ") : undefined,
          target: { section: "meetings", meetingId: m.id },
        });
        // Review L3: a room meeting goes straight on to its rebuild, which needs the
        // speech engine; warming the notes model now would compete with it.
        // 1.46: the same holds for a call, whose rebuild now follows Stop.
        if (rebuildFollows) {
          /* nothing to warm or announce: the rebuild reports for itself */
        } else if ((you.trim() || others.trim()) && !room) {
          // v1.17.0: warm the local notes model so the first "Generate notes"
          // doesn't pay the cold model-load cost.
          // 1.43: sized to this transcript so the notes call reuses the load.
          commands.meetingPrewarmPostProcess(you.length + others.length).catch(() => {});
        } else if (warnings.length === 0 && !room) {
          toast.message(
            "Audio saved, but transcription was empty — you can re-transcribe it.",
          );
        }
        return "saved";
      } catch (e) {
        toast.error(`Meeting stop failed: ${errText(e)}`);
        return "stop-failed";
      } finally {
        set(() => ({ stopping: null }));
      }
    },
  };
});
