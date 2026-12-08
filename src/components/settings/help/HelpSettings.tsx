/* eslint-disable i18next/no-literal-string */
import React, { useEffect, useState } from "react";
import { toast } from "sonner";
import { SettingsGroup } from "../../ui/SettingsGroup";
import { SettingContainer } from "../../ui/SettingContainer";
import { ToggleSwitch } from "../../ui/ToggleSwitch";
import { Button } from "../../ui/Button";
import { LogLevelSelector, LogDirectory } from "../debug";
import { useSettings } from "../../../hooks/useSettings";
import { commands } from "../../../bindings";

/**
 * Kōrero fork (v1.12.0): Help & Guide page.
 *
 * Kōrero 1.42: shown with About as the "Help & about" page. Plain-English guidance on
 * how to use Kōrero — the transcription model and its load/unload behaviour,
 * shortcuts, post-processing, troubleshooting — plus a Diagnostics block that
 * surfaces the log-level selector + log folder (previously buried in the Debug
 * section behind debug_mode) so a normal user can raise logging when reporting
 * an issue. Crash-report controls slot into Diagnostics once the panic-hook
 * backend lands.
 *
 * Guidance text is intentionally literal (not i18n) — it is fork-specific and
 * would bloat the locale files; the file-level eslint-disable above covers it.
 */

/** One guidance entry: a heading and a short body, divider-separated by the group. */
const Guide: React.FC<{ title: string; children: React.ReactNode }> = ({
  title,
  children,
}) => (
  <div className="px-4 py-3 space-y-1">
    <h3 className="text-sm font-medium text-text">{title}</h3>
    <div className="text-sm text-text-muted leading-relaxed space-y-1.5">
      {children}
    </div>
  </div>
);

/** Accent callout used for the fixed-bug note and caveats. */
const Callout: React.FC<{
  tone?: "info" | "warning" | "positive";
  children: React.ReactNode;
}> = ({ tone = "info", children }) => {
  const border =
    tone === "warning"
      ? "border-pill-warning"
      : tone === "positive"
        ? "border-pill-positive"
        : "border-aurora-cyan";
  return (
    <div
      className={`mt-2 rounded-r-lg border-l-2 ${border} bg-glass-surface-thin px-3 py-2 text-sm text-text-muted`}
    >
      {children}
    </div>
  );
};

export const HelpSettings: React.FC = () => {
  const { settings } = useSettings();
  const [saveCrash, setSaveCrash] = useState(true);
  // Kōrero (v1.18.1): routing-spike button state
  const [windowSpikeBusy, setWindowSpikeBusy] = useState(false);
  const [windowSpikeResult, setWindowSpikeResult] = useState("");

  useEffect(() => {
    if (settings) setSaveCrash(settings.save_crash_reports ?? true);
  }, [settings?.save_crash_reports]);

  const onToggleCrash = async (value: boolean) => {
    setSaveCrash(value);
    try {
      await commands.setSaveCrashReports(value);
    } catch (e) {
      toast.error(`Could not update crash report setting: ${String(e)}`);
    }
  };

  const openCrashFolder = async () => {
    try {
      await commands.openCrashReportsDir();
    } catch (e) {
      toast.error(`Could not open crash reports folder: ${String(e)}`);
    }
  };

  return (
    <div className="max-w-3xl w-full mx-auto space-y-6">
      <div>
        <h1 className="kx-title">Help &amp; about</h1>
        <p className="kx-meta mt-1">
          How Kōrero works, how to drive it from the keyboard, and what to do
          when something misbehaves.
        </p>
      </div>

      <SettingsGroup title="Getting started">
        <Guide title="The basic loop">
          <p>
            Kōrero turns speech into text, fully on your machine. Press your
            dictate shortcut, speak, then release — Kōrero transcribes your
            audio and types the result straight into whatever app holds your
            cursor. No audio or text leaves your computer.
          </p>
        </Guide>
        <Guide title="Where the controls live">
          <p>
            Today is the home page: start a meeting, a note or an import, see
            what is running, and check Kōrero is ready. Under Set up: Dictation
            &amp; sound (shortcuts, microphone, sounds), Speech models, AI
            clean-up &amp; notes (prompts and provider) and Advanced. Dictation
            history keeps past dictations.
          </p>
        </Guide>
        <Guide title="Find anything: Ctrl K">
          <p>
            Ctrl K searches your meetings (transcripts and notes), notes,
            dictations and settings at once, and runs common actions: record a
            meeting, flag a moment, new note, import audio. Macrons are
            optional: “whanau” finds “whānau”.
          </p>
        </Guide>
        <Guide title="Activity">
          <p>
            The Activity button (top right) lists what is running, what needs a
            look, and what finished this session. Work carries on when you
            change pages or close the window to the tray.
          </p>
        </Guide>
      </SettingsGroup>

      <SettingsGroup title="The transcription model">
        <Guide title="First use and downloads">
          <p>
            The speech model (Parakeet V3 by default) downloads once on first
            use — that single step needs internet. After it has downloaded,
            transcription is 100% on-device. Manage or switch models in
            Speech models.
          </p>
        </Guide>
        <Guide title="Loading and unloading">
          <p>
            For speed, the model is held in memory. Kōrero pre-warms it at
            startup and keeps it resident while you are working. To free memory
            it unloads the model after a period of inactivity.
          </p>
          <p>
            Set that window in Advanced → Model unload timeout.
            Never keeps the model resident for the fastest possible first word;
            Immediately frees memory after every dictation but adds a reload
            delay each time; the minute options sit in between.
          </p>
          <Callout tone="positive">
            After an unload, your next dictation reloads the model
            automatically — expect a brief pause on the first word, then normal
            speed.
          </Callout>
        </Guide>
      </SettingsGroup>

      <SettingsGroup title="Shortcuts">
        <Guide title="Push-to-talk or toggle">
          <p>
            In push-to-talk you hold the shortcut while speaking and release to
            finish. In toggle mode you tap once to start and tap again to stop.
            Choose the mode and set every binding in Dictation &amp; sound.
          </p>
        </Guide>
        <Guide title="Dictate">
          <p>
            Your main shortcut: speak, release, and the text is inserted at the
            cursor.
          </p>
        </Guide>
        <Guide title="Dictate and clean up">
          <p>
            A separate shortcut (Ctrl+Shift+Space by default) that transcribes
            and then runs your chosen post-processing prompt before inserting
            the result. It is only active while post-processing is turned on.
          </p>
        </Guide>
        <Guide title="Hands-free latch">
          <p>
            Double-tap the dictate shortcut to lock recording on for a long,
            hands-free dictation; a single tap stops it. Useful for notes and
            long passages where you do not want to hold a key. The pill shows
            “Locked on” with a clock, and its Stop button finishes the
            dictation.
          </p>
        </Guide>
        <Guide title="The dictation pill">
          <p>
            The pill near the bottom of the screen shows NZ while New Zealand
            English is on, and names the prompt while it cleans up. If a paste
            fails, the text goes to the clipboard and the pill says so; if
            there is no microphone, its Fix button opens Dictation &amp; sound.
          </p>
        </Guide>
        <Guide title="During a meeting">
          <p>
            Press F (or Flag moment) to mark something that matters; the notes
            give flagged moments their own lines. “Pop out the recorder” opens
            a small window that stays on top of your call, with Pause, Flag and
            Stop. Recording carries on whichever page you are on.
          </p>
        </Guide>
        <Guide title="Cancel">
          <p>
            Press Esc (or your cancel shortcut) while recording to discard the
            current capture without transcribing it.
          </p>
        </Guide>
      </SettingsGroup>

      <SettingsGroup title="Post-processing">
        <Guide title="What it does">
          <p>
            Post-processing runs your raw transcript through an AI prompt — to
            tidy it up, or reshape it into an email, a Slack or WhatsApp
            message, a meeting note, and so on.
          </p>
        </Guide>
        <Guide title="Turn it on">
          <p>
            Turn it on in AI clean-up &amp; notes, where you also manage the
            prompts and choose the provider (a local Ollama model keeps
            everything on this computer).
          </p>
        </Guide>
        <Guide title="Provider and API key">
          <p>
            A new install starts on Ollama (local), so nothing leaves this
            computer until you pick a cloud provider and paste its API key.
            Keys are stored in your operating system keychain, never written to
            disk in plain text.
          </p>
        </Guide>
        <Guide title="Using it">
          <p>
            Trigger it with the Dictate and clean up shortcut, or re-process a
            past entry from History. The active prompt is chosen in Post
            Process.
          </p>
        </Guide>
      </SettingsGroup>

      <SettingsGroup title="Getting the best accuracy">
        <Guide title="Pick the right model">
          <p>
            For everyday English the default Parakeet V3 is both the fastest and
            among the most accurate. It has no te reo Māori support at all — no
            macrons, no Māori vocabulary — so if you dictate te reo, or any other
            language, switch to a Whisper model (Large or Turbo) in Speech
            models. Whisper also applies your custom words at the moment of
            transcription, which Parakeet cannot do.
          </p>
        </Guide>
        <Guide title="Teach it your words">
          <p>
            Add names, jargon and te reo terms as custom words, and fix recurring
            mishears with Teach a correction. On Whisper models these bias the
            transcription as it happens; on Parakeet they are applied as an
            automatic correction afterwards. Either way, the more you teach it,
            the sharper it gets.
          </p>
        </Guide>
        <Guide title="Give it a clean signal">
          <p>
            Start speaking just after the start sound, keep a steady distance from
            the microphone, and prefer a quiet room. Kōrero already trims silence
            and lifts quiet audio automatically — but a good mic signal still
            matters most.
          </p>
          <Callout tone="info">
            Optional noise suppression (Advanced) can help in genuinely
            noisy spaces, but may slightly reduce accuracy in quiet ones — A/B test
            on your own microphone.
          </Callout>
        </Guide>
      </SettingsGroup>

      <SettingsGroup title="Meetings">
        <Guide title="Record a meeting">
          <p>
            Open Meetings and record to capture both sides of a conversation —
            your microphone and the system audio (a call, a video) — on your
            machine. Stop to get a transcript. Each meeting is saved with an
            automatic date-and-time title you can rename, and you can search
            across every meeting.
          </p>
        </Guide>
        <Guide title="Fix and teach words">
          <p>
            Select a mis-heard word in the transcript and choose Teach a
            correction to fix it everywhere and bias future transcriptions
            toward the right spelling. You can also hover any line and edit it
            directly for a one-off fix.
          </p>
        </Guide>
        <Guide title="Notes you can edit and refine">
          <p>
            Turn a transcript into tidy notes with post-processing, then edit
            the notes in place — or type feedback (for example "make it
            shorter" or "pull out the action items") and Refine to have the AI
            revise them. Undo restores the previous version.
          </p>
        </Guide>
      </SettingsGroup>

      <SettingsGroup title="Audio brief (text-to-speech)">
        <Guide title="Listen instead of read">
          <p>
            The Audio brief page turns a document, a meeting, or any text into a
            short spoken MP3. A model first drafts a script written for the ear;
            you edit it, then the on-device voice reads it aloud. Like
            everything else in Kōrero, it runs locally — nothing is uploaded.
          </p>
        </Guide>
        <Guide title="Voice, style and pace">
          <p>
            Choose a preset Voice, a delivery Style (for example warm,
            professional, or energetic), and a Pace. Pick the Default voice to
            use the engine's designed narrator, or one of the named speakers for
            a distinct timbre.
          </p>
        </Guide>
        <Guide title="Save and find your audio">
          <p>
            Once it has rendered you can play it, Download the MP3, or use Show
            in folder to open where it was saved.
          </p>
        </Guide>
        <Guide title="Setting up the voice engine">
          <p>
            The spoken-voice (text-to-speech) engine runs on-device and is set
            up separately from the app. If you see "voice engine not set up",
            install the local TTS engine — or point Kōrero at an existing one
            with the KORERO_TTS_DIR environment variable. Speech models
            shows whether the engine is detected.
          </p>
          <Callout tone="info">
            Speech-to-text works out of the box; the spoken audio-brief voice is
            an optional add-on you set up once.
          </Callout>
        </Guide>
      </SettingsGroup>

      <SettingsGroup title="Troubleshooting">
        <Guide title="A shortcut stopped responding">
          <p>
            A model-reload edge case could previously leave dictation stuck
            until you restarted the app. That is fixed in this version.
          </p>
          <Callout tone="info">
            If a shortcut ever stops responding: dictate once more (the model
            reloads itself). If it is still stuck, restart Kōrero, then turn on
            Trace logging below, reproduce the problem, and send the newest log
            file.
          </Callout>
        </Guide>
        <Guide title="Nothing was typed after I spoke">
          <p>
            Check that the correct input device is selected in Dictation
            &amp; sound, that you began speaking after the start sound, and that the
            target app had focus. Very short clips can produce no text.
          </p>
        </Guide>
        <Guide title="The model will not load, or the first word is slow">
          <p>
            The first dictation after launch — or after an idle unload — takes a
            moment while the model loads. Set Model unload timeout to Never to
            keep it resident. Also confirm the model finished downloading in
            Speech models.
          </p>
        </Guide>
        <Guide title="Microphone is blocked">
          <p>
            Grant microphone permission to Kōrero in Windows Settings. On a
            permission error Kōrero offers a direct link to the right settings
            page.
          </p>
        </Guide>
        <Guide title="Accuracy in noisy rooms">
          <p>
            Optional noise suppression (Advanced) can help in genuinely
            noisy spaces.
          </p>
          <Callout tone="warning">
            Front-end denoising can slightly reduce accuracy in quiet
            conditions, so it is off by default. A/B test on your own microphone
            before leaving it on.
          </Callout>
        </Guide>
      </SettingsGroup>

      <SettingsGroup
        title="Diagnostics and logs"
        description="Raise the detail, reproduce the issue, then open the log folder and share the newest file."
      >
        <LogLevelSelector grouped={true} />
        <LogDirectory grouped={true} />
        {/* Kōrero (v1.18.1): contextual-routing SPIKE — verdict decides
            whether v1.20 builds prompt auto-routing. 3 s delay so you can
            focus the window you want identified. */}
        <SettingContainer
          title="Detect active window (spike)"
          description="Click, then focus another app (Slack, Gmail, Word) within 3 seconds. If the reported title is right, prompt auto-routing is feasible."
          descriptionMode="inline"
          grouped={true}
        >
          <div className="flex items-center gap-3">
            <Button
              variant="secondary"
              size="md"
              disabled={windowSpikeBusy}
              onClick={() => {
                setWindowSpikeBusy(true);
                setWindowSpikeResult("Focus the target window now…");
                setTimeout(async () => {
                  try {
                    const r = await commands.getActiveWindowTitle();
                    setWindowSpikeResult(
                      r.status === "ok" ? `Detected: "${r.data}"` : `Failed: ${r.error}`,
                    );
                  } catch (e) {
                    setWindowSpikeResult(`Failed: ${String(e)}`);
                  } finally {
                    setWindowSpikeBusy(false);
                  }
                }, 3000);
              }}
            >
              {windowSpikeBusy ? "Waiting…" : "Detect in 3 s"}
            </Button>
            {windowSpikeResult && (
              <span className="text-xs text-text-muted break-all">
                {windowSpikeResult}
              </span>
            )}
          </div>
        </SettingContainer>
        <SettingContainer
          title="Save crash reports"
          description="On a fatal error, write a timestamped crash report with a backtrace to a folder you can open below. Panics are always written to the log regardless of this setting."
          descriptionMode="inline"
          grouped={true}
        >
          <ToggleSwitch
            checked={saveCrash}
            onChange={onToggleCrash}
            label="Save crash reports"
            description="Write a crash report file on a fatal error."
          />
        </SettingContainer>
        <SettingContainer
          title="Crash reports folder"
          description="Open the folder where saved crash reports are kept."
          descriptionMode="inline"
          grouped={true}
        >
          <Button variant="secondary" size="md" onClick={openCrashFolder}>
            Open folder
          </Button>
        </SettingContainer>
      </SettingsGroup>
    </div>
  );
};
