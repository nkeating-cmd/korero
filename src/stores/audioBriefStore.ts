// Korero (v1.22.0): Audio Brief state + actions in a Zustand store.
//
// WHY a store and not component state: the settings panel mounts only the
// ACTIVE section's component (App.tsx renders SECTIONS_CONFIG[section].component),
// so navigating away from Audio Brief UNMOUNTS it. With component-local state a
// draft/render in flight would lose its UI hookup and the typed text, drafted
// script and rendered audio would all reset on return.
//
// Holding everything here fixes that: the store is a module-level singleton that
// outlives the view, and its actions are store methods (not bound to the React
// lifecycle), so they keep running in the BACKGROUND and write their results
// into the store even while you're on another tab.
//
// Scope: SESSION memory (survives tab switches, cleared on app restart), except
// the format, length and your own instructions, which are remembered on this
// computer (Kōrero 1.54). Rendered audio is written to disk by the backend.

import { create } from "zustand";
import { toast } from "sonner";
import { open as openFileDialog, save as saveFileDialog } from "@tauri-apps/plugin-dialog";
import { commands } from "@/bindings";
import {
  isEngineMissing,
  buildBriefPrompt,
  markdownToSpeech,
  LENGTHS,
  SPOKEN_RULES,
} from "@/lib/briefScript";
import { useNav } from "./navStore";
import { useTtsStore } from "./ttsStore";

export { LENGTHS };

// Template formats for the spoken script. `instruction` is the format; the
// length and any extra instructions are added by buildBriefPrompt. `prompt` is
// the standard-length prompt, used by the Meetings "Audio brief" button.
const fmt = (id: string, label: string, description: string, instruction: string) => ({
  id,
  label,
  description,
  instruction,
  prompt: buildBriefPrompt(instruction, 280, ""),
});

export const TEMPLATES: {
  id: string;
  label: string;
  description: string;
  instruction: string;
  prompt: string;
}[] = [
  fmt(
    "standard",
    "Standard brief",
    "The most important point first, then the detail, then a one-line close.",
    "Rewrite the text below into a SPOKEN audio brief: lead with the single most important point, then supporting detail, then a clean one-line close.",
  ),
  fmt(
    "executive",
    "Executive summary",
    "The decision or headline, the two or three things that matter and any risk, then what happens next.",
    "Rewrite the text below into a SPOKEN executive summary: the decision or headline first, then the two or three things that matter and any risk, then what happens next.",
  ),
  fmt(
    "actions",
    "Action items",
    "Who does what by when, after one line of context.",
    "From the text below, produce a SPOKEN run-through of the action items: for each, say who does what by when. Open with a one-line context sentence.",
  ),
  fmt(
    "insights",
    "Key insights",
    "Three or four insights, then why they matter.",
    "From the text below, give a SPOKEN rundown of the three or four key insights, each a sentence or two, then one 'so what' line on why it matters.",
  ),
  fmt(
    "narrative",
    "Narrative",
    "Told as a short story with a beginning, middle and end.",
    "Retell the text below as a short SPOKEN narrative that flows naturally when heard, with a clear beginning, middle and end.",
  ),
  fmt(
    "custom",
    "Your own instructions",
    "Write the instruction yourself, for example \"a two-minute update for the board, risks first\".",
    "",
  ),
];

// Preset speakers of the user's own Qwen3-TTS engine (plus its designed voice).
export const SPEAKERS = [
  "Default",
  "Serena",
  "Aiden",
  "Ryan",
  "Vivian",
  "Sohee",
  "Ono Anna",
  "Dylan",
  "Eric",
  "Uncle Fu",
];

// Pace presets: the engine's tempo, or Kokoro's speed.
export const TEMPOS: { label: string; value: number }[] = [
  { label: "Slower", value: 0.9 },
  { label: "Normal", value: 1.0 },
  { label: "Brisk", value: 1.12 },
  { label: "Fast", value: 1.25 },
];

// Delivery styles: the external engine's --style (instruct). Kokoro has none.
export const STYLES: { label: string; value: string }[] = [
  { label: "Natural", value: "" },
  { label: "Warm & friendly", value: "warm and friendly" },
  { label: "Professional", value: "professional and clear" },
  { label: "Energetic", value: "energetic and upbeat" },
  { label: "Calm", value: "calm and measured" },
  { label: "Authoritative", value: "authoritative and confident" },
  { label: "Conversational", value: "relaxed and conversational" },
];

export { SPOKEN_RULES };

/** What an imported file turned into. */
export interface ImportInfo {
  name: string;
  kind: string;
  words: number;
  notes: string[];
}

const PREFS_KEY = "korero.audioBrief.prefs.v1";
interface Prefs {
  templateId: string;
  lengthId: string;
  customPrompt: string;
  extra: string;
  tempo: number;
}
const loadPrefs = (): Partial<Prefs> => {
  try {
    return JSON.parse(localStorage.getItem(PREFS_KEY) ?? "{}") as Partial<Prefs>;
  } catch {
    return {};
  }
};
const savePrefs = (p: Prefs) => {
  try {
    localStorage.setItem(PREFS_KEY, JSON.stringify(p));
  } catch {
    /* storage can be unavailable; the choices still work for this session */
  }
};

interface AudioBriefState {
  source: string;
  transcript: string;
  audioPath: string | null; // the rendered audio path on disk (canonical)
  engineMissing: boolean;
  templateId: string;
  lengthId: string;
  customPrompt: string;
  extra: string;
  speaker: string;
  tempo: number;
  style: string;
  imported: ImportInfo | null;
  voiceSamples: Record<string, string>; // voice id -> sample audio path
  sampling: string | null; // the voice id being sampled
  // Transient progress flags.
  drafting: boolean;
  rendering: boolean;
  importing: boolean;
  // Setters.
  setSource: (v: string) => void;
  setTranscript: (v: string) => void;
  setTemplateId: (v: string) => void;
  setLengthId: (v: string) => void;
  setCustomPrompt: (v: string) => void;
  setExtra: (v: string) => void;
  setSpeaker: (v: string) => void;
  setTempo: (v: number) => void;
  setStyle: (v: string) => void;
  // Background-safe actions.
  importFile: () => Promise<void>;
  saveSourceAsMarkdown: () => Promise<void>;
  useSourceAsScript: () => void;
  draftTranscript: () => Promise<void>;
  renderAudio: () => Promise<void>;
  sampleVoice: (voiceId: string, label: string) => Promise<void>;
}

const prefs = loadPrefs();
const validTemplate = TEMPLATES.some((t) => t.id === prefs.templateId) ? prefs.templateId! : TEMPLATES[0].id;
const validLength = LENGTHS.some((l) => l.id === prefs.lengthId) ? prefs.lengthId! : "standard";

export const useAudioBriefStore = create<AudioBriefState>((set, get) => {
  const remember = () => {
    const s = get();
    savePrefs({
      templateId: s.templateId,
      lengthId: s.lengthId,
      customPrompt: s.customPrompt,
      extra: s.extra,
      tempo: s.tempo,
    });
  };
  return {
    source: "",
    transcript: "",
    audioPath: null,
    engineMissing: false,
    templateId: validTemplate,
    lengthId: validLength,
    customPrompt: prefs.customPrompt ?? "",
    extra: prefs.extra ?? "",
    speaker: SPEAKERS[0],
    tempo: typeof prefs.tempo === "number" ? prefs.tempo : 1.0,
    style: STYLES[0].value,
    imported: null,
    voiceSamples: {},
    sampling: null,
    drafting: false,
    rendering: false,
    importing: false,

    setSource: (v) => set({ source: v }),
    setTranscript: (v) => set({ transcript: v }),
    setTemplateId: (v) => {
      set({ templateId: v });
      remember();
    },
    setLengthId: (v) => {
      set({ lengthId: v });
      remember();
    },
    setCustomPrompt: (v) => {
      set({ customPrompt: v });
      remember();
    },
    setExtra: (v) => {
      set({ extra: v });
      remember();
    },
    setSpeaker: (v) => set({ speaker: v }),
    setTempo: (v) => {
      set({ tempo: v });
      remember();
    },
    setStyle: (v) => set({ style: v }),

    // Kōrero 1.54 (D-018): pick a Word, PDF, text or Markdown file; it becomes
    // Markdown in the Source box, on this computer.
    importFile: async () => {
      if (get().importing) return;
      const picked = await openFileDialog({
        title: "Choose a document to turn into Markdown",
        multiple: false,
        directory: false,
        filters: [
          { name: "Documents", extensions: ["docx", "pdf", "md", "markdown", "txt"] },
          { name: "Word", extensions: ["docx"] },
          { name: "PDF", extensions: ["pdf"] },
          { name: "Text or Markdown", extensions: ["md", "markdown", "txt"] },
        ],
      });
      if (!picked || Array.isArray(picked)) return;
      set({ importing: true });
      try {
        const r = await commands.documentToMarkdown(picked);
        if (r.status !== "ok") throw new Error(r.error);
        set({
          source: r.data.markdown,
          imported: { name: r.data.name, kind: r.data.kind, words: r.data.words, notes: r.data.notes },
          transcript: "",
          audioPath: null,
        });
        toast.success(`${r.data.name} is now Markdown (${r.data.words.toLocaleString()} words).`);
      } catch (e) {
        toast.error(e instanceof Error ? e.message : String(e));
      } finally {
        set({ importing: false });
      }
    },

    saveSourceAsMarkdown: async () => {
      const { source, imported } = get();
      if (!source.trim()) return;
      const base = (imported?.name ?? "audio-brief-source").replace(/\.[^.]+$/, "");
      const chosen = await saveFileDialog({
        title: "Save as Markdown",
        defaultPath: `${base}.md`,
        filters: [{ name: "Markdown", extensions: ["md"] }],
      });
      if (!chosen) return;
      const r = await commands.meetingExportTranscriptTo(chosen, source);
      if (r.status === "ok") toast.success(`Saved ${r.data}`);
      else toast.error(`Could not save: ${r.error}`);
    },

    // Read the source as it is: Markdown symbols out, no drafting.
    useSourceAsScript: () => {
      const text = markdownToSpeech(get().source);
      if (!text) {
        toast.message("Paste or import some text first.");
        return;
      }
      set({ transcript: text, audioPath: null });
    },

    draftTranscript: async () => {
      const { source, drafting, templateId, lengthId, customPrompt, extra } = get();
      const text = source.trim();
      if (!text) {
        toast.message("Paste or import some text first.");
        return;
      }
      if (drafting) return;
      const tpl = TEMPLATES.find((t) => t.id === templateId) ?? TEMPLATES[0];
      if (tpl.id === "custom" && !customPrompt.trim()) {
        toast.message("Write your own instructions first, or pick a format.");
        return;
      }
      const words = (LENGTHS.find((l) => l.id === lengthId) ?? LENGTHS[1]).words;
      const prompt = buildBriefPrompt(tpl.id === "custom" ? customPrompt : tpl.instruction, words, extra);
      set({ drafting: true });
      try {
        const r = await commands.meetingPostProcess(text, prompt, false);
        if (r.status !== "ok") throw new Error(r.error);
        set({ transcript: r.data.trim(), audioPath: null });
        toast.success("Draft ready - edit it, then render audio.");
      } catch (e) {
        toast.error(`Draft failed: ${String(e)}`);
      } finally {
        set({ drafting: false });
      }
    },

    renderAudio: async () => {
      const { transcript, rendering, speaker, style, tempo } = get();
      const text = transcript.trim();
      if (!text) {
        toast.message("Draft or write a script first.");
        return;
      }
      if (rendering) return;
      set({ rendering: true, audioPath: null });
      try {
        // Kōrero 1.54 (D-017): with a Kokoro voice model in use, `speaker` is its
        // voice id and there is no style; the external engine keeps its own.
        const tts = useTtsStore.getState().status ?? (await useTtsStore.getState().refresh());
        const native = tts?.engine === "kokoro";
        const r = await commands.meetingGenerateAudioBrief(
          text,
          native ? (tts?.voice ?? null) : speaker === "Default" ? null : speaker,
          native ? null : style || null,
          tempo,
        );
        if (r.status !== "ok") throw new Error(r.error);
        set({ engineMissing: false, audioPath: r.data });
        toast.success("Audio brief ready.");
      } catch (e) {
        const msg = String(e);
        if (isEngineMissing(msg)) {
          set({ engineMissing: true });
        }
        toast.error(`Audio render failed: ${msg}`, {
          action: isEngineMissing(msg)
            ? { label: "Open Models", onClick: () => useNav.getState().go("models") }
            : undefined,
        });
      } finally {
        set({ rendering: false });
      }
    },

    // Kōrero 1.54: hear a voice before choosing it (built-in voices only).
    sampleVoice: async (voiceId, label) => {
      if (get().sampling) return;
      set({ sampling: voiceId });
      try {
        const name = label.split(" ")[0];
        const r = await commands.ttsPreview(
          voiceId,
          `Kia ora, I'm ${name}. This is how I would read your audio brief, at the pace you choose.`,
        );
        if (r.status !== "ok") throw new Error(r.error);
        set({ voiceSamples: { ...get().voiceSamples, [voiceId]: r.data.path } });
      } catch (e) {
        toast.error(`Could not play that voice: ${e instanceof Error ? e.message : String(e)}`);
      } finally {
        set({ sampling: null });
      }
    },
  };
});
