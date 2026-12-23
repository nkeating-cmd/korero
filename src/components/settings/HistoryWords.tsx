import React from "react";
import { useTranslation } from "react-i18next";
import { Dropdown } from "../ui/Dropdown";
import { SettingContainer } from "../ui/SettingContainer";
import { useSettings } from "../../hooks/useSettings";

const WITH_RECORDING = "with_recording";
const PRESETS = ["30", "90", "365"];

/** Kōrero 1.60: how long words outlive their recording in History. */
export const HistoryWords: React.FC<{
  descriptionMode?: "inline" | "tooltip";
  grouped?: boolean;
}> = ({ descriptionMode = "tooltip", grouped = false }) => {
  const { t } = useTranslation();
  const { getSetting, updateSetting, isUpdating } = useSettings();
  const days = getSetting("history_words_days") ?? null;
  const selected = days === null ? WITH_RECORDING : String(days);

  const options = [
    {
      value: WITH_RECORDING,
      label: t("settings.debug.historyWords.withRecording"),
    },
    { value: "30", label: t("settings.debug.historyWords.days30") },
    { value: "90", label: t("settings.debug.historyWords.days90") },
    { value: "365", label: t("settings.debug.historyWords.days365") },
    { value: "0", label: t("settings.debug.historyWords.forever") },
  ];
  // A number set some other way still shows as itself.
  if (days !== null && days !== 0 && !PRESETS.includes(selected)) {
    options.push({
      value: selected,
      label: t("settings.debug.historyWords.days", { count: days }),
    });
  }

  return (
    <SettingContainer
      title={t("settings.debug.historyWords.title")}
      description={t("settings.debug.historyWords.description")}
      descriptionMode={descriptionMode}
      grouped={grouped}
    >
      <Dropdown
        options={options}
        selectedValue={selected}
        onSelect={(v) =>
          void updateSetting(
            "history_words_days",
            v === WITH_RECORDING ? null : Number(v),
          )
        }
        disabled={isUpdating("history_words_days")}
      />
    </SettingContainer>
  );
};
