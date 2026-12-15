// Kōrero 1.58 (D1): the entries of the meeting device pickers. Pure, so the
// rules are tested without a window (unit-tests/deviceChoices.test.ts).
import type { DeviceChange, MeetingDeviceList } from "@/bindings";

export type DeviceSide = "you" | "others";

export interface DeviceChoice {
  /** An endpoint ID, or "" for the side's default. */
  value: string;
  label: string;
}

type T = (key: string, vars?: Record<string, string>) => string;

/**
 * You: "Same as dictation", then every microphone. Others: "Follow Windows
 * default", then every output. A saved device that is not connected stays in
 * the list (marked), so the picker never silently shows a different choice.
 */
export const deviceChoices = (
  list: MeetingDeviceList | null,
  side: DeviceSide,
  t: T,
): { items: DeviceChoice[]; value: string } => {
  if (!list) return { items: [], value: "" };
  const devices = side === "you" ? list.mics : list.outputs;
  const saved = side === "you" ? list.mic : list.output;
  const def = devices.find((d) => d.is_default)?.name;
  const first: DeviceChoice =
    side === "you"
      ? {
          value: "",
          label: list.dictation_mic
            ? t("meetingDevices.sameAsDictation", { name: list.dictation_mic })
            : t("meetingDevices.sameAsDictationDefault"),
        }
      : {
          value: "",
          label: def
            ? t("meetingDevices.followDefault", { name: def })
            : t("meetingDevices.followDefaultPlain"),
        };
  const items: DeviceChoice[] = [
    first,
    ...devices.map((d) => ({ value: d.id, label: d.name })),
  ];
  if (!saved) return { items, value: "" };
  // By endpoint ID first; by name only when the ID is gone (as the backend).
  const match =
    devices.find((d) => d.id === saved.id) ??
    devices.find((d) => d.name === saved.name);
  if (match) return { items, value: match.id };
  return {
    items: [
      ...items,
      {
        value: saved.id,
        label: t("meetingDevices.notConnected", { name: saved.name }),
      },
    ],
    value: saved.id,
  };
};

/**
 * 1.58 (D2): a device change in words, for a toast and the meeting's "What
 * happened" notes. `clock` formats the recording time (fmtClock).
 */
export const deviceNote = (
  c: DeviceChange,
  t: T,
  clock: (secs: number) => string,
): string => {
  const side = c.side === "you" ? "You" : "Others";
  const reason = ["user", "default", "lost", "missing"].includes(c.reason)
    ? c.reason
    : "user";
  const key = `meetingDevices.changed${side}_${reason}`;
  return t(key, { device: c.device, time: clock(c.at_secs) });
};
