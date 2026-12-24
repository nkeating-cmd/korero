# Changes

The full notes for each release are on the [Releases page](https://github.com/nkeating-cmd/korero/releases). This file lists what changed from 1.58 on.

## 1.61.0 (not released yet)

Quicker to start, lighter to run, and easier to read.

**Dictation**

- The microphone no longer waits for the voice detector. Just after Kōrero opens, the detector waits for the speech engine's first set-up, which can take 15 seconds or more on Windows, so a dictation started then could begin listening late. Now the microphone opens at once, and the detector checks what it heard when it is ready. On Legion, listening began 0.1 s after the key instead of 11 s.
- A silent dictation made before the detector is ready no longer leaves an empty History entry. Until it arrives, quiet counts as silence and anything louder is kept.
- The pill says _Starting…_ until the microphone's first sound arrives. Hands-free shows a live sound level beside "Hands-free" and the time (it said "Locked on"). _Getting ready…_ shows while the speech model loads, and a short tick with the word count shows when the words land.

**History**

- Dictations are grouped under Today, Yesterday and their dates, with the words first and the time beside them. The actions show when you point at a dictation or tab to it, and a new _Play_ button plays its recording. About twelve fit on a screen, where four or five did.

**Notes**

- A note's controls fit on one line: _Dictate_ (clean-up is in its menu), _Process note_, _Teach a correction_, _Copy_ and _Note settings_, which holds the speech model, prompt and AI model. The note starts higher on the page.

**Speech models**

- The advice names a model for everyday English and one for te reo Māori, from the models offered, with _Use_ or _Download_ beside each. It no longer calls Parakeet V3 the default.
- _Use_ waits for a model that is still loading, such as the one loaded when Kōrero opens, then switches. It used to do nothing. If it still can't switch, it says why.

**Meetings**

- _Quit anyway_ during a meeting finishes the recording files first, so their last seconds are kept.

**Lighter**

- Interface languages other than English load when you choose one, and Meetings, Audio briefs and Speech models load when first opened. The code every window loads is less than half its old size.
- The sound meter runs only while recording, at most 30 times a second, and goes to the pill alone.
- No graphics card check at start-up, and the microphone and speaker lists are read without holding up the window.

## 1.60.0 (24 Dec 2026)

Your words stay yours: easier to get back, and harder to lose by accident.

**Dictation**

- Cancelled by mistake? The pill and the tray menu offer _Undo_ for ten seconds, and the dictation is written out as if you had stopped it. It is held in memory only.
- Clicking Stop on the pill no longer takes the keyboard from the window you were typing in.
- Starting a new dictation straight after the last one no longer cuts either of them off.
- If the microphone you chose isn't connected, the pill names the one being used. If the microphone doesn't start, the pill says so.
- With _Mute while recording_ on, cancelling no longer leaves the computer muted, and sound you had muted yourself stays muted.
- With NZ English chosen, the speech model is told to expect English instead of guessing the language.

**History**

- Kōrero can keep the words of a dictation after its recording is deleted: 90 days on a new install. If you are updating, History asks once, and nothing changes until you say yes. It is under _Advanced_, _Keep the words_.
- Going back to 1.59 deletes words that have outlived their recording, at the next dictation. Copy `history.db` from the app's data folder first.
- Search every dictation. Capitals and macrons don't matter.
- Deleted dictations are overwritten in the database file, not only marked as free space.

**Notes**

- A note dictation is saved until its words are in the note. If it can't be transcribed, it waits at the top of Notes to try again or delete.

**Meetings**

- _Quit_ in the tray menu asks first while a meeting is being recorded. Windows can still shut down without a question.

**Security**

- Kōrero doesn't follow an AI server that redirects your text to another address.
- The updater refuses an old release that is offered under a new version number.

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
