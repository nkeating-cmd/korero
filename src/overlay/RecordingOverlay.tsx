import { emit, listen } from "@tauri-apps/api/event";
import React, { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Mic, Cpu, Loader2, X, Lock, ClipboardCheck, TriangleAlert, Clock, Undo2, Check } from "lucide-react";
import "./RecordingOverlay.css";
import { commands } from "@/bindings";
import i18n, { syncLanguageFromSettings } from "@/i18n";
import { getLanguageDirection } from "@/lib/utils/rtl";
import { ErrorBoundary } from "@/components/ErrorBoundary";
import { barScales, HANDS_FREE_BARS, smoothLevels } from "./pillLevels";

// Kōrero (v1.8.0): added "recording-latched" for double-tap latch mode.
// In this state the overlay shows the same bars/mic layout as "recording" but
// with an amber/orange colour scheme (see RecordingOverlay.css).
// Kōrero 1.42: three short notices (see overlay.rs `show_overlay_notice`).
// The pill is the one part of Kōrero you see while dictating, so problems
// show here, not only as a toast in a main window hidden in the tray.
/** Kōrero 1.59: notices that are one warning line (kind to text). */
const PLAIN_NOTICES = {
  "notice-failed-saved": "overlay.failedSaved",
  "notice-failed": "overlay.failed",
  "notice-no-speech": "overlay.noSpeech",
  "notice-mic-lost": "overlay.micLost",
  "notice-in-meeting": "overlay.inMeeting",
  "notice-late-copied": "overlay.lateCopied",
  "notice-no-start": "overlay.noStart",
  "notice-note-recording": "overlay.noteRecording",
} as const;
const plainNotice = (s: OverlayState): string | undefined => (PLAIN_NOTICES as Record<string, string>)[s];

type OverlayState =
  | "recording"
  | "recording-latched"
  | "transcribing"
  | "processing"
  | "notice-paste-copied"
  | "notice-no-mic"
  | "notice-mic-denied"
  // Kōrero 1.45.1 (D-010): the clean-up outlasted the cursor wait, so the words
  // went in as spoken; the clean-up carries on and, if it succeeds, is filed on
  // the dictation's History entry. Says only what is true when it shows.
  | "notice-cleanup-late"
  // Kōrero 1.60: cancelled, with ten seconds to change your mind.
  | "notice-cancelled"
  // Kōrero 1.61: the words are in; a tick and the word count, under a second.
  | "done"
  // Kōrero 1.59: a dictation that gave no text always says why.
  | keyof typeof PLAIN_NOTICES;

const isRecordingState = (s: OverlayState) => s === "recording" || s === "recording-latched";

const fmtClock = (sec: number) => {
  const s = Math.max(0, Math.floor(sec));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const r = String(s % 60).padStart(2, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${r}` : `${m}:${r}`;
};

/**
 * Kōrero recording overlay (the dictation pill).
 *
 * Kōrero 1.42 (C1 on the design canvas): the pill uses the app's palette and
 * says more about itself — an NZ badge while listening when New Zealand
 * English is on, a clock and a real Stop when hands-free, the prompt's name
 * while cleaning up, and short notices when a paste falls back to the
 * clipboard or there is no microphone (with a Fix button).
 *
 * Bar heights (scaleY), unchanged since v1.2.0 and now in ./pillLevels.ts:
 * the RAF loop draws max(idle wave, sound) each frame, so the bars breathe
 * gently in a silent room and the sound rides on top. Kōrero 1.61: drawn
 * straight onto the bar elements, and only once the microphone is live.
 */
const RecordingOverlay: React.FC = () => {
  const { t } = useTranslation();
  const [isVisible, setIsVisible] = useState(false);
  const [state, setState] = useState<OverlayState>("recording");
  // Kōrero 1.61: the RAF loop writes each bar's height straight onto its
  // element (scaleY 0.12–1.0), instead of a React render 60 times a second.
  const barsRef = useRef<HTMLDivElement | null>(null);
  const smoothedLevelsRef = useRef<number[]>(Array(16).fill(0));
  // Kōrero 1.61 (B-160-01): the microphone is sending sound for this dictation.
  // Until then the pill says "Starting…" rather than showing bars, so it never
  // looks as if it is listening before it is.
  const [live, setLive] = useState(false);
  const liveRef = useRef(false);
  // Kōrero 1.61: the speech model is still loading, so "Getting ready…".
  const [modelLoading, setModelLoading] = useState(false);
  // Kōrero 1.61: how many words went in, for the tick.
  const [words, setWords] = useState(0);
  const animFrameRef = useRef<number | null>(null);
  const animStartRef = useRef<number | null>(null);
  const direction = getLanguageDirection(i18n.language);
  // Kōrero 1.42: what the pill says about itself.
  const [nz, setNz] = useState(false);
  const [promptName, setPromptName] = useState<string | null>(null);
  // Kōrero 1.60: named for a few seconds when the chosen microphone is missing.
  const [micName, setMicName] = useState<string | null>(null);
  const startedAtRef = useRef<number | null>(null);
  const visibleRef = useRef(false);
  const stateRef = useRef<OverlayState>("recording");
  const [, setTick] = useState(0);

  // Settings are read when the pill appears, so the NZ badge is never stale:
  // a change in the main window shows next time.
  const readSettings = async () => {
    try {
      const res = await commands.getAppSettings();
      if (res.status !== "ok") return;
      const st = res.data;
      setNz((st.selected_language ?? "").toLowerCase() === "en-nz");
    } catch {
      /* keep what we had */
    }
  };

  // ── Event listeners ────────────────────────────────────────────────────────
  useEffect(() => {
    // Kōrero (v1.20.0): register listeners robustly. The previous version
    // returned the cleanup FROM the async setup(), so useEffect received a
    // Promise (never a function) and the unlisten handlers were never called.
    // Harmless at runtime (the overlay window lives for the app's lifetime),
    // but it stacked DUPLICATE listeners on every HMR reload during
    // `tauri dev`, double-driving state. Now: collect the unlisten fns and
    // tear them down synchronously, with a `cancelled` guard for the case
    // where the effect is torn down before registration completes.
    let cancelled = false;
    const unlisteners: Array<() => void> = [];
    void (async () => {
      const off = await Promise.all([
        listen("show-overlay", async (event) => {
          const next = event.payload as OverlayState;
          // A new dictation starts the clock; going hands-free keeps it.
          const fresh =
            (next === "recording" && (!visibleRef.current || !isRecordingState(stateRef.current))) ||
            (next === "recording-latched" && startedAtRef.current === null);
          if (fresh) {
            startedAtRef.current = Date.now();
            liveRef.current = false;
            setLive(false);
          }
          stateRef.current = next;
          visibleRef.current = true;
          setState(next);
          setIsVisible(true);
          await Promise.all([syncLanguageFromSettings(), readSettings()]);
        }),
        // The prompt's name comes from Rust, which resolves per-app routing,
        // so the pill names the prompt actually being used.
        listen<string | null>("overlay-prompt", (event) => {
          setPromptName(event.payload?.trim() || null);
        }),
        listen<string>("overlay-microphone", (event) => {
          // Windows says "Microphone (BRIO)": the part in brackets tells them apart.
          setMicName(/\((.+)\)\s*$/.exec(event.payload)?.[1] ?? event.payload);
        }),
        // Kōrero 1.61: sent just before "transcribing".
        listen<boolean>("overlay-model-loading", (event) => {
          setModelLoading(event.payload === true);
        }),
        listen<{ event_type?: string }>("model-state-changed", (event) => {
          const kind = event.payload?.event_type;
          if (kind === "loading_completed" || kind === "loading_failed") setModelLoading(false);
        }),
        listen<number>("overlay-words", (event) => {
          setWords(Number(event.payload) || 0);
        }),
        listen("hide-overlay", () => {
          setMicName(null);
          setModelLoading(false);
          liveRef.current = false;
          setLive(false);
          visibleRef.current = false;
          startedAtRef.current = null;
          setIsVisible(false);
        }),
        // The RAF loop draws the bars, so the idle wave and the sound merge in
        // one place. Here we only update the smoothed levels. Kōrero 1.61: the
        // backend sends these only while recording, so the first one means the
        // microphone is working for this dictation.
        listen<number[]>("mic-level", (event) => {
          smoothedLevelsRef.current = smoothLevels(smoothedLevelsRef.current, event.payload ?? []);
          if (!liveRef.current && isRecordingState(stateRef.current)) {
            liveRef.current = true;
            setLive(true);
          }
        }),
      ]);
      if (cancelled) {
        off.forEach((u) => u());
        return;
      }
      unlisteners.push(...off);
    })();
    return () => {
      cancelled = true;
      unlisteners.forEach((u) => u());
    };
  }, []);

  useEffect(() => {
    if (!micName) return;
    const t = window.setTimeout(() => setMicName(null), 5000);
    return () => window.clearTimeout(t);
  }, [micName]);

  // The hands-free clock ticks once a second while it is showing.
  useEffect(() => {
    if (state !== "recording-latched" || !isVisible) return;
    const t = window.setInterval(() => setTick((n) => n + 1), 1000);
    return () => window.clearInterval(t);
  }, [state, isVisible]);

  const fix = () => {
    void commands.showMainWindowCommand().catch(() => {});
    void emit("korero://open-section", "general").catch(() => {});
    setIsVisible(false);
  };

  // ── RAF animation loop ──────────────────────────────────────────────────────
  // Active only while recording, visible and live. Drives a gentle staggered
  // sine wave across the bars as a minimum floor; the sound rides on top.
  // Kōrero 1.61: it runs hands-free too (five bars beside the clock), and
  // writes each bar's transform directly rather than through React state.
  useEffect(() => {
    if (!isRecordingState(state) || !isVisible || !live) {
      if (animFrameRef.current !== null) {
        cancelAnimationFrame(animFrameRef.current);
        animFrameRef.current = null;
      }
      // Reset smoothed levels so the next recording starts clean
      if (!isRecordingState(state) || !isVisible) smoothedLevelsRef.current = Array(16).fill(0);
      return;
    }

    animStartRef.current = null;

    const tick = (now: number) => {
      if (animStartRef.current === null) animStartRef.current = now;
      const t = (now - animStartRef.current) / 1000; // elapsed seconds
      const scales = barScales(smoothedLevelsRef.current, t);
      const bars = barsRef.current?.children;
      if (bars) {
        for (let k = 0; k < bars.length; k++) {
          const el = bars[k] as HTMLElement;
          const v = scales[Number(el.dataset.i)] ?? 0.15;
          el.style.transform = `scaleY(${v.toFixed(3)})`;
          el.style.opacity = String(Math.max(0.4, Math.min(1, v * 1.6)));
        }
      }
      animFrameRef.current = requestAnimationFrame(tick);
    };

    animFrameRef.current = requestAnimationFrame(tick);

    return () => {
      if (animFrameRef.current !== null) {
        cancelAnimationFrame(animFrameRef.current);
        animFrameRef.current = null;
      }
    };
  }, [state, isVisible, live]);

  // ── Render ──────────────────────────────────────────────────────────────────
  // Kōrero 1.42: three cells, as since v1.3.0 (left | middle | right), with
  // the right cell sized to its content for the states that carry a text
  // button (hands-free Stop, Fix). See RecordingOverlay.css for the geometry
  // contract; nothing here may make the pill wider than its 280px max.
  //
  //   recording          mic        | bars + NZ badge           | cancel
  //   recording-latched  lock       | bars + "Hands-free · 3:12" | Stop, cancel
  //     (1.61: both say "Starting…" until the microphone sends its first sound)
  //   transcribing       —          | icon + "Transcribing…"    | —
  //     (1.61: "Getting ready…" while the speech model is still loading)
  //   done (1.61)        tick       | "42 words", under a second | —
  //   processing         —          | icon + "Cleaning up · X"  | —
  //   notice-paste-…     clipboard  | "Couldn't paste · copied" | —
  //   notice-no-mic      warning    | "No microphone found"     | Fix
  //   notice-mic-denied  warning    | "Microphone is blocked"   | Fix
  //   notice-cleanup-late clock     | "Pasted as spoken · clean-up continues" | —
  //   notice-cancelled   undo       | "Dictation cancelled"     | Undo
  //   PLAIN_NOTICES      warning    | one line, see above      | Fix for a lost mic
  const elapsed = startedAtRef.current ? (Date.now() - startedAtRef.current) / 1000 : 0;
  const notice = state.startsWith("notice-");
  const cleaningLabel = promptName
    ? `${t("overlay.cleaningUp")} · ${promptName.length > 24 ? `${promptName.slice(0, 23)}…` : promptName}`
    : t("overlay.processing");

  return (
    <div
      dir={direction}
      className={`korero-overlay ${isVisible ? "fade-in" : ""}`}
      data-state={state}
      role={notice || state === "done" ? "status" : undefined}
    >
      <div className="overlay-left">
        {state === "recording" && (
          <div className="mic-wrap">
            <span className="mic-pulse" aria-hidden="true" />
            <Mic className="state-icon mic-icon" size={15} strokeWidth={2.2} />
          </div>
        )}
        {state === "recording-latched" && (
          <Lock className="state-icon lock-icon" size={15} strokeWidth={2.2} aria-hidden="true" />
        )}
        {state === "done" && <Check className="state-icon done-icon" size={15} strokeWidth={2.6} aria-hidden="true" />}
        {state === "notice-paste-copied" && (
          <ClipboardCheck className="state-icon notice-icon" size={15} strokeWidth={2} aria-hidden="true" />
        )}
        {(state === "notice-no-mic" || state === "notice-mic-denied" || plainNotice(state)) && (
          <TriangleAlert className="state-icon notice-icon" size={15} strokeWidth={2} aria-hidden="true" />
        )}
        {state === "notice-cancelled" && (
          <Undo2 className="state-icon" size={15} strokeWidth={2} aria-hidden="true" />
        )}
        {state === "notice-cleanup-late" && (
          <Clock className="state-icon notice-icon" size={15} strokeWidth={2} aria-hidden="true" />
        )}
      </div>

      <div className="overlay-middle">
        {isRecordingState(state) && micName && (
          <span className="pill-label notice-label" role="status">
            {t("overlay.usingMicrophone", { name: micName })}
          </span>
        )}
        {isRecordingState(state) && !micName && !live && (
          <span className="pill-label starting-label">{t("overlay.starting")}</span>
        )}
        {state === "recording" && !micName && live && (
          <>
            <div className="bars-container" ref={barsRef} aria-hidden="true">
              {Array.from({ length: 9 }, (_, i) => (
                <div key={i} className="bar" data-i={i} />
              ))}
            </div>
            {nz && (
              <span className="nz-badge" title={t("overlay.nzBadge")} aria-label={t("overlay.nzBadge")}>
                NZ
              </span>
            )}
          </>
        )}
        {state === "recording-latched" && !micName && live && (
          <>
            <div className="bars-container bars-small" ref={barsRef} aria-hidden="true">
              {HANDS_FREE_BARS.map((i) => (
                <div key={i} className="bar" data-i={i} />
              ))}
            </div>
            {/* The clock never shrinks; past an hour the word gives way first. */}
            <span className="pill-label hands-free-label">
              <span className="hands-free-word">{t("overlay.handsFree")} ·</span>
              <span className="pill-clock">{fmtClock(elapsed)}</span>
            </span>
          </>
        )}
        {(state === "transcribing" || state === "processing") && (
          <div className="overlay-shimmer-group">
            {state === "transcribing" ? (
              <Cpu className="state-icon transcribe-icon" size={15} strokeWidth={2.0} />
            ) : (
              <Loader2 className="state-icon spin-icon" size={15} strokeWidth={2.2} />
            )}
            <span className="shimmer-text">
              {state === "transcribing"
                ? t(modelLoading ? "overlay.gettingReady" : "overlay.transcribing")
                : cleaningLabel}
            </span>
          </div>
        )}
        {state === "notice-paste-copied" && <span className="pill-label notice-label">{t("overlay.pasteCopied")}</span>}
        {state === "notice-no-mic" && <span className="pill-label notice-label">{t("overlay.noMic")}</span>}
        {state === "notice-mic-denied" && <span className="pill-label notice-label">{t("overlay.micBlocked")}</span>}
        {state === "notice-cleanup-late" && (
          <span className="pill-label notice-label">{t("overlay.cleanupLate")}</span>
        )}
        {state === "notice-cancelled" && <span className="pill-label">{t("overlay.cancelled")}</span>}
        {state === "done" && <span className="pill-label done-label">{t("overlay.words", { count: words })}</span>}
        {plainNotice(state) && <span className="pill-label notice-label">{t(plainNotice(state)!)}</span>}
      </div>

      <div className="overlay-right">
        {state === "recording-latched" && (
          <button
            type="button"
            className="pill-text-button"
            onClick={() => commands.finishActiveRecording()}
            aria-label={t("overlay.stopAndTranscribe")}
            title={t("overlay.stopAndTranscribe")}
          >
            {t("overlay.stop")}
          </button>
        )}
        {isRecordingState(state) && (
          <button
            type="button"
            className="cancel-button"
            onClick={() => commands.cancelOperation()}
            aria-label={t("overlay.cancel")}
            title={t("overlay.cancel")}
          >
            <X size={13} strokeWidth={2.6} />
          </button>
        )}
        {state === "notice-cancelled" && (
          <button
            type="button"
            className="pill-text-button"
            onClick={() => commands.undoCancelDictation()}
            title={t("overlay.undoHint")}
          >
            {t("overlay.undo")}
          </button>
        )}
        {(state === "notice-no-mic" || state === "notice-mic-denied" || state === "notice-mic-lost" || state === "notice-no-start") && (
          <button type="button" className="pill-text-button pill-fix" onClick={fix} title={t("overlay.fixHint")}>
            {t("overlay.fix")}
          </button>
        )}
      </div>
    </div>
  );
};

// Kōrero (v1.7.0 B4 / v1.8.0): wrap in ErrorBoundary so a render crash in the overlay
// shows a minimal fallback rather than freezing the transparent overlay window.
// The overlay fallback is intentionally empty — an invisible frozen overlay is
// less disruptive to the user than an error card floating over their work.
function OverlayRoot() {
  return (
    <ErrorBoundary fallback={null}>
      <RecordingOverlay />
    </ErrorBoundary>
  );
}

export default OverlayRoot;
