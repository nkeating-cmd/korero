// Kōrero 1.42: the contract between the recorder (main window) and the
// companion window. Types and constants only — importing this file must not
// start anything, because the companion imports it too.

import type { MeetingFlag, MeetingMode } from "../components/meetings/model";
import type { MeetingDeviceList } from "../bindings";

export interface LiveSegment {
  source: string;
  text: string;
  /** Seconds into the recording when the line arrived. */
  atSec: number;
}

export interface CaptureWarning {
  at: number;
  text: string;
}

/** What the companion window needs to draw itself. */
export interface RecorderSnapshot {
  recording: boolean;
  paused: boolean;
  stopping: boolean;
  elapsedBase: number;
  runStartedAt: number | null;
  systemCaptured: boolean | null;
  title: string;
  live: LiveSegment[];
  flags: MeetingFlag[];
  warnings: CaptureWarning[];
  devices: { mic: string; system: string } | null;
  /** 1.58 (D2): what the device menus on the live cards offer. */
  deviceOptions: MeetingDeviceList | null;
  /** 1.45: the meeting type chosen for the next recording. */
  mode: MeetingMode;
  /** 1.45: the type of the meeting being recorded, if one is. */
  recordingMode: MeetingMode | null;
}

export type RecorderCommand =
  | { action: "pause" }
  | { action: "resume" }
  | { action: "stop" }
  | { action: "flag"; label?: string }
  | { action: "title"; title: string }
  | { action: "dismiss-warning"; at: number }
  /** Start a new meeting from the companion. */
  | { action: "start"; mode?: MeetingMode }
  /** 1.45: choose the meeting type before starting. */
  | { action: "mode"; mode: MeetingMode }
  /** Bring the main window forward on the meeting (live, or the newest). */
  | { action: "open" }
  /** 1.58 (D2): record a side from another device (null = its default). */
  | { action: "device"; side: "you" | "others"; id: string | null }
  /** 1.58 (D2): refresh the device lists (a menu was opened). */
  | { action: "devices" }
  | { action: "hello" };

export const RECORDER_STATE_EVENT = "korero://recorder-state";
export const RECORDER_COMMAND_EVENT = "korero://recorder-command";
export const COMPANION_LABEL = "recorder";

/** Seconds recorded so far, pauses excluded. */
export const elapsedOf = (s: {
  elapsedBase: number;
  runStartedAt: number | null;
}): number =>
  s.elapsedBase +
  (s.runStartedAt !== null ? Math.max(0, (Date.now() - s.runStartedAt) / 1000) : 0);

