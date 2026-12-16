import { chromium, type Page } from "@playwright/test";
import { readFileSync } from "fs";
import { installTauriMock } from "../../tests/support/tauriMock";
import { extra, meetings, demoMeeting } from "./fixtures";
import { installEmitter } from "./emitter";
import { feedLive } from "./shoot-lib";
const OUT = process.env.MEDIA_OUT ?? ".media";
const W = 1440,
  H = 900;
const icon =
  "data:image/png;base64," +
  readFileSync("src-tauri/icons/128x128@2x.png").toString("base64");
const b = await chromium.launch(
  process.env.KORERO_CHROMIUM
    ? { executablePath: process.env.KORERO_CHROMIUM }
    : {},
);

async function rec(
  name: string,
  over: Record<string, unknown>,
  run: (p: Page) => Promise<void>,
) {
  const ctx = await b.newContext({
    viewport: { width: W, height: H },
    timezoneId: "Pacific/Auckland",
    locale: "en-NZ",
    recordVideo: { dir: `${OUT}/video/${name}`, size: { width: W, height: H } },
  });
  const p = await ctx.newPage();
  p.on("pageerror", (e) => console.log("ERR", e.message));
  await installTauriMock(p, meetings, { ...extra, ...over });
  await installEmitter(p);
  await run(p);
  await ctx.close();
}
const card = (
  title: string,
  lines: string[],
  small = "",
) => `<!doctype html><html><body style="margin:0;background:#0d0d0f;height:${H}px;display:flex;align-items:center;justify-content:center;font-family:Inter,sans-serif;color:#fff">
<div style="text-align:center;animation:f .6s ease-out both"><img src="${icon}" style="width:120px;height:120px"/>
<div style="font-size:76px;font-weight:700;margin-top:18px;letter-spacing:-1px">${title}</div>
${lines.map((l, i) => `<div style="font-size:${i ? 26 : 34}px;color:${i ? "#c7c7cc" : "#e6e6ea"};margin-top:${i ? 10 : 20}px">${l}</div>`).join("")}
${small ? `<div style="font-size:18px;color:#8e8e93;margin-top:36px">${small}</div>` : ""}</div>
<style>@keyframes f{from{opacity:0;transform:translateY(12px)}to{opacity:1;transform:none}}</style></body></html>`;
async function caption(p: Page, text: string) {
  await p.evaluate((t) => {
    let el = document.getElementById("__cap") as HTMLDivElement | null;
    if (!el) {
      el = document.createElement("div");
      el.id = "__cap";
      el.style.cssText =
        "position:fixed;left:50%;bottom:28px;transform:translateX(-50%);z-index:2147483647;background:rgba(11,99,206,.96);color:#fff;font:600 24px Inter,sans-serif;padding:14px 26px;border-radius:14px;box-shadow:0 10px 40px rgba(0,0,0,.5);max-width:1100px;text-align:center;transition:opacity .35s";
      document.body.appendChild(el);
    }
    el.style.opacity = "0";
    setTimeout(() => {
      el!.textContent = t;
      el!.style.opacity = "1";
    }, 200);
  }, text);
  await p.waitForTimeout(250);
}
const nav = (p: Page, label: string) =>
  p.getByText(label, { exact: true }).first().click();

await rec("intro", {}, async (p) => {
  await p.setContent(
    card("Kōrero", [
      "Private dictation and meeting notes for Windows.",
      "Your audio never leaves your computer.",
    ]),
  );
  await p.waitForTimeout(3600);
});
let liveStart = 0;
await rec(
  "a",
  {
    meeting_recording_status: {
      elapsed_secs: 754,
      system_captured: true,
      paused: false,
      room: false,
    },
  },
  async (p) => {
    const t0 = Date.now();
    await p.goto("http://localhost:1420/");
    await p.waitForTimeout(1200);
    await nav(p, "Meetings");
    await feedLive(p, 1200, false);
    await caption(
      p,
      "Record a Teams or Zoom call. No bot joins. Both sides are transcribed live, on your laptop.",
    );
    liveStart = (Date.now() - t0) / 1000;
    await feedLive(p, 7500);
    await p.waitForTimeout(500);
  },
);
console.log("LIVESTART", liveStart);
await rec("b", {}, async (p) => {
  await p.goto("http://localhost:1420/");
  await p.waitForTimeout(1200);
  await nav(p, "Meetings");
  await p.waitForTimeout(400);
  await caption(
    p,
    "Press Stop: Kōrero rebuilds the transcript and tells the speakers apart.",
  );
  await p.getByRole("button", { name: demoMeeting.title }).click();
  await p.waitForTimeout(3800);
  await caption(
    p,
    "The notes write themselves, with an AI model running on your own computer.",
  );
  await p.getByRole("tab", { name: "Notes" }).click();
  await p.waitForTimeout(3800);
  await caption(
    p,
    "Dictate into any app. Kōrero tidies it up and learns the names you correct.",
  );
  await nav(p, "Dictation history");
  await p.waitForTimeout(3400);
  await nav(p, "Today");
  await p.waitForTimeout(400);
  await p.keyboard.press("Control+k");
  await p.waitForTimeout(300);
  await caption(
    p,
    "Search everything. Macrons optional: “whanau” finds “whānau”.",
  );
  await p.keyboard.type("whanau", { delay: 110 });
  await p.waitForTimeout(2600);
  await p.keyboard.press("Escape");
  await caption(
    p,
    "Kōrero picks a local AI model that fits your computer, and checks it works.",
  );
  await nav(p, "AI clean-up & notes");
  await p.waitForTimeout(3600);
  await p.setContent(
    card(
      "Kōrero",
      ["Free and open source · Windows", "github.com/nkeating-cmd/korero"],
      "Made in Aotearoa New Zealand · demo data shown",
    ),
  );
  await p.waitForTimeout(3500);
});
await b.close();
console.log("done");
