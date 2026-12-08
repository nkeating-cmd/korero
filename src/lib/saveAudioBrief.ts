// Kōrero (1.54.1, audit F2): save a rendered audio brief through a Save-As
// dialog. The Download links this replaces worked by navigating the main
// window to the asset protocol, which the navigation guard now refuses. The
// backend copies only Kōrero's own brief files.

import { save as saveFileDialog } from "@tauri-apps/plugin-dialog";
import { toast } from "sonner";
import { commands } from "@/bindings";

export async function saveAudioBrief(sourcePath: string): Promise<void> {
  const ext = sourcePath.toLowerCase().endsWith(".wav") ? "wav" : "mp3";
  try {
    const chosen = await saveFileDialog({
      title: "Save audio brief",
      defaultPath: `audio-brief.${ext}`,
      filters: [
        { name: ext === "wav" ? "WAV audio" : "MP3 audio", extensions: [ext] },
      ],
    });
    if (!chosen) return;
    const r = await commands.meetingSaveAudioBriefTo(sourcePath, chosen);
    if (r.status === "ok") toast.success(`Saved ${r.data}`);
    else toast.error(`Could not save: ${r.error}`);
  } catch (e) {
    toast.error(
      `Could not save: ${e instanceof Error ? e.message : String(e)}`,
    );
  }
}
