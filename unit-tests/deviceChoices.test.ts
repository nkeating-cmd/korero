import { describe, expect, test } from "bun:test";
import { deviceChoices } from "../src/components/meetings/deviceChoices";
import type { MeetingDeviceList } from "../src/bindings";

const t = (key: string, vars?: Record<string, string>) =>
  vars?.name ? `${key}(${vars.name})` : key;

const list = (over: Partial<MeetingDeviceList> = {}): MeetingDeviceList => ({
  mics: [
    { id: "{laptop}", name: "Laptop Mic", is_default: true },
    { id: "{brio}", name: "Microphone (2- Logitech BRIO)", is_default: false },
  ],
  outputs: [
    { id: "{speakers}", name: "Speakers", is_default: true },
    { id: "{prox2}", name: "Headphones (PRO X 2)", is_default: false },
  ],
  mic: null,
  output: null,
  dictation_mic: "Laptop Mic",
  ...over,
});

describe("meeting device pickers", () => {
  test("the defaults lead each list and are chosen when nothing is saved", () => {
    const you = deviceChoices(list(), "you", t);
    expect(you.items[0]).toEqual({
      value: "",
      label: "meetingDevices.sameAsDictation(Laptop Mic)",
    });
    expect(you.value).toBe("");
    const others = deviceChoices(list(), "others", t);
    expect(others.items[0]).toEqual({
      value: "",
      label: "meetingDevices.followDefault(Speakers)",
    });
    expect(others.items.map((i) => i.value)).toEqual([
      "",
      "{speakers}",
      "{prox2}",
    ]);
  });

  test("a saved device is matched by ID first, even after Windows renames it", () => {
    // The BRIO was renamed after a replug, and another device now has its old name.
    const base = list();
    const you = deviceChoices(
      {
        ...base,
        mics: [
          {
            id: "{other}",
            name: "Microphone (Logitech BRIO)",
            is_default: false,
          },
          ...base.mics,
        ],
        mic: { id: "{brio}", name: "Microphone (Logitech BRIO)" },
      },
      "you",
      t,
    );
    expect(you.value).toBe("{brio}");
  });

  test("a saved device that is gone stays visible, marked", () => {
    const others = deviceChoices(
      list({ output: { id: "{gone}", name: "Old Headset" } }),
      "others",
      t,
    );
    expect(others.value).toBe("{gone}");
    expect(others.items.at(-1)).toEqual({
      value: "{gone}",
      label: "meetingDevices.notConnected(Old Headset)",
    });
  });
});
