/* eslint-disable i18next/no-literal-string */
import React, { useEffect, useState } from "react";
import {
  Loader2,
  FileUp,
  Volume2,
  Wand2,
  ShieldCheck,
  Download,
  FolderOpen,
  Play,
  Save,
  ScrollText,
  ChevronDown,
} from "lucide-react";
import { toast } from "sonner";
import { convertFileSrc } from "@tauri-apps/api/core";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { Dropdown } from "@/components/ui/Dropdown";
import { useNav } from "@/stores/navStore";
import { commands } from "@/bindings";
import { useTtsStore, renderBlockedReason } from "@/stores/ttsStore";
import { scriptWords, spokenMinutes, MAX_BRIEF_WORDS } from "@/lib/briefScript";
import { saveAudioBrief } from "@/lib/saveAudioBrief";
import {
  useAudioBriefStore,
  TEMPLATES,
  LENGTHS,
  SPEAKERS,
  TEMPOS,
  STYLES,
} from "@/stores/audioBriefStore";

/**
 * Kōrero (v1.22.0, rebuilt in 1.54): Audio briefs.
 *
 * 1 Source: paste text, or import a Word, text or Markdown file (turned
 *   into Markdown on this computer; it can be saved as a .md file).
 * 2 Script: a format (or your own instructions), a length and extra
 *   instructions; draft it with the AI clean-up model, or read the text as it is.
 *   Drafting sends the text to that model; the page says so unless the model
 *   is on this computer (meeting_provider_is_local, the strict loopback check).
 * 3 Voice: choose and hear the voice, pace and (for your own engine) style,
 *   before anything is drafted.
 * 4 Spoken script: edit, then render on this computer.
 *
 * All working state lives in audioBriefStore, so a draft or render keeps going
 * if you switch tabs. This file is a view over that store.
 */

export const AudioBriefSettings: React.FC = () => {
  const s = useAudioBriefStore();
  const { status: tts, refresh: refreshTts, setStatus: setTts } = useTtsStore();
  const [showGallery, setShowGallery] = useState(false);
  const [playing, setPlaying] = useState<string | null>(null);
  // null until known; anything but true is treated as "leaves this computer" (fail closed).
  const [draftLocal, setDraftLocal] = useState<boolean | null>(null);

  useEffect(() => {
    void refreshTts();
  }, [refreshTts]);

  useEffect(() => {
    commands
      .meetingProviderIsLocal()
      .then((r) => setDraftLocal(r.status === "ok" ? r.data : null))
      .catch(() => setDraftLocal(null));
  }, []);

  const native = tts?.engine === "kokoro";
  const external = tts?.engine === "external";
  const blocked = renderBlockedReason(tts);
  const tpl = TEMPLATES.find((t) => t.id === s.templateId) ?? TEMPLATES[0];
  const length = LENGTHS.find((l) => l.id === s.lengthId) ?? LENGTHS[1];
  const audioUrl = s.audioPath ? convertFileSrc(s.audioPath, "asset") : null;
  const scriptCount = scriptWords(s.transcript);
  const sourceCount = scriptWords(s.source);
  const activeModel = tts?.models.find((m) => m.active);
  const voiceLabel = tts?.voices.find((v) => v.id === tts.voice)?.label ?? tts?.voice ?? "";

  const chooseVoice = (v: string) =>
    void commands.ttsSetChoice(null, null, v).then((r) => {
      if (r.status === "ok") setTts(r.data);
      else toast.error(String(r.error));
    });

  const play = async (voiceId: string, label: string) => {
    if (!s.voiceSamples[voiceId]) await s.sampleVoice(voiceId, label);
    setPlaying(voiceId);
  };
  const playingUrl = playing && s.voiceSamples[playing] ? convertFileSrc(s.voiceSamples[playing], "asset") : null;

  const card = "space-y-3 rounded-xl border border-glass-border bg-glass-surface-thin p-4";
  const inputClass =
    "w-full resize-y rounded-lg border border-glass-border bg-glass-surface-thin px-3.5 py-3 text-sm leading-relaxed text-text placeholder:text-text-subtle transition-colors focus:outline-none";
  const stepLabel = "text-xs font-semibold uppercase tracking-wider text-text-subtle";
  const fieldLabel = "text-xs font-medium text-text-subtle";
  const quietBtn =
    "inline-flex items-center gap-1.5 text-xs text-text-muted transition-colors hover:text-aurora-cyan disabled:opacity-50";

  return (
    <div className="mx-auto w-full max-w-3xl space-y-5">
      <header className="space-y-1">
        <h1 className="kx-title">Audio briefs</h1>
        <p className="max-w-prose kx-meta">
          Turn any text or document into a spoken brief, read aloud on this computer. Choose a format and a
          voice, draft a script you can edit (or read the text as it is), then render it.
        </p>
        <span
          data-testid="brief-privacy"
          className="inline-flex items-center gap-1.5 rounded-full border border-glass-border bg-glass-surface-thin px-2.5 py-1 text-xs font-medium text-text-muted"
        >
          <ShieldCheck size={13} className="text-aurora-cyan" />
          {draftLocal === true
            ? "On-device · nothing leaves your machine"
            : "Voice on this computer · drafting uses your AI clean-up service"}
        </span>
      </header>

      {/* 1 · Source */}
      <section className={card} data-testid="brief-source">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <span className={stepLabel}>1 · Source</span>
          <div className="flex flex-wrap items-center gap-4">
            <button type="button" onClick={() => void s.importFile()} disabled={s.importing} className={quietBtn}>
              {s.importing ? <Loader2 size={14} className="animate-spin" /> : <FileUp size={14} />}
              {s.importing ? "Converting…" : "Import a file (Word, text, Markdown)"}
            </button>
            <button
              type="button"
              onClick={() => void s.saveSourceAsMarkdown()}
              disabled={!s.source.trim()}
              className={quietBtn}
            >
              <Save size={14} /> Save as Markdown…
            </button>
          </div>
        </div>
        {s.imported && (
          <div className="rounded-lg border border-glass-border px-3 py-2 text-xs text-text-muted" data-testid="brief-imported">
            <span className="font-medium text-text">{s.imported.name}</span> converted to Markdown ·{" "}
            {s.imported.words.toLocaleString()} words
            {s.imported.notes.map((n) => (
              <p key={n} className="mt-1 text-text-subtle">
                {n}
              </p>
            ))}
          </div>
        )}
        <textarea
          value={s.source}
          aria-label="Source text"
          onChange={(e) => s.setSource(e.target.value)}
          rows={7}
          placeholder="Paste any text, or import a document…"
          className={inputClass}
        />
        <p className="kx-meta text-xs">{sourceCount.toLocaleString()} words</p>
      </section>

      {/* 2 · Script */}
      <section className={card} data-testid="brief-format">
        <span className={stepLabel}>2 · Script</span>
        <div className="flex flex-wrap items-end gap-4">
          <div className="flex flex-col gap-1.5">
            <label className={fieldLabel}>Format</label>
            <Dropdown
              options={TEMPLATES.map((t) => ({ value: t.id, label: t.label }))}
              selectedValue={s.templateId}
              onSelect={s.setTemplateId}
            />
          </div>
          <div className="flex flex-col gap-1.5">
            <label className={fieldLabel}>Length</label>
            <Dropdown
              options={LENGTHS.map((l) => ({ value: l.id, label: l.label }))}
              selectedValue={s.lengthId}
              onSelect={s.setLengthId}
            />
          </div>
        </div>
        <p className="text-xs text-text-muted">{tpl.description}</p>
        {tpl.id === "custom" && (
          <textarea
            value={s.customPrompt}
            aria-label="Your own instructions"
            onChange={(e) => s.setCustomPrompt(e.target.value)}
            rows={3}
            placeholder="For example: a two-minute update for the board, risks first, then decisions needed."
            className={inputClass}
          />
        )}
        <input
          value={s.extra}
          aria-label="Extra instructions"
          onChange={(e) => s.setExtra(e.target.value)}
          placeholder="Extra instructions (optional), for example: mention the budget first; leave out names."
          className={inputClass}
        />
        {external && length.words > MAX_BRIEF_WORDS && (
          <p className="text-xs text-pill-warning">
            Your own voice engine reads up to about {MAX_BRIEF_WORDS} words at a time. Choose Short or Standard,
            or use a Kokoro voice model.
          </p>
        )}
        {draftLocal !== true && (
          <p className="text-xs text-text-subtle" data-testid="brief-draft-disclosure">
            Draft script sends the text to your AI clean-up service (set in AI clean-up &amp; notes), which is not
            on this computer. Use the text as it is keeps everything here.
          </p>
        )}
        <div className="flex flex-wrap justify-end gap-2">
          <button
            type="button"
            onClick={s.useSourceAsScript}
            disabled={!s.source.trim()}
            className="korero-btn"
            title="Skip drafting: read the text itself, with Markdown symbols removed"
          >
            <ScrollText size={14} /> Use the text as it is
          </button>
          <button
            type="button"
            onClick={() => void s.draftTranscript()}
            disabled={s.drafting || !s.source.trim()}
            className={s.transcript ? "korero-btn" : "korero-btn-primary"}
          >
            {s.drafting ? <Loader2 size={14} className="animate-spin" /> : <Wand2 size={14} />}
            {s.drafting ? "Drafting…" : "Draft script"}
          </button>
        </div>
      </section>

      {/* 3 · Voice */}
      <section className={card} data-testid="brief-voice">
        <span className={stepLabel}>3 · Voice</span>
        {!tts ? (
          <p className="flex items-center gap-2 text-xs text-text-subtle">
            <Loader2 size={12} className="animate-spin" /> Checking the voice…
          </p>
        ) : !tts.ready ? (
          <p className="flex flex-wrap items-center gap-2 text-xs text-pill-warning">
            <span>{tts.reason}</span>
            <button type="button" onClick={() => useNav.getState().go("models")} className="text-aurora-cyan">
              Set up a voice
            </button>
          </p>
        ) : (
          <p className="text-xs text-text-muted">
            {native
              ? `Reads with ${activeModel?.name ?? "Kokoro"} on this computer.`
              : "Reads with your own voice engine (needs the graphics card; slower)."}{" "}
            <button type="button" onClick={() => useNav.getState().go("models")} className="text-aurora-cyan">
              Change model
            </button>
          </p>
        )}
        <div className="flex flex-wrap items-end gap-4">
          <div className="flex flex-col gap-1.5">
            <label className={fieldLabel}>Voice</label>
            {native && tts ? (
              <Dropdown
                options={tts.voices.map((v) => ({ value: v.id, label: v.label }))}
                selectedValue={tts.voice}
                onSelect={chooseVoice}
              />
            ) : (
              <Dropdown
                options={SPEAKERS.map((v) => ({ value: v, label: v }))}
                selectedValue={s.speaker}
                onSelect={s.setSpeaker}
                disabled={!external}
              />
            )}
          </div>
          <div className="flex flex-col gap-1.5">
            <label className={fieldLabel}>Pace</label>
            <Dropdown
              options={TEMPOS.map((t) => ({ value: String(t.value), label: t.label }))}
              selectedValue={String(s.tempo)}
              onSelect={(v) => s.setTempo(Number(v))}
            />
          </div>
          {external && (
            <div className="flex flex-col gap-1.5">
              <label className={fieldLabel}>Style</label>
              <Dropdown
                options={STYLES.map((v) => ({ value: v.value, label: v.label }))}
                selectedValue={s.style}
                onSelect={s.setStyle}
              />
            </div>
          )}
          {native && tts && (
            <button
              type="button"
              className="korero-btn"
              disabled={!!s.sampling}
              onClick={() => void play(tts.voice, voiceLabel)}
              data-testid="brief-preview-voice"
            >
              {s.sampling === tts.voice ? <Loader2 size={14} className="animate-spin" /> : <Play size={14} />}
              Preview voice
            </button>
          )}
        </div>
        {external && (
          <p className="text-xs text-text-subtle">
            Previews use the built-in voices; your own engine takes a minute or more to render anything.
          </p>
        )}
        {native && tts && (
          <div className="space-y-2">
            <button
              type="button"
              className={quietBtn}
              onClick={() => setShowGallery((v) => !v)}
              aria-expanded={showGallery}
            >
              <ChevronDown size={14} className={showGallery ? "rotate-180" : ""} /> Hear every voice
            </button>
            {showGallery && (
              <div className="grid gap-2 sm:grid-cols-2" data-testid="brief-voice-gallery">
                {tts.voices.map((v) => (
                  <div
                    key={v.id}
                    className={[
                      "flex items-center justify-between gap-2 rounded-lg border px-3 py-2 text-xs",
                      v.id === tts.voice ? "border-logo-primary/60 text-text" : "border-glass-border text-text-muted",
                    ].join(" ")}
                  >
                    <span>{v.label}</span>
                    <span className="flex items-center gap-2">
                      <button
                        type="button"
                        className={quietBtn}
                        disabled={!!s.sampling}
                        onClick={() => void play(v.id, v.label)}
                        aria-label={`Play ${v.label}`}
                      >
                        {s.sampling === v.id ? <Loader2 size={13} className="animate-spin" /> : <Play size={13} />}
                      </button>
                      {v.id !== tts.voice && (
                        <button type="button" className={quietBtn} onClick={() => chooseVoice(v.id)}>
                          Use
                        </button>
                      )}
                    </span>
                  </div>
                ))}
              </div>
            )}
          </div>
        )}
        {playingUrl && (
          <audio key={playingUrl} controls autoPlay src={playingUrl} className="w-full" data-testid="brief-voice-audio" />
        )}
      </section>

      {/* 4 · Spoken script */}
      {(s.transcript || s.drafting) && (
        <section className={card} data-testid="brief-script">
          <span className={stepLabel}>4 · Spoken script</span>
          <textarea
            value={s.transcript}
            aria-label="Spoken script"
            onChange={(e) => s.setTranscript(e.target.value)}
            rows={9}
            placeholder="The drafted script will appear here — edit freely before rendering…"
            className={inputClass}
          />
          <div className="flex flex-wrap items-center justify-between gap-3">
            <span className="kx-meta text-xs">
              {scriptCount.toLocaleString()} words · about {spokenMinutes(s.transcript)} min
              {external && scriptCount > MAX_BRIEF_WORDS ? ` · over your engine's ${MAX_BRIEF_WORDS}-word limit` : ""}
            </span>
            <button
              type="button"
              onClick={() => void s.renderAudio()}
              disabled={s.rendering || !s.transcript.trim() || !!blocked}
              title={blocked ?? undefined}
              className="korero-btn-primary"
            >
              {s.rendering ? <Loader2 size={14} className="animate-spin" /> : <Volume2 size={14} />}
              {s.rendering ? "Rendering…" : "Render audio"}
            </button>
          </div>
          {blocked && tts && (
            <p className="flex flex-wrap items-center gap-2 text-xs text-pill-warning" data-testid="render-blocked">
              <span>{blocked}</span>
              <button
                type="button"
                onClick={() => useNav.getState().go("models")}
                className="text-aurora-cyan underline-offset-2 hover:underline"
              >
                Set up a voice
              </button>
            </p>
          )}
          {s.rendering && (
            <p className="flex items-center gap-2 text-xs text-text-subtle">
              <Loader2 size={12} className="animate-spin" />{" "}
              {native
                ? "Reading it aloud on this computer. You can switch tabs; the audio is saved when it finishes."
                : "Rendering on-device - GPU-bound, this can take a few minutes. You can switch tabs; it keeps running and the audio is saved when it finishes."}
            </p>
          )}
        </section>
      )}

      {audioUrl && !s.rendering && (
        <div className="space-y-2 rounded-lg border border-glass-border bg-glass-surface-thin p-3">
          <div className="flex items-center gap-1.5 text-xs font-medium text-text-subtle">
            <Volume2 size={13} className="text-aurora-cyan" /> Your audio brief
          </div>
          <audio controls src={audioUrl} className="w-full" />
          <div className="flex items-center gap-3 text-xs text-text-muted">
            {s.audioPath && (
              <button
                type="button"
                onClick={() => void saveAudioBrief(s.audioPath as string)}
                className="inline-flex items-center gap-1 transition-colors hover:text-aurora-cyan"
                title="Save a copy of the audio brief"
              >
                <Download size={13} /> Download
              </button>
            )}
            {s.audioPath && (
              <button
                type="button"
                onClick={() =>
                  revealItemInDir(s.audioPath as string).catch(() => toast.error("Could not open the folder."))
                }
                className="inline-flex items-center gap-1 transition-colors hover:text-aurora-cyan"
                title="Open the folder where the audio is saved"
              >
                <FolderOpen size={13} /> Show in folder
              </button>
            )}
          </div>
        </div>
      )}

      {s.engineMissing && (
        <div className="space-y-1.5 rounded-lg border border-glass-border bg-glass-surface-thin p-3.5 text-xs leading-relaxed text-text-muted">
          <p className="font-medium text-text">No voice is set up yet</p>
          <p>
            Download a Kokoro voice model on the Speech models page, under Text-to-speech. Drafting scripts and
            everything else on this page work without it.
          </p>
          <button
            type="button"
            onClick={() => useNav.getState().go("models")}
            className="inline-flex items-center gap-1 text-aurora-cyan transition-colors hover:text-text"
          >
            Open Speech models
          </button>
        </div>
      )}
    </div>
  );
};
