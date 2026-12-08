import React, { useState } from "react";
import { useTranslation } from "react-i18next";
import { Dropdown } from "../ui/Dropdown";
import { SettingContainer } from "../ui/SettingContainer";
import { readBackground, setBackground, type Background } from "@/lib/background";

interface BackgroundSettingProps {
  descriptionMode?: "inline" | "tooltip";
  grouped?: boolean;
}

/** Kōrero 1.55: plain or gradient window background (this computer only). */
export const BackgroundSetting: React.FC<BackgroundSettingProps> = React.memo(
  ({ descriptionMode = "tooltip", grouped = false }) => {
    const { t } = useTranslation();
    const [bg, setBg] = useState<Background>(readBackground);

    const options = [
      { value: "plain", label: t("settings.advanced.background.options.plain") },
      { value: "gradient", label: t("settings.advanced.background.options.gradient") },
    ];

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
            const next = value === "gradient" ? "gradient" : "plain";
            setBackground(next);
            setBg(next);
          }}
        />
      </SettingContainer>
    );
  },
);
