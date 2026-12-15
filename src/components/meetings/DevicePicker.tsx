import React, { useEffect } from "react";
import { useTranslation } from "react-i18next";
import { Headphones, Mic } from "lucide-react";
import { useRecorder } from "../../stores/recorderStore";
import { useMeetingJobs } from "../../stores/meetingJobsStore";
import { deviceChoices, type DeviceSide } from "./deviceChoices";

/**
 * Kōrero 1.58 (D1): which microphone (You) and which output (Others) the next
 * meeting records from. Stored for meetings only: the dictation microphone
 * never changes here. "In the room" meetings use the microphone only.
 */
export const DevicePicker: React.FC<{ className?: string; room?: boolean }> = ({
  className,
  room,
}) => {
  const { t } = useTranslation();
  const options = useRecorder((s) => s.deviceOptions);
  const recording = useRecorder((s) => s.recording);
  const stopping = useMeetingJobs((s) => s.stopping !== null);
  const locked = recording || stopping;

  useEffect(() => {
    void useRecorder.getState().loadDeviceOptions();
  }, []);

  const row = (side: DeviceSide) => {
    const id = `kx-meeting-device-${side}`;
    const { items, value } = deviceChoices(options, side, t);
    return (
      <div className="flex items-center gap-2 min-w-0">
        {side === "you" ? (
          <Mic size={14} aria-hidden="true" />
        ) : (
          <Headphones size={14} aria-hidden="true" />
        )}
        <label htmlFor={id} className="kx-meta shrink-0 w-[132px]">
          {side === "you"
            ? t("meetingDevices.youLabel")
            : t("meetingDevices.othersLabel")}
        </label>
        <select
          id={id}
          className="kx-input min-h-[32px] flex-1 min-w-0"
          value={value}
          disabled={locked || !options}
          onChange={(e) =>
            void useRecorder
              .getState()
              .chooseDevice(side, e.target.value || null)
          }
        >
          {!options && <option value="">{t("meetingDevices.loading")}</option>}
          {items.map((o) => (
            <option key={o.value} value={o.value}>
              {o.label}
            </option>
          ))}
        </select>
      </div>
    );
  };

  return (
    <div className={`flex flex-col gap-2 ${className ?? ""}`}>
      {row("you")}
      {!room && row("others")}
      <p className="kx-meta">{t("meetingDevices.hint")}</p>
    </div>
  );
};
