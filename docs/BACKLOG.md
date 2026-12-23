# Kōrero backlog after 1.60

What is left after 1.60.0, in priority order (stability and security first). Each item says why it waits and who it waits on. Updated 23 Dec 2026.

## Next sprint (Claude, on Legion)

| ID       | Item                                                                                                                                                                  | Why it waits                                                                                                                   | Owner            |
| -------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------ | ---------------- |
| B-159-03 | Offer to recover a meeting cut short by a crash.                                                                                                                      | Planned for 1.61. Quit in the tray menu asks first since 1.60. An in-room meeting must recover through the room rebuild.       | Claude           |
| B-159-02 | Warn during a meeting when the other side goes quiet part-way through, not only at the start. The rule must not warn about a microphone that is just listening.       | Planned for 1.61.                                                                                                              | Claude           |
| B-159-01 | Restore a dated copy of the meeting library from inside the app.                                                                                                      | 1.59 makes the copies; going back to one is a file rename until then.                                                          | Claude           |
| B-160-01 | Hands-free: show a sound level, and don't say recording before the microphone has started.                                                                            | Planned for 1.61.                                                                                                              | Claude           |
| B-160-02 | Keep notes in a file of their own, with dated copies, instead of the page's storage.                                                                                  | Depends on whether Nic uses Notes. The dictation audio is safe since 1.60.                                                     | Claude, with Nic |
| B-160-03 | Pasting: slow apps can get the old clipboard, and a copied picture or file is lost.                                                                                   | Planned for 1.61, last, so it can slip.                                                                                        | Claude           |
| B-159-07 | Release script: send `tag_name` and `target_commitish` when publishing a draft, then download the installer through the public `latest.json` and compare its SHA-256. | L-033: 1.59.0 was public under a wrong tag for about 90 seconds. Do it before the next release.                                | Claude           |
| B-158-05 | Export paths: check where a meeting export may be written before writing it.                                                                                          | Plan exists (`docs/KORERO_PLAN_recording-export-paths_2026-07-05.md`); not started.                                            | Claude           |
| B-158-06 | PDF import in a separate, limited process.                                                                                                                            | PDF import stays off until a parser can run without being able to exhaust memory (L-027).                                      | Claude           |
| B-159-08 | Replace `chrono`, which has no maintainer (RUSTSEC-2026-0543).                                                                                                        | No fix exists. `src-tauri/deny.toml` sets a deadline of 28 Feb 2027. Dates and times only, so the risk is low.                 | Claude           |
| B-159-09 | Rehearse replacing the update signing key, and review the page each year.                                                                                             | [UPDATE-KEY-ROTATION.md](UPDATE-KEY-ROTATION.md) says it has never been rehearsed. Needed before the first real change of key. | Claude, with Nic |
| B-159-10 | A speech model that can't load shows the same message again and again during a long rebuild. Say it once.                                                             | Low: found by the 1.59 review; two attempts per piece of audio.                                                                | Claude           |
| B-158-03 | Re-measure idle CPU (the Tauri 2.11.5 runtime arrived in 1.58).                                                                                                       | Wants a quiet machine for 10 minutes.                                                                                          | Claude           |
| B-158-07 | `bun run format:check` fails on main (253 files).                                                                                                                     | Not new; a format-only PR keeps review simple.                                                                                 | Claude           |

## Live tests still to do (Nic at the PC)

Best done together, in about 20 minutes. What has already passed is in [TESTING.md](TESTING.md) and the [changelog](CHANGELOG.md).

| ID       | Test                                                                                                                 | What is known                                                                                                                                                       |
| -------- | -------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| B-159-06 | Pull the microphone's USB cable out, once mid-dictation and once mid-meeting.                                        | 22 Dec: switching the BRIO's microphone off in Windows mid-dictation passed, with the always-on microphone off and on. A pulled cable may report a different error. |
| B-158-01 | _Follow default_ in a meeting, with a real change of the Windows default (plug a headset in).                        | 16 Dec: switching the microphone and call audio by hand mid-meeting passed.                                                                                         |
| B-158-02 | An in-room meeting with notes from a local model; cloud clean-up still connects; _Install now_ held while recording. | Dictation, a call meeting with notes and an import passed on 16 and 22 Dec. _Install now_ needs a newer version to offer.                                           |
| B-159-04 | What a meeting records while the laptop sleeps.                                                                      | Never tested, so what happens isn't known.                                                                                                                          |

## Waiting on Nic

| ID   | Item                                                                                  | Why it waits                                                                                  | Owner |
| ---- | ------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------- | ----- |
| N-01 | Turn on GitHub Issues for the repo.                                                   | Issues are off, so the bug report template can't be used. Security reports work without them. | Nic   |
| N-02 | Non-English interface languages: load them only when chosen, or drop them.            | Product decision: Kōrero is NZ English first; the bundles add size.                           | Nic   |
| N-03 | Detach the fork from Handy on GitHub.                                                 | Changes how the repo is shown and how PRs default; Nic's call.                                | Nic   |
| N-04 | Code-sign the Windows installer.                                                      | Needs a certificate bought in Nic's name; until then SmartScreen warns on a new install.      | Nic   |
| N-05 | AI keys for a provider on the local network over plain http: allow, warn, or refuse.  | Policy decision; today Kōrero sends a key only to the address it was saved for.               | Nic   |
| N-06 | Protect `main`: require a pull request and passing checks.                            | A GitHub setting. Today nothing stops a direct push.                                          | Nic   |
| N-07 | Whose name is on the copyright: Nic Keating (as the README says) or Kyt Services Ltd. | Legal decision.                                                                               | Nic   |
| N-08 | Choose the next product bets.                                                         | `PRODUCT.md` has nothing in Now.                                                              | Nic   |

## Accepted, no action

- Two Dependabot alerts: `glib` (medium) is used only in Linux builds, which Kōrero doesn't ship; `rand` 0.7.3 (low) is used only while building, not in the app.
- A library file set aside because it can't be read may still hold a meeting you delete later. The dialog says the file is kept.
