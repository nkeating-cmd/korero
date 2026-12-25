# Kōrero

**Private dictation and meeting notes for Windows. Your audio never leaves your computer.**

[**Download for Windows**](https://github.com/nkeating-cmd/korero/releases/latest) · [Everything it does](docs/FEATURES.md) · [What's new](https://github.com/nkeating-cmd/korero/releases) · Free and open source (MIT) · Made in Aotearoa New Zealand

![Kōrero recording a call live, then showing the transcript by speaker and the notes it wrote](docs/media/demo.gif)

Many AI note-takers send every word of a meeting to a cloud service, often overseas, and some join the call as a bot. Kōrero does the listening, the transcript and the speaker labels on your own laptop, so it suits conversations you would not paste into a website.

Current version: **v1.61.0** ([release notes](https://github.com/nkeating-cmd/korero/releases/tag/v1.61.0)).

## Who it is for

- **Public servants and advisers** who need meeting notes but can't put sensitive discussions through an offshore AI service.
- **Consultants, lawyers, clinicians and anyone else bound by confidentiality** who want notes without a bot in the room.
- **Anyone in New Zealand** tired of dictation that mangles te reo Māori, place names and the organisations they work with.

## What it does

- **Dictate anywhere.** Press a shortcut, speak, and the text appears where your cursor is, in any app.
- **Meetings without a bot.** Record both sides of a Teams, Zoom or Google Meet call, or everyone around a table. When you stop, Kōrero rebuilds the transcript, labels the speakers and writes the notes. Check the speaker labels before you rely on them: on public room recordings, about a fifth of the speech was missed or given to the wrong speaker, and accuracy on calls has not been measured yet.
- **Choose the microphone and call audio.** Pick them before a meeting, or switch either one mid-meeting without losing your place. If a headset drops out, Kōrero moves to the Windows default and tells you.
- **A crash doesn't lose a meeting.** Audio is written to disk as you record, and can be transcribed again at any time.
- **AI that stays home.** New installs use AI on your own computer for notes and clean-up. Kōrero checks your hardware, suggests a model that fits, and downloads and tests it in one step. Cloud AI is optional, off until you turn it on, and labelled wherever text would leave your computer.
- **Learns your words.** Correct a misheard name twice and Kōrero gets it right from then on. What it learns stays on your computer.
- **Written for Aotearoa.** New Zealand English by default. Common te reo Māori words and place names get their macrons, on your computer, without AI. Search finds _whānau_ when you type "whanau".
- **Audio briefs.** Turn notes or a document into a short spoken summary, read aloud on your own computer.

The [full feature list](docs/FEATURES.md) covers every option, with the version it arrived in.

## See it

|                                                                                            |                                                                                      |
| ------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------ |
| ![A finished call: the transcript by speaker, beside the notes](docs/media/transcript.png) | ![Recording a call: both sides' levels and the live transcript](docs/media/live.png) |
| **After the call.** The transcript by speaker, named, beside the notes.                    | **During the call.** Both sides heard and transcribed as you go.                     |
| ![Today: start a call, a note or an import, and see what's ready](docs/media/today.png)    | ![Search: "whanau" finds "whānau"](docs/media/search.png)                            |
| **Today.** Everything checked and ready, with your shortcuts.                              | **Search everything.** Macrons optional.                                             |
| ![Dictation history, cleaned up](docs/media/history.png)                                   | ![Local AI chosen to fit the computer, and checked](docs/media/cleanup.png)          |
| **Dictation history.** Every dictation, tidied, with the audio.                            | **Local AI.** A model that fits your computer, checked in one click.                 |

Screens from Kōrero 1.55 with invented demo data.

## What stays on your computer

|                                         | Stays on your computer                          | Leaves it                                                                                 |
| --------------------------------------- | ----------------------------------------------- | ----------------------------------------------------------------------------------------- |
| Your voice and recordings               | Always                                          | Never                                                                                     |
| Transcripts and speaker labels          | Always                                          | Only if you choose a cloud AI provider for notes, clean-up or Ask; Kōrero warns you first |
| Notes, clean-up and audio-brief scripts | When you use local AI (Ollama, or Kōrero's own) | Only if you choose a cloud AI provider; Kōrero warns you first                            |
| Speech, speaker and voice models        | After the one-off download                      | The download itself                                                                       |
| Update check                            |                                                 | At start-up and every 6 hours, Kōrero asks GitHub for a newer version                     |

No telemetry, no account, no sign-in. A diagnostics report goes out only as an email you review and send yourself, and holds settings and timings, never what you said.

**Tell people you are recording.** Kōrero makes no sound and shows nothing to the other people on a call. Let them know, and follow your organisation's rules on recording.

Kōrero has not been independently certified against any government security standard. If your organisation needs that, the source is open for your security team to review.

## For IT, security and privacy teams

- **Where data lives:** recordings, transcripts, notes and settings stay in the user's Windows profile (`%APPDATA%\com.kyt.korero`), unless the user picks another folder for recordings; logs and Notes-page notes are in `%LOCALAPPDATA%\com.kyt.korero`. The portable edition keeps everything in a `Data` folder beside `korero.exe`. Nothing is stored in a cloud account, because there isn't one.
- **Network use:** speech-model downloads (from Handy's model host and Kōrero's own GitHub release, checked against SHA-256 hashes), speaker, voice and local-AI downloads (from Hugging Face and pinned GitHub release files), local-AI models a user pulls through Ollama (from Ollama's library), an optional winget install of Ollama, the WebView2 runtime if Windows lacks it, the update check against GitHub Releases, and, only if a user turns it on, the cloud AI provider they choose.
- **Updates:** installed only when the update's signature matches the public key built into the app. Kōrero installs an update by itself once the computer has been idle for 10 minutes and nothing is being recorded or transcribed. To deploy versions centrally instead, set the DWORD `DisableAutoInstall` = 1 under `HKLM\SOFTWARE\Policies\KYT\Korero`: users are still told about updates but nothing installs on its own. Users can also turn update checks off in Settings.
- **Silent install:** the installer accepts `/S` for an unattended per-user install.
- **Reporting a security problem:** privately, through GitHub, as [SECURITY.md](SECURITY.md) explains.
- **Source:** all of it is here, under the MIT licence. Third-party components and model licences are in [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).

The Privacy Commissioner advises a privacy impact assessment before an organisation starts using an AI tool ([guidance](https://privacy.org.nz/news/statements-media-releases/ai-tools-and-the-privacy-act-commissioner-issues-new-guidance)). The points above are the facts that assessment will ask for.

## Install

Download **`Korero_<version>_x64-setup.exe`** from the
[latest release](https://github.com/nkeating-cmd/korero/releases/latest) and run it, or build from source below.
After that, Kōrero keeps itself up to date: it checks GitHub at start-up and every 6 hours, and installs a new version when you have been away from the computer for 10 minutes.
Your settings, meetings and recordings are kept.

The installer isn't code-signed yet, so Windows SmartScreen may warn you: choose **More info → Run anyway**.
Updates are protected separately: the app installs one only if its signature matches.

WebView2 runtime is required (ships with Windows 11 / Microsoft Edge).

## Build from source

Kōrero is built and tested on Windows only.

Prerequisites: Rust (stable), Bun, Visual Studio 2022 Build Tools (C++ x64), LLVM, and CMake, plus the
[Tauri prerequisites](https://tauri.app/start/prerequisites/).

```powershell
bun install

# live dev (hot reload)
bun run tauri dev

# tests
bun run test:unit
cd src-tauri; cargo test --locked; cd ..

# installer, built the way CI builds it (unsigned, no update files)
bun run tauri build --bundles nsis --config .github/ci-no-updater.json
```

The installer lands in `src-tauri\target\release\bundle\nsis\`. A plain `bun run tauri build` also writes
update-signature files, so it needs the release signing key; use the `--config` line above instead.

MSI is intentionally not built — WiX 3 can't handle the macron in the product name — so the
NSIS `.exe` is the installer. [`BUILD.md`](BUILD.md) is upstream Handy's guide; it also covers macOS
and Linux, which Kōrero doesn't test.

## Help and feedback

Kōrero is maintained by one person, so support is best effort. To report a security problem, follow [SECURITY.md](SECURITY.md): use GitHub's private reporting, not a public post. For anything else, use the contact under Help & about in the app.

## Licence & attribution

Kōrero is built on [Handy](https://github.com/cjpais/Handy), the free, open-source dictation app by CJ Pais. All credit for that foundation goes to CJ Pais and the Handy contributors.

MIT — Copyright (c) 2025 CJ Pais and Handy contributors (upstream); fork changes
Copyright (c) 2026 Nic Keating. Retaining the upstream notice is required under MIT.
Third-party components and model licences are listed in
[`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).

Kōrero is not affiliated with or endorsed by CJ Pais or the Handy project.
