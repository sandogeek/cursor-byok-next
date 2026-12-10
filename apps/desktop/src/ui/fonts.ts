import { platform, registerFont, signal } from "nsh";
import type { DesktopState, InterfaceFont } from "cursor-byok-next/native";
import type { DesktopPreferences } from "../screens/services";

const interfaceFontPreferenceSignal = signal<InterfaceFont>("system");
const enhancedFontFamilySignal = signal<string | null>(null);
const enhancedFontCachedSignal = signal(false);
const enhancedFontBytesSignal = signal(0);
const fontDownloadStatusSignal = signal<"idle" | "downloading" | "error">("idle");
const fontDownloadErrorSignal = signal("");

export const interfaceFontPreference = () => interfaceFontPreferenceSignal();
export const enhancedFontFamily = () => enhancedFontFamilySignal();
export const enhancedFontCached = () => enhancedFontCachedSignal();
export const enhancedFontBytes = () => enhancedFontBytesSignal();
export const fontDownloadStatus = () => fontDownloadStatusSignal();
export const fontDownloadError = () => fontDownloadErrorSignal();

/** Synchronizes UI font signals from a Rust `DesktopState` snapshot. */
export function syncFontStateFromDesktop(state: DesktopState) {
  interfaceFontPreferenceSignal.set(state.interfaceFont);
  enhancedFontCachedSignal.set(state.enhancedFontCached);
  enhancedFontBytesSignal.set(state.enhancedFontBytes);
}

/**
 * Restores and registers a cached enhanced font on Windows before mounting so
 * the initial frame renders in the chosen typeface without flashing.
 */
export async function restoreInterfaceFont(
  desktop: DesktopPreferences,
  state: DesktopState,
) {
  syncFontStateFromDesktop(state);
  if (platform.os !== "windows" || state.interfaceFont !== "enhanced" || !state.enhancedFontCached) {
    return;
  }
  try {
    const bytes = await desktop.readCachedFont();
    if (!bytes) {
      enhancedFontCachedSignal.set(false);
      enhancedFontBytesSignal.set(0);
      return;
    }
    const { family } = await registerFont(bytes);
    enhancedFontFamilySignal.set(family);
  } catch (cause) {
    console.warn("failed to restore cached Windows interface font", cause);
  }
}

/**
 * Applies a Windows interface font choice. Selecting `"enhanced"` uses the
 * in-memory registration or disk cache when present, otherwise downloads and
 * caches `Noto Sans SC` on demand before registering it.
 */
export async function chooseInterfaceFont(
  desktop: DesktopPreferences,
  next: InterfaceFont,
): Promise<DesktopState | null> {
  fontDownloadErrorSignal.set("");
  if (next === "system") {
    fontDownloadStatusSignal.set("idle");
    const updated = await desktop.setInterfaceFont("system");
    syncFontStateFromDesktop(updated);
    return updated;
  }

  if (enhancedFontFamilySignal() !== null) {
    fontDownloadStatusSignal.set("idle");
    const updated = await desktop.setInterfaceFont("enhanced");
    syncFontStateFromDesktop(updated);
    return updated;
  }

  fontDownloadStatusSignal.set("downloading");
  try {
    const bytes = await desktop.installEnhancedFont();
    const { family } = await registerFont(bytes);
    enhancedFontFamilySignal.set(family);
    const updated = await desktop.snapshot();
    syncFontStateFromDesktop(updated);
    fontDownloadStatusSignal.set("idle");
    return updated;
  } catch (cause) {
    fontDownloadStatusSignal.set("error");
    fontDownloadErrorSignal.set(cause instanceof Error ? cause.message : String(cause));
    return null;
  }
}

/** Deletes the cached Windows enhanced font and resets to system stack if needed. */
export async function clearCachedInterfaceFont(desktop: DesktopPreferences): Promise<DesktopState> {
  fontDownloadErrorSignal.set("");
  fontDownloadStatusSignal.set("idle");
  const updated = await desktop.clearEnhancedFontCache();
  syncFontStateFromDesktop(updated);
  return updated;
}

/** Whether Windows is currently rendering with the registered enhanced font. */
export function isEnhancedFontActive(osOverride?: string): boolean {
  return (
    (osOverride ?? platform.os) === "windows" &&
    interfaceFontPreferenceSignal() === "enhanced" &&
    enhancedFontFamilySignal() !== null
  );
}

/**
 * Root Tailwind font utility class for the active platform. macOS and Linux
 * keep their native system font untouched (`""`), while Windows selects either
 * the refined system stack (`font-win`) or the cached enhanced stack
 * (`font-win-enhanced`).
 */
export function rootInterfaceFontClass(osOverride?: string): string {
  if ((osOverride ?? platform.os) !== "windows") return "";
  return isEnhancedFontActive(osOverride) ? "font-win-enhanced" : "font-win";
}

/**
 * Section/page heading weight class. Microsoft YaHei lacks 500/600 weights so
 * `font-semibold` collapses to 400 in CJK while Segoe UI renders 600; using
 * `font-bold` (700) in Windows system mode aligns Latin and Chinese headings.
 */
export function headingWeightClass(osOverride?: string): string {
  if ((osOverride ?? platform.os) !== "windows") return "font-semibold";
  return isEnhancedFontActive(osOverride) ? "font-semibold" : "font-bold";
}

/** Formats cached font size in megabytes for display in Settings. */
export function formatFontCacheSize(bytes: number): string {
  if (bytes <= 0) return "0 MB";
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}
