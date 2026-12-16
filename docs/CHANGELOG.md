# Changes

The full notes for each release are on the [Releases page](https://github.com/nkeating-cmd/korero/releases). This file lists what changed from 1.58 on.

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
