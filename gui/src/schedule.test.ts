import { describe, expect, test } from "bun:test";
import { fromOnCalendar, nextRuns, toOnCalendar } from "./schedule";

/// The thing that matters most: reading then writing back must produce the
/// original string. Get this wrong and merely opening the settings tab and
/// pressing Save is enough to change the user's backup schedule.
describe("đọc rồi ghi lại không đổi chuỗi", () => {
  for (const value of [
    "*-*-* 02:00:00",
    "*-*-* 23:45:00",
    "Sun *-*-* 02:00:00",
    "Mon,Wed,Fri *-*-* 23:30:00",
    "*-*-* 00,06,12,18:00:00",
    "*-*-* 00,12:00:00",
    "*-*-* 00,01,02,03,04,05,06,07,08,09,10,11,12,13,14,15,16,17,18,19,20,21,22,23:30:00",
  ]) {
    test(value, () => {
      expect(toOnCalendar(fromOnCalendar(value))).toBe(value);
    });
  }
});

test("nhận đúng chế độ", () => {
  expect(fromOnCalendar("*-*-* 02:00:00").mode).toBe("daily");
  expect(fromOnCalendar("Sun *-*-* 02:00:00").mode).toBe("weekly");
  expect(fromOnCalendar("*-*-* 00,06,12,18:00:00").mode).toBe("hours");
});

test("đọc được giờ và thứ", () => {
  const weekly = fromOnCalendar("Mon,Fri *-*-* 07:05:00");
  expect(weekly.time).toBe("07:05");
  expect(weekly.days).toEqual(["Mon", "Fri"]);

  const hours = fromOnCalendar("*-*-* 00,08,16:15:00");
  expect(hours.interval).toBe(8);
  expect(hours.minute).toBe(15);
});

/// systemd's syntax is far wider than the three shapes the UI can build. Those
/// must fall back to free-text and be kept **verbatim**, never rewritten.
describe("dạng lạ thì giữ nguyên", () => {
  for (const value of [
    "daily",
    "weekly",
    "Mon..Fri *-*-* 02:00:00",
    "*-*-01 04:00:00",
    "*-*-* 01,07,13,19:00:00",
    "*-*-* 00,05,10:00:00",
  ]) {
    test(value, () => {
      const parsed = fromOnCalendar(value);
      expect(parsed.mode).toBe("custom");
      expect(toOnCalendar(parsed)).toBe(value);
    });
  }
});

test("thứ viết hoa lẫn lộn vẫn đọc được", () => {
  expect(fromOnCalendar("sun *-*-* 02:00:00").days).toEqual(["Sun"]);
  expect(fromOnCalendar("MON,tue *-*-* 02:00:00").days).toEqual(["Mon", "Tue"]);
});

test("thứ được sắp lại theo tuần, không theo thứ tự bấm", () => {
  const schedule = fromOnCalendar("*-*-* 02:00:00");
  expect(toOnCalendar({ ...schedule, mode: "weekly", days: ["Fri", "Mon"] })).toBe(
    "Mon,Fri *-*-* 02:00:00",
  );
});

describe("xem trước lần chạy kế tiếp", () => {
  test("hằng ngày ra đúng giờ đã chọn và luôn ở tương lai", () => {
    const runs = nextRuns(fromOnCalendar("*-*-* 02:00:00"));
    expect(runs).toHaveLength(3);
    for (const run of runs) {
      expect(run.getTime()).toBeGreaterThan(Date.now());
      expect(run.getHours()).toBe(2);
      expect(run.getMinutes()).toBe(0);
    }
    // Three consecutive runs exactly one day apart.
    expect(runs[1].getTime() - runs[0].getTime()).toBe(24 * 3600 * 1000);
  });

  test("hằng tuần chỉ ra đúng thứ đã chọn", () => {
    const runs = nextRuns(fromOnCalendar("Sun *-*-* 02:00:00"));
    for (const run of runs) expect(run.getDay()).toBe(0);
  });

  test("cách vài giờ thì cách đều nhau", () => {
    const runs = nextRuns(fromOnCalendar("*-*-* 00,06,12,18:00:00"));
    expect(runs[1].getTime() - runs[0].getTime()).toBe(6 * 3600 * 1000);
    for (const run of runs) expect(run.getHours() % 6).toBe(0);
  });

  test("dạng tự nhập thì không đoán", () => {
    expect(nextRuns(fromOnCalendar("Mon..Fri *-*-* 02:00:00"))).toHaveLength(0);
  });
});
