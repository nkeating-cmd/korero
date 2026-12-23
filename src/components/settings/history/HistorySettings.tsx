/**
 * Kōrero (v1.4.0) — HistorySettings overlay
 *
 * v1.4.0 enhancements over upstream:
 * - Post-processed text is shown as the primary text when available.
 * - "✦ Post-processed" badge on entries that went through the LLM.
 * - "Show original transcription" toggle expands the raw Whisper output.
 * - Pencil icon opens inline correction: editable textarea, ⌘↵ to save, Esc to cancel.
 * - Inline correction persists via update_post_processed_text Rust command (SQLite).
 * - HistoryUpdatePayload::Updated event keeps the frontend in sync after save.
 * - Copy button copies the effective text (post-processed if present, else raw).
 * - "⚠ Post-processing unavailable" indicator when PP was requested but failed.
 *
 * Kōrero 1.61: text first. Entries are grouped under Today, Yesterday and the
 * date, each with its time; the words are in plain type; the actions show on
 * hover or keyboard focus; and the audio player opens only when Play is used.
 * About twice as many dictations fit on the screen. Every action is kept.
 */

import React, { useCallback, useEffect, useRef, useState } from "react";
import { convertFileSrc } from "@tauri-apps/api/core";
import { readFile } from "@tauri-apps/plugin-fs";
import {
  AlertTriangle,
  Check,
  ChevronDown,
  ChevronUp,
  Copy,
  FolderOpen,
  Pencil,
  Play,
  RotateCcw,
  Search,
  Sparkles,
  Languages,
  Star,
  Trash2,
  X,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { confirmDestructive } from "../../ui/confirmToast";
import {
  commands,
  events,
  type HistoryEntry,
  type HistoryUpdatePayload,
} from "@/bindings";
import { useOsType } from "@/hooks/useOsType";
import { useSettings } from "@/hooks/useSettings";
import { useSettingsStore } from "@/stores/settingsStore";
import { formatDateTime } from "@/utils/dateFormat";
import { dayHeading, groupByDay, relativeDay, timeOfDay } from "./historyDays";
import { AudioPlayer } from "../../ui/AudioPlayer";
import { Button } from "../../ui/Button";
import { Input } from "../../ui/Input";
import { AddCorrectionInline, ClickableWords } from "../../ui/Corrections";
import { cleanupOutcome } from "../../../lib/cleanupOutcome";
import {
  addressChanges,
  type AddressChange,
} from "../../../lib/addressLearning";
import { useCorrections } from "../../ui/Corrections";

// ---------------------------------------------------------------------------
// Shared UI primitives
// ---------------------------------------------------------------------------

const IconButton: React.FC<{
  onClick: () => void;
  title: string;
  disabled?: boolean;
  active?: boolean;
  children: React.ReactNode;
}> = ({ onClick, title, disabled, active, children }) => (
  <button
    onClick={onClick}
    disabled={disabled}
    className={`p-1.5 rounded-md flex items-center justify-center transition-colors cursor-pointer disabled:cursor-not-allowed disabled:text-text/20 ${
      active
        ? "text-logo-primary hover:text-logo-primary/80"
        : "text-text/50 hover:text-logo-primary"
    }`}
    title={title}
    aria-label={title}
  >
    {children}
  </button>
);

const PAGE_SIZE = 30;

/** Kōrero 1.60: what a yes to "Keep your words for longer?" sets (settings.rs). */
const WORDS_DAYS = 90;

const OpenRecordingsButton: React.FC<{
  onClick: () => void;
  label: string;
}> = ({ onClick, label }) => (
  <Button
    onClick={onClick}
    variant="secondary"
    size="sm"
    className="flex items-center gap-2"
    title={label}
  >
    <FolderOpen className="w-4 h-4" />
    <span>{label}</span>
  </Button>
);

// ---------------------------------------------------------------------------
// Main page component
// ---------------------------------------------------------------------------

/** SEC-02: loopback means localhost / 127.0.0.1 / ::1 — nothing else is "local". */
const isLoopbackUrl = (url: string): boolean => {
  try {
    const host = new URL(
      url.includes("://") ? url : `http://${url}`,
    ).hostname.toLowerCase();
    return (
      host === "localhost" ||
      host === "127.0.0.1" ||
      host === "[::1]" ||
      host === "::1"
    );
  } catch {
    return false;
  }
};

export const HistorySettings: React.FC = () => {
  const { t, i18n } = useTranslation();
  const osType = useOsType();
  const [entries, setEntries] = useState<HistoryEntry[]>([]);
  const [loading, setLoading] = useState(true);
  const [hasMore, setHasMore] = useState(true);
  // Kōrero 1.60: search. `found` is null when there is nothing to search for.
  const [query, setQuery] = useState("");
  const [found, setFound] = useState<HistoryEntry[] | null>(null);
  const [searchFailed, setSearchFailed] = useState(false);
  const sentinelRef = useRef<HTMLDivElement>(null);
  const entriesRef = useRef<HistoryEntry[]>([]);
  const loadingRef = useRef(false);

  useEffect(() => {
    entriesRef.current = entries;
  }, [entries]);

  const loadPage = useCallback(async (cursor?: number) => {
    const isFirstPage = cursor === undefined;
    if (!isFirstPage && loadingRef.current) return;
    loadingRef.current = true;
    if (isFirstPage) setLoading(true);

    try {
      const result = await commands.getHistoryEntries(
        cursor ?? null,
        PAGE_SIZE,
      );
      if (result.status === "ok") {
        const { entries: newEntries, has_more } = result.data;
        setEntries((prev) =>
          isFirstPage ? newEntries : [...prev, ...newEntries],
        );
        setHasMore(has_more);
      }
    } catch (error) {
      console.error("Failed to load history entries:", error);
    } finally {
      setLoading(false);
      loadingRef.current = false;
    }
  }, []);

  // Initial load
  useEffect(() => {
    loadPage();
  }, [loadPage]);

  const searching = found !== null || searchFailed;

  // Infinite scroll
  useEffect(() => {
    if (loading) return;
    const sentinel = sentinelRef.current;
    if (!sentinel || !hasMore) return;

    const observer = new IntersectionObserver(
      (observerEntries) => {
        if (observerEntries[0].isIntersecting) {
          const last = entriesRef.current[entriesRef.current.length - 1];
          if (last) loadPage(last.id);
        }
      },
      { threshold: 0 },
    );

    observer.observe(sentinel);
    return () => observer.disconnect();
  }, [loading, hasMore, loadPage, searching]);

  // Kōrero 1.60: search all of History, a moment after the typing stops.
  useEffect(() => {
    const q = query.trim();
    if (!q) {
      setFound(null);
      setSearchFailed(false);
      return;
    }
    let cancelled = false;
    const timer = window.setTimeout(async () => {
      let hits: HistoryEntry[] | null = null;
      try {
        const res = await commands.searchHistoryEntries(q);
        if (res.status === "ok") hits = res.data;
      } catch (error) {
        console.error("History search failed:", error);
      }
      // A slow answer to an earlier query must not replace a newer one.
      if (cancelled) return;
      setFound(hits);
      setSearchFailed(hits === null);
    }, 150);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [query]);

  // Real-time updates from transcription pipeline
  useEffect(() => {
    const unlisten = events.historyUpdatePayload.listen((event) => {
      const payload: HistoryUpdatePayload = event.payload;
      if (payload.action === "added") {
        setEntries((prev) => [payload.entry, ...prev]);
      } else if (payload.action === "updated") {
        setEntries((prev) =>
          prev.map((e) => (e.id === payload.entry.id ? payload.entry : e)),
        );
        setFound(
          (prev) =>
            prev?.map((e) => (e.id === payload.entry.id ? payload.entry : e)) ??
            null,
        );
      } else if (payload.action === "deleted") {
        // Kōrero 1.60: entries that clean-up deletes used to stay on the page.
        setEntries((prev) => prev.filter((e) => e.id !== payload.id));
        setFound((prev) => prev?.filter((e) => e.id !== payload.id) ?? null);
      }
    });
    return () => {
      unlisten.then((fn) => fn());
    };
  }, []);

  // ---------------------------------------------------------------------------
  // Actions
  // ---------------------------------------------------------------------------

  const toggleSaved = async (id: number) => {
    const flip = (list: HistoryEntry[]) =>
      list.map((e) => (e.id === id ? { ...e, saved: !e.saved } : e));
    const flipBoth = () => {
      setEntries(flip);
      setFound((prev) => (prev ? flip(prev) : prev));
    };
    // Optimistic
    flipBoth();
    try {
      const result = await commands.toggleHistoryEntrySaved(id);
      if (result.status !== "ok") flipBoth();
    } catch {
      flipBoth();
    }
  };

  const copyToClipboard = async (text: string) => {
    try {
      await navigator.clipboard.writeText(text);
    } catch (error) {
      console.error("Failed to copy to clipboard:", error);
    }
  };

  const getAudioUrl = useCallback(
    async (fileName: string) => {
      try {
        const result = await commands.getAudioFilePath(fileName);
        if (result.status === "ok") {
          if (osType === "linux") {
            const fileData = await readFile(result.data);
            const blob = new Blob([fileData], { type: "audio/wav" });
            return URL.createObjectURL(blob);
          }
          return convertFileSrc(result.data, "asset");
        }
        return null;
      } catch {
        return null;
      }
    },
    [osType],
  );

  const deleteAudioEntry = async (id: number) => {
    setEntries((prev) => prev.filter((e) => e.id !== id));
    setFound((prev) => prev?.filter((e) => e.id !== id) ?? null);
    try {
      const result = await commands.deleteHistoryEntry(id);
      if (result.status !== "ok") loadPage();
    } catch {
      loadPage();
    }
  };

  const retryHistoryEntry = async (id: number) => {
    const result = await commands.retryHistoryEntryTranscription(id);
    if (result.status !== "ok") throw new Error(String(result.error));
  };

  // Kōrero (v1.40.0, M5 / backlog T7): "Tidy te reo" is shown only when a
  // LOOPBACK Ollama is running with a model selected — hidden, never disabled
  // (UX-SPEC 2). Probed once per page mount, not per card. "Local" is judged
  // by the URL, not the provider flag (SEC-02).
  const { getSetting, refreshSettings } = useSettings();

  // Kōrero 1.60: words used to be deleted with their recording, after five
  // dictations. Keeping more private text is the person's choice, so ask, once.
  const askAboutWords =
    getSetting("history_words_asked") === false &&
    getSetting("recording_retention_period") !== "never";
  const answerKeepWords = async (days: number | null) => {
    const res = await commands.setHistoryWordsDays(days);
    if (res.status !== "ok") toast.error(res.error);
    await refreshSettings();
  };

  const [tidyReoAvailable, setTidyReoAvailable] = useState(false);
  useEffect(() => {
    let cancelled = false;
    const probe = async () => {
      const providers = getSetting("post_process_providers") ?? [];
      const ollama = providers.find((p) => p.id === "ollama");
      const model = (getSetting("post_process_models") ?? {})["ollama"];
      if (!ollama || !model || !isLoopbackUrl(ollama.base_url)) {
        if (!cancelled) setTidyReoAvailable(false);
        return;
      }
      try {
        const status = await commands.ollamaStatus(ollama.base_url);
        if (!cancelled) setTidyReoAvailable(Boolean(status.running));
      } catch {
        if (!cancelled) setTidyReoAvailable(false);
      }
    };
    probe();
    return () => {
      cancelled = true;
    };
  }, [getSetting]);

  const tidyReoEntry = async (id: number) => {
    const result = await commands.tidyHistoryEntryReo(id);
    if (result.status !== "ok") throw new Error(String(result.error));
    handleEntryUpdated(result.data);
  };

  const openRecordingsFolder = async () => {
    try {
      const result = await commands.openRecordingsFolder();
      if (result.status !== "ok") throw new Error(String(result.error));
    } catch (error) {
      console.error("Failed to open recordings folder:", error);
    }
  };

  // Optimistic update for inline corrections — event from Rust also arrives
  // but this prevents a visible flicker back to the old value first.
  const handleEntryUpdated = useCallback((updated: HistoryEntry) => {
    const swap = (list: HistoryEntry[]) =>
      list.map((e) => (e.id === updated.id ? updated : e));
    setEntries(swap);
    setFound((prev) => (prev ? swap(prev) : prev));
  }, []);

  // ---------------------------------------------------------------------------
  // Render
  // ---------------------------------------------------------------------------

  const shown = found ?? entries;
  const now = new Date();
  let content: React.ReactNode;

  if (searchFailed) {
    content = (
      <div className="px-4 py-3 text-center text-text/60" role="status">
        {t("settings.history.searchFailed")}
      </div>
    );
  } else if (found && found.length === 0) {
    content = (
      <div className="px-4 py-3 text-center text-text/60" role="status">
        {t("settings.history.searchNone", { query: query.trim() })}
      </div>
    );
  } else if (loading) {
    content = (
      <div className="px-4 py-3 text-center text-text/60">
        {t("settings.history.loading")}
      </div>
    );
  } else if (entries.length === 0) {
    content = (
      <div className="px-4 py-3 text-center text-text/60">
        {t("settings.history.empty")}
      </div>
    );
  } else {
    content = (
      <>
        {groupByDay(shown).map((day) => {
          const named = relativeDay(day.first, now);
          const heading = named
            ? t(`settings.history.${named}`)
            : dayHeading(day.first, now, i18n.language);
          return (
            <section key={day.key} aria-label={heading}>
              {/* Kōrero 1.61: one heading per day, so each entry shows only its time. */}
              <h3 className="sticky top-0 z-10 px-4 pt-3 pb-1.5 bg-background text-xs font-medium text-mid-gray uppercase tracking-wide border-b border-mid-gray/10">
                {heading}
              </h3>
              <div className="divide-y divide-mid-gray/10">
                {day.entries.map((entry) => (
                  <HistoryEntryComponent
                    key={entry.id}
                    entry={entry}
                    onToggleSaved={() => toggleSaved(entry.id)}
                    onCopyText={copyToClipboard}
                    getAudioUrl={getAudioUrl}
                    deleteAudio={deleteAudioEntry}
                    retryTranscription={retryHistoryEntry}
                    tidyReo={tidyReoAvailable ? tidyReoEntry : undefined}
                    onEntryUpdated={handleEntryUpdated}
                  />
                ))}
              </div>
            </section>
          );
        })}
        {!found && <div ref={sentinelRef} className="h-1" />}
      </>
    );
  }

  return (
    <div className="max-w-3xl w-full mx-auto space-y-6">
      <div className="space-y-2">
        <div className="px-4 flex items-center justify-between">
          <div>
            <h2 className="text-xs font-medium text-mid-gray uppercase tracking-wide">
              {t("settings.history.title")}
            </h2>
          </div>
          <OpenRecordingsButton
            onClick={openRecordingsFolder}
            label={t("settings.history.openFolder")}
          />
        </div>
        {askAboutWords && (
          <div
            className="flex flex-col gap-2 rounded-lg border border-logo-primary/30 bg-logo-primary/5 px-4 py-3"
            role="group"
            aria-label={t("settings.history.keepWords.title")}
          >
            <p className="text-sm font-medium">
              {t("settings.history.keepWords.title")}
            </p>
            <p className="text-sm text-text/70">
              {t("settings.history.keepWords.body", { days: WORDS_DAYS })}
            </p>
            <div className="flex gap-2">
              <Button
                size="sm"
                variant="primary"
                onClick={() => void answerKeepWords(WORDS_DAYS)}
              >
                {t("settings.history.keepWords.yes", { days: WORDS_DAYS })}
              </Button>
              <Button
                size="sm"
                variant="secondary"
                onClick={() => void answerKeepWords(null)}
              >
                {t("settings.history.keepWords.no")}
              </Button>
            </div>
          </div>
        )}
        <div className="relative">
          <Search
            className="absolute left-3 top-1/2 -translate-y-1/2 w-4 h-4 text-text/40 pointer-events-none"
            aria-hidden="true"
          />
          <Input
            type="text"
            role="searchbox"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Escape") setQuery("");
            }}
            placeholder={t("settings.history.search")}
            aria-label={t("settings.history.search")}
            className="w-full pl-9 pr-9"
          />
          {query && (
            <button
              type="button"
              onClick={() => setQuery("")}
              className="absolute right-2 top-1/2 -translate-y-1/2 p-1 text-text/50 hover:text-text cursor-pointer"
              aria-label={t("settings.history.searchClear")}
              title={t("settings.history.searchClear")}
            >
              <X className="w-4 h-4" />
            </button>
          )}
        </div>
        <div className="bg-background border border-mid-gray/20 rounded-lg overflow-visible">
          {content}
        </div>
      </div>
    </div>
  );
};

// ---------------------------------------------------------------------------
// Per-entry component
// ---------------------------------------------------------------------------

interface HistoryEntryProps {
  entry: HistoryEntry;
  onToggleSaved: () => void;
  onCopyText: (text: string) => void;
  getAudioUrl: (fileName: string) => Promise<string | null>;
  deleteAudio: (id: number) => Promise<void>;
  retryTranscription: (id: number) => Promise<void>;
  /** Kōrero (v1.40.0, M5): present only when a loopback Ollama is available. */
  tidyReo?: (id: number) => Promise<void>;
  onEntryUpdated: (entry: HistoryEntry) => void;
}

const HistoryEntryComponent: React.FC<HistoryEntryProps> = ({
  entry,
  onToggleSaved,
  onCopyText,
  getAudioUrl,
  deleteAudio,
  retryTranscription,
  tidyReo,
  onEntryUpdated,
}) => {
  const { t, i18n } = useTranslation();
  const [showCopied, setShowCopied] = useState(false);
  const [retrying, setRetrying] = useState(false);
  const [tidying, setTidying] = useState(false);
  const [editing, setEditing] = useState(false);
  const [editText, setEditText] = useState("");
  const [saving, setSaving] = useState(false);
  const [showOriginal, setShowOriginal] = useState(false);
  // Kōrero 1.61: the recording's address once Play is used; the player shows then.
  const [audioUrl, setAudioUrl] = useState<string | null>(null);
  const [opening, setOpening] = useState(false);
  // v1.16.0: click any word in the transcript to teach a correction —
  // History is where mistakes get noticed, so it's a teaching surface.
  const [teachWord, setTeachWord] = useState<string | null>(null);
  // Kōrero 1.51: address swaps found in the user's last edit, offered to learn.
  const [learn, setLearn] = useState<AddressChange[]>([]);
  const corrections = useCorrections();
  const { getSetting, updateSetting, refreshSettings } = useSettings();
  const textareaRef = useRef<HTMLTextAreaElement>(null);

  // Derived state
  const hasPostProcessed =
    entry.post_process_requested &&
    entry.post_processed_text !== null &&
    entry.post_processed_text !== undefined &&
    entry.post_processed_text.trim().length > 0;
  const ppFailed =
    entry.post_process_requested &&
    (entry.post_processed_text === null ||
      entry.post_processed_text === undefined ||
      entry.post_processed_text.trim().length === 0);
  // Kōrero 1.51: a dictation corrected here, or an address Kōrero replaced,
  // keeps the words as heard in transcription_text and the text to use in
  // post_processed_text, even when no clean-up was asked for.
  const hasCorrected =
    !entry.post_process_requested &&
    entry.post_processed_text !== null &&
    entry.post_processed_text !== undefined &&
    entry.post_processed_text.trim().length > 0;
  const effectiveText =
    hasPostProcessed || hasCorrected
      ? (entry.post_processed_text as string)
      : entry.transcription_text;
  const hasTranscription = effectiveText.trim().length > 0;

  // Auto-focus + position cursor at end when entering edit mode
  useEffect(() => {
    if (editing && textareaRef.current) {
      textareaRef.current.focus();
      const len = textareaRef.current.value.length;
      textareaRef.current.setSelectionRange(len, len);
    }
  }, [editing]);

  const handlePlay = async () => {
    if (audioUrl) {
      setAudioUrl(null);
      return;
    }
    setOpening(true);
    try {
      const url = await getAudioUrl(entry.file_name);
      if (url) setAudioUrl(url);
      else toast.error(t("settings.history.playError"));
    } finally {
      setOpening(false);
    }
  };

  const handleCopyText = () => {
    if (!hasTranscription) return;
    onCopyText(effectiveText);
    setShowCopied(true);
    setTimeout(() => setShowCopied(false), 2000);
  };

  const handleStartEdit = () => {
    setEditText(effectiveText);
    setLearn([]);
    setEditing(true);
    setShowOriginal(false); // collapse original when entering edit
  };

  const handleCancelEdit = () => {
    setEditing(false);
    setEditText("");
  };

  const learnFromCorrection = async (
    original: string,
    before: string,
    after: string,
  ) => {
    try {
      const r = await commands.learnFromEdit(original, before, after);
      if (r.status !== "ok" || !r.data) return;
      const {
        learnt = [],
        switched_off = [],
        watching = 0,
        suggested = [],
      } = r.data;
      if (
        learnt.length + switched_off.length + suggested.length + watching ===
        0
      )
        return;
      await refreshSettings();
      for (const p of learnt)
        toast.success(
          t("settings.debug.learning.learnt", {
            heard: p.heard,
            meant: p.meant,
          }),
          {
            duration: 10000,
            action: {
              label: t("settings.debug.learning.undo"),
              onClick: () => {
                const now =
                  useSettingsStore.getState().settings?.learned_pairs ?? [];
                updateSetting(
                  "learned_pairs",
                  now.map((q) =>
                    q.heard === p.heard ? { ...q, off: true } : q,
                  ),
                );
              },
            },
          },
        );
      for (const p of switched_off)
        toast.message(
          t("settings.debug.learning.switchedOff", {
            heard: p.heard,
            meant: p.meant,
          }),
        );
      // A single word corrected three times: offer, once, to always write it.
      for (const p of suggested)
        toast.message(
          t("settings.debug.learning.offer", {
            heard: p.heard,
            meant: p.meant,
          }),
          {
            duration: 20000,
            action: {
              label: t("settings.debug.learning.always"),
              onClick: () => {
                void commands
                  .acceptLearnedSuggestion(p.heard)
                  .then(() => refreshSettings());
              },
            },
          },
        );
      if (watching > 0 && learnt.length === 0 && suggested.length === 0)
        toast.message(t("settings.debug.learning.noted"));
    } catch (error) {
      console.error("Learning from the correction failed:", error);
    }
  };

  const handleSaveEdit = async () => {
    if (saving) return;
    if (editText === effectiveText) {
      // Nothing changed: an unchanged plain dictation is not "Corrected".
      setEditing(false);
      setEditText("");
      return;
    }
    setSaving(true);
    try {
      const result = await commands.updatePostProcessedText(entry.id, editText);
      if (result.status === "ok") {
        // Optimistic update before the Rust event arrives
        onEntryUpdated({ ...entry, post_processed_text: editText });
        // Kōrero 1.51: an address swapped for another is offered to learn.
        setLearn(
          addressChanges(
            effectiveText,
            editText,
            corrections.list,
            getSetting("known_addresses") || [],
          ),
        );
        // Kōrero 1.52 (B14): a misheard name corrected here is noted; the second
        // time the same correction is made, Kōrero makes it itself (`learning.rs`).
        if (getSetting("learning_enabled") !== false)
          void learnFromCorrection(
            entry.transcription_text,
            effectiveText,
            editText,
          );
        setEditing(false);
        setEditText("");
      } else {
        toast.error("Failed to save correction");
      }
    } catch (error) {
      console.error("Failed to save post-processed text:", error);
      toast.error("Failed to save correction");
    } finally {
      setSaving(false);
    }
  };

  const handleTextareaKeyDown = (
    e: React.KeyboardEvent<HTMLTextAreaElement>,
  ) => {
    if (e.key === "Escape") {
      handleCancelEdit();
    } else if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
      void handleSaveEdit();
    }
  };

  const handleDeleteEntry = async () => {
    // v1.25.0 (UX batch): confirm before irreversible delete (audit #2).
    confirmDestructive(
      "Delete this dictation?",
      "The transcript and its audio are removed permanently.",
      "Delete",
      async () => {
        try {
          await deleteAudio(entry.id);
        } catch (error) {
          console.error("Failed to delete entry:", error);
          toast.error(t("settings.history.deleteError"));
        }
      },
    );
  };

  const handleRetranscribe = async () => {
    // Kōrero 1.51: every dictation can now be corrected; re-transcribing replaces the correction.
    if (
      hasCorrected &&
      entry.post_processed_text !== entry.transcription_text
    ) {
      confirmDestructive(
        t("settings.history.retranscribeLosesEdit"),
        undefined,
        t("settings.history.retranscribe"),
        retranscribeNow,
      );
      return;
    }
    await retranscribeNow();
  };

  const retranscribeNow = async () => {
    try {
      setRetrying(true);
      await retryTranscription(entry.id);
    } catch (error) {
      console.error("Failed to re-transcribe:", error);
      toast.error(t("settings.history.retranscribeError"));
    } finally {
      setRetrying(false);
    }
  };

  const handleTidyReo = async () => {
    if (!tidyReo) return;
    try {
      setTidying(true);
      await tidyReo(entry.id);
    } catch (error) {
      console.error("Failed to tidy te reo:", error);
      toast.error(t("settings.history.tidyReoError", { error: String(error) }));
    } finally {
      setTidying(false);
    }
  };

  const formattedDate = formatDateTime(String(entry.timestamp), i18n.language);
  // Kōrero 1.61: the actions stay in view while in use, not only on hover.
  const busy =
    editing || retrying || tidying || showCopied || saving || !!audioUrl;

  // Kōrero 1.61: one set of actions. While editing they sit above the text;
  // otherwise they float at the top right, shown on hover or keyboard focus
  // (always on a touch screen, and while one of them is in use).
  const toolbar = (
    <div className="flex items-center">
      {editing ? (
        <>
          <IconButton
            onClick={() => {
              void handleSaveEdit();
            }}
            disabled={saving}
            title="Save correction (⌘↵)"
          >
            {saving ? (
              <span className="h-4 w-4 border-2 border-current border-t-transparent rounded-full animate-spin block" />
            ) : (
              <Check width={16} height={16} />
            )}
          </IconButton>
          <IconButton
            onClick={handleCancelEdit}
            disabled={saving}
            title="Cancel (Esc)"
          >
            <X width={16} height={16} />
          </IconButton>
        </>
      ) : (
        <>
          {entry.has_audio && (
            <IconButton
              onClick={() => void handlePlay()}
              disabled={opening}
              active={!!audioUrl}
              title={t(
                audioUrl
                  ? "settings.history.closePlayer"
                  : "settings.history.play",
              )}
            >
              <Play width={16} height={16} />
            </IconButton>
          )}
          <IconButton
            onClick={handleCopyText}
            disabled={!hasTranscription || retrying}
            title={t("settings.history.copyToClipboard")}
          >
            {showCopied ? (
              <Check width={16} height={16} />
            ) : (
              <Copy width={16} height={16} />
            )}
          </IconButton>
          {hasTranscription && (
            <IconButton
              onClick={handleStartEdit}
              disabled={retrying}
              title="Correct this text"
            >
              <Pencil width={16} height={16} />
            </IconButton>
          )}
          <IconButton
            onClick={onToggleSaved}
            disabled={retrying}
            active={entry.saved}
            title={
              entry.saved
                ? t("settings.history.unsave")
                : t("settings.history.save")
            }
          >
            <Star
              width={16}
              height={16}
              fill={entry.saved ? "currentColor" : "none"}
            />
          </IconButton>
          <IconButton
            onClick={handleRetranscribe}
            disabled={retrying || !entry.has_audio}
            title={t(
              entry.has_audio
                ? "settings.history.retranscribe"
                : "settings.history.retranscribeNoAudio",
            )}
          >
            <RotateCcw
              width={16}
              height={16}
              style={
                retrying
                  ? { animation: "spin 1s linear infinite reverse" }
                  : undefined
              }
            />
          </IconButton>
          {tidyReo && hasTranscription && (
            <IconButton
              onClick={handleTidyReo}
              disabled={retrying || tidying}
              title={t("settings.history.tidyReo")}
            >
              <Languages
                width={16}
                height={16}
                style={
                  tidying ? { animation: "spin 1s linear infinite" } : undefined
                }
              />
            </IconButton>
          )}
          <IconButton
            onClick={handleDeleteEntry}
            disabled={retrying}
            title={t("settings.history.delete")}
          >
            <Trash2 width={16} height={16} />
          </IconButton>
        </>
      )}
    </div>
  );

  return (
    <div className="group relative px-4 py-2.5 flex gap-3">
      {/* Kōrero 1.61: the time, with the full date on hover; the day is the heading. */}
      <time
        className="w-16 shrink-0 pt-0.5 text-xs text-mid-gray tabular-nums"
        dateTime={new Date(entry.timestamp * 1000).toISOString()}
        title={formattedDate}
      >
        {timeOfDay(entry.timestamp, i18n.language)}
        {entry.saved && (
          <Star
            className="inline-block ml-1 -mt-0.5 h-3 w-3 text-logo-primary"
            fill="currentColor"
            aria-hidden="true"
          />
        )}
      </time>
      <div className="flex-1 min-w-0 flex flex-col gap-1.5">
        {editing && <div className="flex justify-end">{toolbar}</div>}
        {/* Text area — edit mode -------------------------------------------- */}
        {editing ? (
          <div className="flex flex-col gap-1.5">
            <textarea
              ref={textareaRef}
              value={editText}
              onChange={(e) => setEditText(e.target.value)}
              onKeyDown={handleTextareaKeyDown}
              rows={4}
              className="w-full text-sm bg-mid-gray/10 border border-mid-gray/30 rounded-md px-3 py-2 text-text/90 resize-y focus:outline-none focus:border-cyan-400/50 select-text cursor-text"
              placeholder="Post-processed text…"
            />
            <p className="text-xs text-mid-gray/40">
              ⌘↵ to save · Esc to cancel
            </p>
          </div>
        ) : (
          /* Text area — display mode ---------------------------------------- */
          <div className="flex flex-col gap-1.5">
            <p
              className={`text-sm leading-relaxed ${
                retrying
                  ? ""
                  : hasTranscription
                    ? "text-text/90 select-text cursor-text whitespace-pre-wrap break-words"
                    : "text-text/40"
              }`}
              style={
                retrying
                  ? { animation: "transcribe-pulse 3s ease-in-out infinite" }
                  : undefined
              }
            >
              {retrying && (
                <style>{`
                @keyframes transcribe-pulse {
                  0%, 100% { color: color-mix(in srgb, var(--color-text) 40%, transparent); }
                  50%       { color: color-mix(in srgb, var(--color-text) 90%, transparent); }
                }
              `}</style>
              )}
              {retrying ? (
                t("settings.history.transcribing")
              ) : hasTranscription ? (
                <ClickableWords
                  text={effectiveText}
                  onWordClick={(w) => setTeachWord(w)}
                />
              ) : (
                t("settings.history.transcriptionFailed")
              )}
            </p>

            {/* v1.16.0: teach form, prefilled from the clicked word. */}
            {teachWord !== null && (
              <AddCorrectionInline
                initialWrong={teachWord}
                onDone={() => setTeachWord(null)}
              />
            )}

            {/* Kōrero 1.51: learn an address the user just corrected. */}
            {learn.length > 0 && (
              <div
                className="flex flex-col gap-1.5 rounded-md border border-cyan-400/30 bg-cyan-400/5 px-3 py-2"
                role="group"
                aria-label={t("settings.debug.rememberAddress.title")}
              >
                <span className="text-xs font-medium text-text/90">
                  {t("settings.debug.rememberAddress.title")}
                </span>
                {learn.map((c) => (
                  <span key={c.heard} className="text-xs text-text/70">
                    {t("settings.debug.rememberAddress.body", {
                      heard: c.heard,
                      means: c.means,
                    })}
                  </span>
                ))}
                <div className="flex gap-2">
                  <Button
                    size="sm"
                    variant="primary"
                    onClick={() => {
                      const known = getSetting("known_addresses") || [];
                      const add = learn
                        .map((c) => c.means)
                        .filter(
                          (m, i, all) =>
                            !known.includes(m) && all.indexOf(m) === i,
                        );
                      if (add.length)
                        updateSetting("known_addresses", [...known, ...add]);
                      const taught = corrections.addMany(
                        learn.map((c) => ({ wrong: c.heard, right: c.means })),
                      );
                      if (taught > 0 || add.length > 0)
                        for (const c of learn)
                          toast.success(
                            t("settings.debug.rememberAddress.done", {
                              means: c.means,
                            }),
                          );
                      setLearn([]);
                    }}
                  >
                    {t("settings.debug.rememberAddress.remember")}
                  </Button>
                  <Button
                    size="sm"
                    variant="secondary"
                    onClick={() => setLearn([])}
                  >
                    {t("settings.debug.rememberAddress.notNow")}
                  </Button>
                </div>
              </div>
            )}
          </div>
        )}

        {/* Kōrero 1.61: what happened to the words, in one small line under them. */}
        {!editing &&
          (hasPostProcessed ||
            hasCorrected ||
            ppFailed ||
            !entry.has_audio) && (
            <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
              {/* Post-processing status badge -------------------------------------- */}
              {hasPostProcessed && (
                <div className="flex items-center gap-1.5">
                  <Sparkles className="h-3 w-3 text-cyan-400/70 flex-shrink-0" />
                  <span className="text-xs text-cyan-400/70 font-medium">
                    Post-processed
                  </span>
                </div>
              )}
              {hasCorrected && (
                <div className="flex items-center gap-1.5">
                  <Pencil className="h-3 w-3 text-cyan-400/70 flex-shrink-0" />
                  <span className="text-xs text-cyan-400/70 font-medium">
                    {t("settings.debug.rememberAddress.corrected")}
                  </span>
                </div>
              )}
              {ppFailed && (
                <div className="flex items-center gap-1.5">
                  {/* Korero (UX round, 2026-09-02): Lucide, not a bare U+26A0. A text
                glyph renders from the OS emoji font, so it did not match the
                stroke weight, optical size or colour of every other icon in the
                app -- and it is the ONE icon a user sees when something failed. */}
                  <AlertTriangle
                    size={12}
                    className="text-pill-warning/70 shrink-0"
                  />
                  <span className="text-xs text-pill-warning/70">
                    {/* Kōrero 1.49: the stored reason, in the same words as Today. */}
                    {cleanupOutcome(entry).long}
                  </span>
                </div>
              )}

              {!entry.has_audio && (
                <span className="text-xs text-text/50">
                  {t("settings.history.noAudio")}
                </span>
              )}
              {/* Show / hide original raw transcription ---------------------- */}
              {(hasPostProcessed || hasCorrected) && !retrying && (
                <button
                  onClick={() => setShowOriginal((v) => !v)}
                  className="flex items-center gap-1 text-xs text-mid-gray/60 hover:text-mid-gray transition-colors w-fit"
                >
                  {showOriginal ? (
                    <ChevronUp width={12} height={12} />
                  ) : (
                    <ChevronDown width={12} height={12} />
                  )}
                  {showOriginal
                    ? "Hide original"
                    : "Show original transcription"}
                </button>
              )}
            </div>
          )}
        {showOriginal && !editing && !retrying && (
          <p className="text-xs text-mid-gray/70 select-text cursor-text whitespace-pre-wrap break-words bg-mid-gray/10 rounded-md px-3 py-2">
            {/* v1.16.0: the RAW transcript is where the transcriber's
                actual mistakes live — clickable too. */}
            <ClickableWords
              text={entry.transcription_text}
              onWordClick={(w) => setTeachWord(w)}
            />
          </p>
        )}
        {audioUrl && <AudioPlayer src={audioUrl} autoPlay className="w-full" />}
      </div>
      {!editing && (
        <div
          className={`absolute right-3 top-1 rounded-md border border-mid-gray/20 bg-background shadow-sm transition-opacity ${
            busy
              ? "opacity-100"
              : "opacity-0 group-hover:opacity-100 group-focus-within:opacity-100 [@media(hover:none)]:opacity-100"
          }`}
        >
          {toolbar}
        </div>
      )}
    </div>
  );
};
