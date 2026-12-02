/// Read and write systemd OnCalendar strings.
///
/// The GUI lets people pick "every day at 02:00" instead of making them type
/// `*-*-* 02:00:00`. Only the three common shapes are recognised; anything else
/// falls back to free-text mode and is kept verbatim, so a hand-written
/// expression is never rewritten.

export type ScheduleMode = "daily" | "weekly" | "hours" | "custom";

/// Order and abbreviations exactly as systemd understands them.
export const WEEKDAYS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"] as const;
export type Weekday = (typeof WEEKDAYS)[number];

export interface Schedule {
  mode: ScheduleMode;
  /// "HH:MM" cho daily/weekly.
  time: string;
  days: Weekday[];
  /// Hours between runs in "hours" mode.
  interval: number;
  /// Minute within the hour in "hours" mode.
  minute: number;
  /// The original string, used only in custom mode.
  raw: string;
}

const DEFAULTS: Schedule = {
  mode: "daily",
  time: "02:00",
  days: ["Sun"],
  interval: 6,
  minute: 0,
  raw: "*-*-* 02:00:00",
};

function pad(value: number): string {
  return String(value).padStart(2, "0");
}

export function toOnCalendar(schedule: Schedule): string {
  const [hour, minute] = schedule.time.split(":");
  switch (schedule.mode) {
    case "daily":
      return `*-*-* ${hour}:${minute}:00`;
    case "weekly": {
      // No days means a meaningless schedule; treat it as daily so systemd
      // still accepts it. The UI has already warned about this.
      const days = schedule.days.length > 0 ? schedule.days : WEEKDAYS.slice();
      const ordered = WEEKDAYS.filter((day) => days.includes(day));
      return `${ordered.join(",")} *-*-* ${hour}:${minute}:00`;
    }
    case "hours": {
      const hours: string[] = [];
      for (let h = 0; h < 24; h += schedule.interval) hours.push(pad(h));
      return `*-*-* ${hours.join(",")}:${pad(schedule.minute)}:00`;
    }
    case "custom":
      return schedule.raw;
  }
}

export function fromOnCalendar(value: string): Schedule {
  const raw = value.trim();
  const base = { ...DEFAULTS, raw };

  const daily = raw.match(/^\*-\*-\* (\d{1,2}):(\d{2}):00$/);
  if (daily) {
    return { ...base, mode: "daily", time: `${pad(+daily[1])}:${daily[2]}` };
  }

  const weekly = raw.match(/^([A-Za-z]{3}(?:,[A-Za-z]{3})*) \*-\*-\* (\d{1,2}):(\d{2}):00$/);
  if (weekly) {
    const days = weekly[1]
      .split(",")
      .map((day) => day.slice(0, 1).toUpperCase() + day.slice(1, 3).toLowerCase())
      .filter((day): day is Weekday => WEEKDAYS.includes(day as Weekday));
    if (days.length > 0) {
      return {
        ...base,
        mode: "weekly",
        days,
        time: `${pad(+weekly[2])}:${weekly[3]}`,
      };
    }
  }

  const stepped = raw.match(/^\*-\*-\* ([\d,]+):(\d{2}):00$/);
  if (stepped) {
    const hours = stepped[1].split(",").map(Number);
    // Only accept evenly spaced hours starting at 0 — exactly what the UI
    // produces. Anything off-beat is shown to the user verbatim instead.
    const interval = hours.length > 1 ? hours[1] - hours[0] : 24;
    const even =
      hours[0] === 0 &&
      interval > 0 &&
      hours.every((hour, index) => hour === index * interval) &&
      24 % interval === 0 &&
      hours.length === 24 / interval;
    if (even && hours.length > 1) {
      return { ...base, mode: "hours", interval, minute: +stepped[2] };
    }
  }

  return { ...base, mode: "custom" };
}

/// The next few run times, computed locally as a preview before saving.
///
/// Only for shapes the UI generates; free-text is left alone, since systemd is
/// the only thing that understands the full syntax and the daemon reports the
/// real answer back after saving.
export function nextRuns(schedule: Schedule, count = 3): Date[] {
  if (schedule.mode === "custom") return [];

  const [hour, minute] = schedule.time.split(":").map(Number);
  const now = new Date();
  const runs: Date[] = [];

  if (schedule.mode === "hours") {
    const candidate = new Date(now);
    candidate.setSeconds(0, 0);
    candidate.setMinutes(schedule.minute);
    candidate.setHours(0);
    while (runs.length < count) {
      if (candidate > now && candidate.getHours() % schedule.interval === 0) {
        runs.push(new Date(candidate));
      }
      candidate.setHours(candidate.getHours() + 1);
    }
    return runs;
  }

  const allowed =
    schedule.mode === "weekly"
      ? schedule.days.map((day) => (WEEKDAYS.indexOf(day) + 1) % 7)
      : null;

  const candidate = new Date(now);
  candidate.setSeconds(0, 0);
  candidate.setHours(hour, minute);
  for (let day = 0; day < 400 && runs.length < count; day += 1) {
    if (candidate > now && (!allowed || allowed.includes(candidate.getDay()))) {
      runs.push(new Date(candidate));
    }
    candidate.setDate(candidate.getDate() + 1);
  }
  return runs;
}
