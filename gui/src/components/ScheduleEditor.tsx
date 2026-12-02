import { useI18n } from "../i18n";
import {
  WEEKDAYS,
  fromOnCalendar,
  nextRuns,
  toOnCalendar,
  type Schedule,
  type ScheduleMode,
  type Weekday,
} from "../schedule";

const MODES: ScheduleMode[] = ["daily", "weekly", "hours", "custom"];
/// Only intervals that divide 24, so each day repeats on the same beat.
const INTERVALS = [1, 2, 3, 4, 6, 8, 12];

export function ScheduleEditor({
  value,
  onChange,
}: {
  value: string;
  onChange: (onCalendar: string) => void;
}) {
  const { t, formatTime } = useI18n();
  const schedule = fromOnCalendar(value);

  const update = (patch: Partial<Schedule>) => {
    onChange(toOnCalendar({ ...schedule, ...patch }));
  };

  const toggleDay = (day: Weekday) => {
    const days = schedule.days.includes(day)
      ? schedule.days.filter((other) => other !== day)
      : [...schedule.days, day];
    update({ days });
  };

  const runs = nextRuns(schedule);

  return (
    <div className="sched">
      <div className="segmented">
        {MODES.map((mode) => (
          <button
            key={mode}
            type="button"
            className={mode === schedule.mode ? "seg seg-active" : "seg"}
            onClick={() => update({ mode })}
          >
            {t(`sched.mode.${mode}`)}
          </button>
        ))}
      </div>

      {(schedule.mode === "daily" || schedule.mode === "weekly") && (
        <label className="sched-row">
          <span className="sched-label">{t("sched.at")}</span>
          <input
            type="time"
            className="sched-time"
            value={schedule.time}
            onChange={(e) => update({ time: e.target.value })}
          />
        </label>
      )}

      {schedule.mode === "weekly" && (
        <div className="sched-row">
          <span className="sched-label">{t("sched.days")}</span>
          <div className="chips">
            {WEEKDAYS.map((day) => (
              <button
                key={day}
                type="button"
                className={schedule.days.includes(day) ? "chip chip-on" : "chip"}
                onClick={() => toggleDay(day)}
              >
                {t(`sched.dow.${day}`)}
              </button>
            ))}
          </div>
        </div>
      )}

      {schedule.mode === "hours" && (
        <div className="sched-row">
          <span className="sched-label">{t("sched.every")}</span>
          <select
            className="sched-interval"
            value={schedule.interval}
            onChange={(e) => update({ interval: Number(e.target.value) })}
          >
            {INTERVALS.map((hours) => (
              <option key={hours} value={hours}>
                {t("sched.nHours", { n: hours })}
              </option>
            ))}
          </select>
          <span className="sched-label">{t("sched.atMinute")}</span>
          <input
            type="number"
            className="sched-minute"
            min={0}
            max={59}
            value={schedule.minute}
            onChange={(e) =>
              update({ minute: Math.min(59, Math.max(0, Number(e.target.value) || 0)) })
            }
          />
        </div>
      )}

      {schedule.mode === "custom" && (
        <label className="sched-row">
          <span className="sched-label">{t("sched.oncalendar")}</span>
          <input
            className="sched-raw"
            value={schedule.raw}
            onChange={(e) => onChange(e.target.value)}
            spellCheck={false}
            placeholder="*-*-* 02:00:00"
          />
        </label>
      )}

      {schedule.mode === "weekly" && schedule.days.length === 0 && (
        <div className="sched-warn">{t("sched.noDays")}</div>
      )}

      <div className="sched-preview">
        {runs.length > 0 ? (
          <>
            <span className="sched-preview-label">{t("sched.nextRuns")}</span>
            {runs.map((run) => (
              <span key={run.toISOString()} className="sched-run">
                {formatTime(run.toISOString())}
              </span>
            ))}
          </>
        ) : (
          <span className="sched-preview-label">{t("sched.customHint")}</span>
        )}
      </div>

      {schedule.mode !== "custom" && (
        <div className="sched-generated">
          {t("sched.generated")} <code>{value}</code>
        </div>
      )}
    </div>
  );
}
