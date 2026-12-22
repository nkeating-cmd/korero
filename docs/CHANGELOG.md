# Changes

The full notes for each release are on the [Releases page](https://github.com/nkeating-cmd/korero/releases). This file lists what changed from 1.58 on.

## 1.59.0 (22 Dec 2026)

Nothing you say is lost.

**Dictation**

- You can dictate while Kōrero is transcribing something else, such as the rebuild after a call or an imported file. The dictation waits its turn; it used to fail with nothing pasted.
- If the microphone disconnects while you are dictating, Kōrero finishes with what you had already said. It used to throw it away.
- If a dictation had to wait and you have moved to another window, its words are copied, not pasted into the wrong place. Cancel in the tray menu also stops the paste.
- When a dictation gives no text, the pill says why: it failed (and the audio is in History), no speech was heard, the microphone disconnected, or a meeting is being recorded.

**Meetings**

- Kōrero keeps a dated copy of your meeting library for each of the last 14 days you changed it. Opening Meetings no longer rewrites the library.
- A blank or damaged library is reported, not shown as "no meetings", and you can set it aside and start again without losing the file.
- Deleting a meeting removes it from those copies too.
- Meeting audio is removed after 30 days only once its meeting has a transcript. Audio without one stays until you delete it.
- If the speaker-by-speaker transcript of an in-room meeting can't be made, the notes are written from the live transcript.
- An update never restarts Kōrero while a transcript is being rebuilt.

**Under the hood**

- The frontend tests and lint run on every pull request.
- Tested live on Windows: a microphone switched off mid-dictation (always-on microphone off and on), a dictation during a long import, and a one-minute call with notes from a local model. Not tried live: a pulled USB cable, sleep during a meeting, an in-room meeting.

## 1.58.1 (16 Dec 2026)

**Meetings**

- The _Change device_ menus now show in every meeting. In 1.58.0 they were missing when you started a call from Today, the tray or a shortcut, so you couldn't switch devices mid-meeting.

## 1.58.0 (15 Dec 2026)

**Meetings**

- Choose the microphone and the call audio for a meeting before you start, on the meeting page.
- Switch either one mid-meeting. The recording stays in time, so the transcript lines up.
- If the device you chose disappears (a headset unplugged), Kōrero moves to the Windows default and tells you.
- _Follow default_ follows Windows when its default device changes.

**Local AI**

- When Ollama lists no models at all, usually because an update moved its model folder, Kōrero says "Ollama can't see its models" with a [how to fix it](ollama-model-folder.md) link, instead of "HTTP 404".
- When one model is missing, it says so by name, with _Download it_ and _Choose another_.

**Safer**

- _Install now_ waits while a meeting is recording, and says why.
- On Windows, Kōrero no longer pastes through an external script; it uses the normal paste instead.
- Imported media plays from a list of the files you imported, not from a whole folder.
- Settings and data commands only answer Kōrero's main window.
- A saved AI key is only ever sent to the address it was saved for.
- The window may only connect to Kōrero itself.

**Under the hood**

- Tauri 2.11.5.
- Dependency updates that clear every advisory the lock file can fix.
- A dependency and workflow audit on every pull request.
- GitHub Actions pinned to exact versions.

**Today**

- The Today page says what is ready, with a row for each check.
