import { describe, expect, test } from "bun:test";
import {
  dayHeading,
  dayKey,
  groupByDay,
  relativeDay,
} from "../src/components/settings/history/historyDays";

const at = (iso: string) => Math.floor(new Date(iso).getTime() / 1000);

describe("History by day (1.61)", () => {
  const now = new Date("2026-12-24T09:00:00");

  test("today and yesterday go by the calendar, not by 24 hours", () => {
    expect(relativeDay(at("2026-12-24T00:05:00"), now)).toBe("today");
    expect(relativeDay(at("2026-12-23T23:55:00"), now)).toBe("yesterday");
    expect(relativeDay(at("2026-12-23T00:01:00"), now)).toBe("yesterday");
    expect(relativeDay(at("2026-12-22T23:59:00"), now)).toBeNull();
  });

  test("older days are named, with the year only when it isn't this one", () => {
    expect(dayHeading(at("2026-12-22T10:00:00"), now, "en")).toContain(
      "22 December",
    );
    expect(dayHeading(at("2026-12-22T10:00:00"), now, "en")).not.toContain(
      "2026",
    );
    expect(dayHeading(at("2025-12-22T10:00:00"), now, "en")).toContain("2025");
  });

  test("entries keep their order and split where the day changes", () => {
    const e = (iso: string) => ({ timestamp: at(iso) });
    const days = groupByDay([
      e("2026-12-24T08:00:00"),
      e("2026-12-24T07:00:00"),
      e("2026-12-23T22:00:00"),
      e("2026-12-21T10:00:00"),
    ]);
    expect(days.map((d) => d.entries.length)).toEqual([2, 1, 1]);
    expect(days[0].key).toBe(dayKey(at("2026-12-24T08:00:00")));
  });
});
