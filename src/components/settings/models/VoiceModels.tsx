/* eslint-disable i18next/no-literal-string */
import React, { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { convertFileSrc } from "@tauri-apps/api/core";
import { open as openFileDialog } from "@tauri-apps/plugin-dialog";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { toast } from "sonner";
import {
  AudioLines,
  CheckCircle2,
  AlertTriangle,
  Loader2,
  FolderOpen,
  Download,
  Trash2,
  Play,
  ChevronDown,
} from "lucide-react";
import { Dropdown } from "@/components/ui/Dropdown";
import { commands, type TtsStatus, type VoiceModelStatus } from "@/bindings";
import { useTtsStore } from "@/stores/ttsStore";

/**
 * Kōrero 1.54 (D-017): the voices that read audio briefs, on this computer.
 *
 * Kokoro voice models download here like the speech models (pinned files, each
 * checked by size and SHA-256). The external Qwen3-TTS engine folder stays under
 * "Your own voice engine" for anyone who built it.
 */

const ENGINE_OPTIONS = [
  { value: "auto", label: "Automatic (a downloaded voice model first)" },
  { value: "kokoro", label: "Kokoro voice model (built in)" },
  { value: "external", label: "My own voice engine (advanced)" },
];

type Progress = { model_id: string; done: number; total: number };

export const VoiceModels: React.FC = () => {
  const { status, refresh, setStatus } = useTtsStore();
  const [progress, setProgress] = useState<Progress | null>(null);
  const [downloading, setDownloading] = useState<string | null>(null);
  const [previewing, setPreviewing] = useState(false);
  const [previewUrl, setPreviewUrl] = useState<string | null>(null);
  const [showExternal, setShowExternal] = useState(false);

  useEffect(() => {
    void refresh();
    const un = listen<Progress>("tts-download-progress", (e) => setProgress(e.payload));
    return () => {
      void un.then((f) => f());
    };
  }, [refresh]);

  const apply = (r: { status: "ok"; data: TtsStatus } | { status: "error"; error: string }) => {
    if (r.status === "ok") setStatus(r.data);
    else toast.error(String(r.error));
  };

  const download = async (m: VoiceModelStatus) => {
    setDownloading(m.id);
    setProgress({ model_id: m.id, done: 0, total: m.size_mb * 1_000_000 });
    try {
      const r = await commands.ttsDownloadModel(m.id);
      apply(r);
      if (r.status === "ok") toast.success(`${m.name} is ready.`);
    } finally {
      setDownloading(null);
      setProgress(null);
    }
  };

  const use = async (m: VoiceModelStatus) => {
    apply(await commands.ttsSetChoice(status?.preference === "external" ? "kokoro" : null, m.id, null));
  };

  const remove = async (m: VoiceModelStatus) => {
    apply(await commands.ttsDeleteModel(m.id));
  };

  const preview = async () => {
    if (!status) return;
    setPreviewing(true);
    setPreviewUrl(null);
    try {
      const r = await commands.ttsPreview(status.voice, null);
      if (r.status !== "ok") throw new Error(r.error);
      setPreviewUrl(convertFileSrc(r.data.path, "asset"));
      toast.message(
        `Rendered ${(r.data.audio_ms / 1000).toFixed(1)} s of speech in ${(r.data.total_ms / 1000).toFixed(1)} s.`,
      );
    } catch (e) {
      toast.error(`Preview failed: ${e instanceof Error ? e.message : String(e)}`);
    } finally {
      setPreviewing(false);
    }
  };

  const chooseFolder = async () => {
    const picked = await openFileDialog({
      directory: true,
      title: "Choose the voice engine folder (it holds audio_brief.py)",
    });
    if (!picked || Array.isArray(picked)) return;
    const r = await commands.setTtsEngineDir(picked);
    if (r.status !== "ok") {
      toast.error(String(r.error));
      return;
    }
    await refresh();
  };

  const anyDownloaded = status?.models.some((m) => m.downloaded) ?? false;
  const activeModel = status?.models.find((m) => m.active);
  const voiceLabel = status?.voices.find((v) => v.id === status.voice)?.label ?? status?.voice;

  return (
    <section className="space-y-3 pt-2" data-testid="voice-models">
      <div className="flex items-center gap-2">
        <AudioLines className="h-4 w-4 text-aurora-cyan" />
        <h2 className="text-sm font-semibold text-text">Text-to-speech (audio briefs)</h2>
      </div>
      <p className="text-sm leading-relaxed text-text-muted">
        A voice model reads your notes and briefs aloud on this computer, with nothing sent anywhere
        except the one-off download of the model. Drafting a brief's script uses your AI clean-up service.
      </p>

      {!status ? (
        <div className="flex items-center gap-2 text-sm text-text-subtle">
          <Loader2 className="h-4 w-4 animate-spin" /> Checking voices…
        </div>
      ) : status.ready ? (
        <div className="flex items-center gap-2 text-sm text-pill-positive" data-testid="tts-ready">
          <CheckCircle2 className="h-4 w-4" />
          <span>
            {status.engine === "kokoro"
              ? `Audio briefs use ${activeModel?.name ?? "Kokoro"}, voice ${voiceLabel}.`
              : "Audio briefs use your own voice engine."}
          </span>
        </div>
      ) : (
        <div className="flex items-start gap-2 text-sm text-pill-warning" data-testid="tts-not-ready">
          <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0" />
          <span>{status.reason}</span>
        </div>
      )}

      {status && (
        <div className="grid gap-3">
          {status.models.map((m) => {
            const busy = downloading === m.id;
            const pct =
              busy && progress && progress.model_id === m.id && progress.total > 0
                ? Math.min(100, Math.round((progress.done / progress.total) * 100))
                : 0;
            return (
              <div
                key={m.id}
                data-testid={`voice-model-${m.id}`}
                className={[
                  "flex flex-col gap-2 px-5 py-4 text-left",
                  m.active ? "glass-card-selected" : "glass-card-thin",
                  m.downloaded && !m.active ? "glass-card-interactive" : "",
                  m.active ? "glass-card-interactive" : "",
                ].join(" ")}
              >
                <div className="flex items-center justify-between gap-3">
                  <div className="min-w-0">
                    <div className="flex flex-wrap items-center gap-2">
                      <h3 className="text-base font-semibold text-text">{m.name}</h3>
                      {m.active && (
                        <span className="rounded-full bg-logo-primary/15 px-2 py-0.5 text-xs font-medium text-logo-primary">
                          Active
                        </span>
                      )}
                    </div>
                    <p className="text-sm text-text/60">{m.description}</p>
                  </div>
                  <span className="shrink-0 text-xs text-text/50">{m.size_mb} MB</span>
                </div>
                {busy ? (
                  <div className="flex items-center gap-3">
                    <div className="h-1.5 flex-1 overflow-hidden rounded-full bg-mid-gray/20">
                      <div className="h-full rounded-full bg-logo-primary" style={{ width: `${pct}%` }} />
                    </div>
                    <span className="w-24 text-end text-xs text-text/60">Downloading {pct}%</span>
                  </div>
                ) : (
                  <div className="flex flex-wrap gap-2">
                    {!m.downloaded && (
                      <button
                        type="button"
                        className="kx-btn kx-btn-primary kx-btn-sm"
                        disabled={!!downloading}
                        onClick={() => void download(m)}
                      >
                        <Download size={13} /> Download
                      </button>
                    )}
                    {m.downloaded && !m.active && (
                      <button type="button" className="kx-btn kx-btn-quiet kx-btn-sm" onClick={() => void use(m)}>
                        Use this model
                      </button>
                    )}
                    {m.downloaded && (
                      <button
                        type="button"
                        className="kx-btn kx-btn-ghost kx-btn-sm"
                        disabled={!!downloading}
                        title={downloading ? "Wait for the download to finish" : undefined}
                        onClick={() => void remove(m)}
                      >
                        <Trash2 size={13} /> Delete
                      </button>
                    )}
                  </div>
                )}
              </div>
            );
          })}
        </div>
      )}

      {status && anyDownloaded && (
        <div className="flex flex-wrap items-end gap-3 rounded-xl border border-glass-border bg-glass-surface-thin p-4">
          <div className="flex flex-col gap-1.5">
            <label className="text-xs font-medium text-text-subtle">Voice</label>
            <Dropdown
              options={status.voices.map((v) => ({ value: v.id, label: v.label }))}
              selectedValue={status.voice}
              onSelect={(v) => void commands.ttsSetChoice(null, null, v).then(apply)}
            />
          </div>
          <button
            type="button"
            className="kx-btn kx-btn-quiet kx-btn-sm"
            disabled={previewing || status.engine !== "kokoro"}
            onClick={() => void preview()}
            data-testid="tts-preview"
          >
            {previewing ? <Loader2 size={13} className="animate-spin" /> : <Play size={13} />} Preview
          </button>
          {previewUrl && <audio controls autoPlay src={previewUrl} className="w-full" />}
        </div>
      )}

      {status && (
        <div className="space-y-3 rounded-xl border border-glass-border bg-glass-surface-thin p-4 text-sm text-text-muted">
          <div className="flex flex-col gap-1.5">
            <label className="text-xs font-medium text-text-subtle">Which voice reads audio briefs</label>
            <Dropdown
              options={ENGINE_OPTIONS}
              selectedValue={status.preference}
              onSelect={(v) => void commands.ttsSetChoice(v, null, null).then(apply)}
            />
          </div>
          <button
            type="button"
            className="inline-flex items-center gap-1.5 text-xs text-text-muted transition-colors hover:text-aurora-cyan"
            onClick={() => setShowExternal((s) => !s)}
            aria-expanded={showExternal}
          >
            <ChevronDown size={14} className={showExternal ? "rotate-180" : ""} /> Your own voice engine (advanced)
          </button>
          {showExternal && (
            <div className="space-y-2">
              <p>
                For a Qwen3-TTS engine you have built yourself: choose the folder that holds{" "}
                <span className="font-mono text-xs">audio_brief.py</span>. It needs a graphics card and
                ffmpeg, and reads up to about 330 words at a time.
              </p>
              {status.external_ready ? (
                <div className="flex items-center gap-2 text-pill-positive">
                  <CheckCircle2 className="h-4 w-4" /> Engine found
                </div>
              ) : (
                <div className="flex items-start gap-2 text-pill-warning">
                  <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0" />
                  <span>{status.external_reason}</span>
                </div>
              )}
              {status.external_path && (
                <p className="break-all font-mono text-xs text-text-subtle">{status.external_path}</p>
              )}
              <div className="flex flex-wrap gap-2">
                {status.external_path && (
                  <button
                    type="button"
                    onClick={() => revealItemInDir(status.external_path as string).catch(() => {})}
                    className="kx-btn kx-btn-quiet kx-btn-sm"
                  >
                    <FolderOpen size={13} /> Open engine folder
                  </button>
                )}
                <button type="button" onClick={() => void chooseFolder()} className="kx-btn kx-btn-quiet kx-btn-sm">
                  {status.external_path ? "Change folder…" : "Choose folder…"}
                </button>
              </div>
            </div>
          )}
        </div>
      )}
    </section>
  );
};
