import { chromium, type Page } from "@playwright/test";
import { installTauriMock } from "../../tests/support/tauriMock";
import { extra, meetings, demoMeeting } from "./fixtures";
import { installEmitter } from "./emitter";
import { feedLive } from "./shoot-lib";
const OUT = process.env.MEDIA_OUT ?? ".media";
import { mkdirSync } from "fs";
mkdirSync(`${OUT}/shots`, { recursive: true });
mkdirSync(`${OUT}/out`, { recursive: true });
const b = await chromium.launch(
  process.env.KORERO_CHROMIUM
    ? { executablePath: process.env.KORERO_CHROMIUM }
    : {},
);
const which = process.argv.slice(2);
async function page(over: Record<string, unknown> = {}): Promise<Page> {
  const ctx = await b.newContext({
    viewport: { width: 1440, height: 900 },
    deviceScaleFactor: 2,
    timezoneId: "Pacific/Auckland",
    locale: "en-NZ",
  });
  const p = await ctx.newPage();
  p.on("pageerror", (e) => console.log("ERR", e.message));
  await installTauriMock(p, meetings, { ...extra, ...over });
  await installEmitter(p);
  await p.goto("http://localhost:1420/");
  await p.waitForTimeout(1500);
  return p;
}
const nav = (p: Page, label: string) =>
  p.getByText(label, { exact: true }).first().click();
const overrides: Record<string, Record<string, unknown>> = {
  live: {
    meeting_recording_status: {
      elapsed_secs: 754,
      system_captured: true,
      paused: false,
      room: false,
    },
  },
};
const shots: Record<string, (p: Page) => Promise<void>> = {
  live: async (p) => {
    await nav(p, "Meetings");
    await p.waitForTimeout(800);
    await feedLive(p, 6000);
  },
  brief2: async (p) => {
    await nav(p, "Audio briefs");
    await p
      .getByLabel("Source text")
      .fill(
        "Community hall refit, 3 December. Stage one is the kitchen and accessible toilet, capped at $84,000 including contingency. Aroha confirms the builder's quote by Friday; Sam drafts the community fund application in January.",
      );
    await p.getByRole("button", { name: "Draft script" }).click();
    await p.waitForTimeout(1200);
  },
  today: async () => {},
  transcript: async (p) => {
    await nav(p, "Meetings");
    await p.getByRole("button", { name: demoMeeting.title }).click();
    await p.waitForTimeout(800);
  },
  notes: async (p) => {
    await nav(p, "Meetings");
    await p.getByRole("button", { name: demoMeeting.title }).click();
    await p.getByRole("tab", { name: "Notes" }).click();
    await p.waitForTimeout(800);
  },
  history: async (p) => {
    await nav(p, "Dictation history");
    await p.waitForTimeout(800);
  },
  cleanup: async (p) => {
    await nav(p, "AI clean-up & notes");
    await p.waitForTimeout(1200);
  },
  models: async (p) => {
    await nav(p, "Speech models");
    await p.waitForTimeout(1000);
  },
  briefs: async (p) => {
    await nav(p, "Audio briefs");
    await p.waitForTimeout(800);
  },
  search: async (p) => {
    await p.keyboard.press("Control+k");
    await p.keyboard.type("whanau");
    await p.waitForTimeout(800);
  },
};
for (const [name, fn] of Object.entries(shots)) {
  if (which.length && !which.includes(name)) continue;
  const p = await page(overrides[name] ?? {});
  try {
    await fn(p);
    await p.screenshot({ path: `${OUT}/shots/${name}.png` });
    console.log("ok", name);
  } catch (e) {
    console.log("FAIL", name, String(e).slice(0, 200));
  }
  await p.context().close();
}
await b.close();
