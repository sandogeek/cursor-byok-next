import { appInfo, locale, signal, Storage } from "nsh";
import {
  checkForUpdate,
  downloadUpdate,
  installAndRestart,
  shellInfo,
  type AppUpdate,
} from "nsh/updater";

/**
 * The update check state, owned here and mirrored into signals: the
 * settings page, sidebar badge, and tray read the signals while periodic
 * checks run in the background even when the window is hidden.
 */
export type UpdateStatus = "idle" | "checking" | "available" | "downloading" | "ready" | "failed";

export interface UpdateState {
  status: UpdateStatus;
  /** The offered version; `null` when the app is current or cannot tell. */
  update: AppUpdate | null;
  error: string;
  /** Whether a failure happened during update check or download/install. */
  failedPhase?: "check" | "install";
}

export interface UpdateProgressState {
  /** Bytes received of the archive, for the progress line. */
  received: number;
  /** The archive's size, when the manifest says it. */
  total: number | null;
}

export interface UpdateCheckOptions {
  /** Silent background checks never pop the dialog or surface network errors. */
  quiet?: boolean;
  /** Clock override for deterministic tests. */
  now?: number;
  /** Fetcher override for deterministic tests. */
  check?: () => Promise<AppUpdate | null>;
  /** Whether to write `lastCheckedAt` / `acknowledgedVersion` to `Storage`. */
  persist?: boolean;
}

export interface UpdateSchedulerOptions {
  now?: () => number;
  check?: () => Promise<AppUpdate | null>;
  intervalMs?: number;
  heartbeatMs?: number;
  checkOnStart?: boolean;
  persist?: boolean;
}

/** Check every 6 hours, driven by a 30-minute heartbeat so sleep doesn't skew it. */
export const UPDATE_CHECK_INTERVAL_MS = 6 * 60 * 60 * 1000;
export const UPDATE_HEARTBEAT_MS = 30 * 60 * 1000;
/** Coalesce chunk progress notifications to ~10 Hz to avoid saturating UI layout/repaint. */
export const UPDATE_PROGRESS_THROTTLE_MS = 100;

const STORAGE_PREFIX = "cursor-byok-next:updates";

const initial: UpdateState = {
  status: "idle",
  update: null,
  error: "",
};

const initialProgress: UpdateProgressState = {
  received: 0,
  total: null,
};

/** The one update lifecycle state the app shows. */
export const updateState = signal<UpdateState>(initial);

/** Live byte progress for an active download, kept separate from `updateState`
 *  so chunk ticks do not invalidate dialog, tray, or background screen bindings. */
export const updateProgress = signal<UpdateProgressState>(initialProgress);

/** Whether the changelog dialog is showing for the offered release. */
export const updateDialogOpen = signal(false);

/** Whether periodic background update checks are enabled. */
export const autoUpdateCheck = signal(true);

const acknowledgedVersion = signal<string | null>(null);
const lastCheckedAt = signal<number | null>(null);

let autoCheckTouched = false;
let acknowledgedTouched = false;
let lastCheckedTouched = false;
let inFlight: Promise<void> | null = null;
let schedulerStop: (() => void) | null = null;

function storageKey(field: "autoCheck" | "acknowledgedVersion" | "lastCheckedAt"): string {
  const base = `${STORAGE_PREFIX}:${field}`;
  return appInfo().development ? `${base}:dev` : base;
}

async function readStorage(key: string): Promise<string | null> {
  try {
    return await Storage.getItem(key);
  } catch {
    return null;
  }
}

async function persistStorage(key: string, value: string | null): Promise<void> {
  await (value === null ? Storage.removeItem(key) : Storage.setItem(key, value));
}

function writeStorage(key: string, value: string | null) {
  try {
    void (value === null ? Storage.removeItem(key) : Storage.setItem(key, value));
  } catch {
    // Unit tests without a host runtime may not provide Storage.
  }
}

function parseTimestamp(raw: string | null): number | null {
  if (!raw) return null;
  const parsed = Number(raw);
  return Number.isFinite(parsed) && parsed >= 0 ? parsed : null;
}

/** Restores update preferences and last-check metadata before mounting UI. */
export async function restoreUpdatePreferences(): Promise<void> {
  const [savedAutoCheck, savedAcknowledged, savedLastChecked] = await Promise.all([
    readStorage(storageKey("autoCheck")),
    readStorage(storageKey("acknowledgedVersion")),
    readStorage(storageKey("lastCheckedAt")),
  ]);
  if (!autoCheckTouched) {
    autoUpdateCheck.set(savedAutoCheck !== "false");
  }
  if (!acknowledgedTouched) {
    acknowledgedVersion.set(savedAcknowledged || null);
  }
  if (!lastCheckedTouched) {
    lastCheckedAt.set(parseTimestamp(savedLastChecked));
  }
}

/** Enables or disables background periodic update checks. */
export async function setAutoUpdateCheck(enabled: boolean, persist = true): Promise<void> {
  autoCheckTouched = true;
  autoUpdateCheck.set(enabled);
  if (enabled && !appInfo().development) {
    void checkDueUpdates({ persist });
  }
  if (persist) {
    await persistStorage(storageKey("autoCheck"), enabled ? null : "false");
  }
}

/** Whether a newer release is available, downloading, or ready to install. */
export function hasAvailableUpdate(): boolean {
  const current = updateState();
  return (
    current.update !== null &&
    (current.status === "available" ||
      current.status === "downloading" ||
      current.status === "ready")
  );
}

/** Returns the offered release version when an update is available. */
export function currentUpdateVersion(): string | null {
  return hasAvailableUpdate() ? (updateState().update?.version ?? null) : null;
}

/** Whether an available update has not been acknowledged by the user yet. */
export function hasUnreadUpdate(): boolean {
  const version = currentUpdateVersion();
  return version !== null && version !== acknowledgedVersion();
}

/** Whether a completed update check has happened in this or an earlier run. */
export function hasCheckedUpdates(): boolean {
  return lastCheckedAt() !== null;
}

/** Marks the currently offered version as seen so sidebar/tray dots clear. */
export function acknowledgeCurrentUpdate(persist = true) {
  const version = currentUpdateVersion();
  if (!version || acknowledgedVersion() === version) return;
  acknowledgedTouched = true;
  acknowledgedVersion.set(version);
  if (persist) {
    writeStorage(storageKey("acknowledgedVersion"), version);
  }
}

/** The installed app's version: the one the release notes and the update check use. */
export function installedVersion() {
  return shellInfo().version ?? appInfo().version ?? "";
}

function describe(cause: unknown) {
  return cause instanceof Error ? cause.message : String(cause);
}

function recordCheckedAt(now: number, persist: boolean) {
  lastCheckedTouched = true;
  lastCheckedAt.set(now);
  if (persist) {
    writeStorage(storageKey("lastCheckedAt"), String(now));
  }
}

function offerUpdate(update: AppUpdate, openDialog: boolean, persist: boolean) {
  if (openDialog) {
    acknowledgedTouched = true;
    acknowledgedVersion.set(update.version);
    if (persist) {
      writeStorage(storageKey("acknowledgedVersion"), update.version);
    }
  }
  updateState.set({
    ...updateState(),
    status: "available",
    update,
    error: "",
    failedPhase: undefined,
  });
  if (openDialog) {
    updateDialogOpen.set(true);
  }
}

/** Opens the changelog when a release is already offered and clears its unread dot. */
export function openUpdateDialog() {
  if (!updateState().update) return;
  acknowledgeCurrentUpdate();
  updateDialogOpen.set(true);
}

/** Hides the changelog without discarding the offered release. */
export function closeUpdateDialog() {
  acknowledgeCurrentUpdate();
  updateDialogOpen.set(false);
}

/**
 * Asks the signed manifest for a newer release. `nsh/updater` resolves
 * `null` in a development run and on the web, where nothing updates.
 * Manual checks open the changelog dialog on success; quiet background checks
 * leave the dialog closed and light up the unread indicator instead.
 */
export async function checkForUpdates(options?: UpdateCheckOptions): Promise<void> {
  if (inFlight) return inFlight;
  const status = updateState().status;
  if (status === "checking" || status === "downloading" || status === "ready") return;

  const quiet = options?.quiet ?? false;
  const now = options?.now ?? Date.now();
  const check = options?.check ?? (() => checkForUpdate({ locale: locale() }));
  const persist = options?.persist ?? true;
  const previous = updateState();

  const task = (async () => {
    updateState.set({
      ...previous,
      status: "checking",
      error: quiet ? previous.error : "",
      failedPhase: quiet ? previous.failedPhase : undefined,
    });
    try {
      const update = await check();
      recordCheckedAt(now, persist);
      if (update) {
        offerUpdate(update, !quiet, persist);
        return;
      }
      updateState.set({
        ...updateState(),
        status: "idle",
        update: null,
        error: "",
        failedPhase: undefined,
      });
      updateDialogOpen.set(false);
    } catch (cause) {
      if (quiet) {
        console.warn("background update check failed", cause);
        // Keep an already-offered release intact when a background check fails offline.
        updateState.set(previous.update ? previous : { ...previous, status: "idle", error: "", failedPhase: undefined });
        return;
      }
      updateState.set({ ...updateState(), status: "failed", failedPhase: "check", error: describe(cause) });
    }
  })();

  inFlight = task.finally(() => {
    inFlight = null;
  });
  return inFlight;
}

/** Whether a background update check is due based on wall-clock elapsed time. */
export function isUpdateCheckDue(
  now = Date.now(),
  intervalMs = UPDATE_CHECK_INTERVAL_MS,
): boolean {
  if (!autoUpdateCheck()) return false;
  const last = lastCheckedAt();
  if (last === null) return true;
  return now - last >= intervalMs;
}

/** Runs a quiet check only when auto-checks are on and the cooldown elapsed. */
export async function checkDueUpdates(options?: {
  now?: number;
  intervalMs?: number;
  check?: () => Promise<AppUpdate | null>;
  persist?: boolean;
}): Promise<boolean> {
  const now = options?.now ?? Date.now();
  if (!isUpdateCheckDue(now, options?.intervalMs)) return false;
  await checkForUpdates({
    quiet: true,
    now,
    check: options?.check,
    persist: options?.persist,
  });
  return true;
}

/** Stops the active background update timer if one is running. */
export function stopUpdateScheduler() {
  schedulerStop?.();
  schedulerStop = null;
}

/** Starts launch and periodic background checks, returning a stop callback. */
export function startUpdateScheduler(options?: UpdateSchedulerOptions): () => void {
  stopUpdateScheduler();
  const now = options?.now ?? Date.now;
  const intervalMs = options?.intervalMs ?? UPDATE_CHECK_INTERVAL_MS;
  const heartbeatMs = options?.heartbeatMs ?? UPDATE_HEARTBEAT_MS;
  const persist = options?.persist ?? true;

  if ((options?.checkOnStart ?? true) && autoUpdateCheck()) {
    void checkForUpdates({
      quiet: true,
      now: now(),
      check: options?.check,
      persist,
    });
  }

  const timer = setInterval(() => {
    void checkDueUpdates({
      now: now(),
      intervalMs,
      check: options?.check,
      persist,
    });
  }, heartbeatMs);

  schedulerStop = () => {
    clearInterval(timer);
    schedulerStop = null;
  };
  return schedulerStop;
}

/** Formats a byte count into a compact human-readable size (B / KB / MB / GB). */
export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  const kb = bytes / 1024;
  if (kb < 1024) return `${kb.toFixed(1)} KB`;
  const mb = kb / 1024;
  if (mb < 1024) return `${mb.toFixed(1)} MB`;
  return `${(mb / 1024).toFixed(2)} GB`;
}

/** Returns clamped integer download percentage (0–100), or `null` when total is unknown. */
export function downloadPercent(received: number, total: number | null): number | null {
  if (total == null || !Number.isFinite(total) || total <= 0) return null;
  if (!Number.isFinite(received) || received <= 0) return 0;
  return Math.min(100, Math.max(0, Math.round((received / total) * 100)));
}

export interface UpdateInstallOptions {
  /** Downloader override for deterministic tests. */
  download?: typeof downloadUpdate;
  /** Restarter override for deterministic tests. */
  restart?: typeof installAndRestart;
  /** Clock override for deterministic throttling tests. */
  now?: () => number;
  /** Minimum interval between progress signal updates in milliseconds. */
  throttleMs?: number;
}

/** Downloads the offered release and restarts into it. The process is replaced on success. */
export async function installUpdate(options?: UpdateInstallOptions) {
  const update = updateState().update;
  if (!update?.canInstall) return;
  if (updateState().status === "downloading") return;
  const download = options?.download ?? downloadUpdate;
  const restart = options?.restart ?? installAndRestart;
  const now = options?.now ?? Date.now;
  const throttleMs = options?.throttleMs ?? UPDATE_PROGRESS_THROTTLE_MS;

  updateProgress.set(initialProgress);
  updateState.set({
    ...updateState(),
    status: "downloading",
    error: "",
    failedPhase: undefined,
  });

  let lastEmitAt: number | null = null;
  let pending: UpdateProgressState | null = null;
  let flushTimer: ReturnType<typeof setTimeout> | null = null;

  const clearPendingTimer = () => {
    if (flushTimer !== null) {
      clearTimeout(flushTimer);
      flushTimer = null;
    }
  };

  const emitProgress = (next: UpdateProgressState) => {
    pending = null;
    clearPendingTimer();
    lastEmitAt = now();
    updateProgress.set(next);
  };

  const handleProgress = ({ received, total }: { received: number; total?: number | null }) => {
    const next: UpdateProgressState = { received, total: total ?? null };
    const current = updateProgress();
    const totalResolved = current.total === null && next.total !== null;
    const completed = next.total !== null && next.total > 0 && next.received >= next.total;
    const elapsed = lastEmitAt === null ? throttleMs : now() - lastEmitAt;

    if (throttleMs <= 0 || lastEmitAt === null || totalResolved || completed || elapsed >= throttleMs) {
      emitProgress(next);
      return;
    }

    pending = next;
    if (flushTimer === null) {
      flushTimer = setTimeout(() => {
        flushTimer = null;
        if (pending) {
          emitProgress(pending);
        }
      }, Math.max(0, throttleMs - elapsed));
    }
  };

  try {
    await download(handleProgress);
    clearPendingTimer();
    const finalProgress = pending ?? updateProgress();
    pending = null;
    updateProgress.set({
      received: finalProgress.total ?? finalProgress.received,
      total: finalProgress.total,
    });
    updateState.set({
      ...updateState(),
      status: "ready",
    });
    await restart();
  } catch (cause) {
    clearPendingTimer();
    pending = null;
    updateState.set({
      ...updateState(),
      status: "failed",
      failedPhase: "install",
      error: describe(cause),
    });
  }
}

const LANG_SECTION_RE = /<!--\s*lang:([\w-]+)\s*-->([\s\S]*?)<!--\s*\/lang:\1\s*-->/gi;

/**
 * Extracts the active locale's section from bilingual release notes (marked with
 * `<!-- lang:zh-CN -->` / `<!-- lang:en-US -->`) and strips a redundant leading
 * `# Title` heading that duplicates the dialog title.
 */
export function formatReleaseNotes(raw: string, activeLocale: string): string {
  const normalized = raw.replace(/\r\n/g, "\n").trim();
  if (!normalized) return "";

  const sections: Array<{ tag: string; body: string }> = [];
  for (const match of normalized.matchAll(LANG_SECTION_RE)) {
    const tag = match[1]?.toLowerCase();
    const body = match[2]?.trim();
    if (tag && body) {
      sections.push({ tag, body });
    }
  }

  if (sections.length > 0) {
    const target = activeLocale.toLowerCase();
    const primary = target.split("-")[0] ?? target;
    const picked =
      sections.find((s) => s.tag === target) ??
      sections.find((s) => (s.tag.split("-")[0] ?? s.tag) === primary) ??
      sections.find((s) => s.tag === "en-us" || s.tag === "en") ??
      sections[0];
    return picked ? picked.body : "";
  }

  return normalized.replace(/^#[ \t]+[^\n]*(?:\n[ \t]*\n|\n)?/, "").trim();
}

/** Resets in-memory update state and scheduler for isolated tests. */
export function resetUpdatesForTest() {
  stopUpdateScheduler();
  inFlight = null;
  updateState.set(initial);
  updateProgress.set(initialProgress);
  updateDialogOpen.set(false);
  autoUpdateCheck.set(true);
  acknowledgedVersion.set(null);
  lastCheckedAt.set(null);
  autoCheckTouched = false;
  acknowledgedTouched = false;
  lastCheckedTouched = false;
}
