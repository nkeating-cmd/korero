/* eslint-disable i18next/no-literal-string */
import React, { useEffect, useLayoutEffect, useRef, useState } from "react";
import {
  Mic,
  Square,
  Loader2,
  Copy,
  Plus,
  Trash2,
  Check,
  Wand2,
  GraduationCap,
  X,
  ChevronDown,
  Settings2,
} from "lucide-react";
import { toast } from "sonner";
import { confirmDestructive } from "../../ui/confirmToast";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { Button } from "../../ui/Button";
import { Dropdown, type DropdownOption } from "../../ui/Dropdown";
import {
  AddCorrectionInline,
  mineCorrectionSuggestions,
  useCorrections,
  type Correction,
} from "../../ui/Corrections";
import { commands, type ModelInfo } from "../../../bindings";
import i18n from "../../../i18n";
import { formatRelativeTime } from "../../../utils/dateFormat";
import { useSettings } from "../../../hooks/useSettings";
import { noteTitle, useNotes } from "../../../stores/notesStore";
import { useNav } from "../../../stores/navStore";
import { fmtClock } from "../../meetings/model";

/**
 * Kōrero Notes page (v1.12.0; reworked 1.42).
 *
 * A dictation canvas: press Dictate, talk, press Stop, and the words land at
 * your cursor. Since 1.42 the notes, the dictation and the processing run live
 * in `useNotes` (src/stores/notesStore.ts), so leaving this page mid-dictation
 * no longer loses the words or strands the microphone.
 */

const MODE_KEY = "korero.notes.postprocess";
const PROMPT_ID_KEY = "korero.notes.promptId";
const PROMPT_TEXT_KEY = "korero.notes.customPrompt";
const PP_MODEL_KEY = "korero.notes.ppModel";

const readKey = (k: string, fallback = ""): string => {
  try {
    return localStorage.getItem(k) ?? fallback;
  } catch {
    return fallback;
  }
};
const writeKey = (k: string, v: string) => {
  try {
    localStorage.setItem(k, v);
  } catch {
    /* a remembered choice is a convenience */
  }
};

/** Ticks once a second from `startedAt`, so elapsed counters survive remounts. */
const useSecondsSince = (startedAt: number | null): number => {
  const [, force] = useState(0);
  useEffect(() => {
    if (startedAt === null) return;
    const t = window.setInterval(() => force((n) => n + 1), 1000);
    return () => window.clearInterval(t);
  }, [startedAt]);
  return startedAt === null ? 0 : Math.floor((Date.now() - startedAt) / 1000);
};

/** One choice in the Dictate menu (1.61). */
const MenuChoice: React.FC<{
  checked: boolean;
  disabled?: boolean;
  onSelect: () => void;
  sub: string;
  children: React.ReactNode;
}> = ({ checked, disabled, onSelect, sub, children }) => (
  <button
    type="button"
    role="menuitemradio"
    aria-checked={checked}
    // aria-disabled, so an unavailable choice is still announced (A11Y-03).
    aria-disabled={disabled || undefined}
    tabIndex={-1}
    onClick={disabled ? undefined : onSelect}
    className={`kx-menu-item gap-2 ${disabled ? "opacity-50 cursor-not-allowed" : ""}`}
  >
    <span className="w-4 shrink-0 flex justify-center" aria-hidden="true">
      {checked && <Check size={14} />}
    </span>
    <span className="flex-1 min-w-0 py-1.5 text-left !whitespace-normal">
      <span className="block">{children}</span>
      <span className="block text-[11.5px] font-normal text-[var(--kx-ink-2)]">{sub}</span>
    </span>
  </button>
);

/** In a narrow note toolbar, Process note and Copy show their icon alone;
 *  the words stay for screen readers. */
const NARROW_LABEL = "sr-only @min-[34rem]:not-sr-only";
const NARROW_ICON = "@max-[34rem]:!w-9 @max-[34rem]:!px-0";

/** A Dropdown's list is drawn at the end of the page, outside the panel. */
const inDropdownList = (t: EventTarget | null) =>
  t instanceof Element && t.closest('[role="listbox"]') !== null;

export const NotesSettings: React.FC = () => {
  const { settings, postProcessModelOptions } = useSettings();
  const ppEnabled = settings?.post_process_enabled ?? false;

  const notes = useNotes((s) => s.notes);
  const activeId = useNotes((s) => s.activeId);
  const dictation = useNotes((s) => s.dictation);
  const dictationNoteId = useNotes((s) => s.dictationNoteId);
  const dictationStartedAt = useNotes((s) => s.dictationStartedAt);
  const processing = useNotes((s) => s.processing);
  const unwritten = useNotes((s) => s.unwritten);
  const retrying = useNotes((s) => s.retrying);

  const [postProcess, setPostProcess] = useState<boolean>(
    () => readKey(MODE_KEY) === "1",
  );
  const [justCopied, setJustCopied] = useState(false);
  const [models, setModels] = useState<ModelInfo[] | null>(null);
  const [promptId, setPromptId] = useState<string>(() => readKey(PROMPT_ID_KEY));
  const [customPrompt, setCustomPrompt] = useState<string>(() =>
    readKey(PROMPT_TEXT_KEY),
  );
  const [ppModel, setPpModel] = useState<string>(() => readKey(PP_MODEL_KEY));
  const corrections = useCorrections();
  const [teachWrong, setTeachWrong] = useState<string | null>(null);
  const [suggestions, setSuggestions] = useState<Correction[]>([]);
  // 1.61: the Dictate menu (clean-up on or off) and the Note settings panel.
  const [menu, setMenu] = useState<null | "dictate" | "settings">(null);
  const dictateRef = useRef<HTMLDivElement>(null);
  const settingsRef = useRef<HTMLDivElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const panelRef = useRef<HTMLDivElement>(null);
  const go = useNav((s) => s.go);

  const textareaRef = useRef<HTMLTextAreaElement>(null);
  // Keep the caret so dictated text lands where the cursor was — clicking
  // Stop moves focus off the textarea.
  const lastCaretRef = useRef<{ start: number; end: number } | null>(null);

  const activeNote = notes.find((n) => n.id === activeId) ?? notes[0];
  const recording = dictation === "recording" || dictation === "starting";
  const finishing = dictation === "finishing";
  const processingHere = processing?.noteId === activeNote.id;
  const cleanupActive = postProcess && ppEnabled;
  const elapsed = useSecondsSince(dictationStartedAt);
  const processElapsed = useSecondsSince(processing?.startedAt ?? null);

  useEffect(() => void useNotes.getState().loadUnwritten(), []);
  useEffect(() => writeKey(MODE_KEY, postProcess ? "1" : "0"), [postProcess]);
  useEffect(() => writeKey(PROMPT_ID_KEY, promptId), [promptId]);
  useEffect(() => writeKey(PROMPT_TEXT_KEY, customPrompt), [customPrompt]);
  useEffect(() => writeKey(PP_MODEL_KEY, ppModel), [ppModel]);

  // A link from Today, search or Activity can ask for a particular note.
  const navSeq = useNav((s) => s.navSeq);
  useEffect(() => {
    const id = useNav.getState().takeNoteFocus();
    if (id && useNotes.getState().notes.some((n) => n.id === id)) {
      useNotes.getState().setActive(id);
    }
  }, [navSeq]);

  // Close the open menu on a click elsewhere (a Dropdown's list counts as inside).
  useEffect(() => {
    if (!menu) return;
    const onDown = (e: MouseEvent) => {
      const root = menu === "dictate" ? dictateRef.current : settingsRef.current;
      if (root?.contains(e.target as Node) || inDropdownList(e.target)) return;
      setMenu(null);
    };
    document.addEventListener("mousedown", onDown);
    return () => document.removeEventListener("mousedown", onDown);
  }, [menu]);

  // Focus the chosen item, or the panel's first control, when one opens.
  useLayoutEffect(() => {
    if (menu === "dictate") {
      const items = Array.from(
        menuRef.current?.querySelectorAll<HTMLButtonElement>('[role="menuitemradio"]') ?? [],
      );
      (items.find((b) => b.getAttribute("aria-checked") === "true") ?? items[0])?.focus();
    } else if (menu === "settings") {
      panelRef.current
        ?.querySelector<HTMLElement>("button:not([disabled]), textarea")
        ?.focus();
    }
  }, [menu]);

  const closeMenu = () => {
    const was = menu;
    setMenu(null);
    const root = was === "dictate" ? dictateRef.current : settingsRef.current;
    root?.querySelector<HTMLButtonElement>("[aria-haspopup]")?.focus();
  };

  const onMenuKey = (e: React.KeyboardEvent) => {
    const items = Array.from(
      menuRef.current?.querySelectorAll<HTMLButtonElement>('[role="menuitemradio"]') ?? [],
    );
    const i = items.indexOf(document.activeElement as HTMLButtonElement);
    const to = (n: number) => {
      e.preventDefault();
      items[(n + items.length) % items.length]?.focus();
    };
    if (e.key === "ArrowDown") to(i + 1);
    else if (e.key === "ArrowUp") to(i - 1);
    else if (e.key === "Home") to(0);
    else if (e.key === "End") to(items.length - 1);
    else if (e.key === "Escape") {
      e.preventDefault();
      closeMenu();
    } else if (e.key === "Tab") setMenu(null);
  };

  const onPanelKey = (e: React.KeyboardEvent) => {
    // Escape in an open Dropdown closes only its list.
    const t = e.target as HTMLElement;
    if (e.key !== "Escape" || e.defaultPrevented || inDropdownList(t)) return;
    if (t.getAttribute("aria-expanded") === "true") return;
    e.preventDefault();
    closeMenu();
  };

  const chooseCleanup = (on: boolean) => {
    setPostProcess(on);
    closeMenu();
  };

  useEffect(() => {
    commands
      .getAvailableModels()
      .then((res) =>
        setModels(res.status === "ok" ? res.data.filter((m) => m.is_downloaded) : []),
      )
      .catch(() => setModels([]));
  }, []);

  useEffect(() => {
    if (!promptId && settings?.post_process_selected_prompt_id) {
      setPromptId(settings.post_process_selected_prompt_id);
    }
  }, [settings?.post_process_selected_prompt_id]);

  // While this page is open it inserts dictation at the cursor; when it is
  // closed the store appends to the end of the note instead.
  useEffect(() => {
    const insert = (noteId: string, text: string): string | null => {
      const st = useNotes.getState();
      if (noteId !== st.activeId) return null;
      const note = st.notes.find((n) => n.id === noteId);
      if (!note) return null;
      const t = text.trim();
      const content = note.content;
      const ta = textareaRef.current;
      let caret: { start: number; end: number } | null = null;
      if (ta && document.activeElement === ta) {
        caret = {
          start: ta.selectionStart ?? content.length,
          end: ta.selectionEnd ?? content.length,
        };
      } else if (lastCaretRef.current) {
        const clamp = (n: number) => Math.max(0, Math.min(n, content.length));
        caret = {
          start: clamp(lastCaretRef.current.start),
          end: clamp(lastCaretRef.current.end),
        };
      }
      let next: string;
      let pos: number;
      if (caret) {
        const before = content.slice(0, caret.start);
        const after = content.slice(caret.end);
        const sep = before && !/\s$/.test(before) ? " " : "";
        next = before + sep + t + after;
        pos = before.length + sep.length + t.length;
      } else {
        const sep = content && !/\s$/.test(content) ? " " : "";
        next = content + sep + t;
        pos = next.length;
      }
      lastCaretRef.current = { start: pos, end: pos };
      st.patchNote(noteId, { content: next });
      if (ta) {
        requestAnimationFrame(() => {
          ta.focus();
          ta.setSelectionRange(pos, pos);
        });
      }
      return next;
    };
    useNotes.getState().setInserter(insert);
    return () => useNotes.getState().setInserter(null);
  }, []);

  const effectivePrompt = (): string => {
    if (promptId === "custom") return customPrompt;
    const found = settings?.post_process_prompts?.find((p) => p.id === promptId);
    return found?.prompt ?? customPrompt ?? "";
  };
  const suggest = (before: string, after: string) =>
    setSuggestions(mineCorrectionSuggestions(before, after, corrections.list));

  const toggleDictation = async () => {
    const st = useNotes.getState();
    if (st.dictation === "recording") {
      await st.stopDictation({
        cleanup: cleanupActive,
        prompt: effectivePrompt(),
        model: ppModel.trim() ? ppModel.trim() : null,
        onSuggest: suggest,
      });
    } else if (st.dictation === "idle") {
      await st.startDictation();
    }
  };

  const copyNote = async () => {
    if (!activeNote.content.trim()) return;
    try {
      await writeText(activeNote.content);
      setJustCopied(true);
      window.setTimeout(() => setJustCopied(false), 1500);
    } catch {
      toast.error("Could not copy to clipboard.");
    }
  };

  const addNote = () => {
    useNotes.getState().addNote();
    requestAnimationFrame(() => textareaRef.current?.focus());
  };

  const wordCount = activeNote.content.trim()
    ? activeNote.content.trim().split(/\s+/).length
    : 0;

  const currentModel = settings?.selected_model ?? "";
  const modelOptions: DropdownOption[] = (models ?? []).map((m) => ({
    value: m.id,
    label: m.name,
  }));
  const changeModel = async (id: string) => {
    try {
      const res = await commands.setActiveModel(id);
      if (res.status === "error") toast.error(res.error);
    } catch (e) {
      toast.error(String(e));
    }
  };

  const promptOptions: DropdownOption[] = [
    ...(settings?.post_process_prompts ?? []).map((p) => ({
      value: p.id,
      label: p.name,
    })),
    { value: "custom", label: "Custom prompt…" },
  ];

  // Fetched models win; suggestions are a fallback for remote providers only
  // (v1.35.0: a local provider must never offer models that are not installed).
  const activeProvider = settings?.post_process_providers?.find(
    (p) => p.id === settings?.post_process_provider_id,
  );
  const configuredPpModel =
    (settings?.post_process_models ?? {})[settings?.post_process_provider_id ?? ""] ?? "";
  const fetchedPpModels =
    postProcessModelOptions[settings?.post_process_provider_id ?? ""] ?? [];
  const ppModelCandidates =
    fetchedPpModels.length > 0
      ? fetchedPpModels
      : activeProvider?.is_local_provider
        ? []
        : (activeProvider?.suggested_models ?? []);
  const ppModelOptions: DropdownOption[] = [
    {
      value: "",
      label: configuredPpModel ? `Default (${configuredPpModel})` : "Provider default",
    },
    ...ppModelCandidates
      .filter((m) => m && m !== configuredPpModel)
      .map((m) => ({ value: m, label: m })),
  ];

  const dictatingElsewhere =
    recording && dictationNoteId !== null && dictationNoteId !== activeNote.id;

  return (
    <div className="kx-page kx-page-wide flex flex-col gap-4" style={{ maxWidth: 1180 }}>
      <header>
        <h1 className="kx-title">Notes</h1>
        <p className="kx-meta mt-1">
          Dictate long-form notes, then copy them out. Your words land at the
          cursor; they are not pasted into other apps.
        </p>
      </header>

      {unwritten.length > 0 && !finishing && (
        <section
          aria-label="Dictations that aren't in a note"
          className="kx-card p-3 flex flex-col gap-2"
        >
          <p className="text-[13.5px]">
            {unwritten.length === 1
              ? "One dictation couldn't be written out. Its recording is kept until you try again or delete it."
              : `${unwritten.length} dictations couldn't be written out. Their recordings are kept until you try again or delete them, up to the latest ten.`}
          </p>
          {unwritten.map((r) => (
            <div key={r.name} className="flex flex-wrap items-center gap-2">
              <span className="kx-meta flex-1 min-w-40">
                {formatRelativeTime(String(Math.floor(r.at / 1000)), i18n.language)} ·{" "}
                <span className="kx-mono">{fmtClock(r.seconds)}</span>
              </span>
              <Button
                variant="secondary"
                size="sm"
                disabled={retrying !== null || dictation !== "idle" || !!processing}
                onClick={() => void useNotes.getState().retryUnwritten(r.name)}
              >
                {retrying === r.name ? (
                  <>
                    <Loader2 size={14} className="animate-spin" /> Transcribing…
                  </>
                ) : (
                  "Add to this note"
                )}
              </Button>
              <Button
                variant="ghost"
                size="sm"
                disabled={retrying !== null}
                onClick={() =>
                  confirmDestructive(
                    "Delete this recording?",
                    "It hasn't been written out, so what you said will be gone.",
                    "Delete",
                    () => void useNotes.getState().deleteUnwritten(r.name),
                  )
                }
              >
                <Trash2 size={14} /> Delete
              </Button>
            </div>
          ))}
        </section>
      )}

      <div className="flex gap-4 min-h-0">
        <nav aria-label="Notes" className="kx-card w-60 shrink-0 p-2 flex flex-col gap-1 max-h-[72vh] overflow-y-auto">
          <Button variant="secondary" size="sm" onClick={addNote} className="mb-1 w-full">
            <Plus size={15} /> New note
          </Button>
          {notes.map((n) => {
            const isActive = n.id === activeNote.id;
            return (
              <div key={n.id} className="group relative">
                <button
                  type="button"
                  aria-current={isActive ? "true" : undefined}
                  onClick={() => useNotes.getState().setActive(n.id)}
                  className="kx-list-item pr-9"
                >
                  <span className="block text-[13.5px] truncate">{noteTitle(n)}</span>
                  <span className="kx-meta flex items-center gap-1.5">
                    {dictationNoteId === n.id && recording && (
                      <span className="kx-dot kx-dot-alert" aria-hidden="true" />
                    )}
                    {formatRelativeTime(String(Math.floor(n.updatedAt / 1000)), i18n.language)}
                  </span>
                </button>
                <button
                  type="button"
                  aria-label={`Delete note ${noteTitle(n)}`}
                  title="Delete note"
                  onClick={() => {
                    const del = () => useNotes.getState().deleteNote(n.id);
                    if (!n.content.trim() && !n.title.trim()) del();
                    else
                      confirmDestructive(
                        `Delete "${noteTitle(n)}"?`,
                        "The note is removed permanently.",
                        "Delete",
                        del,
                      );
                  }}
                  className="kx-btn kx-btn-ghost kx-btn-icon kx-btn-sm absolute right-1.5 top-1.5 opacity-0 group-hover:opacity-100 focus-visible:opacity-100"
                >
                  <Trash2 size={14} />
                </button>
              </div>
            );
          })}
        </nav>

        <section aria-label="Note editor" className="kx-card flex-1 min-w-0 p-4 flex flex-col gap-3">
          <div className="flex items-baseline gap-3">
            <label htmlFor="note-title" className="kx-sr-only">
              Note title
            </label>
            <input
              id="note-title"
              value={activeNote.title}
              onChange={(e) =>
                useNotes.getState().patchNote(activeNote.id, { title: e.target.value })
              }
              placeholder="Note title"
              className="flex-1 min-w-0 bg-transparent kx-title placeholder:text-[var(--kx-ink-2)] focus:outline-none"
            />
            <span className="kx-meta kx-mono shrink-0">
              {wordCount} {wordCount === 1 ? "word" : "words"}
            </span>
          </div>

          {/* 1.61: one line. Clean-up is Dictate's menu; the speech model, prompt
              and AI model are in Note settings, so the note starts right below. */}
          <div role="toolbar" aria-label="Note" className="@container flex flex-wrap items-center gap-2">
            <div
              ref={dictateRef}
              onKeyDown={menu === "dictate" ? onMenuKey : undefined}
              className="relative flex"
            >
              <Button
                variant={recording ? "danger" : "primary"}
                onClick={toggleDictation}
                disabled={finishing || dictation === "starting" || dictatingElsewhere || !!processing || retrying !== null}
                className={!recording && !finishing ? "rounded-r-none" : ""}
              >
                {finishing ? (
                  <>
                    <Loader2 size={15} className="animate-spin" />
                    {cleanupActive ? "Transcribing + cleaning…" : "Transcribing…"}
                  </>
                ) : recording ? (
                  <>
                    <Square size={13} fill="currentColor" /> Stop ·{" "}
                    <span className="kx-mono">{fmtClock(elapsed)}</span>
                  </>
                ) : (
                  <>
                    <Mic size={15} /> {cleanupActive ? "Dictate + clean up" : "Dictate"}
                  </>
                )}
              </Button>
              {!recording && !finishing && (
                <button
                  type="button"
                  aria-label="Dictation options"
                  aria-haspopup="menu"
                  aria-expanded={menu === "dictate"}
                  title="Transcribe only, or clean up the note too"
                  onClick={() => setMenu(menu === "dictate" ? null : "dictate")}
                  className="kx-btn kx-btn-primary rounded-l-none !px-2 border-l border-l-white/25"
                >
                  <ChevronDown size={15} />
                </button>
              )}
              {menu === "dictate" && (
                <div
                  ref={menuRef}
                  role="menu"
                  aria-label="Dictation options"
                  className="kx-menu absolute left-0 top-[calc(100%+6px)] z-50 w-[260px] !max-h-none"
                >
                  <MenuChoice
                    checked={!postProcess}
                    onSelect={() => chooseCleanup(false)}
                    sub="Your words as you said them"
                  >
                    Transcribe
                  </MenuChoice>
                  <MenuChoice
                    checked={postProcess}
                    disabled={!ppEnabled}
                    onSelect={() => chooseCleanup(true)}
                    sub={
                      ppEnabled
                        ? "Then clean up the whole note"
                        : "Turn on AI clean-up to use this"
                    }
                  >
                    Transcribe + clean up
                  </MenuChoice>
                </div>
              )}
            </div>
            {recording && (
              <Button variant="ghost" onClick={() => useNotes.getState().cancelDictation()}>
                <X size={14} /> Cancel
              </Button>
            )}

            <div className="ml-auto flex items-center gap-2">
              {ppEnabled && (
                <Button
                  variant="secondary"
                  className={NARROW_ICON}
                  onClick={() =>
                    useNotes.getState().processNote({
                      noteId: activeNote.id,
                      content: activeNote.content,
                      prompt: effectivePrompt(),
                      model: ppModel.trim() ? ppModel.trim() : null,
                      onSuggest: suggest,
                    })
                  }
                  disabled={!!processing || retrying !== null || finishing || recording || !activeNote.content.trim()}
                  title="Run the prompt and AI model in Note settings over the whole note (Undo available)"
                >
                  {processingHere ? (
                    <>
                      <Loader2 size={15} className="animate-spin" />
                      <span className={NARROW_LABEL}>
                        Processing… <span className="kx-mono">{processElapsed}s</span>
                      </span>
                    </>
                  ) : (
                    <>
                      <Wand2 size={15} />
                      <span className={NARROW_LABEL}>Process note</span>
                    </>
                  )}
                </Button>
              )}
              <button
                type="button"
                aria-label="Teach a correction"
                aria-pressed={teachWrong !== null}
                title="Select a mis-transcribed word in the note, then teach the correction"
                onClick={() => {
                  if (teachWrong !== null) return setTeachWrong(null);
                  const ta = textareaRef.current;
                  const s = ta?.selectionStart ?? 0;
                  const e = ta?.selectionEnd ?? 0;
                  setTeachWrong(activeNote.content.slice(s, e).trim().slice(0, 80));
                }}
                className={`kx-btn kx-btn-ghost kx-btn-icon !w-9 !min-h-9 ${teachWrong !== null ? "bg-[var(--kx-selected)]" : ""}`}
              >
                <GraduationCap size={16} />
              </button>
              <Button
                variant="secondary"
                className={NARROW_ICON}
                onClick={copyNote}
                disabled={!activeNote.content.trim()}
              >
                {justCopied ? <Check size={15} /> : <Copy size={15} />}
                <span className={NARROW_LABEL}>{justCopied ? "Copied" : "Copy"}</span>
              </Button>
              <div
                ref={settingsRef}
                onKeyDown={menu === "settings" ? onPanelKey : undefined}
                className="relative"
              >
                <button
                  type="button"
                  aria-label="Note settings"
                  aria-haspopup="dialog"
                  aria-expanded={menu === "settings"}
                  title="Speech model, prompt and AI model for notes"
                  onClick={() => setMenu(menu === "settings" ? null : "settings")}
                  className={`kx-btn kx-btn-ghost kx-btn-icon !w-9 !min-h-9 ${menu === "settings" ? "bg-[var(--kx-raised-2)]" : ""}`}
                >
                  <Settings2 size={16} />
                </button>
                {menu === "settings" && (
                  <div
                    ref={panelRef}
                    role="dialog"
                    aria-label="Note settings"
                    className="kx-menu absolute right-0 top-[calc(100%+6px)] z-50 w-[320px] !max-h-none !overflow-visible !p-3 flex flex-col gap-3"
                  >
                    <div className="kx-field">
                      <span className="kx-overline">Speech model</span>
                      <Dropdown
                        className="w-full"
                        options={modelOptions}
                        selectedValue={currentModel}
                        onSelect={changeModel}
                        disabled={!models || models.length === 0 || recording}
                      />
                    </div>
                    {ppEnabled ? (
                      <>
                        <div className="kx-field">
                          <span className="kx-overline">Prompt</span>
                          <Dropdown
                            className="w-full"
                            options={promptOptions}
                            selectedValue={promptId}
                            onSelect={setPromptId}
                            disabled={!!processing}
                          />
                        </div>
                        {promptId === "custom" && (
                          <>
                            <label htmlFor="note-prompt" className="kx-sr-only">
                              Custom processing prompt
                            </label>
                            <textarea
                              id="note-prompt"
                              value={customPrompt}
                              onChange={(e) => setCustomPrompt(e.target.value)}
                              rows={3}
                              placeholder="e.g. 'Rewrite this note as a client-ready email, NZ English.' Leave empty for a standard clean-up."
                              className="kx-input"
                            />
                          </>
                        )}
                        <div className="kx-field">
                          <span className="kx-overline">AI model</span>
                          <Dropdown
                            className="w-full"
                            options={ppModelOptions}
                            selectedValue={ppModel}
                            onSelect={setPpModel}
                            disabled={!!processing}
                          />
                        </div>
                      </>
                    ) : (
                      <p className="kx-meta">
                        Turn on AI clean-up to choose a prompt and AI model for notes.{" "}
                        <button
                          type="button"
                          className="kx-accent-ink underline underline-offset-2"
                          onClick={() => {
                            setMenu(null);
                            go("postprocessing");
                          }}
                        >
                          AI clean-up settings
                        </button>
                      </p>
                    )}
                  </div>
                )}
              </div>
            </div>
          </div>

          {dictatingElsewhere && (
            <p className="kx-banner kx-banner-info">
              A dictation is running in another note. It will land there when you stop it.
            </p>
          )}
          {postProcess && !ppEnabled && (
            <p className="kx-banner kx-banner-warn">
              Clean-up needs AI clean-up turned on. Until then, notes are transcribed only.
            </p>
          )}
          {teachWrong !== null && (
            <AddCorrectionInline initialWrong={teachWrong} onDone={() => setTeachWrong(null)} />
          )}

          {suggestions.length > 0 && (
            <div className="flex flex-wrap items-center gap-2 text-xs">
              <span className="kx-meta">The clean-up suggests teaching:</span>
              {suggestions.map((sug, i) => (
                <span key={`${sug.wrong}-${i}`} className="kx-chip">
                  <span className="line-through opacity-70">{sug.wrong}</span>
                  <span className="text-white">{sug.right}</span>
                  <button
                    type="button"
                    aria-label={`Teach ${sug.wrong} as ${sug.right}`}
                    onClick={() => {
                      corrections.add(sug.wrong, sug.right);
                      setSuggestions((prev) => prev.filter((_, j) => j !== i));
                    }}
                    className="kx-accent-ink"
                  >
                    <Plus size={12} />
                  </button>
                </span>
              ))}
              <button
                type="button"
                aria-label="Dismiss suggestions"
                onClick={() => setSuggestions([])}
                className="kx-ink-2 hover:text-white"
              >
                <X size={12} />
              </button>
            </div>
          )}

          <label htmlFor="note-body" className="kx-sr-only">
            Note
          </label>
          <textarea
            id="note-body"
            ref={textareaRef}
            value={activeNote.content}
            onChange={(e) =>
              useNotes.getState().patchNote(activeNote.id, { content: e.target.value })
            }
            onSelect={(e) => {
              const ta = e.currentTarget;
              lastCaretRef.current = { start: ta.selectionStart, end: ta.selectionEnd };
            }}
            onBlur={(e) => {
              const ta = e.currentTarget;
              lastCaretRef.current = { start: ta.selectionStart, end: ta.selectionEnd };
            }}
            // Read-only while the model rewrites the note: edits made during the
            // run would be overwritten when the result lands.
            readOnly={processingHere}
            placeholder="Start dictating, or type here. Your words land at the cursor."
            spellCheck
            className={`kx-read w-full max-w-none flex-1 min-h-[340px] resize-none bg-transparent placeholder:text-[var(--kx-ink-2)] focus:outline-none ${
              processingHere ? "opacity-60 cursor-wait" : ""
            }`}
          />
        </section>
      </div>
    </div>
  );
};
