# Everything Kōrero does

The full feature list, grouped by area, with the version each feature arrived in. For a short overview see the [README](../README.md); for each release, see [Releases](https://github.com/nkeating-cmd/korero/releases).

Kōrero is built on [Handy](https://github.com/cjpais/Handy) by CJ Pais. This page lists what Kōrero adds.

## Since the trust release (v1.56–v1.61)

- **The first dictation after opening listens at once** (v1.61). The microphone no longer waits for the voice detector, which waits for the speech engine's first set-up (15 seconds or more on Windows); the detector checks what was heard when it is ready. Until then, quiet counts as silence, so a silent dictation leaves nothing in History.
- **The pill says what it is doing** (v1.61): _Starting…_ until the microphone's first sound, a live sound level beside "Hands-free", _Getting ready…_ while the speech model loads, and a short tick with the word count when the words land.
- **History by day, words first** (v1.61), under Today, Yesterday and their dates, with a _Play_ button for each dictation's recording.
- **A note's controls on one line** (v1.61): _Dictate_ (clean-up is in its menu), _Process note_, _Teach a correction_, _Copy_ and _Note settings_.
- **Advice on Speech models** (v1.61): a pick for everyday English (Cohere Transcribe 2 Nano) and one for te reo Māori (Whisper Turbo), with _Use_ or _Download_ beside each. _Use_ waits for a model that is still loading, and says why if it can't switch.
- **Lighter** (v1.61). Interface languages other than English, and the Meetings, Audio briefs and Speech models pages, load when first needed; the sound meter runs only while recording.
- **Undo a cancelled dictation** (v1.60), from the pill or the tray menu, for ten seconds. It is held in memory only and is gone when the next dictation starts.
- **Words that outlive their recording** (v1.60). History can keep the text for 30 days, 90 days, a year or until you delete it, and you can search all of it. Everything stays on the computer. If Kōrero ever had to set a damaged history aside, that file (`history.db.unreadable-…` in the app's data folder) still holds the old text until you delete it.
- **Note dictations are kept until they are written out** (v1.60). One that failed waits at the top of Notes.
- **The pill names a stand-in microphone** (v1.60) when the one you chose isn't connected, and says when a microphone doesn't start.
- **Quit asks during a meeting** (v1.60), from the tray menu only. Since 1.61, _Quit anyway_ finishes the recording files first, so their last seconds are kept.
- **Dictate while Kōrero is busy** (v1.59). A dictation made while a call is being rebuilt or a file is importing waits its turn and is then pasted. If it was ready late and you have moved to another window, the words are copied for you to paste, and the pill says so.
- **A microphone that disconnects doesn't lose your words** (v1.59). Kōrero finishes the dictation with what you had already said.
- **The pill says why a dictation gave no text** (v1.59): it failed and the audio is in History, no speech was heard, the microphone disconnected, or a meeting is being recorded.
- **Dated copies of your meeting library** (v1.59), one for each of the last 14 days you changed it. A blank or damaged library is reported and can be set aside, and a deleted meeting is removed from the copies too.
- **Meeting audio is kept until it is transcribed** (v1.59). After 30 days, only recordings whose meeting has a transcript are removed.
- **Choose and switch meeting devices** (v1.58). Pick the microphone and the call audio for a meeting before you start, or switch either one mid-meeting; the recording stays in time. If the device you chose disappears, Kōrero moves to the Windows default and says so. _Follow default_ follows Windows when its default changes.
- **"Ollama can't see its models"** (v1.58). When Ollama lists no models at all, usually because an update moved its model folder, Kōrero says so and links to [how to fix it](ollama-model-folder.md), instead of reporting each model as missing. A single missing model offers _Download it_ or _Choose another_.
- **Install now waits for a meeting** (v1.58). The update button holds off while a meeting is recording, and says why.
- **Lighter when idle** (v1.57). The neon rim rests after two turns, so the open window uses a fraction of the processor it did; model downloads are checked as they arrive.
- **Safer with your text** (v1.57). Local AI servers are checked to be running under your own account; pasted text stays out of Windows Clipboard History; recordings are always new files; cancelled downloads stop straight away.
- **Cohere Transcribe 2 and Transcribe 2 Nano** (v1.56). Two new local speech models on the processor; Nano is the faster of the two, the full model the most accurate on general English.
- **Appearance** (v1.56). Light, dark or System; seven backgrounds in light and dark; liquid glass with a Clarity slider; Smooth, Fast or Minimal motion.
- **Suggest a title on older meetings, and space used** (v1.56). The Meetings footer shows disk used, with a breakdown under Recordings & storage.

## The trust release (v1.55)

- **Local AI by default.** New installs use Ollama on this computer for notes and clean-up. Existing settings are kept, and a cloud provider still has to be chosen on purpose.
- **Updates install themselves when idle.** Kōrero checks at start-up and every 6 hours, downloads and verifies a signed update straight away, and installs it only once nothing is running (no dictation, meeting, notes or download) and nobody has touched the keyboard or mouse for 10 minutes. After the restart it says which version it moved to. IT can turn the silent install off machine-wide with the DWORD `DisableAutoInstall` = 1 under `HKLM\SOFTWARE\Policies\KYT\Korero`; the notice and the Install button stay.
- **The installer waits for Kōrero to close** instead of failing when the app is running.
- **No plain-text copy of API keys.** The backup left behind when keys moved to Windows Credential Manager (`settings_store.pre-keychain.json.bak`) is deleted once every key in it is safely stored there.
- **A faster first clean-up.** The first dictation after start-up no longer loads the clean-up model twice.
- **Resumable downloads.** Speaker and voice model downloads pick up where they stopped.
- **A new look.** Neon edges, and seven backgrounds (now under Appearance).
- **Security housekeeping.** The updater's unused zip support is removed, dependencies are updated, and [SECURITY.md](../SECURITY.md) explains how to report a problem privately.

## Meetings — record both sides of a call (v1.13–1.14), or everyone in the room (v1.45)

- **Meetings name themselves** (v1.47). A meeting you did not name is named by its topic once its notes are written, with its date: _Budget forecast and hiring · 12 Nov 2026_. The name comes from the notes, using the same model that wrote them. A name you typed is never replaced. Older meetings have a _Suggest a title_ button.
- **Room meetings finish themselves too** (v1.47). After an "In the room" meeting, the notes follow the transcript, under the same rule as calls: by themselves when the notes model runs on this computer, and only after you tick the box when it is a cloud model.
- **The version is always in view** (v1.47), beside _Help & about_ in the sidebar.
- **A call finishes itself** (v1.46). When you stop a call, Kōrero carries on without being asked: it transcribes the call again from the two recordings, then writes the notes. The live transcript is saved first and stays if the second one fails; when the second one replaces it, the live one is kept too, and _Put the live transcript back_ on the Audio tab restores it. If Kōrero is busy with another meeting, the call waits its turn (while Kōrero stays open); if it gave up waiting, Activity says so. Lines of a call can't be edited until its rebuild has finished. The notes step runs by itself only when your notes model is on this computer (Ollama). **With a cloud model it is off until you turn it on** (the meeting's Audio tab), because the transcript would be sent to that service.
- **Callers told apart** (v1.46). In that second transcript the call's side is split by voice and labelled Caller 1, Caller 2 and so on, instead of everyone being "Others". Name a caller on the Transcript tab and the name is used from then on: on screen, in copy and export, in search, in Ask, and in notes you write or rewrite afterwards (notes already written keep the numbers). Speakers in a room meeting can be named the same way. It uses the same on-computer speaker models as _Separate speakers_. How often it gets a caller wrong on call audio has not been measured yet (on room recordings about a fifth of the speech is missed or given to the wrong speaker), so check the labels before you rely on them.
- **Quiet speech is no longer skipped** (v1.46). The live transcript only listens to sound above a fixed loudness, so a quiet microphone could lose whole stretches. The second transcript finds speech with the speaker model instead. A live line is replaced only when the second transcript covers at least half of it; otherwise it is kept, so now and then a few words can appear twice where the two overlap.
- **On a call or in the room** (v1.45). Choose before you press Record (on Today, Meetings, the pop-out recorder, or Ctrl K: _Record a call_ / _Record in the room_), and Kōrero remembers it. _In the room_ records your microphone only, so nothing warns about missing call audio, and it picks up quieter speech from across the table. When you stop, the transcript is rebuilt from the recording one speaker turn at a time and labelled Speaker 1, Speaker 2, and so on.
- **Separate speakers** (v1.45). On any meeting's Audio tab, Kōrero works out who said what from the microphone recording and labels each line. It runs on this computer; the first time, it downloads two small models (about 32 MB, checked against pinned hashes). On four public meeting recordings (AMI), about a fifth of the speech was missed or given the wrong speaker (21.5% diarisation error), so check the labels before you rely on them.
- **A meetings library and a live view** (v1.42). Meetings are grouped by day beside the open meeting, with Transcript, Notes, Audio and Ask tabs. While you record, the live view shows both sides' levels and the transcript as it arrives. Press **F** to flag a moment and the notes give it its own line. After Stop, a short wrap-up says what was saved and what to check. Recording carries on whichever page you are on.
- **Pop-out recorder** (v1.42): a small always-on-top window with the clock, both sides' levels, Pause, Flag and Stop, so you can keep it beside the call. If the call goes quiet for 90 seconds, Kōrero says it may be playing through a different device.
- **Live transcript while you record** (v1.14): speech is segmented and transcribed on the fly, streaming into the Meetings page — and you can **ask your configured model about the meeting so far**, mid-meeting. Stopping is near-instant because the transcript already exists.
- **Live input meters + device test** (v1.13.5–6): per-stream level meters with device names and captured-time counters, a no-risk _Test audio_ button that exercises the real capture path, and **native WASAPI loopback** (with cpal fallback) for reliable system-audio capture.
- **Dual capture**: your microphone ("You") **and system audio via WASAPI loopback ("Others")** — a free speaker split without diarisation models.
- **Failsafe by design**: audio streams straight to WAV on disk _while recording_ (header flushed every ~5 s), so a crash never loses a meeting; bounded memory even on long calls; on-disk recordings can be recovered and re-transcribed any time.
- **Notes for long meetings read the whole meeting** (v1.44). Over 48,000 characters, the transcript is read in parts and the notes are written from all of them, with progress shown ("reading part 1 of 3…"). Flagged moments always make it in. Notes written by an earlier version from part of a meeting show a _Write full notes_ button.
- **Audio brief, fixed** (v1.44). Choose the voice engine's folder in Settings → Models → Text-to-speech. The Meetings _Audio brief_ button now writes a short spoken script first, and a script too long to read in full is refused instead of being cut off.
- Pick the **transcription model** per meeting; **re-transcribe**, **post-process with a custom per-meeting prompt** (rendered as markdown — tables and all), or both; rename, copy, and **export** the transcript + processed notes.
- **Import audio files** — WAV, **M4A**, MP3, FLAC, OGG (v1.16.1), plus **CAF** and **AIFF** (v1.30.1) — and have them transcribed + post-processed through the same bounded-memory pipeline. Both common `.m4a` payloads decode: **AAC** and **ALAC (Apple Lossless)**, so a lossless Voice Memo or QuickTime recording works without converting it first.
- Privacy guard: a warning whenever the configured LLM provider is a cloud endpoint, plus a Rust-side check so a tampered config can't point a built-in cloud provider (and your key and transcripts) at another host.

## New surfaces & workflows

- **Always see what's in use** (v1.43). The foot of the sidebar shows the microphone (the real device, even on "system default"), the speech model and the clean-up model with its prompt, on every page. Click any of them to change it. The clean-up line says where text goes: on this computer, or the cloud service it's sent to.
- **A local AI model that fits your computer** (v1.43). AI clean-up & notes reads your graphics card, memory and free disk, suggests one model that fits, and downloads, tests and switches to it with one button. Other models are labelled Fits well, Fits, Slower or Won't fit. Since v1.49 the list comes from a test of each model on Kōrero's own clean-up prompt: the gemma4 models changed the fewest words, the qwen3.5 models carry a caution, and qwen3.5:2b is no longer offered.
- **Check local AI** (v1.49). One page says whether clean-up on this computer will work and, if not, the one thing to do next: start or update the local AI, download the model, or choose a prompt. A full check runs a real clean-up. The report it copies, or drafts as an email to the maintainer, holds settings and timings, never what you said.
- **Kōrero's own local AI** (v1.49). On a computer without Ollama, Kōrero can download and run its own copy (about 650 MB, each file checked against a pinned list) on a port of its own, and stop or remove it again. Turning it off puts back the clean-up settings you had before, including whether clean-up was on.
- **Today** (v1.42) — the home page: start a meeting, a note or an import, see what's running and what just finished, and a _Ready to go_ panel that checks your microphone, NZ English, speech model, notes model and call audio, with a fix button for each.
- **Search everything with Ctrl K** (v1.42) — meetings (titles, transcripts and notes), notes, dictations and settings in one box. Macrons are optional: "whanau" finds _whānau_. It also runs common actions: record, flag a moment, new note, import.
- **Activity** (v1.42) — one panel for what's running, what needs a look, and what finished this session.
- **Notes page** — a built-in dictation canvas: press _Dictate_, ramble, press again, and the text lands at your cursor. _Transcribe + clean up_ runs your chosen post-processing prompt over the **whole note** (v1.14.3), and a **Process note** button re-runs it any time with a selectable prompt (saved or custom) and AI model — with one-click Undo. Copy the finished note out in one click. Notes persist across restarts.
- **Help & Guide page** — plain-English guidance on the model, shortcuts, post-processing, and troubleshooting, plus a **Diagnostics** panel.
- **Record-and-clean-up shortcut** (`Ctrl+Shift+Space`) — records, transcribes, then runs your chosen post-processing prompt in one gesture.
- **Alternative one-handed dictation shortcut** (`Ctrl+Shift+Enter`, v1.14.1) — a second, independently rebindable trigger for plain transcription, placed so the right hand can press it alone (Right Ctrl + Right Shift + Enter).
- **Latch / hands-free mode** — double-tap a shortcut to lock recording on for long dictation; tap once to stop.

## Reliability

- **Clean-up survives a slow local model** (v1.45.1, Ollama). When you start a clean-up dictation and your Ollama model isn't loaded, Kōrero starts loading it straight away, so the load happens while you speak. If the clean-up still isn't ready 30 seconds after you stop, your words go in as you said them, the pill says _Pasted as spoken · clean-up continues_, and the clean-up keeps going: if it succeeds, the cleaned version appears on that dictation in History (it never replaces a correction you made in the meantime). Before, a model that took longer than 30 seconds to load lost the clean-up entirely, and giving up made Ollama throw away the half-loaded model. Cloud and custom providers keep their 30-second limit. Kōrero also keeps its last five log files instead of one.
- **Cloud AI keys are kept** (v1.45.1). An API key for a cloud AI provider (OpenAI, Anthropic, OpenRouter and the others) is now stored in Windows Credential Manager and is still there after a restart. From v1.18.1 to v1.45.0 the key was lost every time Kōrero closed, so cloud clean-up and meeting notes stopped working until you typed it in again. **If you use a cloud provider, enter your key once more after updating** (Settings → Post-processing); it will stay this time. Ollama was never affected. Kōrero now checks that a key can be read back before it treats it as saved.
- **Nothing lost, nothing hidden** (v1.42). If a paste fails, the text goes to the clipboard and the dictation pill says so. No microphone shows on the pill with a Fix button. A note's dictation always lands in the note it started in, even if you change page, and a failed clean-up is labelled instead of passing as done.
- **Meetings keep working when you leave the tab** (v1.41). Stop, re-transcribe, import, recover, notes and refine all run in the background, and the spinner and progress are still there when you come back. One queue now handles every read and write of the meetings store, so a page you return to can no longer save its older copy over a finished result.
- **Capture warnings while there's still time to fix them** (v1.41). If the microphone hears nothing for two minutes, or almost nothing comes through from the computer's audio output after 90 seconds, Kōrero warns you mid-meeting with a toast and a taskbar flash. Stop explains why a side came back empty.
- **Missed speech is rebuilt from the recording** (v1.41). If live transcription falls behind or hits an error, Stop re-transcribes that speaker from the saved audio. The speech engine reloads itself after a failure. Re-transcribe reports the real error and keeps your existing transcript.
- **Honest notes** (v1.41). Notes for a transcript cut at the 48,000-character limit say what share of it they cover, and notes cut short by the model's length limit are labelled incomplete.
- **Work finishes even if you leave the tab** (v1.30.3). Meeting post-processing runs in a store that outlives the view, so navigating away no longer discards the result — it lands whether or not you are watching, and returning mid-run shows the spinner and the text generated while you were gone. Transcriptions, imports and note refinements write straight to disk when no view is mounted, and both the Meetings and Notes autosaves now flush on the way out instead of cancelling, so an edit made in the last half-second before you switch tabs survives.
- **Long generations are no longer cut off at five minutes** (v1.30.3). The stream is bounded by silence between tokens rather than a total deadline, and output that stops early is kept and labelled as incomplete instead of being thrown away.
- **Macrons survive the stream** (v1.30.3). Generated notes are decoded at SSE frame boundaries rather than per network chunk, so a _whānau_ split across two packets no longer arrives as a replacement character.
- **Fixed: shortcuts going dead after the model auto-unloads.** Model (re)loading is now panic-safe, so an idle unload can no longer wedge transcription until an app restart.
- **Model pre-warm** at start-up and **early global-shortcut init** for a faster, more dependable first dictation.
- **Window size & position persistence** across launches.

## Crash reporting & logging

- **Global crash capture** — a panic hook writes a timestamped crash report (with backtrace) to a `crash-reports` folder, and always logs the panic.
- **User-facing diagnostics** — set log verbosity (Trace→Error), open the log folder, and toggle crash-report saving, all without enabling developer mode.

## Audio

- **Optional noise suppression** — RNNoise via the pure-Rust [`nnnoiseless`](https://github.com/jneem/nnnoiseless) crate (off by default; 48 kHz mics).

## Post-processing (LLM clean-up)

- **11 providers** out of the box — Ollama (local, the default for new installs), DeepSeek, OpenAI, Anthropic Claude, Google Gemini, OpenRouter, Groq, Cerebras, z.ai, AWS Bedrock, and a custom endpoint. Post-processing is off until you turn it on.
- **Long meetings no longer get notes from half the transcript** (v1.43). Ollama reads only 4,000 tokens by default on graphics cards under 24 GB, so notes and Ask for a meeting longer than about 15–20 minutes were written from part of it, without saying so. Kōrero now asks Ollama for a context sized to each request, refuses rather than truncates if it can't fit, and keeps the model loaded at that size so dictation doesn't wait for a reload. Before a local model reads a long meeting, Kōrero also frees the speech model's graphics memory (unless you've set it to stay loaded), because sharing the card made reading about 20 times slower on a 12 GB laptop.
- **Thinking off for local models** (v1.42). Ollama models that think by default (gemma4, qwen3) ran past the clean-up time limit. Kōrero now turns thinking off, and gemma4:12b answered a clean-up in 20–30 seconds instead of timing out.
- **Local models via Ollama**, including in-app model pull — plus an **Ollama doctor** (v1.17): detects a missing or stopped Ollama, installs it via winget from inside the app, starts it with one click, **auto-restarts it when a clean-up request finds it down**, and checks it's running at start-up.
- **Curated default prompts** — clean transcript, client email, Slack/WhatsApp, meeting note, red-team, and **NZ English + te reo Māori** (restores macrons, never translates te reo, fixes common mis-hearings like "far no" → _whānau_).

## Localisation & defaults

- **Learns the names you correct** (v1.52). Correct a misheard name in Dictation history ("car pity" to _Kāpiti_) and Kōrero notes it. Make the same correction a second time and Kōrero makes it for you from then on, when you dictate. A single word is never changed everywhere without asking: after three corrections Kōrero offers to always write it. It only learns names, never rewording or ordinary words; it switches a rule off if you change it back; and what it learns stays on your computer and out of meetings and notes until you choose _Use everywhere_. See it, or turn it off, under AI clean-up & notes → _Learnt from your corrections_.
- **Audio briefs on any computer** (v1.54.0). Kōrero now has its own voice: download a Kokoro voice model on the Speech models page, under Text-to-speech, the same way as a speech model, pick one of twelve English voices (British or American) and press Preview. Audio briefs then read aloud on this computer's processor, with no separate install and no graphics card, and long scripts are read whole, in parts. Reading aloud needs nothing from the internet except the one-off model download; drafting a script from your text uses your AI clean-up service, which may be online (the Audio briefs page says which). Your own Qwen3-TTS engine still works under _Your own voice engine (advanced)_. With no voice set up, the Render and Audio brief buttons say so instead of failing. Te reo Māori words are read as English spellings.
- **Audio briefs, rebuilt; documents to Markdown** (v1.54.0). The Audio briefs page now shows every choice up front: a format (standard brief, executive summary, action items, key insights, narrative, or _your own instructions_), a length (about 1, 2 or 5 minutes) and extra instructions; the voice, pace and style, with _Preview voice_ and _Hear every voice_, before anything is drafted; and _Use the text as it is_ to read a document without drafting. _Import a file_ turns a Word (.docx), text or Markdown file into Markdown on this computer (headings, lists, bold and tables from Word), which you can edit, read aloud or _Save as Markdown_. PDF import is held back until it can run in a separate, limited process; for now, save a PDF as Word or paste its text.
- **Saving an audio brief asks where** (v1.54.1). The _Download_ buttons on Audio briefs and in a meeting's notes open a Save-As window, so you choose the folder and the name.
- **A lit edge on the speech model in use** (v1.53). On Settings, Models, the model you are using now has a slow travelling light around its edge, and the others light up when you point at them, in place of the old shimmer. If Windows animation effects are off, the edge stays lit and does not move.
- **Numbers written as figures** (v1.50). The speech model writes many numbers as figures by itself, but sometimes leaves them as words ("about one thousand two hundred"). Kōrero now writes those the way people write them (_about 1,200_), on every dictation, without the AI clean-up. Numbers the model already wrote as figures are not changed. It covers amounts, percentages, measurements, dates, years, times, NZ phone numbers, versions and email addresses. One to nine stay as words in a sentence, a dollar sign appears only when you say a currency, and te reo Māori, your custom words and your corrections are never changed. English only; turn it off in Advanced → _Write numbers as figures_.
- **New Zealand English on by default** (v1.41; Handy defaults to auto-detect). Macrons, NZ place names and NZ spelling apply out of the box. An existing plain "English" setting switches over once; turn it off in Dictation & sound and it stays off.
- **NZ + te reo Māori custom dictionary** seeded by default, with **macron-aware matching** so words like _whānau_ / _hapū_ resolve correctly.
- **Teachable corrections** (v1.15) — select a mis-transcribed word anywhere and teach the right one. Fixed deterministically in every future transcription, fed to the AI clean-up as a glossary, and the Notes clean-up even **suggests corrections** it noticed itself.
- Sensible defaults: trailing space on insert, 15-minute model unload timeout.

## Look & feel

- **A new mark** (v1.48). A speech bubble holding an ō, in the tray and as the app icon. The tray bubble is blue when Kōrero is ready, red while it records and amber while it transcribes, and the ō becomes a progress arc while it transcribes, so the state shows by shape as well as colour. Each bubble keeps at least 3:1 contrast on both light and dark taskbars.
- **One system across the app** (v1.42). The sidebar is grouped into Capture, Library and Set up, with plain-English names. The dictation pill uses the same palette and shows when New Zealand English is on, a clock and a real Stop when hands-free, and the prompt it is cleaning up with.
- (Since superseded by Appearance, v1.56.) **Quiet Instrument** (v1.33.0) — a true-neutral dark ladder with **one** accent, replacing the aurora-on-navy theme. The animated cyan/purple/pink background is gone: it was three competing hues, a permanently-promoted full-window compositing layer, and the loudest thing on every screen.
- (Since superseded by Appearance, v1.56.) **Glass is chrome only.** Sidebar and toolbars keep the material; anything you _read_ sits on an opaque surface. Following Apple's own 2025–26 position that the material exists to bring focus to content, not to sit under it.
- **Typography on the ladder that exists** — the installed Aptos has exactly two faces (Regular and Bold), measured, so hierarchy comes from size, colour and space rather than from weights the renderer silently rounds. Aptos Display for large titles, tabular figures everywhere numbers tick, a 74ch measure on transcripts.
- Keyboard-accessible focus ring expressed as an outline so it can never be clipped; subtle page transitions that honour `prefers-reduced-motion`.
- Colour system unified on design tokens, and the light palette became switchable in v1.56 (Appearance).

## Security & supply chain

- **API keys stored in the OS keychain** (Windows Credential Manager), with a one-time migration and clear failure surfacing; the plain-text pre-migration backup is deleted once every key is safely stored (v1.55).
- **Content-Security-Policy** added to the webview; **filesystem capability narrowed** to the app's own data directory.
- **Signed updates** — the app installs an update only if its signature matches the public key built into it.
- CI runs `cargo test --locked`, the frontend tests, lint and a frontend build on every pull request and every push to `main`, with `clippy` as an advisory check. `src-tauri/deny.toml` holds the `cargo-deny` licence, source and advisory rules.

## Models & acceleration

- **Parakeet V3** — CPU-efficient, NZ-accent friendly, with DirectML GPU acceleration on Windows. Since 1.61, Speech models suggests Cohere Transcribe 2 Nano for everyday English and Whisper Turbo for te reo Māori.
- **Whisper models run on the CPU on Windows.** This build leaves out Whisper's Vulkan GPU support to avoid a build dependency, so the larger Whisper models can be much slower than real time. Use Parakeet or Transcribe 2 for everyday English.

## Build & distribution

- **Windows NSIS installer** with **signed automatic updates** from GitHub Releases.
- **Portable mode** (inherited from Handy): put an empty file named `portable` next to `korero.exe` and Kōrero keeps its settings, models and recordings in a `Data` folder beside it instead of in `%APPDATA%`.
