import React, { useState } from "react";
import { useTranslation } from "react-i18next";
import { Dropdown } from "../ui/Dropdown";
import { SettingContainer } from "../ui/SettingContainer";
import {
  BACKGROUNDS,
  isBackground,
  readBackground,
  setBackground,
  type Background,
} from "@/lib/background";

interface BackgroundSettingProps {
  descriptionMode?: "inline" | "tooltip";
  grouped?: boolean;
}

/** Kōrero window background: plain or a static preset (this computer only). */
export const BackgroundSetting: React.FC<BackgroundSettingProps> = React.memo(
  ({ descriptionMode = "tooltip", grouped = false }) => {
    const { t } = useTranslation();
    const [bg, setBg] = useState<Background>(readBackground);

    const options = BACKGROUNDS.map((value) => ({
      value,
      label: t(`settings.advanced.background.options.${value}`),
    }));

    return (
      <SettingContainer
        title={t("settings.advanced.background.title")}
        description={t("settings.advanced.background.description")}
        descriptionMode={descriptionMode}
        grouped={grouped}
      >
        <Dropdown
          options={options}
          selectedValue={bg}
          onSelect={(value) => {
            const next = isBackground(value) ? value : "plain";
            setBackground(next);
            setBg(next);
          }}
        />
      </SettingContainer>
    );
  },
);
