import { describe, expect, test } from "bun:test";
import { fmtBytes } from "../src/components/meetings/model";

// Kōrero 1.56.1: the "space used" figure in the Meetings footer.
describe("fmtBytes", () => {
  test("shows sizes the way Windows Explorer does", () => {
    expect(fmtBytes(0)).toBe("0 KB");
    expect(fmtBytes(500)).toBe("0 KB");
    expect(fmtBytes(2048)).toBe("2 KB");
    expect(fmtBytes(1.9 * 1024 * 1024)).toBe("1.9 MB");
    expect(fmtBytes(290 * 1024 * 1024)).toBe("290 MB");
    expect(fmtBytes(5.03 * 1024 ** 3)).toBe("5.0 GB");
  });

  test("never shows nonsense for a bad number", () => {
    expect(fmtBytes(Number.NaN)).toBe("0 KB");
    expect(fmtBytes(-5)).toBe("0 KB");
  });
});
