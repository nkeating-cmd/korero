import type { Page } from "@playwright/test";
let fed = 0;
export async function feedLive(p: Page, ms: number, withLines = true) {
  const lines: [string, string][] = [
    ["you", "Kia ora koutou, thanks for making time."],
    ["others", "Mōrena. I've had the builder's numbers back."],
    [
      "others",
      "If we do the kitchen and the accessible toilet first, we're at about seventy-six thousand.",
    ],
    ["you", "Great. Let's cap stage one at eighty-four with contingency."],
    ["others", "Agreed. I'll get the revised quote confirmed by Friday."],
  ];
  const steps = Math.floor(ms / 120);
  for (let i = 0; i < steps; i++) {
    const t = i / 8;
    await p.evaluate(
      ([a, b, w]) => {
        (window as any).__emit("meeting-level", {
          source: "you",
          level: a,
          written: w,
        });
        (window as any).__emit("meeting-level", {
          source: "others",
          level: b,
          written: w,
        });
      },
      [
        Math.max(0, 0.25 + 0.2 * Math.sin(t * 2.1) + 0.15 * Math.random()),
        Math.max(0, 0.3 + 0.25 * Math.sin(t * 1.3 + 1) + 0.15 * Math.random()),
        (754 + fed++ * 0.12) * 16000,
      ] as const,
    );
    if (withLines && i % Math.floor(steps / lines.length) === 0) {
      const l = lines[Math.floor(i / Math.floor(steps / lines.length))];
      if (l)
        await p.evaluate(
          ([s, x]) =>
            (window as any).__emit("meeting-live-segment", {
              source: s,
              text: x,
            }),
          l,
        );
    }
    await p.waitForTimeout(120);
  }
}
