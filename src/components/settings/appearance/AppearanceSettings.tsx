import React, { useRef } from "react";
import { useTranslation } from "react-i18next";
import { Check, Monitor, Moon, RotateCcw, Sun } from "lucide-react";
import {
  BACKGROUNDS,
  MATERIALS,
  THEME_MODES,
  resetAppearance,
  setAppearance,
  systemTheme,
  useAppearance,
  type Background,
  type Material,
  type ResolvedTheme,
} from "@/lib/appearance";
import { ToggleSwitch } from "../../ui/ToggleSwitch";

/**
 * Kōrero 1.56: Settings → Appearance. Every choice previews itself: each
 * tile is a small Kōrero window drawn with the same tokens and background
 * layers as the real one, and picking a tile changes the whole window at
 * once. Look-only and this computer only (src/lib/appearance.ts).
 */

interface MiniWindowProps {
  theme: ResolvedTheme;
  background: Background;
  material: Material;
  neon: boolean;
}

/** A small Kōrero window: sidebar, a card and the primary action. */
const MiniWindow: React.FC<MiniWindowProps> = ({
  theme,
  background,
  material,
  neon,
}) => {
  const style = {
    "--pv-bg":
      background === "plain"
        ? "var(--pv-ground)"
        : `var(--kx-bg-${background}-${theme})`,
  } as React.CSSProperties;
  return (
    <div
      className="kx-pv"
      data-pv-theme={theme}
      data-pv-material={material}
      data-pv-plain={background === "plain" ? "" : undefined}
      data-pv-neon={neon ? "on" : "off"}
      style={style}
      aria-hidden="true"
    >
      <div className="kx-pv-side">
        <span className="kx-pv-nav kx-pv-nav-on" />
        <span className="kx-pv-nav" />
        <span className="kx-pv-nav" />
        <span className="kx-pv-nav kx-pv-nav-short" />
      </div>
      <div className="kx-pv-main">
        <span className="kx-pv-title" />
        <div className="kx-pv-card">
          <span className="kx-pv-line" />
          <span className="kx-pv-line kx-pv-line-short" />
          <span className="kx-pv-btn" />
        </div>
        <div className="kx-pv-card kx-pv-card-low">
          <span className="kx-pv-line kx-pv-line-short" />
        </div>
      </div>
    </div>
  );
};

interface TileOption<T extends string> {
  value: T;
  label: string;
  hint?: string;
  icon?: React.ReactNode;
  preview: React.ReactNode;
}

interface TileGroupProps<T extends string> {
  label: string;
  value: T;
  options: TileOption<T>[];
  onChange: (value: T) => void;
  columns: "mode" | "swatch" | "material";
}

/** A radio group of preview tiles, with arrow keys like any radio group. */
function TileGroup<T extends string>({
  label,
  value,
  options,
  onChange,
  columns,
}: TileGroupProps<T>) {
  const refs = useRef<(HTMLButtonElement | null)[]>([]);
  const onKeyDown = (e: React.KeyboardEvent, index: number) => {
    const step =
      e.key === "ArrowRight" || e.key === "ArrowDown"
        ? 1
        : e.key === "ArrowLeft" || e.key === "ArrowUp"
          ? -1
          : 0;
    if (!step) return;
    e.preventDefault();
    const next = (index + step + options.length) % options.length;
    onChange(options[next].value);
    refs.current[next]?.focus();
  };
  return (
    <div
      role="radiogroup"
      aria-label={label}
      className={`kx-tiles kx-tiles-${columns}`}
    >
      {options.map((o, i) => {
        const checked = o.value === value;
        return (
          <button
            key={o.value}
            ref={(el) => {
              refs.current[i] = el;
            }}
            type="button"
            role="radio"
            aria-checked={checked}
            tabIndex={checked ? 0 : -1}
            className="kx-tile"
            onClick={() => onChange(o.value)}
            onKeyDown={(e) => onKeyDown(e, i)}
          >
            <span className="kx-tile-preview">
              {o.preview}
              {checked && (
                <span className="kx-tile-check" aria-hidden="true">
                  <Check size={12} strokeWidth={3} />
                </span>
              )}
            </span>
            <span className="kx-tile-label">
              {o.icon}
              <span className="truncate">{o.label}</span>
            </span>
            {o.hint && <span className="kx-tile-hint">{o.hint}</span>}
          </button>
        );
      })}
    </div>
  );
}

const Section: React.FC<{
  title: string;
  description: string;
  children: React.ReactNode;
  aside?: React.ReactNode;
}> = ({ title, description, children, aside }) => (
  <section className="space-y-3">
    <div className="px-1 flex items-end justify-between gap-4">
      <div>
        <h2 className="kx-heading">{title}</h2>
        <p className="kx-meta mt-0.5">{description}</p>
      </div>
      {aside}
    </div>
    {children}
  </section>
);

export const AppearanceSettings: React.FC = () => {
  const { t } = useTranslation();
  const look = useAppearance();
  const { mode, background, material, neon, resolved } = look;
  const os = systemTheme();

  const modeIcon = { dark: Moon, light: Sun, system: Monitor };
  const modeOptions = THEME_MODES.map((m) => {
    const Icon = modeIcon[m];
    return {
      value: m,
      label: t(`settings.appearance.mode.options.${m}`),
      hint:
        m === "system"
          ? t("settings.appearance.mode.systemNow", {
              mode: t(`settings.appearance.mode.options.${os}`),
            })
          : t(`settings.appearance.mode.hints.${m}`),
      icon: <Icon size={14} aria-hidden="true" />,
      preview:
        m === "system" ? (
          <span className="kx-pv-split">
            <MiniWindow
              theme="light"
              background={background}
              material={material}
              neon={neon}
            />
            <MiniWindow
              theme="dark"
              background={background}
              material={material}
              neon={neon}
            />
          </span>
        ) : (
          <MiniWindow
            theme={m}
            background={background}
            material={material}
            neon={neon}
          />
        ),
    };
  });

  const backgroundOptions = BACKGROUNDS.map((b) => ({
    value: b,
    label: t(`settings.appearance.background.options.${b}`),
    preview: (
      <MiniWindow
        theme={resolved}
        background={b}
        material={material}
        neon={neon}
      />
    ),
  }));

  const materialOptions = MATERIALS.map((m) => ({
    value: m,
    label: t(`settings.appearance.material.options.${m}`),
    hint: t(`settings.appearance.material.hints.${m}`),
    preview: (
      <MiniWindow
        theme={resolved}
        background={background === "plain" ? "aurora" : background}
        material={m}
        neon={neon}
      />
    ),
  }));

  const isDefault =
    mode === "dark" && background === "plain" && material === "solid" && neon;

  return (
    <div className="max-w-3xl w-full mx-auto space-y-8">
      <Section
        title={t("settings.appearance.mode.title")}
        description={t("settings.appearance.mode.description")}
      >
        <TileGroup
          label={t("settings.appearance.mode.title")}
          value={mode}
          options={modeOptions}
          onChange={(m) => setAppearance({ mode: m })}
          columns="mode"
        />
      </Section>

      <Section
        title={t("settings.appearance.background.title")}
        description={t("settings.appearance.background.description")}
      >
        <TileGroup
          label={t("settings.appearance.background.title")}
          value={background}
          options={backgroundOptions}
          onChange={(b) => setAppearance({ background: b })}
          columns="swatch"
        />
      </Section>

      <Section
        title={t("settings.appearance.material.title")}
        description={t("settings.appearance.material.description")}
      >
        <TileGroup
          label={t("settings.appearance.material.title")}
          value={material}
          options={materialOptions}
          onChange={(m) => setAppearance({ material: m })}
          columns="material"
        />
        {material === "glass" && background === "plain" && (
          <p className="kx-meta px-1">
            {t("settings.appearance.material.plainNote")}
          </p>
        )}
      </Section>

      <Section
        title={t("settings.appearance.effects.title")}
        description={t("settings.appearance.effects.description")}
      >
        <div className="kx-card overflow-visible p-1">
          <ToggleSwitch
            checked={neon}
            onChange={(on) => setAppearance({ neon: on })}
            label={t("settings.appearance.effects.neon.title")}
            description={t("settings.appearance.effects.neon.description")}
            descriptionMode="inline"
            grouped
          />
        </div>
      </Section>

      <div className="flex items-center justify-between gap-4 px-1 pb-4">
        <p className="kx-meta">{t("settings.appearance.thisComputer")}</p>
        <button
          type="button"
          className="kx-btn kx-btn-ghost kx-btn-sm"
          onClick={resetAppearance}
          disabled={isDefault}
        >
          <RotateCcw size={14} aria-hidden="true" />
          {t("settings.appearance.reset")}
        </button>
      </div>
    </div>
  );
};
