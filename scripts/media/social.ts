import { chromium } from "@playwright/test";
import { readFileSync } from "fs";
const OUT = process.env.MEDIA_OUT ?? ".media";
const b64 = (f: string) =>
  "data:image/png;base64," + readFileSync(f).toString("base64");
const b = await chromium.launch(
  process.env.KORERO_CHROMIUM
    ? { executablePath: process.env.KORERO_CHROMIUM }
    : {},
);
const p = await b.newPage({
  viewport: { width: 1280, height: 640 },
  deviceScaleFactor: 1,
});
await p.setContent(`<!doctype html><body style="margin:0;width:1280px;height:640px;background:radial-gradient(1200px 600px at 85% 30%,#0b2a52 0%,#0d0d0f 60%);font-family:Inter,sans-serif;color:#fff;overflow:hidden;position:relative">
<div style="position:absolute;left:64px;top:150px;width:520px">
<div style="display:flex;align-items:center;gap:18px"><img src="${b64("src-tauri/icons/128x128@2x.png")}" style="width:84px;height:84px"/><div style="font-size:72px;font-weight:700;letter-spacing:-1px">Kōrero</div></div>
<div style="font-size:34px;font-weight:600;margin-top:28px;line-height:1.2">Private dictation and meeting notes for Windows.</div>
<div style="font-size:24px;color:#c7c7cc;margin-top:16px">Your audio never leaves your computer.</div>
<div style="font-size:18px;color:#8e8e93;margin-top:30px">Free and open source · Made in Aotearoa New Zealand</div></div>
<img src="${b64(`${OUT}/out/transcript.png`)}" style="position:absolute;left:640px;top:70px;width:900px;border-radius:14px;box-shadow:0 30px 80px rgba(0,0,0,.6);border:1px solid #2a2a2e"/>
</body>`);
await p.waitForTimeout(500);
await p.screenshot({ path: `${OUT}/out/social-preview.png` });
await b.close();
