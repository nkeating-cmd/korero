---
type: product-brief
app: korero
reviewed: 2026-12-22
owner: Nic (decides the order); dev-product skill (maintains this file)
source_of_truth: this file; detail in the Kōrero claude.ai project (KORERO_STATE.md, plans and build notes) and the backlog kept outside the repo
wip_limit: 3
---

# Kōrero: product brief

What this app is for, who it is for, and the order we build in. Checked by
`product-check.py` (kyt-dev-platform). A session starts feature work only on a bet in **Now**
(`product-check.py gate docs/PRODUCT.md <bet id>`); fixes and security work skip the gate.

## Customer

- **Who buys:** nobody yet. Kōrero is free and open source (a fork of Handy), released on GitHub.
- **Who uses:** Nic, on two Windows laptops, and since 12 Nov 2026 some of his clients (E14), who install
  it from the GitHub release on their own (often managed) work laptops.
- **Job to be done:** when Nic is in a meeting, on a call or in a room, he wants an accurate local record of who
  said what, and notes he can act on, so he can stay in the conversation and follow up without a cloud service
  hearing it. When dictating, he wants New Zealand English and te reo Māori written correctly.
- **What they use today:** Kōrero itself; before that, cloud meeting tools and typing notes by hand.
- **Biggest unknown:** whether anyone besides Nic needs Kōrero. Decided 20 Sept: external users are parked, so
  the brief optimises for Nic's own use until that changes.

## Outcomes

| ID | Outcome | Measure | Target date |
|---|---|---|---|
| O1 | Nothing said in a recorded meeting is lost | Over a month of Nic's meetings: no meeting with audio but an empty transcript, and no notes that silently skip part of the meeting | 2026-11-30 |
| O2 | In-room meetings come out with who said what | Speaker error on the AMI far-field test set at or under the bar Nic sets from M0, and Nic rates 3 real room meetings as usable | 2026-12-18 |
| O3 | New Zealand English and te reo Māori come out right | Te reo term accuracy on Nic's 108-line recording (never measured yet) | 2027-02-26 |
| O4 | Releases are safe and update themselves | Each release signed and gated; the second laptop offered the update on its own | 2026-11-30 |
| O5 | Clients get local clean-up working without help, or are told plainly why not | On a clean Windows laptop with no Ollama, a first-time user reaches a passing "Check local AI" from the setup guide with no outside help; every failed clean-up in History names its reason | 2026-12-18 |

## Evidence

Basis, in the same words Kriya uses: **research** (a real customer said or did it, or usage data shows it),
**requirement** (a law, rule, contract or accreditation obliges it), **hypothesis** (our belief, untested),
**simulated** (a persona panel or other AI output; never counts as proof). Quote the source so anyone can check it.
Sources named `KORERO_*` are in the Kōrero claude.ai project.

| ID | Basis | Source | Date | What it shows |
|---|---|---|---|---|
| E1 | research | Meetings store on the main laptop, counted for `KORERO_MEETINGS-RELIABILITY_2026-09-25.md` | 2026-09-25 | Of 60 meetings, 5 had audio but an empty transcript and 25 had a transcript but no notes; Nic reported failures and work stopping when he left the Meetings tab |
| E2 | research | Meetings store on the main laptop, `KORERO_1.44_FIX-PLAN_2026-10-08.md` | 2026-10-08 | Notes for 8 of 35 transcribed meetings covered only the first 48,000 characters and lost every flagged moment |
| E3 | research | GitHub release download counts, `KORERO_REVIEW-NEXT-ROUND_2026-10-01.md` | 2026-10-01 | v1.41.0: 1 installer download and 2 `latest.json` downloads in 6 days, so about 1–2 installs |
| E4 | research | Nic's request in the Kōrero project chat | 2026-10-16 | Nic wants meetings designed for in-person use, with speakers separated automatically |
| E5 | research | A 34-minute meeting on the main laptop (T1 in `KORERO_MEETINGS-RELIABILITY_2026-09-25.md`) | 2026-09-14 | The microphone peaked at RMS 0.0073, under the fixed 0.010 speech gate, so nothing was transcribed |
| E6 | research | Nic's report, diagnosed in `KORERO_1.44_FIX-PLAN_2026-10-08.md` | 2026-10-08 | Audio brief failed with "voice engine not found" |
| E7 | hypothesis | Kōrero project plan, 16 Oct | 2026-10-16 | In-room meetings will often be recorded on a phone and imported later |
| E8 | hypothesis | `KORERO_v1.40_CHARTER_2026-09-06.md` | 2026-09-06 | Te reo Māori terms are often transcribed wrongly, and a lexicon or model choice can fix it; never measured |
| E9 | hypothesis | `KORERO_STATE.md` ("still to prove") | 2026-10-02 | Installed copies update themselves; never observed on the second laptop |
| E10 | hypothesis | Kōrero project plan, 16 Oct | 2026-10-16 | Remembering voices across meetings (auto-labelling Nic) would be worth the privacy cost |
| E11 | requirement | Biometric Processing Privacy Code 2025 (Privacy Commissioner), in force 3 Nov 2025 | 2025-11-03 | Any feature that uses a stored voiceprint to recognise people must meet the code's rules; it constrains B7, it does not justify it |
| E12 | hypothesis | Kōrero project plan, 16 Oct | 2026-10-16 | Speakers can be told apart well enough from one laptop or room microphone to be useful |
| E13 | hypothesis | Kōrero project plan, 16 Oct | 2026-10-16 | Remote voices picked up by the room microphone from a loudspeaker can be removed in software well enough |
| E14 | research | Nic in the Kōrero project chat ("I've given this to clients") | 2026-11-12 | Kōrero is installed by people other than Nic |
| E15 | research | Nic's request in the Kōrero project chat | 2026-11-17 | Nic wants users with little experience to be able to set up the local AI clean-up model and work out what is wrong when it fails. No client has reported a setup failure yet: Kōrero sends nothing home, so there is no channel for one |
| E16 | research | Nic's screenshot and request in the Kōrero project chat | 2026-11-22 | "one thousand two hundred" was pasted as words; Nic wants numbers formatted by context the way Wispr Flow does it, without waiting for the AI clean-up |
| E18 | research | Nic's request in the Kōrero project chat, and legion's meetings store counted the same day (`KORERO_LEARNING_APPROACH_2026-11-26.md`) | 2026-11-26 | "Fire and Emergency" keeps coming out as "foreign emergency" (the wrong form in 5 of his meetings, the right form in 1); the speech model in use takes no vocabulary; he wants Kōrero to learn from the changes he makes, as automatically as data security allows |
| E17 | research | Nic's tests of 1.50.1 and 1.50.2 in the Kōrero project chat | 2026-11-26 | His own address, said "Nic at KYT dot NZ", came out as nick@kite.co.nz; he asked for addresses he knows to be matched, and for Kōrero to learn from the corrections he makes |

## Bets

Type: **build** (a production feature), **learn** (exists to produce evidence: an interview round, a demo, a
prototype, an experiment), **enable** (platform, security or compliance the product needs either way).
Value and Effort are 1 to 5. Score = Value x Confidence / Effort for build and enable (Confidence comes from the
strongest evidence: research or requirement 1, hypothesis 0.5, simulated 0.25); Value / Effort for learn.
A build or enable bet enters Now only on research or a requirement. Keep Now to `wip_limit` bets.

| ID | Bet | Type | Outcome | Evidence | Value | Effort | Status | Since | Link |
|---|---|---|---|---|---|---|---|---|---|
| B1 | Release 1.44: long-meeting notes read in parts; audio brief finds its engine | build | O1 | E2, E6 | 4 | 1 | done | 2026-10-19 | branch `fix/1.44`; `KORERO_1.44_BUILD_2026-10-08.md` |
| B2 | M0 probe: can speakers be separated on Kōrero's own runtime, from a room mic? | learn | O2 | E4, E12 | 4 | 1 | done | 2026-10-16 | `KORERO_1.45_IN-ROOM-SPEAKERS-PLAN_2026-10-16.md` |
| B3 | "In the room" meeting mode: mic only, no false call-audio warning, a speech gate that hears the far end of the table (M1) | build | O2, O1 | E4, E5 | 4 | 2 | done | 2026-10-19 | plan M1 |
| B4 | Separate speakers after Stop, then name, merge and reassign them; names reach the notes (M2–M3) | build | O2 | E4 | 5 | 4 | next | 2026-11-17 | plan M2–M3; `docs/DECISIONS.md` D-007 |
| B5 | Imports return timed segments and get speakers separated (M4) | build | O2 | E7 | 3 | 2 | next | 2026-10-16 | plan M4 |
| B6 | Confirm the second laptop is offered the next release on its own | learn | O4 | E9 | 3 | 1 | next | 2026-10-16 | `KORERO_STATE.md` |
| B7 | Remember voices across meetings | build | O2 | E10 | 2 | 4 | later | 2026-10-16 | plan D2; must meet E11 if built |
| B8 | Hybrid meetings (room plus remote people): stop remote speech appearing twice (M5) | learn | O2 | E4, E13 | 2 | 2 | later | 2026-10-16 | plan M5 |
| B10 | Local AI that sets itself up: Kōrero runs its own Ollama, "Check local AI" explains what is wrong, the setup guide ends checked, and every failed clean-up records why (D-014) | build | O5 | E14, E15 | 4 | 4 | done | 2026-11-20 | `KORERO_LOCAL-AI-BUNDLE_REVIEW_2026-11-17.md` |
| B11 | Numbers, money, percentages, dates, times and measures written as figures on every dictation, rule-based and offline (`audio_toolkit/written_forms.rs`) | build | O3 | E16 | 4 | 3 | done | 2026-11-26 | `KORERO_1.50_NUMBERS-PLAN_2026-11-22.md` |
| B13 | Known email addresses: a misheard address that sounds like exactly one of the user's own is written as that address on dictation; correcting an address in History offers to remember it (`audio_toolkit/known_addresses.rs`) | build | O3 | E17 | 3 | 2 | done | 2026-11-26 | `KORERO_1.51_KNOWN-ADDRESSES_2026-11-26.md` |
| B14 | Learn mishearings of names from the corrections the user makes in Dictation history: seen twice, then made automatically on dictation; switches itself off if changed back (`learning.rs`, D-015) | build | O3 | E18 | 4 | 2 | done | 2026-11-26 | `KORERO_LEARNING_APPROACH_2026-11-26.md` |
| B15 | Probe: after a paste, can Kōrero read the text back from the applications Nic dictates into, and again after he edits it? Decides whether learning can follow corrections made outside Kōrero | learn | O3 | E18 | 4 | 1 | next | 2026-11-26 | same |
| B12 | Compare `text-processing-rs` (a Rust port of NVIDIA NeMo's formatting grammars) against B11's tests: replace, borrow grammars, or drop | learn | O3 | E16 | 2 | 2 | later | 2026-11-22 | same |
| B9 | Record and score the 108-line te reo take; decide on the lexicon work from the number | learn | O3 | E8 | 3 | 2 | later | 2026-09-25 | `KORERO_PLAN_2026-09-25.md` |

## Decisions and why

Dated one-liners for every reorder, drop or gate decision, newest first. Larger product decisions go to
`docs/DECISIONS.md`.

- 2026-12-22: B10 shipped in 1.49.0 (20 Nov) and B14 in 1.52.0 (26 Nov), so both are done and **Now is empty (0 of 3)**; Nic picks what comes next. 1.55 to 1.59 were trust, security and reliability releases and work Nic asked for directly, so they were not ranked here. The target dates for O1 and O4 (30 Nov) and O2 and O5 (18 Dec) have passed and their measures have not been taken; 1.59.0 is aimed at O1.
- 2026-11-26: Nic chose B14 ("red team review and then determine the approach", then "execute, please"). The red team ruled out matching vocabulary by sound as a rewriter: "for an emergency" scores closer to "Fire and Emergency" than "foreign emergency" does, and that phrase is in his own meetings. So a sound match only judges an edit he actually made. B11 and B13 shipped (1.50.0, 1.51.0) and are done; Now holds B10 and B14 (2 of 3). B15 (reading corrections back from other applications) is a probe in Next: nothing is built on it until the probe gives a number, and it stays opt-in.
- 2026-11-26: Nic chose B13 ("option C is the best one to go. Red team review and then execute"): his own addresses matched by sound, dictation only, exactly one match or nothing; learning comes from corrections made in History (a Remember card), not from reading other apps after pasting, which stays out until he decides on it. Now holds B10, B11 and B13 (3 of 3).
- 2026-11-22: Nic chose B11 ("I like option A … please execute this"): numbers written as figures by fixed rules on every dictation, both shortcuts, no AI. B12 (the NeMo grammar port) goes to Later at his request. B11 is built without the `text2num` crate the plan named: measured on 22 Nov, the crate handled only plain numbers, and every other rule (money, dates, times, phones, the guards) had to be Kōrero's own, so a client-installed dependency bought little. Defaults until Nic says otherwise: `3:30 pm`, a comma from 1,000, one to nine as words in prose. Now holds B10 and B11 (2 of 3).
- 2026-11-17: Nic chose B10 for Now ("Add O5 + B10 to Now"), with Kōrero running its own Ollama (D-014), a model bake-off gating 1.49, and a "Send report to Kyt" email the user reviews and sends. B1 and B3 shipped in 1.45.0 and are done; B4's naming shipped in 1.46, and its merge, split and reassign move to Next. Now holds B10 alone (1 of 3).
- 2026-11-12: Clients now have Kōrero (Nic: "I've given this to clients"), so "external users parked" (20 Sept) no longer holds: fixes that reach other people's installs (lost cloud keys, the updater) rank first. 1.45.1 released for that. Then 1.46 on a call's saved transcript (D-011): rebuilt from the recordings after Stop, callers told apart and nameable, notes written without being asked. Naming speakers (part of B4's M3) shipped with it; merge, split and reassign are still to come. The accuracy set built from corrections (replacing B9's recording) was not built in this round.
- 2026-10-17: B3 built on `feat/in-room`: "On a call" or "In the room" is chosen before Record; room meetings record the mic only and rebuild the transcript by speaker turn (D-009). Nic's 26 s test meeting (in-person) produced no lines: the recording held no speech the model could recognise, even at nine times the volume.
- 2026-10-16: B4, first slice built on `feat/diarise`: the engine and a "Separate speakers" action on the Audio tab, with speaker labels reaching copy, export, search, Ask and the notes. Mean error 21.5% on the AMI check (bar 25%). Still to come in B4: naming, merge and split (M3), and splitting lines where the speaker changes mid-sentence.
- 2026-10-16: Nic: "Execute D007". B4 moves to Now beside B1 and B3 (3 of 3), and is built on its own branch from `main`, ahead of B3 (M1); D-007 is Accepted.
- 2026-10-16: First brief (dev-product Mode A). Proposed order, for Nic to confirm: B1 then B3 in Now; B6, B4 and B5
  in Next. Nic sets the order; this is the session's proposal.
- 2026-10-16: B2 done. M0 found in-room separation workable on the room microphone (mean error 23.1% on four AMI
  far-field meetings, collar 0.25), but only with a different embedding model from the one `pyannote-rs` ships
  (D-007, L-012). Nic accepted D-007 the same evening.
- 2026-10-16: The "How many people?" prompt was dropped from B3. Told the count, the clusterer did worse (31.5%) than
  finding the count itself (23.1%).
- 2026-10-16: B5 rests on a hypothesis (E7: room meetings get recorded on a phone), so it ranks below B4. Asking Nic
  how he records room meetings would settle it.
- 2026-10-16: **O3 has no bet in Now or Next (checker WARN).** B9's kill date (2 Oct, `KORERO_PLAN_2026-09-25.md`)
  passed with no record of the te reo take. Nic to decide: drop B9 and park O3, or schedule the 25-minute take.
- 2026-10-16: Fixes are not ranked here and skip the gate: cloud provider keys lost on restart (L-007) and the
  release line-ending stop (L-004) are the two open ones.
- 2026-09-20: External users parked (Nic): the brief optimises for Nic's own use until that changes.
