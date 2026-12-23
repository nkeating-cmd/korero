import React from "react";
import { useTranslation } from "react-i18next";
import { Dropdown } from "../ui/Dropdown";
import { SettingContainer } from "../ui/SettingContainer";
import { confirmDestructive } from "../ui/confirmToast";
import { useSettings } from "../../hooks/useSettings";

const WITH_RECORDING = "with_recording";
const PRESETS = ["30", "90", "365"];

/** Days as something to compare: 0 is for good, none is as long as the recording. */
const length = (days: number | null) =>
  days === null ? -1 : days === 0 ? Infinity : days;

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

  const choose = (value: string) => {
    const next = value === WITH_RECORDING ? null : Number(value);
    const save = () => updateSetting("history_words_days", next);
    // A shorter time deletes words straight away, and they can't be brought back.
    if (length(next) < length(days)) {
      confirmDestructive(
        t("settings.debug.historyWords.shorterTitle"),
        t("settings.debug.historyWords.shorterBody"),
        t("settings.debug.historyWords.shorterYes"),
        save,
      );
    } else void save();
  };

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
        onSelect={choose}
        disabled={isUpdating("history_words_days")}
      />
    </SettingContainer>
  );
};
