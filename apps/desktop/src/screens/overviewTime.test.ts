import { expect, test } from "nsh/test";
import {
  buildContributionCalendar,
  calculateRate,
  formatCompactInteger,
  formatMetricValue,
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
  expect(formatMetricValue(42)).toBe("42");
  expect(formatMetricValue(1_200)).toBe("1,200 (1.2K)");
  expect(calculateRate(1, 4)).toBe(0.25);
  expect(calculateRate(0, 0)).toBeNull();
});

test("buildContributionCalendar maps zero tokens to level 0 and non-zero to levels 1..4", () => {
  const endMs = Date.UTC(2026, 11, 5, 12, 0, 0);
  const empty = buildContributionCalendar([], endMs);
  expect(empty.cells.length).toBe(365);
  expect(empty.cells.every((cell) => cell.tokens === 0 && cell.level === "0")).toBe(true);
  expect(empty.weeks.length).toBeGreaterThanOrEqual(52);
  expect(empty.monthTicks.length).toBeGreaterThanOrEqual(11);
  expect(empty.monthTicks.length).toBeLessThanOrEqual(13);
  for (let i = 1; i < empty.monthTicks.length; i++) {
    expect(empty.monthTicks[i].weekIndex - empty.monthTicks[i - 1].weekIndex).toBeGreaterThanOrEqual(4);
    expect(empty.monthTicks[i].monthIndex).toBeGreaterThanOrEqual(0);
    expect(empty.monthTicks[i].monthIndex).toBeLessThanOrEqual(11);
  }

  const dayMs = 24 * 60 * 60_000;
  const latestDay = Date.UTC(2026, 11, 5, 0, 0, 0);
  const mixed = buildContributionCalendar(
    [
      { bucketStartMs: latestDay, inputTokens: 1_000, cacheReadTokens: 0, cacheWriteTokens: 0, outputTokens: 0 },
      { bucketStartMs: latestDay - dayMs, inputTokens: 700, cacheReadTokens: 0, cacheWriteTokens: 0, outputTokens: 0 },
      { bucketStartMs: latestDay - 2 * dayMs, inputTokens: 400, cacheReadTokens: 0, cacheWriteTokens: 0, outputTokens: 0 },
      { bucketStartMs: latestDay - 3 * dayMs, inputTokens: 100, cacheReadTokens: 0, cacheWriteTokens: 0, outputTokens: 0 },
    ],
    endMs,
  );
  const byDate = new Map(mixed.cells.map((cell) => [cell.date, cell]));
  expect(byDate.get("2026-12-05")?.level).toBe("4");
  expect(byDate.get("2026-12-04")?.level).toBe("3");
  expect(byDate.get("2026-12-03")?.level).toBe("2");
  expect(byDate.get("2026-12-02")?.level).toBe("1");
  expect(byDate.get("2026-12-01")?.level).toBe("0");
});
