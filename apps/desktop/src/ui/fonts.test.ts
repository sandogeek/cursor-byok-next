import { expect, test } from "nsh/test";
import {
  formatFontCacheSize,
  headingWeightClass,
  rootInterfaceFontClass,
} from "./fonts";

test("rootInterfaceFontClass only applies Windows font stack on Windows", () => {
  expect(rootInterfaceFontClass("macos")).toBe("");
  expect(rootInterfaceFontClass("linux")).toBe("");
  expect(rootInterfaceFontClass("windows")).toBe("font-win");
});

test("headingWeightClass balances Windows system CJK weights without affecting macOS", () => {
  expect(headingWeightClass("macos")).toBe("font-semibold");
  expect(headingWeightClass("linux")).toBe("font-semibold");
  expect(headingWeightClass("windows")).toBe("font-bold");
});

test("formatFontCacheSize formats bytes in megabytes", () => {
  expect(formatFontCacheSize(0)).toBe("0 MB");
  expect(formatFontCacheSize(17_825_792)).toBe("17.0 MB");
});
