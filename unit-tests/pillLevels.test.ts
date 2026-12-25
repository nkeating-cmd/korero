import { describe, expect, test } from "bun:test";
import {
  barScales,
  HANDS_FREE_BARS,
  smoothLevels,
} from "../src/overlay/pillLevels";

describe("the pill's sound meter (1.61)", () => {
  test("bars breathe at silence and are never flat", () => {
    const quiet = barScales(Array(16).fill(0), 0.5);
    expect(quiet).toHaveLength(9);
    for (const v of quiet) {
      expect(v).toBeGreaterThanOrEqual(0.12);
      expect(v).toBeLessThanOrEqual(0.18);
    }
  });

  test("sound rides on top, up to full height", () => {
    const loud = barScales(Array(16).fill(1), 0.5);
    expect(loud.every((v) => v === 1)).toBe(true);
  });

  test("a level counts for more now that they come 30 a second", () => {
    const once = smoothLevels(Array(16).fill(0), Array(16).fill(1));
    expect(once[0]).toBeCloseTo(0.55);
    expect(smoothLevels([0.5], [])[0]).toBeCloseTo(0.225);
  });

  test("hands-free picks five of the nine bars", () => {
    expect(HANDS_FREE_BARS).toHaveLength(5);
    expect(HANDS_FREE_BARS.every((i) => i >= 0 && i < 9)).toBe(true);
  });
});
