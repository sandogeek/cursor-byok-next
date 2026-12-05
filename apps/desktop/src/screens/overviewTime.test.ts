import { expect, test } from "nsh/test";
import {
  calculateRate,
  formatCompactInteger,
  formatTimeInput,
  parseTimeInput,
} from "./overviewTime";

test("parseTimeInput understands now, today, relative phrases and local dates", () => {
  const now = new Date("2026-08-23T18:00:00");
  expect(parseTimeInput("now", now)).toBe(now.getTime());
  expect(parseTimeInput("现在", now)).toBe(now.getTime());
  const today = parseTimeInput("today", now);
  expect(today).not.toBeNull();
  expect(new Date(today!).getHours()).toBe(0);
  expect(parseTimeInput("1小时前", now)).toBe(now.getTime() - 60 * 60_000);
  expect(parseTimeInput("2 hours ago", now)).toBe(now.getTime() - 2 * 60 * 60_000);
  expect(parseTimeInput("2026-08-23 09:00", now)).toBe(new Date(2026, 7, 23, 9, 0, 0).getTime());
  expect(parseTimeInput("bad", now)).toBeNull();
  expect(parseTimeInput("", now)).toBeNull();
});

test("formatTimeInput is the local datetime the custom fields show", () => {
  expect(formatTimeInput(new Date(2026, 7, 23, 9, 5, 0))).toBe("2026-08-23 09:05");
});

test("compact integers match the overview cards", () => {
  expect(formatCompactInteger(42)).toBe("42");
  expect(formatCompactInteger(1_200)).toBe("1.2K");
  expect(formatCompactInteger(1_000_000)).toBe("1M");
  expect(calculateRate(1, 4)).toBe(0.25);
  expect(calculateRate(0, 0)).toBeNull();
});
