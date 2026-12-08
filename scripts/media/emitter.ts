import type { Page } from "@playwright/test";
/** Lets a script fire Tauri events at the page: window.__emit(name, payload). */
export async function installEmitter(page: Page) {
  await page.addInitScript(() => {
    const w = window as any;
    const ls: { event: string; handler: number; id: number }[] = [];
    let n = 1000;
    const wrap = () => {
      const t = w.__TAURI_INTERNALS__;
      if (!t || t.__wrapped) return;
      const inner = t.invoke;
      t.invoke = async (cmd: string, args: any) => {
        if (cmd === "plugin:event|listen") {
          n += 1;
          ls.push({ event: args.event, handler: args.handler, id: n });
          return n;
        }
        if (cmd === "plugin:event|unlisten") return null;
        return inner(cmd, args);
      };
      t.__wrapped = true;
    };
    wrap();
    w.__emit = (event: string, payload: unknown) => {
      for (const l of ls)
        if (l.event === event) {
          const cb = w["_" + l.handler];
          if (cb) cb({ event, id: l.id, payload });
        }
    };
  });
}
