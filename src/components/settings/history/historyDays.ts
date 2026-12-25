// Kōrero 1.61: History is grouped by day (Today, Yesterday, then the date), so
// each entry needs only its time.

const dateLocale = (locale: string): string =>
  locale === "en" ? "en-NZ" : locale;

/** The local calendar day of a Unix time in seconds, as "2026-12-24". */
export const dayKey = (seconds: number): string => {
  const d = new Date(seconds * 1000);
  const m = String(d.getMonth() + 1).padStart(2, "0");
  const day = String(d.getDate()).padStart(2, "0");
  return `${d.getFullYear()}-${m}-${day}`;
};

export type DayName = "today" | "yesterday" | null;

/** Whether a day is today or yesterday, by the local calendar, not 24 hours. */
export const relativeDay = (seconds: number, now: Date): DayName => {
  const today = dayKey(Math.floor(now.getTime() / 1000));
  const y = new Date(now);
  y.setDate(y.getDate() - 1);
  const yesterday = dayKey(Math.floor(y.getTime() / 1000));
  const key = dayKey(seconds);
  if (key === today) return "today";
  if (key === yesterday) return "yesterday";
  return null;
};

/** "Tuesday 22 December", with the year only when it isn't this year. */
export const dayHeading = (
  seconds: number,
  now: Date,
  locale: string,
): string => {
  const d = new Date(seconds * 1000);
  return new Intl.DateTimeFormat(dateLocale(locale), {
    weekday: "long",
    day: "numeric",
    month: "long",
    ...(d.getFullYear() === now.getFullYear() ? {} : { year: "numeric" }),
  }).format(d);
};

/** "9:11 pm". */
export const timeOfDay = (seconds: number, locale: string): string =>
  new Intl.DateTimeFormat(dateLocale(locale), {
    hour: "numeric",
    minute: "2-digit",
  }).format(new Date(seconds * 1000));

export interface Day<T> {
  key: string;
  first: number;
  entries: T[];
}

/** Entries in their order, split where the day changes. */
export const groupByDay = <T extends { timestamp: number }>(
  entries: T[],
): Day<T>[] => {
  const days: Day<T>[] = [];
  for (const e of entries) {
    const key = dayKey(e.timestamp);
    const last = days[days.length - 1];
    if (last && last.key === key) last.entries.push(e);
    else days.push({ key, first: e.timestamp, entries: [e] });
  }
  return days;
};
