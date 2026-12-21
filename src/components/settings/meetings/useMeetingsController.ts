// Kōrero 1.42: the Meetings page's state and actions, separated from its
// layout so the page could be rebuilt as a library + meeting view without
// touching a line of the logic that keeps meetings safe.
//
// This is the logic of the pre-1.42 MeetingsSettings.tsx (v1.13 → v1.41),
// moved, not rewritten. Two things left it:
//   - Recording (start, pause, the clock, live segments, the capture test)
//     moved to `useRecorder`, so every page can drive a meeting.
//   - Stop's meeting builder moved with it.
// What was added: the open tab, a search highlight, Ask after the meeting, and
// flagged moments in the notes input.

import { useEffect, useRef, useState } from "react";
import { toast } from "sonner";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { convertFileSrc } from "@tauri-apps/api/core";
import { open as openFileDialog, save as saveFileDialog } from "@tauri-apps/plugin-dialog";
import { confirmDestructive } from "../../ui/confirmToast";
import { createSaveGate } from "../../../stores/saveGate";
import type { DropdownOption } from "../../ui/Dropdown";
import { commands, type ModelInfo } from "../../../bindings";
import { useSettings } from "../../../hooks/useSettings";
import {
  useMeetingJobs,
  meetingsBridge,
  type TranscriptPatch,
} from "../../../stores/meetingJobsStore";
import type { MeetingDoc } from "../../../stores/meetingsBridge";
import { logActivity } from "../../../stores/activityStore";
import { useNav, type MeetingTab } from "../../../stores/navStore";
import { TEMPLATES } from "../../../stores/audioBriefStore";
import { draftSpokenScript, isEngineMissing } from "../../../lib/briefScript";
import { isAwaitingFinish, useRecorder } from "../../../stores/recorderStore";
import { useSettingsStore } from "../../../stores/settingsStore";
import { autoNotesChoice, autoNotesOn, setAutoNotes } from "../../meetings/autoNotes";
import {
  DEFAULT_PROMPT,
  baseName,
  combine,
  fmtTrimMs,
  hiddenCount,
  isTrimmed,
  newId,
  normaliseMeetings,
  notesAreStale,
  notesInput,
  parseTrimInput,
  separationBlocker,
  callRebuildBlocker,
  combineCallers,
  restoreLivePatch,
  titleOf,
  trimKeyOf,
  visibleSegs,
  type Meeting,
  type RecordingFile,
  type StorageUsage,
  type TranscriptSeg,
} from "../../meetings/model";
import { applyMeetingPatch, isUnnamed, TITLE_INPUT_CHARS } from "../../meetings/titles";

const LEGACY_MEETINGS_STORAGE = "korero.meetings.v1";

// Legacy localStorage store (pre-v1.13.4) — read only for one-time migration.
const loadLegacyMeetings = (): Meeting[] => {
  try {
    const raw = localStorage.getItem(LEGACY_MEETINGS_STORAGE);
    if (raw) return normaliseMeetings(JSON.parse(raw));
  } catch {
    /* ignore corrupt store */
  }
  return [];
};

export type MeetingsView =
  | { kind: "meeting" }
  | { kind: "live" }
  | { kind: "import" }
  | { kind: "recordings" };

export const useMeetingsController = () => {
  const { settings, updateSetting } = useSettings();

  const [meetings, setMeetings] = useState<Meeting[]>([]);
  const [activeId, setActiveId] = useState<string | null>(null);
  const [view, setView] = useState<MeetingsView>({ kind: "meeting" });
  const [tab, setTab] = useState<MeetingTab>("transcript");
  const [highlight, setHighlight] = useState<string>("");
  const [storeReady, setStoreReady] = useState(false);
  // v1.29.0 (R-02): non-null means the store could not be read this session.
  // While set, `storeReady` stays false and NOTHING is written to disk.
  const [storeLoadError, setStoreLoadError] = useState<string | null>(null);

  const job = useMeetingJobs((s) => s.job);
  const task = useMeetingJobs((s) => s.task);
  const stopping = useMeetingJobs((s) => s.stopping);
  const transcribeProgress = task?.progress ?? null;

  const [briefBusy, setBriefBusy] = useState(false);
  // 1.44: which half of the audio brief is running (a script, then audio).
  const [briefStage, setBriefStage] = useState<"script" | "audio" | null>(null);
  const [briefUrl, setBriefUrl] = useState<string | null>(null);
  const [briefPath, setBriefPath] = useState<string | null>(null);
  const [briefFor, setBriefFor] = useState<string | null>(null);
  const [editingNotes, setEditingNotes] = useState(false);
  const [notesDraft, setNotesDraft] = useState("");
  const [feedback, setFeedback] = useState("");
  const refining = job?.kind === "refine";
  const [editingSegIdx, setEditingSegIdx] = useState<number | null>(null);
  const [trimInDraft, setTrimInDraft] = useState("");
  const [trimOutDraft, setTrimOutDraft] = useState("");
  const [trimError, setTrimError] = useState<string | null>(null);
  // Ask (after the meeting).
  const [askQuestion, setAskQuestion] = useState("");
  const [askAnswer, setAskAnswer] = useState<{ q: string; a: string } | null>(null);
  const [asking, setAsking] = useState(false);

  const importBusy = task?.kind === "import";
  // 1.47: naming a meeting uses the same slot but writes no notes, so the Notes tab
  // keeps showing the notes while it runs.
  const jobRunningHere = job && job.kind !== "title" && job.meetingId === activeId ? job : null;
  const namingHere = !!job && job.kind === "title" && job.meetingId === activeId;
  // Keyed off ANY running work: the engine and the local model are shared,
  // and the store runs one thing at a time.
  const busy: null | "transcribe" | "post" | "both" | "speakers" | "other" =
    task?.kind === "transcribe"
      ? "transcribe"
      : task?.kind === "both"
        ? "both"
        : task?.kind === "speakers"
          ? "speakers"
          : task
          ? "other"
          : job
            ? job.kind === "title"
              ? "other"
              : job.kind === "both"
                ? "both"
                : "post"
            : null;
  const busyMeetingId = task ? task.meetingId : (job?.meetingId ?? null);
  const liveProcessed = jobRunningHere ? jobRunningHere.live : "";
  const elsewhereJobTitle =
    busy && busyMeetingId !== activeId
      ? busyMeetingId
        ? (meetings.find((m) => m.id === busyMeetingId)?.title ?? "another meeting")
        : (task?.label ?? "another job")
      : null;
  const [busyElapsed, setBusyElapsed] = useState(0);
  const busyStartedAt = task?.startedAt ?? job?.startedAt ?? null;
  useEffect(() => {
    if (!busy) {
      setBusyElapsed(0);
      return;
    }
    const started = busyStartedAt ?? Date.now();
    setBusyElapsed(Math.floor((Date.now() - started) / 1000));
    const t = window.setInterval(
      () => setBusyElapsed(Math.floor((Date.now() - started) / 1000)),
      1000,
    );
    return () => window.clearInterval(t);
  }, [busy, busyStartedAt]);

  const [models, setModels] = useState<ModelInfo[] | null>(null);
  const [customPrompt, setCustomPrompt] = useState(DEFAULT_PROMPT);
  const [meetingPromptId, setMeetingPromptId] = useState<string>("custom");
  const [importPromptId, setImportPromptId] = useState<string>("custom");
  const [providerLocal, setProviderLocal] = useState<boolean | null>(null);
  const [recordings, setRecordings] = useState<RecordingFile[] | null>(null);
  const busyFile = task?.kind === "recover" ? (task.path ?? null) : null;
  const [copied, setCopied] = useState(false);
  const [exportedPath, setExportedPath] = useState<string | null>(null);
  useEffect(() => {
    setExportedPath(null);
  }, [activeId]);
  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);
  const activeIdRef = useRef<string | null>(null);
  useEffect(() => {
    activeIdRef.current = activeId;
  }, [activeId]);
  const [dirs, setDirs] = useState<{
    recordingDir: string;
    recordingIsCustom: boolean;
    defaultRecordingDir: string;
    exportSeedDir: string;
  } | null>(null);
  const [dirBusy, setDirBusy] = useState(false);
  // 1.56.1: disk used by meetings, recordings and models, for the library footer.
  const [storage, setStorage] = useState<StorageUsage | null>(null);
  const [search, setSearch] = useState("");
  const [editingListId, setEditingListId] = useState<string | null>(null);
  const [editingLabel, setEditingLabel] = useState<null | "you" | "others">(null);
  const [teachWrong, setTeachWrong] = useState<string | null>(null);
  const [mergeWithId, setMergeWithId] = useState<string>("");
  const [importPath, setImportPath] = useState<string | null>(null);
  const [importPrompt, setImportPrompt] = useState(DEFAULT_PROMPT);

  const active = meetings.find((m) => m.id === activeId) ?? null;

  // Clear per-meeting edit state when the active meeting changes.
  useEffect(() => {
    setEditingNotes(false);
    setEditingSegIdx(null);
    setFeedback("");
    setAskAnswer(null);
    setAskQuestion("");
  }, [activeId]);

  // Keep the in/out fields showing the CURRENT window.
  useEffect(() => {
    setTrimInDraft(active?.trimStartMs != null ? fmtTrimMs(active.trimStartMs) : "");
    setTrimOutDraft(active?.trimEndMs != null ? fmtTrimMs(active.trimEndMs) : "");
    setTrimError(null);
  }, [activeId, active?.trimStartMs, active?.trimEndMs]);
  const currentModel = settings?.selected_model ?? "";

  const ppProvider = settings?.post_process_providers?.find(
    (p) => p.id === settings?.post_process_provider_id,
  );
  const ppModel =
    (settings?.post_process_models ?? {})[settings?.post_process_provider_id ?? ""] ?? "";
  const ppLabel = ppModel
    ? `${ppProvider?.label ?? "Model"} · ${ppModel}`
    : ppProvider?.label
      ? `${ppProvider.label} · no model set`
      : "not configured";

  const promptOptions: DropdownOption[] = [
    ...(settings?.post_process_prompts ?? []).map((p) => ({ value: p.id, label: p.name })),
    { value: "custom", label: "Custom prompt…" },
  ];
  const savedPromptText = (id: string): string =>
    settings?.post_process_prompts?.find((p) => p.id === id)?.prompt ?? "";
  const savePromptAsNew = async (text: string): Promise<string | null> => {
    const body = text.trim();
    if (!body) {
      toast.error("Nothing to save — the prompt is empty.");
      return null;
    }
    const name = window.prompt("Name this prompt:")?.trim();
    if (!name) return null;
    const id = `user_${Date.now()}`;
    const next = [
      ...(settings?.post_process_prompts ?? []),
      { id, name, prompt: body, alias: null },
    ];
    try {
      await updateSetting("post_process_prompts", next);
      toast.success(`Saved prompt "${name}".`);
      return id;
    } catch (e) {
      toast.error(`Could not save prompt: ${String(e)}`);
      return null;
    }
  };

  // This view's handle on `meetingsBridge` (see meetingsBridge.ts).
  const meetingsRef = useRef<Meeting[]>([]);
  useEffect(() => {
    meetingsRef.current = meetings;
  }, [meetings]);
  const storeReadyRef = useRef(false);
  const saveGate = useRef(createSaveGate()).current;
  // 1.59: bumped to read the library again after a failed read.
  const [loadAttempt, setLoadAttempt] = useState(0);

  useEffect(() => {
    // Attach BEFORE loading, so work finishing mid-load waits for this view.
    const token = meetingsBridge.attach({
      applyPatch: (id, patch) => {
        if (!meetingsRef.current.some((m) => m.id === id)) return "missing";
        const apply = (list: Meeting[]) =>
          list.map((m) => (m.id === id ? applyMeetingPatch(m, patch) : m));
        meetingsRef.current = apply(meetingsRef.current);
        setMeetings(apply);
        return activeIdRef.current === id ? "shown" : "view";
      },
      addMeeting: (doc, select) => {
        const [m] = normaliseMeetings([doc]);
        if (!meetingsRef.current.some((x) => x.id === m.id)) {
          meetingsRef.current = [m, ...meetingsRef.current];
          setMeetings((prev) => (prev.some((x) => x.id === m.id) ? prev : [m, ...prev]));
        }
        if (select) {
          activeIdRef.current = m.id;
          setActiveId(m.id);
          setView({ kind: "meeting" });
          setTab(m.captureWarnings?.length ? "transcript" : "notes");
        }
        return activeIdRef.current === m.id ? "shown" : "view";
      },
    });
    (async () => {
      let list: Meeting[] = [];
      // v1.29.0 (R-02): we only ever save a store we successfully READ.
      let loadFailure: string | null = null;
      try {
        const res = await meetingsBridge.load();
        if (!res.ok) loadFailure = res.error || "could not read the meetings store";
        else if (res.data.trim()) {
          list = normaliseMeetings(JSON.parse(res.data));
          saveGate.loaded(JSON.stringify(list));
        } else saveGate.loaded("[]");
      } catch (e) {
        loadFailure = e instanceof Error ? e.message : String(e);
      }
      if (loadFailure) {
        console.error("Meetings store failed to load:", loadFailure);
        setStoreLoadError(loadFailure);
        setMeetings([]);
        setActiveId(null);
        meetingsBridge.detach(token);
        return;
      }
      if (list.length === 0) {
        const legacy = loadLegacyMeetings();
        if (legacy.length > 0) {
          list = legacy;
          try {
            const saved = await meetingsBridge.save(JSON.stringify(legacy));
            if (saved.ok) {
              saveGate.loaded(JSON.stringify(legacy));
              const check = await meetingsBridge.load();
              if (check.ok && check.data.trim()) localStorage.removeItem(LEGACY_MEETINGS_STORAGE);
            }
          } catch {
            /* keep the legacy copy until a save round-trips */
          }
        }
      }
      meetingsRef.current = list;
      // A focus request (search, Today) may already have chosen a meeting.
      const initial = activeIdRef.current && list.some((m) => m.id === activeIdRef.current)
        ? activeIdRef.current
        : (list[0]?.id ?? null);
      activeIdRef.current = initial;
      setMeetings(list);
      setActiveId(initial);
      storeReadyRef.current = true;
      setStoreReady(true);
      meetingsBridge.markReady(token);
    })();
    return () => {
      let finalSave: string | undefined;
      if (storeReadyRef.current) {
        const payload = JSON.stringify(meetingsRef.current);
        if (saveGate.needsFinalSave(payload)) finalSave = payload;
      }
      storeReadyRef.current = false;
      meetingsBridge.detach(token, finalSave);
    };
  }, [loadAttempt]);

  /** 1.59: the library could not be read. Try again, or carry on without it. */
  const retryLoad = () => {
    setStoreLoadError(null);
    setLoadAttempt((n) => n + 1);
  };
  const startWithEmptyLibrary = () =>
    confirmDestructive(
      "Start with an empty library?",
      "The damaged file is renamed and kept, along with Kōrero's dated copies of your library, so the meetings can still be recovered from them.",
      "Start empty",
      async () => {
        const r = await commands.meetingsStoreSetAside();
        if (r.status !== "ok") toast.error(r.error);
        retryLoad();
      },
    );

  // Debounced save, through the bridge's single FIFO queue.
  useEffect(() => {
    if (!storeReady) return;
    // Kōrero 1.56: the library is serialised once the edits pause, not on every
    // change. It is one document holding every transcript (megabytes after a
    // few months), so serialising it for changes that the timer then discards
    // was wasted work on the UI thread.
    const t = window.setTimeout(() => {
      const payload = JSON.stringify(meetingsRef.current);
      if (!saveGate.needsSave(payload)) return;
      saveGate.queued(payload);
      void meetingsBridge.save(payload).then((r) => {
        if (r.ok) return saveGate.landed(payload);
        saveGate.failed(payload);
        toast.error(`Couldn't save meetings: ${r.error}`);
      });
    }, 500);
    return () => window.clearTimeout(t);
  }, [meetings, storeReady]);

  const loadStorage = async () => {
    try {
      const r = await commands.meetingStorageUsage();
      if (r.status === "ok") setStorage(JSON.parse(r.data) as StorageUsage);
    } catch {
      /* non-fatal: the footer just shows no size */
    }
  };
  // Again when a meeting is added or deleted, since that changes what is on disk.
  useEffect(() => {
    void loadStorage();
  }, [meetings.length]);

  const loadRecordings = async () => {
    void loadStorage();
    try {
      const res = await commands.meetingListRecordings();
      setRecordings(res.status === "ok" ? res.data : []);
    } catch {
      setRecordings([]);
    }
  };

  const deleteRecording = async (f: RecordingFile) => {
    confirmDestructive(
      `Delete ${f.file_name}?`,
      "The audio file is removed from disk permanently.",
      "Delete",
      async () => {
        try {
          const res = await commands.meetingDeleteRecording(f.path);
          if (res.status === "ok") {
            toast.success(`Deleted ${f.file_name}`);
            loadRecordings();
          } else toast.error(res.error);
        } catch (e) {
          toast.error(String(e));
        }
      },
    );
  };

  useEffect(() => {
    loadRecordings();
    commands
      .meetingProviderIsLocal()
      .then((r) => setProviderLocal(r.status === "ok" ? r.data : null))
      .catch(() => setProviderLocal(null));
    commands
      .getAvailableModels()
      .then((r) => setModels(r.status === "ok" ? r.data.filter((m) => m.is_downloaded) : []))
      .catch(() => setModels([]));
  }, []);

  // Reload the Recordings list when a meeting finishes saving.
  const wasStopping = useRef(false);
  useEffect(() => {
    if (wasStopping.current && !stopping) loadRecordings();
    wasStopping.current = !!stopping;
  }, [stopping]);

  useEffect(() => {
    setCustomPrompt(active?.processPrompt?.trim() ? active.processPrompt : DEFAULT_PROMPT);
  }, [activeId]);

  const patchMeeting = (id: string, patch: Partial<Meeting>) =>
    setMeetings((prev) => prev.map((m) => (m.id === id ? { ...m, ...patch } : m)));

  // ---- trim markers (v1.27.0): writers patch ONLY the marker fields --------
  const setTrimPoint = (which: "start" | "end", ms: number) => {
    if (!active) return;
    const start = which === "start" ? ms : active.trimStartMs;
    const end = which === "end" ? ms : active.trimEndMs;
    if (start != null && end != null && end <= start) {
      toast.error(
        which === "start"
          ? "That start is at or after the current end point — set the end further down first."
          : "That end is at or before the current start point — set the start higher up first.",
      );
      return;
    }
    patchMeeting(active.id, which === "start" ? { trimStartMs: ms } : { trimEndMs: ms });
    setTrimError(null);
  };

  const clearTrim = () => {
    if (!active) return;
    patchMeeting(active.id, { trimStartMs: undefined, trimEndMs: undefined });
    setTrimError(null);
    toast.success("Trim cleared — showing the whole meeting.");
  };

  const commitTrimInputs = () => {
    if (!active) return;
    const inRaw = trimInDraft.trim();
    const outRaw = trimOutDraft.trim();
    let startMs: number | undefined;
    if (inRaw) {
      const parsed = parseTrimInput(inRaw);
      if (parsed == null) {
        setTrimError("Start must be mm:ss.s (e.g. 1:05.5) or seconds (e.g. 65.5).");
        return;
      }
      startMs = parsed;
    }
    let endMs: number | undefined;
    if (outRaw) {
      const parsed = parseTrimInput(outRaw);
      if (parsed == null) {
        setTrimError("End must be mm:ss.s (e.g. 4:30.0) or seconds (e.g. 270).");
        return;
      }
      endMs = parsed;
    }
    if (startMs != null && endMs != null && endMs <= startMs) {
      setTrimError("The end must come after the start — that window would hide the whole meeting.");
      return;
    }
    setTrimError(null);
    patchMeeting(active.id, { trimStartMs: startMs, trimEndMs: endMs });
  };

  // Search in the library: title + transcript (honouring the trim) + notes.
  const searchQ = search.trim().toLowerCase();
  const filteredMeetings = searchQ
    ? meetings.filter((m) =>
        `${titleOf(m)} ${m.you} ${m.others} ${visibleSegs(m)
          .map((s) => s.text)
          .join(" ")} ${m.processed}`
          .normalize("NFD")
          .replace(/[̀-ͯ]/g, "")
          .toLowerCase()
          .includes(searchQ.normalize("NFD").replace(/[̀-ͯ]/g, "")),
      )
    : meetings;

  // v1.17.0: merge two meetings into a NEW combined entry — non-destructive.
  const mergeMeetings = (otherId: string) => {
    const a = active;
    const b = meetings.find((m) => m.id === otherId);
    if (!a || !b || a.id === b.id) return;
    const [first, second] = a.createdAt <= b.createdAt ? [a, b] : [b, a];
    const joinPart = (x: string, y: string) =>
      [x.trim(), y.trim()].filter(Boolean).join("\n\n— · —\n\n");
    const m: Meeting = {
      id: newId(),
      title: `${titleOf(first)} + ${titleOf(second)}`,
      you: joinPart(first.you, second.you),
      others: joinPart(first.others, second.others),
      // The FULL transcript of both parts: merge is a write path.
      // 1.46: each part numbers its own callers from 1, so the second part's are
      // moved up past the first's; otherwise two different people share a label.
      ...combineCallers(first, second),
      // Deliberately UNTRIMMED: the two parts' offsets are not comparable.
      youLabel: first.youLabel,
      othersLabel: first.othersLabel,
      imported: first.imported && second.imported,
      processed: joinPart(first.processed, second.processed),
      processPrompt: first.processPrompt || second.processPrompt,
      createdAt: Date.now(),
      systemCaptured: first.systemCaptured || second.systemCaptured,
      micPath: first.micPath ?? second.micPath,
      systemPath: first.systemPath ?? second.systemPath,
      // 1.45: lines from two recordings can't be matched to one for speakers.
      mergedFrom: [first.id, second.id],
    };
    setMeetings((prev) => [m, ...prev]);
    setActiveId(m.id);
    setMergeWithId("");
    toast.success(
      "Merged into a new meeting — both originals kept. Re-process to get one combined summary.",
    );
    if (isTrimmed(first) || isTrimmed(second)) {
      toast.message("Trim cleared on the merged meeting.", {
        description:
          "The two parts come from different audio files, so their timings are no longer comparable. The originals keep their own trims.",
      });
    }
  };

  // ---- Ask (after the meeting, 1.42) ---------------------------------------
  const ask = async () => {
    const q = askQuestion.trim();
    if (!active || !q || asking) return;
    const transcript = combine(
      active.you,
      active.others,
      active.youLabel,
      active.othersLabel,
      visibleSegs(active),
      active.speakerNames,
      active.callerNames,
    );
    if (!transcript.trim()) {
      toast.message("There is no transcript to ask about yet.");
      return;
    }
    setAsking(true);
    try {
      const res = await commands.meetingQuery(transcript, q);
      if (res.status === "ok") setAskAnswer({ q, a: res.data });
      else toast.error(res.error);
    } catch (e) {
      toast.error(String(e));
    } finally {
      setAsking(false);
    }
  };

  // ---- model -------------------------------------------------------------
  const changeModel = async (id: string) => {
    if (!id || id === currentModel) return;
    try {
      const res = await commands.setActiveModel(id);
      if (res.status !== "ok") toast.error(`Couldn't switch model: ${res.error}`);
    } catch (e) {
      toast.error(`Couldn't switch model: ${String(e)}`);
    }
  };

  // ---- transcription / notes: every action hands its work to the store -----
  // Review M3: a room meeting is always transcribed by speaker turns, never by the
  // call path's energy gate (which loses far-field speech).
  const isRoom = (m: Meeting | null | undefined): m is Meeting & { micPath: string } =>
    !!m && m.mode === "room" && !!m.micPath && /\.wav$/i.test(m.micPath);

  const runRoom = (m: Meeting & { micPath: string }, withNotes: boolean) =>
    confirmDestructive(
      "Rebuild the transcript by speaker?",
      "The lines are replaced with a fresh transcript from the recording, and speaker names you gave are cleared. Lines the rebuild can't cover are kept.",
      "Rebuild",
      async () => {
        if (withNotes) setTab("notes");
        await useMeetingJobs.getState().roomTranscript({
          meetingId: m.id,
          title: titleOf(m),
          micPath: m.micPath,
          existing: m.transcript ?? [],
          thenNotes: withNotes
            ? {
                buildText: (t: TranscriptPatch) => {
                  const next = { ...m, you: t.you, others: t.others, transcript: t.transcript as TranscriptSeg[] };
                  return notesInput(next, visibleSegs(next));
                },
                prompt: customPrompt.trim(),
                trimKey: trimKeyOf(m),
              }
            : undefined,
        });
      },
    );

  const onReTranscribe = async () => {
    if (!active || busy) return;
    if (isRoom(active)) return runRoom(active, false);
    if (isCall(active)) return runCall(active, false);
    await useMeetingJobs.getState().transcribe({
      meetingId: active.id,
      title: titleOf(active),
      micPath: active.micPath,
      systemPath: active.systemPath,
    });
  };

  // 1.47: name a meeting that still has a placeholder, from its notes if it has any,
  // otherwise from the visible transcript.
  const titleSource = (m: Meeting): string =>
    m.processed.trim() || notesInput(m, visibleSegs(m)).trim();
  const canSuggestTitle = !!active && isUnnamed(active) && !!titleSource(active);
  const onSuggestTitle = async () => {
    if (!active || !canSuggestTitle) return;
    // Not while an audio brief's script is being written (same model). 1.56.1: say so,
    // and let the jobs store explain any other running work, instead of a silent return.
    if (briefStage === "script") {
      toast.message("Busy writing the audio brief. Try again when it finishes.");
      return;
    }
    await useMeetingJobs.getState().suggestTitle({
      meetingId: active.id,
      title: titleOf(active),
      text: titleSource(active).slice(0, TITLE_INPUT_CHARS),
    });
  };

  const onSeparateSpeakers = async () => {
    if (!active || busy || !active.micPath) return;
    await useMeetingJobs.getState().separateSpeakers({
      meetingId: active.id,
      title: titleOf(active),
      micPath: active.micPath,
      transcript: active.transcript ?? [],
    });
  };

  const onRoomTranscript = async () => {
    if (!active || busy || !isRoom(active)) return;
    runRoom(active, false);
  };

  // 1.46: a call with its recordings is transcribed again from them, the far end by
  // caller. This is the one way to redo a call's transcript; the older loudness-gate
  // path stays for meetings it cannot handle (imports, combined, pre-1.26).
  const isCall = (m: Meeting | null | undefined): boolean => !!m && callRebuildBlocker(m) === null;
  const runCall = (m: Meeting, withNotes: boolean) =>
    confirmDestructive(
      "Transcribe this call again from its recordings?",
      "Each side is transcribed again, and the call's side is split by caller. Corrections you made to lines, and names you gave callers or speakers, are replaced. Lines the new transcript can't cover are kept.",
      "Transcribe again",
      async () => {
        if (withNotes) setTab("notes");
        await useMeetingJobs.getState().callTranscript({
          meetingId: m.id,
          title: titleOf(m),
          micPath: m.micPath,
          systemPath: m.systemPath,
          existing: m.transcript ?? [],
          thenNotes: withNotes
            ? {
                buildText: (t: TranscriptPatch) => {
                  const next = { ...m, you: t.you, others: t.others, transcript: t.transcript as TranscriptSeg[], callerNames: undefined };
                  return notesInput(next, visibleSegs(next));
                },
                prompt: customPrompt.trim(),
                trimKey: trimKeyOf(m),
              }
            : undefined,
        });
      },
    );
  const onCallTranscript = async () => {
    if (!active || busy || !isCall(active)) return;
    runCall(active, false);
  };
  // 1.46: put back the transcript as it was heard live (kept by the rebuild after Stop).
  const onRestoreLive = () => {
    if (!active || busy) return;
    const m = active;
    const patch = restoreLivePatch(m);
    if (!patch) return;
    confirmDestructive(
      "Put the live transcript back?",
      "The rebuilt transcript is replaced with the one Kōrero wrote during the call. Corrections you made to the rebuilt lines are lost, and caller and speaker labels and names are cleared. Notes already written are not changed. You can rebuild again afterwards.",
      "Put it back",
      async () => {
        patchMeeting(m.id, patch);
      },
    );
  };

  // Notes after a call: on by default only when the notes model runs on this computer.
  const notesProviderId = useSettingsStore((s) => s.settings?.post_process_provider_id ?? "");
  const [autoChoice, setAutoChoice] = useState(() => autoNotesChoice(notesProviderId));
  const [notesModelLocal, setNotesModelLocal] = useState(false);
  useEffect(() => {
    let live = true;
    // Re-read the stored choice: a yes counts only for the provider it was given for.
    setAutoChoice(autoNotesChoice(notesProviderId));
    commands
      .meetingProviderIsLocal()
      .then((r) => {
        if (live) setNotesModelLocal(r.status === "ok" && r.data);
      })
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [active?.id, notesProviderId]);
  const autoNotes = autoNotesOn(autoChoice, notesModelLocal);
  const toggleAutoNotes = (on: boolean) => {
    setAutoNotes(on, notesProviderId);
    setAutoChoice(on ? "on" : "off");
  };

  const onPostProcess = async () => {
    // 1.44: not while an audio brief's script is being written (same model).
    if (!active || busy || briefStage === "script") return;
    // The trim is applied HERE, and flagged moments are added for the model.
    const text = notesInput(active, visibleSegs(active));
    if (!text.trim()) {
      toast.message(
        isTrimmed(active)
          ? "The current trim hides every segment — widen or clear it first."
          : "Nothing to post-process — transcribe first.",
      );
      return;
    }
    setTab("notes");
    await useMeetingJobs.getState().start({
      meetingId: active.id,
      title: titleOf(active),
      kind: "post",
      text,
      prompt: customPrompt.trim(),
      trimKey: trimKeyOf(active),
    });
  };

  const onBoth = async () => {
    if (!active || busy || briefStage === "script") return;
    if (isRoom(active)) return runRoom(active, true);
    if (isCall(active)) return runCall(active, true);
    const m = active;
    setTab("notes");
    await useMeetingJobs.getState().transcribe({
      meetingId: m.id,
      title: titleOf(m),
      micPath: m.micPath,
      systemPath: m.systemPath,
      thenNotes: {
        buildText: (t: TranscriptPatch) => {
          const next = { ...m, you: t.you, others: t.others, transcript: t.transcript as TranscriptSeg[] };
          return notesInput(next, visibleSegs(next));
        },
        prompt: customPrompt.trim(),
        trimKey: trimKeyOf(m),
      },
    });
  };

  // ---- import ------------------------------------------------------------
  const pickImportFile = async () => {
    const blocked = importBlocked();
    if (blocked) {
      toast.message(blocked);
      return;
    }
    try {
      const sel = await openFileDialog({
        multiple: false,
        filters: [
          {
            name: "Audio files",
            extensions: ["wav", "m4a", "mp3", "aac", "flac", "ogg", "caf", "aiff", "aif"],
          },
        ],
      });
      if (typeof sel === "string") startImport(sel);
    } catch (e) {
      toast.error(`Could not open file picker: ${String(e)}`);
    }
  };

  /** Why an import can't start right now, or null. */
  const importBlocked = (): string | null => {
    if (useRecorder.getState().recording || useMeetingJobs.getState().stopping) {
      return "Finish the meeting first: importing uses the same speech engine.";
    }
    if (useMeetingJobs.getState().task?.kind === "import") {
      return "An import is already running. Start the next one when it finishes.";
    }
    return null;
  };

  const startImport = (path: string) => {
    const blocked = importBlocked();
    if (blocked) {
      toast.message(blocked);
      return;
    }
    setImportPath(path);
    setImportPrompt(DEFAULT_PROMPT);
    setImportPromptId("custom");
    setView({ kind: "import" });
  };

  const runImport = async (alsoProcess: boolean) => {
    if (!importPath || importBusy) return;
    const path = importPath;
    const ok = await useMeetingJobs.getState().importFile({
      path,
      label: baseName(path),
      notesPrompt: alsoProcess ? importPrompt.trim() : null,
      makeMeeting: (transcript) => {
        const m: Meeting = {
          id: newId(),
          title: `Imported · ${baseName(path)}`,
          you: transcript,
          others: "",
          youLabel: "You",
          othersLabel: "Others",
          imported: true,
          processed: "",
          processPrompt: "",
          processedTrimKey: ":",
          createdAt: Date.now(),
          systemCaptured: false,
          micPath: path,
          systemPath: null,
        };
        return m as unknown as MeetingDoc;
      },
    });
    if (ok && mountedRef.current) setImportPath(null);
  };

  // ---- copy / export / brief / notes ------------------------------------
  const copyActive = async () => {
    if (!active) return;
    const body = combine(active.you, active.others, active.youLabel, active.othersLabel, visibleSegs(active), active.speakerNames, active.callerNames);
    const text = active.processed.trim()
      ? `${body}\n\n--- Processed ---\n${active.processed.trim()}`
      : body;
    try {
      await writeText(text);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1500);
    } catch {
      toast.error("Could not copy to clipboard.");
    }
  };

  const genAudioBrief = async () => {
    if (!active || briefBusy) return;
    // 1.44: the script is written by the notes model. One model job at a time:
    // its streamed text would otherwise land in the running job's preview.
    if (busy) {
      toast.message("Wait for the current job to finish, then make the audio brief.");
      return;
    }
    const text = active.processed.trim();
    if (!text) {
      toast.message("Generate notes first.");
      return;
    }
    const forId = active.id;
    const forTitle = titleOf(active);
    setBriefBusy(true);
    setBriefUrl(null);
    setBriefFor(forId);
    try {
      // 1.44: write a spoken script first, as the Audio Brief page does. The raw
      // notes are Markdown and can run to ~1,000 words; the engine reads about
      // 330 and stops, silently.
      setBriefStage("script");
      const script = await draftSpokenScript(text, TEMPLATES[0].prompt, (t, p) =>
        commands.meetingPostProcess(t, p, false),
      );
      setBriefStage("audio");
      const r = await commands.meetingGenerateAudioBrief(script, null, null, null);
      if (r.status !== "ok") throw new Error(r.error);
      setBriefUrl(convertFileSrc(r.data, "asset"));
      setBriefPath(r.data);
      toast.success("Audio brief ready.");
      logActivity({
        status: "done",
        title: "Audio brief ready",
        detail: forTitle,
        target: { section: "meetings", meetingId: forId, tab: "notes" },
      });
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      toast.error(`Audio brief failed: ${msg}`, {
        action: isEngineMissing(msg)
          ? { label: "Open Models", onClick: () => useNav.getState().go("models") }
          : undefined,
      });
      logActivity({ status: "failed", title: "Audio brief failed", detail: msg });
    } finally {
      setBriefBusy(false);
      setBriefStage(null);
    }
  };

  const copyProcessed = async () => {
    if (!active?.processed.trim()) return;
    try {
      await writeText(active.processed.trim());
      toast.success("Notes copied (markdown).");
    } catch {
      toast.error("Could not copy to clipboard.");
    }
  };

  const saveNotes = () => {
    if (!active) return;
    patchMeeting(active.id, { processed: notesDraft });
    setEditingNotes(false);
    toast.success("Notes updated.");
  };

  const refineNotes = async () => {
    if (!active || busy) return;
    const fb = feedback.trim();
    if (!fb) {
      toast.message("Tell the AI what to improve.");
      return;
    }
    if (!active.processed.trim()) {
      toast.message("Generate notes first.");
      return;
    }
    const ok = await useMeetingJobs.getState().refine({
      meetingId: active.id,
      title: titleOf(active),
      previous: active.processed,
      feedback: fb,
    });
    if (ok && mountedRef.current) setFeedback("");
  };

  const saveSegment = (idx: number, text: string) => {
    if (!active) return;
    // 1.45: "Separate speakers" will write the whole transcript back when it ends,
    // so an edit made meanwhile would be overwritten. Refuse it, and say why.
    if (task?.kind === "speakers" && task.meetingId === active.id) {
      toast.message("The transcript is being rebuilt — edit this line when it finishes.");
      setEditingSegIdx(null);
      return;
    }
    // 1.46: a call that has just ended is rebuilt from what Stop saved, possibly
    // after waiting for other work, and would overwrite an edit made meanwhile.
    if (isAwaitingFinish(active.id)) {
      toast.message("This meeting is about to be rebuilt from its recording — edit this line when that finishes.");
      setEditingSegIdx(null);
      return;
    }
    const before = (active.transcript ?? [])[idx]?.text ?? "";
    const next = (active.transcript ?? []).map((s, i) => (i === idx ? { ...s, text } : s));
    patchMeeting(active.id, { transcript: next });
    setEditingSegIdx(null);
    suggestCorrectionFromEdit(before, text);
  };

  // Offer to TEACH a clean one-word substitution (conservative by design).
  const suggestCorrectionFromEdit = (beforeText: string, afterText: string) => {
    const a = beforeText.trim().split(/\s+/).filter(Boolean);
    const b = afterText.trim().split(/\s+/).filter(Boolean);
    if (a.length === 0 || a.length !== b.length) return;
    const changed: number[] = [];
    for (let i = 0; i < a.length; i++) if (a[i] !== b[i]) changed.push(i);
    if (changed.length !== 1) return;
    const strip = (w: string) => w.replace(/^[^\p{L}\p{N}]+|[^\p{L}\p{N}]+$/gu, "");
    const wrong = strip(a[changed[0]]);
    const right = strip(b[changed[0]]);
    if (wrong.length < 2 || !right) return;
    if (wrong.toLowerCase() === right.toLowerCase()) return;
    const existing = settings?.transcript_corrections ?? [];
    if (existing.some((c) => c.wrong.toLowerCase() === wrong.toLowerCase())) return;
    toast(`Teach "${wrong}" → "${right}"?`, {
      description: "Fixes it everywhere and sharpens future transcriptions.",
      action: {
        label: "Teach",
        onClick: () => {
          updateSetting("transcript_corrections", [...existing, { wrong, right }]);
          toast.success(`Teaching "${wrong}" → "${right}".`);
        },
      },
    });
  };

  const exportActive = async () => {
    if (!active) return;
    const parts = [
      `# ${titleOf(active)}`,
      "",
      combine(active.you, active.others, active.youLabel, active.othersLabel, visibleSegs(active), active.speakerNames, active.callerNames) ||
        "(no transcript)",
    ];
    if (isTrimmed(active)) {
      parts.push(
        "",
        `_Trimmed excerpt: ${
          active.trimStartMs != null ? fmtTrimMs(active.trimStartMs) : "start"
        } – ${active.trimEndMs != null ? fmtTrimMs(active.trimEndMs) : "end"} · ${hiddenCount(
          active,
        )} segment(s) hidden._`,
      );
    }
    if (active.processed.trim()) {
      parts.push("", "## Processed", "", active.processed.trim());
      if (notesAreStale(active)) {
        parts.push("", "_These notes were generated before the current trim — re-process to update them._");
      }
    }
    const stamp = new Date().toISOString().slice(0, 19).replace(/[:T]/g, "-");
    const base = (active.title.trim() || "meeting").replace(/[\\/:*?"<>|]/g, "_");
    try {
      let seed = "";
      try {
        const info = await commands.meetingDirsInfo();
        if (info.status === "ok") seed = JSON.parse(info.data).exportSeedDir ?? "";
      } catch {
        /* seeding is best-effort */
      }
      const chosen = await saveFileDialog({
        title: "Export meeting",
        defaultPath: seed ? `${seed}\\${base}-${stamp}.md` : `${base}-${stamp}.md`,
        filters: [
          { name: "Markdown", extensions: ["md"] },
          { name: "Plain text", extensions: ["txt"] },
        ],
      });
      if (!chosen) return;
      const res = await commands.meetingExportTranscriptTo(chosen, parts.join("\n"));
      if (res.status === "ok") {
        setExportedPath(res.data);
        toast.success("Exported.");
      } else toast.error(`Export failed: ${res.error}`);
    } catch (e) {
      toast.error(`Export failed: ${String(e)}`);
    }
  };

  // ---- storage folders (v1.24.0) ------------------------------------------
  const loadDirs = async () => {
    try {
      const r = await commands.meetingDirsInfo();
      if (r.status === "ok") setDirs(JSON.parse(r.data));
    } catch {
      /* non-fatal */
    }
  };
  useEffect(() => {
    void loadDirs();
  }, []);

  const changeRecordingDir = async () => {
    const picked = await openFileDialog({
      directory: true,
      title: "Choose a folder for meeting recordings",
    });
    if (!picked || Array.isArray(picked)) return;
    setDirBusy(true);
    try {
      const r = await commands.setMeetingRecordingDir(picked);
      if (r.status !== "ok") throw new Error(r.error);
      await loadDirs();
      await loadRecordings();
      toast.success("New recordings will be saved there.", {
        description:
          "Existing recordings stay where they are — use Move existing to relocate them.",
      });
    } catch (e) {
      toast.error(`Couldn't use that folder: ${e instanceof Error ? e.message : String(e)}`);
    } finally {
      setDirBusy(false);
    }
  };

  const resetRecordingDir = async () => {
    setDirBusy(true);
    try {
      const r = await commands.setMeetingRecordingDir(null);
      if (r.status !== "ok") throw new Error(r.error);
      await loadDirs();
      await loadRecordings();
      toast.success("Recording folder reset to the default.");
    } catch (e) {
      toast.error(`Reset failed: ${e instanceof Error ? e.message : String(e)}`);
    } finally {
      setDirBusy(false);
    }
  };

  const moveExistingRecordings = async () => {
    // The move rewrites every meeting's file paths, so it needs a store that
    // was READ (R-02): otherwise the files would move and the references
    // could not follow, or an empty list could be written over the file.
    if (!storeReadyRef.current) {
      toast.error("Your meetings haven't loaded, so their recordings can't be moved yet. Reopen Kōrero and try again.");
      return;
    }
    setDirBusy(true);
    try {
      const r = await commands.meetingMoveRecordings();
      if (r.status !== "ok") throw new Error(r.error);
      const rep = JSON.parse(r.data) as {
        moved: Record<string, string>;
        failed: number;
        errors: string[];
      };
      const map = rep.moved ?? {};
      const movedCount = Object.keys(map).length;
      if (movedCount > 0) {
        // Rewrite stored file references and persist at once: the files have
        // ALREADY moved on disk.
        // From the LATEST list (a meeting may have landed during a long move),
        // never from the list as it was when the button was pressed.
        const rewrite = (list: Meeting[]) =>
          list.map((m) => ({
            ...m,
            micPath: m.micPath && map[m.micPath] ? map[m.micPath] : m.micPath,
            systemPath: m.systemPath && map[m.systemPath] ? map[m.systemPath] : m.systemPath,
          }));
        const next = rewrite(meetingsRef.current);
        meetingsRef.current = next;
        setMeetings(rewrite);
        if (storeReadyRef.current) {
          try {
            await meetingsBridge.save(JSON.stringify(next));
          } catch {
            /* autosave remains the fallback */
          }
        }
      }
      await loadRecordings();
      if (rep.failed > 0) {
        toast.warning(`Moved ${movedCount}, ${rep.failed} skipped.`, {
          description: rep.errors.slice(0, 3).join(" · "),
        });
      } else {
        toast.success(
          movedCount > 0
            ? `Moved ${movedCount} recording(s) to the new folder.`
            : "Nothing to move — the default folder has no meeting recordings.",
        );
      }
    } catch (e) {
      toast.error(`Move failed: ${e instanceof Error ? e.message : String(e)}`);
    } finally {
      setDirBusy(false);
    }
  };

  const deleteMeeting = (id: string) => {
    const gone = meetings.find((m) => m.id === id);
    confirmDestructive(
      `Delete "${gone ? titleOf(gone) : "this meeting"}"?`,
      "Transcript, notes and the meeting audio are removed permanently.",
      "Delete",
      () => {
        if (!mountedRef.current) {
          toast.message("Meetings was closed — open Meetings and delete again.");
          return;
        }
        // A file that is in use is deleted at the next start (1.59).
        [gone?.micPath, gone?.systemPath].forEach((p) => {
          if (p) commands.meetingDeleteRecording(p).catch(() => {});
        });
        void meetingsBridge.forget(id).then((r) => {
          if (!r.ok) toast.warning(`The meeting is deleted, but a copy of your library still has it: ${r.error}`);
        });
        meetingsRef.current = meetingsRef.current.filter((m) => m.id !== id);
        setMeetings((prev) => {
          const next = prev.filter((m) => m.id !== id);
          if (id === activeIdRef.current) setActiveId(next[0]?.id ?? null);
          return next;
        });
      },
    );
  };

  const transcribeRecording = async (file: RecordingFile) => {
    await useMeetingJobs.getState().recover({
      path: file.path,
      label: file.file_name,
      makeMeeting: (transcript) => {
        const isOthers = /others|system/i.test(file.file_name);
        const m: Meeting = {
          id: newId(),
          title: `Recovered · ${file.file_name}`,
          you: isOthers ? "" : transcript,
          others: isOthers ? transcript : "",
          youLabel: "You",
          othersLabel: "Others",
          imported: true,
          processed: "",
          processPrompt: "",
          createdAt: file.modified ? file.modified * 1000 : Date.now(),
          systemCaptured: isOthers,
          micPath: isOthers ? null : file.path,
          systemPath: isOthers ? file.path : null,
        };
        return m as unknown as MeetingDoc;
      },
    });
  };

  const modelOptions: DropdownOption[] = (models ?? []).map((m) => ({
    value: m.id,
    label: m.name,
  }));
  const activeHasAudio = !!active && (!!active.micPath || !!active.systemPath);
  const activeHasTranscript = !!active && (!!active.you.trim() || !!active.others.trim());
  // 1.45: why speakers can't be separated on this meeting (null = they can).
  const separateBlocker = active ? separationBlocker(active) : "No meeting selected.";
  const activeCanSeparate = separateBlocker === null;
  const callBlocker = active ? callRebuildBlocker(active) : "No meeting selected.";

  const selectMeeting = (id: string) => {
    activeIdRef.current = id;
    setActiveId(id);
    setView({ kind: "meeting" });
    setHighlight("");
  };

  /** Open a meeting from elsewhere (search, Today, Activity). Safe before the store loads. */
  const focusMeeting = (id: string, focusTab?: MeetingTab, query?: string) => {
    if (storeReadyRef.current && !meetingsRef.current.some((m) => m.id === id)) {
      toast.message("That meeting is no longer in your library.");
      setView({ kind: "meeting" });
      return;
    }
    activeIdRef.current = id;
    setActiveId(id);
    setView({ kind: "meeting" });
    setTab(focusTab ?? (query ? "transcript" : "notes"));
    setHighlight(query ?? "");
  };

  return {
    // data
    meetings,
    setMeetings,
    filteredMeetings,
    active,
    activeId,
    setActiveId,
    selectMeeting,
    focusMeeting,
    view,
    setView,
    tab,
    setTab,
    highlight,
    setHighlight,
    storeReady,
    storeLoadError,
    retryLoad,
    startWithEmptyLibrary,
    // jobs
    job,
    task,
    stopping,
    busy,
    busyElapsed,
    busyMeetingId,
    elsewhereJobTitle,
    liveProcessed,
    jobRunningHere,
    transcribeProgress,
    importBusy,
    refining,
    busyFile,
    // models and prompts
    models,
    modelOptions,
    currentModel,
    changeModel,
    customPrompt,
    setCustomPrompt,
    meetingPromptId,
    setMeetingPromptId,
    importPromptId,
    setImportPromptId,
    promptOptions,
    savedPromptText,
    savePromptAsNew,
    providerLocal,
    ppLabel,
    // edits
    patchMeeting,
    editingListId,
    setEditingListId,
    editingLabel,
    setEditingLabel,
    editingSegIdx,
    setEditingSegIdx,
    saveSegment,
    teachWrong,
    setTeachWrong,
    // trim
    trimInDraft,
    setTrimInDraft,
    trimOutDraft,
    setTrimOutDraft,
    trimError,
    setTrimPoint,
    clearTrim,
    commitTrimInputs,
    // search
    search,
    setSearch,
    // actions
    onReTranscribe,
    namingHere,
    canSuggestTitle,
    onSuggestTitle,
    onSeparateSpeakers,
    onRoomTranscript,
    onCallTranscript,
    onRestoreLive,
    callBlocker,
    autoNotes,
    notesModelLocal,
    toggleAutoNotes,
    activeCanSeparate,
    separateBlocker,
    onPostProcess,
    onBoth,
    mergeWithId,
    setMergeWithId,
    mergeMeetings,
    copyActive,
    copied,
    exportActive,
    exportedPath,
    deleteMeeting,
    activeHasAudio,
    activeHasTranscript,
    // notes
    editingNotes,
    setEditingNotes,
    notesDraft,
    setNotesDraft,
    saveNotes,
    feedback,
    setFeedback,
    refineNotes,
    copyProcessed,
    briefBusy,
    briefStage,
    briefUrl: briefFor === activeId ? briefUrl : null,
    briefPath: briefFor === activeId ? briefPath : null,
    genAudioBrief,
    // ask
    askQuestion,
    setAskQuestion,
    askAnswer,
    asking,
    ask,
    // import
    importPath,
    setImportPath,
    importPrompt,
    setImportPrompt,
    pickImportFile,
    startImport,
    runImport,
    // recordings + storage
    recordings,
    loadRecordings,
    deleteRecording,
    transcribeRecording,
    dirs,
    dirBusy,
    storage,
    loadStorage,
    changeRecordingDir,
    resetRecordingDir,
    moveExistingRecordings,
  };
};

export type MeetingsController = ReturnType<typeof useMeetingsController>;
