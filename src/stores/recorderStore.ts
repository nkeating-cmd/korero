// Kōrero 1.42: the meeting recorder, outside React.
//
// Recording state used to be component state inside MeetingsSettings, so only
// the Meetings page could start, see or stop a meeting. Now Today, Ctrl K, the
// top bar, the Live view and the pop-out companion window all drive the same
// recorder. Stop is still owned by `useMeetingJobs` (it must survive any view
// unmounting); this store builds the meeting it saves.
//
// The companion window is a separate webview with its own JavaScript. It never
// owns state: this store (in the main window) broadcasts a snapshot on every
// change, and the companion sends commands back as events. One owner, so the
// two windows can never disagree about whether a meeting is running.

import { create } from "zustand";
export type { LiveSegment, CaptureWarning, RecorderSnapshot } from "./recorderProtocol";
import { emit, listen } from "@tauri-apps/api/event";
import { toast } from "sonner";
import i18n from "i18next";
import { commands, type DeviceChange } from "@/bindings";
import { deviceNote } from "../components/meetings/deviceChoices";
import { notesNoLongerAllowed, useMeetingJobs } from "./meetingJobsStore";
import { logActivity } from "./activityStore";
import { finishMeeting } from "./finishMeeting";
import { useNav } from "./navStore";
import type { MeetingDoc } from "./meetingsBridge";
import {
  COMPANION_LABEL,
  RECORDER_COMMAND_EVENT,
  RECORDER_STATE_EVENT,
  elapsedOf,
  type RecorderCommand,
  type RecorderSnapshot,
} from "./recorderProtocol";
import {
  DEFAULT_PROMPT,
  defaultMeetingTitle,
  fmtClock,
  newId,
  notesInput,
  trimKeyOf,
  visibleSegs,
  type Meeting,
  type MeetingMode,
} from "../components/meetings/model";
import { afterStopPlan, autoNotesChoice, autoNotesOn, notesModelReady } from "../components/meetings/autoNotes";
import { useSettingsStore } from "./settingsStore";

// 1.45 (B3): the meeting type is chosen before Record and remembered on this computer.
const MODE_KEY = "korero.meetingMode";

/** What Stop hands the room rebuild. */
type RoomSaved = {
  id: string;
  micPath: string | null;
  systemPath: string | null;
  title: string;
  segments: NonNullable<Meeting["transcript"]>;
  meeting: Meeting;
};
const isWav = (p: string | null | undefined): p is string => !!p && /\.wav$/i.test(p);
/** Resolves true once no meeting job is running and nothing is being recorded, or
 *  false after `maxMs`. A call that ends while another job holds the slot (the
 *  rebuild of the call before it, an import) waits its turn here. */
const whenIdle = (maxMs: number): Promise<boolean> =>
  new Promise((resolve) => {
    const idle = () => {
      const j = useMeetingJobs.getState();
      return !j.task && !j.job && !j.stopping && !useRecorder.getState().recording;
    };
    if (idle()) return resolve(true);
    const started = Date.now();
    const timer = setInterval(() => {
      if (idle()) {
        clearInterval(timer);
        resolve(true);
      } else if (Date.now() - started > maxMs) {
        clearInterval(timer);
        resolve(false);
      }
    }, 3_000);
  });

/** How long a finished call waits for its turn before giving up and saying so. */
const FINISH_WAIT_MS = 3 * 60 * 60 * 1000;

/** Calls saved by Stop that have not been finished yet (waiting or running). */
const awaitingFinish = new Set<string>();
/** Finished calls are dealt with one after another, in the order they stopped. */
let finishChain: Promise<void> = Promise.resolve();

/** 1.46: true while a call is waiting for, or going through, its automatic rebuild.
 *  The rebuild replaces the transcript from what Stop saved, so a line edited
 *  meanwhile would be overwritten: the transcript view refuses the edit and says why. */
export const isAwaitingFinish = (meetingId: string): boolean => awaitingFinish.has(meetingId);

const queueFinish = (s: RoomSaved, finish: (s: RoomSaved) => Promise<void> = finishCall): void => {
  awaitingFinish.add(s.id);
  finishChain = finishChain
    .then(() => finish(s))
    .catch(() => {})
    .finally(() => {
      awaitingFinish.delete(s.id);
    });
};

/** May notes be written without being asked, with the service chosen right now? */
const notesAllowed = async (): Promise<{ auto: boolean; modelReady: boolean }> => {
  let providerLocal = false;
  try {
    const r = await commands.meetingProviderIsLocal();
    providerLocal = r.status === "ok" && r.data;
  } catch {
    /* unknown counts as not local: nothing is sent by default */
  }
  // Read after the answer above, so both are about the same moment.
  const settings = useSettingsStore.getState().settings;
  return {
    auto: autoNotesOn(autoNotesChoice(settings?.post_process_provider_id ?? ""), providerLocal),
    modelReady: notesModelReady(settings),
  };
};
const notesAllowedNow = async (): Promise<boolean> => {
  const may = await notesAllowed();
  return may.auto && may.modelReady;
};

/**
 * Kōrero 1.46: what happens to a call after Stop has saved it: the transcript is
 * rebuilt from the recordings, then the notes are written. The rules are in
 * `afterStopPlan` (tested); this only wires the jobs, one call at a time. It runs
 * only while Kōrero stays open: a call still waiting when the app closes is not
 * picked up again (the live transcript is already saved).
 */
const finishCall = async (s: RoomSaved): Promise<void> => {
  const target = { section: "meetings" as const, meetingId: s.id, tab: "audio" as const };
  const skipped = (why: string) =>
    logActivity({
      status: "attention",
      title: "A call was not finished automatically",
      detail: `${why} Open the meeting's Audio tab and choose Rebuild from the recordings.`,
      target,
    });
  if (!(await whenIdle(FINISH_WAIT_MS))) {
    skipped("Kōrero was busy with other work for too long.");
    return;
  }
  // Decided now, not at Stop: the notes provider may have changed while waiting.
  const may = await notesAllowed();
  const plan = afterStopPlan({
    micWav: isWav(s.micPath),
    systemWav: isWav(s.systemPath),
    hasLiveText: !!(s.meeting.you.trim() || s.meeting.others.trim()),
    autoNotes: may.auto,
    modelReady: may.modelReady,
  });
  if (!plan.rebuild && !plan.notes) return;
  const jobs = useMeetingJobs.getState();
  const notesFrom = (m: Meeting) => ({ text: notesInput(m, visibleSegs(m)), trimKey: trimKeyOf(m) });
  await finishMeeting({
    rebuild: plan.rebuild
      ? () =>
          jobs.callTranscript({
            meetingId: s.id,
            title: s.title,
            micPath: s.micPath,
            systemPath: s.systemPath,
            existing: s.segments,
            quiet: true,
            keepLive: true,
            thenNotes: plan.notes
              ? {
                  buildText: (t) =>
                    notesFrom({ ...s.meeting, you: t.you, others: t.others, transcript: t.transcript as Meeting["transcript"], callerNames: undefined }).text,
                  prompt: DEFAULT_PROMPT,
                  trimKey: trimKeyOf(s.meeting),
                  allowed: notesAllowedNow,
                }
              : undefined,
          })
      : null,
    notesFromLive: plan.notes && plan.notesFromLive ? () => notesFromLive(s) : null,
    whenIdle: () => whenIdle(FINISH_WAIT_MS),
    skipped,
  });
};

/** The notes, written from the transcript Stop saved, when there was no rebuild to use. */
const notesFromLive = async (s: RoomSaved): Promise<"busy" | "done"> => {
  const text = notesInput(s.meeting, visibleSegs(s.meeting));
  // Asked again: a rebuild and a wait of hours can lie between the plan and this.
  if (!text.trim()) return "done";
  if (!(await notesAllowedNow())) {
    notesNoLongerAllowed(s.id);
    return "done";
  }
  // Something may have started during the question above.
  const jobs = useMeetingJobs.getState();
  if (jobs.task || jobs.job) return "busy";
  await jobs.start({
    meetingId: s.id,
    title: s.title,
    kind: "post",
    text,
    prompt: DEFAULT_PROMPT,
    trimKey: trimKeyOf(s.meeting),
  });
  return "done";
};

/**
 * Kōrero 1.47: a room meeting also carries on by itself. Its transcript is rebuilt by
 * speaker (as since 1.45) and, under the same rule as a call (`autoNotesOn`: by
 * default only when the notes model runs on this computer), the notes follow. The
 * notes job then names the meeting if nobody has.
 */
const finishRoom = async (s: RoomSaved): Promise<void> => {
  const micPath = s.micPath;
  if (!micPath) return;
  // Takes its turn like a call (1.47 review): started while other work held the
  // engine, the rebuild used to be refused with a toast and never tried again.
  const skipped = (why: string) =>
    logActivity({
      status: "attention",
      title: "A room meeting was not finished automatically",
      detail: `${why} Open the meeting's Audio tab and choose Re-transcribe.`,
      target: { section: "meetings", meetingId: s.id, tab: "audio" },
    });
  if (!(await whenIdle(FINISH_WAIT_MS))) {
    skipped("Kōrero was busy with other work for too long.");
    return;
  }
  const notes = await notesAllowedNow();
  await finishMeeting({
    rebuild: () =>
      useMeetingJobs.getState().roomTranscript({
        meetingId: s.id,
        title: s.title,
        micPath,
        existing: s.segments,
        quiet: true,
        thenNotes: notes
          ? {
              buildText: (t) => {
                const next = { ...s.meeting, you: t.you, others: t.others, transcript: t.transcript as Meeting["transcript"] };
                return notesInput(next, visibleSegs(next));
              },
              prompt: DEFAULT_PROMPT,
              trimKey: trimKeyOf(s.meeting),
              allowed: notesAllowedNow,
            }
          : undefined,
      }),
    // 1.59: a rebuild that fails falls back to the live transcript, as a call does.
    notesFromLive: notes ? () => notesFromLive(s) : null,
    whenIdle: () => whenIdle(FINISH_WAIT_MS),
    skipped,
  });
};

const savedMode = (): MeetingMode => {
  try {
    return localStorage.getItem(MODE_KEY) === "room" ? "room" : "call";
  } catch {
    return "call";
  }
};

interface RecorderState extends Omit<RecorderSnapshot, "stopping"> {
  starting: boolean;
  /** An 8-second capture test is running. */
  testing: boolean;
  /** When the last capture test finished, and what it found (this session). */
  lastTest: { at: number; micOk: boolean; systemOk: boolean } | null;
  captureError: string | null;
  /** 1.45: the type the next meeting will be recorded as. */
  mode: MeetingMode;
  /** 1.45: the type of the meeting being recorded now (fixed at Start). */
  recordingMode: MeetingMode | null;
  setMode: (mode: MeetingMode) => void;
  restore: () => Promise<void>;
  /** 1.45: `mode` chooses the meeting type (and remembers it) before starting. */
  start: (mode?: MeetingMode) => Promise<boolean>;
  stop: () => Promise<void>;
  togglePause: () => Promise<void>;
  flag: (label?: string) => void;
  setTitle: (title: string) => void;
  refreshDevices: () => Promise<void>;
  loadDeviceOptions: () => Promise<void>;
  /**
   * 1.58: choose a side's device for meetings (null = its default). While a
   * meeting records, the side switches at once (D2); the old device keeps
   * recording if the new one can't open.
   */
  chooseDevice: (side: "you" | "others", id: string | null) => Promise<void>;
  dismissWarning: (at: number) => void;
  clearCaptureError: () => void;
  openCompanion: () => Promise<void>;
  testCapture: () => Promise<void>;
}

const LIVE_KEEP = 400;

let listenersAttached = false;

/** i18next's 	 in the shape deviceNote takes. */
const tr = (key: string, vars?: Record<string, string>) => i18n.t(key, vars);

export const useRecorder = create<RecorderState>((set, get) => {
  const now = () => elapsedOf(get());

  const attach = () => {
    if (listenersAttached) return;
    listenersAttached = true;
    listen<{ source: string; text: string }>("meeting-live-segment", (e) => {
      if (!get().recording) return;
      set((s) => ({
        live: [...s.live, { ...e.payload, atSec: now() }].slice(-LIVE_KEEP),
      }));
    }).catch(() => (listenersAttached = false));
    listen<string>("meeting-capture-error", (e) => {
      set({ captureError: e.payload });
      toast.error(e.payload);
    }).catch(() => {});
    listen<string>("meeting-capture-warning", (e) => {
      set((s) => ({
        warnings: [...s.warnings, { at: Date.now(), text: e.payload }],
      }));
    }).catch(() => {});
    // 1.58 (D2): a side changed device (chosen, followed the default, or
    // the old one went away).
    listen<DeviceChange>("meeting-device-changed", (e) => {
      const c = e.payload;
      toast.message(deviceNote(c, tr, fmtClock));
      if (c.side === "you" && get().recordingMode === "room") {
        const text = i18n.t("meetingDevices.roomSpeakerSplit", { time: fmtClock(c.at_secs) });
        set((s) => ({ warnings: [...s.warnings, { at: Date.now(), text }] }));
      }
      void get().refreshDevices();
      void get().loadDeviceOptions();
    }).catch(() => {});
    listen<{ side: string; error: string }>("meeting-device-switch-failed", (e) => {
      const key =
        e.payload.side === "you"
          ? "meetingDevices.fallbackFailedYou"
          : "meetingDevices.fallbackFailedOthers";
      toast.error(i18n.t(key, { error: e.payload.error }), { duration: 12000 });
    }).catch(() => {});
    // Commands from the companion window.
    listen<RecorderCommand>(RECORDER_COMMAND_EVENT, (e) => {
      const st = get();
      switch (e.payload.action) {
        case "pause":
          if (!st.paused) void st.togglePause();
          break;
        case "resume":
          if (st.paused) void st.togglePause();
          break;
        case "stop":
          void st.stop();
          break;
        case "flag":
          st.flag(e.payload.label);
          break;
        case "title":
          st.setTitle(e.payload.title);
          break;
        case "dismiss-warning":
          st.dismissWarning(e.payload.at);
          break;
        case "start":
          if (!st.recording && !st.starting) void st.start(e.payload.mode);
          break;
        case "mode":
          if (!st.recording) st.setMode(e.payload.mode);
          break;
        case "device":
          void st.chooseDevice(e.payload.side, e.payload.id);
          break;
        case "devices":
          void st.loadDeviceOptions();
          break;
        case "open":
          void commands.showMainWindowCommand().catch(() => {});
          if (st.recording || useMeetingJobs.getState().stopping) {
            useNav.getState().openMeeting({ id: "live" });
          } else {
            useNav.getState().go("meetings");
          }
          break;
        case "hello":
          broadcast();
          break;
      }
    }).catch(() => {});
  };

  const broadcast = () => {
    const s = get();
    const snap: RecorderSnapshot = {
      recording: s.recording,
      paused: s.paused,
      stopping: useMeetingJobs.getState().stopping !== null,
      elapsedBase: s.elapsedBase,
      runStartedAt: s.runStartedAt,
      systemCaptured: s.systemCaptured,
      title: s.title,
      live: s.live.slice(-12),
      flags: s.flags,
      warnings: s.warnings,
      devices: s.devices,
      deviceOptions: s.deviceOptions,
      mode: s.mode,
      recordingMode: s.recordingMode,
    };
    void emit(RECORDER_STATE_EVENT, snap).catch(() => {});
  };

  // Broadcast after every change (deferred so a burst of sets sends once).
  let pending = false;
  const scheduleBroadcast = () => {
    if (pending) return;
    pending = true;
    queueMicrotask(() => {
      pending = false;
      broadcast();
    });
  };

  queueMicrotask(() => {
    attach();
    useRecorder.subscribe(scheduleBroadcast);
    useMeetingJobs.subscribe((s, prev) => {
      if ((s.stopping === null) !== (prev.stopping === null)) scheduleBroadcast();
    });
  });

  return {
    recording: false,
    paused: false,
    starting: false,
    testing: false,
    lastTest: null,
    elapsedBase: 0,
    runStartedAt: null,
    systemCaptured: null,
    title: "",
    live: [],
    flags: [],
    warnings: [],
    devices: null,
    deviceOptions: null,
    captureError: null,
    mode: savedMode(),
    recordingMode: null,

    setMode: (mode) => {
      set({ mode });
      try {
        localStorage.setItem(MODE_KEY, mode);
      } catch {
        /* a per-computer convenience only */
      }
    },

    restore: async () => {
      attach();
      try {
        const res = await commands.meetingRecordingStatus();
        if (res.status === "ok" && res.data) {
          const d = res.data;
          set({
            recording: true,
            paused: d.paused,
            elapsedBase: d.elapsed_secs,
            runStartedAt: d.paused ? null : Date.now(),
            systemCaptured: d.system_captured,
            // Review L5: the backend knows the meeting type, so a reload mid-meeting
            // no longer guesses it.
            recordingMode: d.room ? "room" : "call",
            title: get().title || defaultMeetingTitle(Date.now() - d.elapsed_secs * 1000),
          });
          void get().refreshDevices();
          void get().loadDeviceOptions();
        }
      } catch {
        /* nothing running, or the backend is not ready: start idle */
      }
    },

    start: async (modeOverride) => {
      const st = get();
      if (st.recording || st.starting || useMeetingJobs.getState().stopping) {
        return false;
      }
      if (modeOverride) get().setMode(modeOverride);
      attach();
      set({ starting: true, captureError: null });
      void get().refreshDevices();
      // 1.58.1: the live Change device menus need the list, and a meeting
      // started from Today, the tray or a shortcut never loaded it.
      void get().loadDeviceOptions();
      try {
        const mode = get().mode;
        const res = await commands.meetingStartCapture(mode === "room");
        if (res.status !== "ok") {
          toast.error(res.error);
          return false;
        }
        set({
          recording: true,
          paused: false,
          elapsedBase: 0,
          runStartedAt: Date.now(),
          systemCaptured: res.data,
          recordingMode: mode,
          title: defaultMeetingTitle(Date.now()),
          live: [],
          flags: [],
          warnings: [],
        });
        // Review H1: a room start always says so, so a remembered choice is never a surprise.
        if (mode === "room") {
          toast.message(
            "Recording in the room: your microphone only. The transcript is sorted by speaker when you stop.",
          );
        } else if (!res.data) {
          toast.message("System audio couldn't be captured — recording your mic only.");
        }
        return true;
      } catch (e) {
        toast.error(`Could not start the meeting: ${String(e)}`);
        return false;
      } finally {
        set({ starting: false });
      }
    },

    stop: async () => {
      const st = get();
      if (!st.recording) return;
      const durationSec = Math.round(now());
      const captured = st.systemCaptured ?? false;
      const mode: MeetingMode = st.recordingMode ?? "call";
      const room = mode === "room";
      let saved: RoomSaved | null = null;
      const flags = st.flags;
      const title = st.title.trim() || defaultMeetingTitle(Date.now());
      const liveWarnings = st.warnings.map((w) => w.text);
      const before = {
        paused: st.paused,
        elapsedBase: st.elapsedBase,
        runStartedAt: st.runStartedAt,
        systemCaptured: st.systemCaptured,
      };
      set({ recording: false, paused: false, runStartedAt: null, systemCaptured: null, recordingMode: null });
      const outcome = await useMeetingJobs.getState().stopMeeting({
        room,
        // 1.46: a call's transcript is rebuilt from its recordings straight after.
        rebuildFollows: !room,
        makeMeeting: ({
          you,
          others,
          segments,
          mic_path,
          system_path,
          warnings,
          device_changes,
        }) => {
          const m: Meeting = {
            id: newId(),
            title,
            you,
            others,
            transcript: segments ?? [],
            processed: "",
            processPrompt: "",
            createdAt: Date.now(),
            systemCaptured: captured,
            micPath: mic_path,
            systemPath: system_path,
            // 1.45: a room meeting's unlabelled lines are the room, not "You".
            youLabel: room ? "Room" : "You",
            othersLabel: "Others",
            mode,
            imported: false,
            flags,
            durationSec,
            // Stop's own verdict first, then anything raised mid-meeting that
            // Stop did not repeat.
            captureWarnings: [
              ...warnings,
              ...liveWarnings.filter((w) => !warnings.includes(w)),
              // 1.58 (D2): "Microphone changed to X at 12:34".
              ...(device_changes ?? []).map((c) => deviceNote(c, tr, fmtClock)),
            ],
          };
          saved = { id: m.id, micPath: mic_path, systemPath: system_path, title, segments: segments ?? [], meeting: m };
          return m as unknown as MeetingDoc;
        },
      });
      if (outcome === "stop-failed") {
        // The backend may still be recording. Keep the title, flags and live
        // lines (they exist nowhere else) and re-read the real state.
        set({ elapsedBase: elapsedOf(before) });
        await get().restore();
        if (!get().recording) set({ ...before, recording: false, paused: false, runStartedAt: null });
        return;
      }
      set({ elapsedBase: 0, live: [], flags: [], warnings: [] });
      // 1.45 (B3): a room meeting's transcript is rebuilt by speaker straight away. The
      // live lines stay if this fails or finds nothing.
      const s = saved as RoomSaved | null;
      if (room && outcome === "saved" && s?.micPath && /\.wav$/i.test(s.micPath)) {
        queueFinish(s, finishRoom);
      } else if (!room && outcome === "saved" && s) {
        // 1.46: a call carries on by itself. The transcript is rebuilt from the two
        // recordings (the far end by caller), then the notes are written, unless
        // that is switched off or no AI model is set up. Each step keeps what the
        // step before it saved, so stopping at any point loses nothing.
        queueFinish(s);
      }
    },

    togglePause: async () => {
      const st = get();
      if (!st.recording) return;
      const next = !st.paused;
      // Optimistic: freeze or restart the clock now, roll back on failure.
      const before = { paused: st.paused, elapsedBase: st.elapsedBase, runStartedAt: st.runStartedAt };
      set(
        next
          ? { paused: true, elapsedBase: now(), runStartedAt: null }
          : { paused: false, runStartedAt: Date.now() },
      );
      try {
        const res = next ? await commands.meetingPause() : await commands.meetingResume();
        if (res.status !== "ok") {
          set(before);
          toast.error(res.error);
        }
      } catch (e) {
        set(before);
        toast.error(`Could not ${next ? "pause" : "resume"} the meeting: ${String(e)}`);
      }
    },

    flag: (label = "") => {
      const st = get();
      if (!st.recording) return;
      const atSec = Math.round(now());
      // Two presses within three seconds are one moment.
      if (st.flags.some((f) => Math.abs(f.atSec - atSec) < 3)) return;
      set({ flags: [...st.flags, { atSec, label }] });
    },

    setTitle: (title) => set({ title }),

    refreshDevices: async () => {
      try {
        const res = await commands.meetingCaptureDevices();
        if (res.status === "ok") set({ devices: res.data });
      } catch {
        /* names are cosmetic */
      }
    },

    loadDeviceOptions: async () => {
      try {
        const res = await commands.meetingListDevices();
        if (res.status === "ok") set({ deviceOptions: res.data });
      } catch {
        /* the pickers stay as they were */
      }
    },

    chooseDevice: async (side, id) => {
      const key = get().recording ? "meetingDevices.switchFailed" : "meetingDevices.saveFailed";
      try {
        // Not recording: the same as saving the choice.
        const res = await commands.meetingSwitchDevice(side, id);
        if (res.status !== "ok") toast.error(i18n.t(key, { error: res.error }));
      } catch (e) {
        toast.error(i18n.t(key, { error: String(e) }));
      }
      await get().loadDeviceOptions();
      void get().refreshDevices();
    },

    dismissWarning: (at) =>
      set((s) => ({ warnings: s.warnings.filter((w) => w.at !== at) })),

    clearCaptureError: () => set({ captureError: null }),

    // Runs the EXACT meeting capture path for 8 s against throwaway WAVs, so
    // mic and call audio can be checked without risking a real meeting.
    testCapture: async () => {
      const st = get();
      if (st.recording || st.testing || useMeetingJobs.getState().stopping) return;
      set({ testing: true });
      void get().refreshDevices();
      // Review M2: an "In the room" meeting has no call, so only the microphone is tested.
      const room = get().mode === "room";
      toast.message(
        room
          ? "Testing the microphone for 8 seconds: say a few words now."
          : "Testing for 8 seconds — play any audio now so the call-audio meter has something to capture.",
      );
      try {
        const res = await commands.meetingTestCapture(8, room);
        if (res.status !== "ok") {
          toast.error(res.error);
          return;
        }
        const { mic_device, system_device, mic_samples, system_samples } = res.data;
        const micOk = mic_samples > 0;
        const systemOk = system_samples > 0;
        set({ lastTest: { at: Date.now(), micOk, systemOk: room || systemOk } });
        if (micOk) toast.success(`Microphone OK — ${mic_device}`);
        else
          toast.error(
            `No audio from the microphone (${mic_device}). Check it isn't muted or in use by another app.`,
          );
        if (room) {
          /* no call to test */
        } else if (systemOk) toast.success(`Call audio OK — ${system_device}`);
        else
          toast.error(
            i18n.t("meetingDevices.noCallAudio", { name: system_device }),
            { duration: 12000 },
          );
      } catch (e) {
        toast.error(String(e));
      } finally {
        set({ testing: false });
      }
    },

    openCompanion: async () => {
      try {
        const { WebviewWindow } = await import("@tauri-apps/api/webviewWindow");
        const existing = await WebviewWindow.getByLabel(COMPANION_LABEL);
        if (existing) {
          await existing.show();
          await existing.setFocus();
          return;
        }
        const win = new WebviewWindow(COMPANION_LABEL, {
          url: "src/recorder/index.html",
          title: "Kōrero recorder",
          width: 380,
          height: 600,
          minWidth: 340,
          minHeight: 440,
          resizable: true,
          alwaysOnTop: true,
          focus: true,
        });
        win.once("tauri://error", (e) => {
          toast.error(`Could not open the recorder window: ${String(e.payload)}`);
          logActivity({
            status: "failed",
            title: "Recorder window did not open",
            detail: String(e.payload),
          });
        });
      } catch (e) {
        toast.error(`Could not open the recorder window: ${String(e)}`);
      }
    },
  };
});
