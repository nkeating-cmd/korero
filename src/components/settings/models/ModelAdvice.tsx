/* eslint-disable i18next/no-literal-string */
import React from "react";
import { Check, Loader2 } from "lucide-react";
import type { ModelInfo } from "@/bindings";
import type { ModelCardStatus } from "@/components/onboarding";
import { Button } from "@/components/ui/Button";
import { formatModelSize } from "@/lib/utils/format";
import { adviceFor, shortName } from "./advicePicks";

interface Props {
  models: ModelInfo[];
  currentModel: string;
  status: (id: string) => ModelCardStatus;
  onUse: (id: string) => void;
  onDownload: (id: string) => void;
}

const BUSY: Partial<Record<ModelCardStatus, string>> = {
  downloading: "Downloading…",
  verifying: "Checking…",
  extracting: "Unpacking…",
  switching: "Switching…",
};

/**
 * Kōrero 1.61 (B4): which model to use, from the models this copy of Kōrero
 * offers, with the one in use and a one-click Use or Download for each pick.
 */
export const ModelAdvice: React.FC<Props> = ({
  models,
  currentModel,
  status,
  onUse,
  onDownload,
}) => {
  const a = adviceFor(models, currentModel);

  const action = (m: ModelInfo) => {
    const s = status(m.id);
    if (s === "active") {
      return (
        <span className="inline-flex items-center gap-1 text-[12.5px] font-medium text-[var(--kx-accent-ink)]">
          <Check size={14} /> In use
        </span>
      );
    }
    const busy = BUSY[s];
    if (busy) {
      return (
        <span className="inline-flex items-center gap-1.5 kx-meta">
          <Loader2 size={13} className="animate-spin" /> {busy}
        </span>
      );
    }
    return s === "available" ? (
      <Button
        variant="secondary"
        size="sm"
        onClick={() => onUse(m.id)}
        aria-label={`Use ${shortName(m)}`}
      >
        Use
      </Button>
    ) : (
      <Button
        variant="secondary"
        size="sm"
        onClick={() => onDownload(m.id)}
        aria-label={`Download ${shortName(m)}`}
      >
        Download · {formatModelSize(Number(m.size_mb))}
      </Button>
    );
  };

  const row = (title: string, pick: ModelInfo | null, why: React.ReactNode) =>
    pick && (
      <div className="flex items-start gap-3 py-2.5 border-t border-[var(--kx-hairline)] first:border-t-0">
        <div className="flex-1 min-w-0">
          <p className="text-[13.5px] text-[var(--kx-ink-read)]">
            <span className="kx-overline mr-2">{title}</span>
            <span className="font-semibold">{shortName(pick)}</span>
          </p>
          <p className="kx-meta mt-0.5">{why}</p>
        </div>
        <div className="shrink-0 pt-0.5">{action(pick)}</div>
      </div>
    );

  return (
    <section
      aria-label="Choosing a model"
      className="rounded-xl border border-glass-border bg-glass-surface-thin px-3.5 py-2.5"
    >
      <div className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1 pb-1">
        <h3 className="text-sm font-semibold text-text">Choosing a model</h3>
        {/* Said here only when the model in use isn't one of the picks. */}
        {a.inUse &&
          a.inUse.id !== a.english?.id &&
          a.inUse.id !== a.reo?.id && (
            <span className="kx-meta">
              In use:{" "}
              <span className="text-text font-medium">
                {shortName(a.inUse)}
              </span>
            </span>
          )}
      </div>
      {row(
        "Everyday English",
        a.english,
        <>
          The quickest here, and accurate.
          {a.englishBest &&
            ` Most accurate: ${shortName(a.englishBest)} (slower, ${formatModelSize(Number(a.englishBest.size_mb))}).`}
        </>,
      )}
      {row(
        "Te reo Māori",
        a.reo,
        <>
          {a.reoOnlyWhisper
            ? "Only Whisper lists te reo Māori and hears your custom words as you speak."
            : "These models list te reo Māori: " +
              a.reoModels.map(shortName).join(", ") +
              "."}
          {a.reoBest &&
            a.reo &&
            a.reoBest.id !== a.reo.id &&
            ` ${shortName(a.reoBest)} is more accurate but slower.`}{" "}
          Try a short recording first.
        </>,
      )}
    </section>
  );
};
