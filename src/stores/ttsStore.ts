// Kōrero 1.54 (D-017): which voice reads audio briefs, shared by the Models
// page, the Audio Brief page and the Meetings "Audio brief" button, so all three
// agree on whether Render can run and why not.

import { create } from "zustand";
import { commands, type TtsStatus } from "@/bindings";

interface TtsState {
  status: TtsStatus | null;
  refresh: () => Promise<TtsStatus | null>;
  setStatus: (s: TtsStatus) => void;
}

export const useTtsStore = create<TtsState>((set) => ({
  status: null,
  refresh: async () => {
    try {
      const s = await commands.ttsStatus();
      set({ status: s });
      return s;
    } catch {
      return null;
    }
  },
  setStatus: (s) => set({ status: s }),
}));

/** The plain reason Render is disabled, or null when it can run. */
export const renderBlockedReason = (s: TtsStatus | null): string | null =>
  s === null ? "Checking the voice…" : s.ready ? null : (s.reason ?? "No voice is set up yet.");
