// Settings' update card, periodic scheduler, and unread-dot state: the
// release manifest is not reachable in a test run, so checks are driven via
// injected fetchers and clocks.

import { effect } from "nsh";
import { beforeEach, expect, test } from "nsh/test";
import { TextView } from "nsh/base";
import {
  acknowledgeCurrentUpdate,
  autoUpdateCheck,
  checkDueUpdates,
  checkForUpdates,
  closeUpdateDialog,
  downloadPercent,
  formatBytes,
  formatReleaseNotes,
  hasAvailableUpdate,
  hasCheckedUpdates,
  hasUnreadUpdate,
  installUpdate,
  isUpdateCheckDue,
  openUpdateDialog,
  resetUpdatesForTest,
  setAutoUpdateCheck,
  startUpdateScheduler,
  UPDATE_CHECK_INTERVAL_MS,
  updateDialogOpen,
  updateProgress,
  updateState,
  type UpdateState,
} from "./updates";

const offered = {
  version: "1.1.0",
  notes: "## 新功能\n\n- **Markdown** 渲染",
  url: "https://example.com/a.zip",
  canInstall: true,
  shell: false,
};

const newerOffered = {
  ...offered,
  version: "1.2.0",
};

function shown(state: UpdateState) {
  return `${state.status}:${state.update?.version ?? "-"}`;
}

beforeEach(() => {
  resetUpdatesForTest();
});

test("a development run has no update to offer", () => {
  expect(shown(updateState())).toBe("idle:-");
  expect(updateDialogOpen()).toBe(false);
  expect(hasAvailableUpdate()).toBe(false);
  expect(hasUnreadUpdate()).toBe(false);
});

test("an offered release opens the notes dialog", () => {
  updateState.set({
    status: "available",
    update: offered,
    error: "",
  });
  openUpdateDialog();
  expect(shown(updateState())).toBe("available:1.1.0");
  expect(updateState().update?.canInstall).toBe(true);
  expect(updateDialogOpen()).toBe(true);
});

test("dismissing the notes dialog keeps the offered release", () => {
  updateState.set({
    status: "available",
    update: offered,
    error: "",
  });
  openUpdateDialog();
  closeUpdateDialog();
  expect(updateDialogOpen()).toBe(false);
  expect(updateState().update?.version).toBe("1.1.0");
  openUpdateDialog();
  expect(updateDialogOpen()).toBe(true);
});

test("a download reports bytes against the manifest's size", () => {
  updateState.set({
    status: "downloading",
    update: { version: "1.1.0", url: "https://example.com/a.zip", canInstall: true, shell: true },
    error: "",
  });
  updateProgress.set({ received: 1024, total: 4096 });
  expect(updateProgress().received).toBe(1024);
  expect(updateProgress().total).toBe(4096);
  expect(updateState().update?.shell).toBe(true);
});

test("a failed check keeps the message the card shows", () => {
  updateState.set({
    status: "failed",
    update: null,
    error: "manifest: signature does not match",
  });
  expect(updateState().error).toContain("signature");
  expect(updateDialogOpen()).toBe(false);
});

test("release notes markdown drops markers in the plain text", () => {
  const text = TextView.plainText(TextView.parse(offered.notes));
  expect(text).toContain("新功能");
  expect(text).toContain("Markdown");
  expect(text.includes("##")).toBe(false);
  expect(text.includes("**")).toBe(false);
});

test("quiet background check lights up the unread dot without opening the dialog", async () => {
  await checkForUpdates({
    quiet: true,
    now: 1_000,
    persist: false,
    check: async () => offered,
  });

  expect(shown(updateState())).toBe("available:1.1.0");
  expect(updateDialogOpen()).toBe(false);
  expect(hasAvailableUpdate()).toBe(true);
  expect(hasUnreadUpdate()).toBe(true);
  expect(hasCheckedUpdates()).toBe(true);
});

test("acknowledging clears the red dot while keeping the offered update, and a newer release lights it again", async () => {
  await checkForUpdates({
    quiet: true,
    now: 1_000,
    persist: false,
    check: async () => offered,
  });
  expect(hasUnreadUpdate()).toBe(true);

  acknowledgeCurrentUpdate(false);
  expect(hasUnreadUpdate()).toBe(false);
  expect(hasAvailableUpdate()).toBe(true);
  expect(updateState().update?.version).toBe("1.1.0");

  await checkForUpdates({
    quiet: true,
    now: 2_000,
    persist: false,
    check: async () => newerOffered,
  });
  expect(hasUnreadUpdate()).toBe(true);
  expect(updateDialogOpen()).toBe(false);
});

test("manual check opens the changelog dialog and clears the unread dot", async () => {
  await checkForUpdates({
    quiet: false,
    now: 1_000,
    persist: false,
    check: async () => offered,
  });

  expect(updateDialogOpen()).toBe(true);
  expect(hasAvailableUpdate()).toBe(true);
  expect(hasUnreadUpdate()).toBe(false);
});

test("periodic cooldown skips checks until the 6-hour interval elapses", async () => {
  let calls = 0;
  const check = async () => {
    calls += 1;
    return null;
  };

  expect(isUpdateCheckDue(10_000)).toBe(true);
  expect(await checkDueUpdates({ now: 10_000, persist: false, check })).toBe(true);
  expect(calls).toBe(1);

  expect(isUpdateCheckDue(10_000 + UPDATE_CHECK_INTERVAL_MS - 1)).toBe(false);
  expect(await checkDueUpdates({ now: 10_000 + UPDATE_CHECK_INTERVAL_MS - 1, persist: false, check })).toBe(false);
  expect(calls).toBe(1);

  expect(isUpdateCheckDue(10_000 + UPDATE_CHECK_INTERVAL_MS)).toBe(true);
  expect(await checkDueUpdates({ now: 10_000 + UPDATE_CHECK_INTERVAL_MS, persist: false, check })).toBe(true);
  expect(calls).toBe(2);
});

test("disabling autoUpdateCheck prevents periodic checks", async () => {
  setAutoUpdateCheck(false, false);
  expect(autoUpdateCheck()).toBe(false);
  expect(isUpdateCheckDue(100_000)).toBe(false);

  let calls = 0;
  const ran = await checkDueUpdates({
    now: 100_000,
    persist: false,
    check: async () => {
      calls += 1;
      return offered;
    },
  });
  expect(ran).toBe(false);
  expect(calls).toBe(0);
});

test("quiet check failure preserves an already-discovered update instead of showing an error", async () => {
  await checkForUpdates({
    quiet: true,
    now: 1_000,
    persist: false,
    check: async () => offered,
  });
  expect(hasUnreadUpdate()).toBe(true);

  await checkForUpdates({
    quiet: true,
    now: 2_000,
    persist: false,
    check: async () => {
      throw new Error("offline");
    },
  });

  expect(updateState().status).toBe("available");
  expect(updateState().update?.version).toBe("1.1.0");
  expect(hasUnreadUpdate()).toBe(true);
});

test("scheduler runs an initial quiet check when autoUpdateCheck is enabled and cleans up its timer", async () => {
  let calls = 0;
  const stop = startUpdateScheduler({
    now: () => 5_000,
    heartbeatMs: 60_000,
    persist: false,
    check: async () => {
      calls += 1;
      return offered;
    },
  });
  await Promise.resolve();
  await Promise.resolve();
  stop();

  expect(calls).toBe(1);
  expect(hasUnreadUpdate()).toBe(true);
  expect(updateDialogOpen()).toBe(false);
});

test("formatReleaseNotes picks the active locale section and strips redundant headings", () => {
  const bilingual = [
    "# Cursor-BYOK-Next v0.1.1",
    "",
    "<!-- lang:zh-CN -->",
    "> 中文摘要",
    "",
    "## 新增",
    "- **能力 A**",
    "<!-- /lang:zh-CN -->",
    "",
    "---",
    "",
    "<!-- lang:en-US -->",
    "> English summary",
    "",
    "## Added",
    "- **Feature A**",
    "<!-- /lang:en-US -->",
  ].join("\n");

  const zh = formatReleaseNotes(bilingual, "zh-CN");
  expect(zh).toContain("中文摘要");
  expect(zh.includes("English summary")).toBe(false);
  expect(zh.includes("# Cursor-BYOK-Next")).toBe(false);

  const en = formatReleaseNotes(bilingual, "en-US");
  expect(en).toContain("English summary");
  expect(en.includes("中文摘要")).toBe(false);

  // Prefix fallback (e.g. "zh" -> "zh-CN") and unknown locale fallback ("en-US").
  expect(formatReleaseNotes(bilingual, "zh")).toContain("中文摘要");
  expect(formatReleaseNotes(bilingual, "ja-JP")).toContain("English summary");

  // Legacy notes without language markers keep full body without the duplicate H1.
  const legacy = "# Cursor-BYOK-Next v0.1.0\n\n## 更新内容\n- 旧格式";
  expect(formatReleaseNotes(legacy, "zh-CN")).toBe("## 更新内容\n- 旧格式");

  // Leading H2 headings are preserved.
  expect(formatReleaseNotes("## 新功能\n\n- 内容", "zh-CN")).toBe("## 新功能\n\n- 内容");
});

test("formatBytes and downloadPercent format progress for display", () => {
  expect(formatBytes(0)).toBe("0 B");
  expect(formatBytes(512)).toBe("512 B");
  expect(formatBytes(1536)).toBe("1.5 KB");
  expect(formatBytes(5 * 1024 * 1024)).toBe("5.0 MB");
  expect(formatBytes(2 * 1024 * 1024 * 1024)).toBe("2.00 GB");

  expect(downloadPercent(0, null)).toBeNull();
  expect(downloadPercent(100, 0)).toBeNull();
  expect(downloadPercent(0, 1000)).toBe(0);
  expect(downloadPercent(250, 1000)).toBe(25);
  expect(downloadPercent(1500, 1000)).toBe(100);
});

test("installUpdate streams download progress without invalidating updateState, throttles bursts, and marks install failures", async () => {
  updateState.set({
    status: "available",
    update: offered,
    error: "",
  });

  const statusEvents: string[] = [];
  effect(() => {
    statusEvents.push(updateState().status);
  });
  statusEvents.length = 0;

  let clock = 1_000;
  const snapshots: Array<{ status: string; received: number; total: number | null }> = [];
  let restarted = false;

  await installUpdate({
    now: () => clock,
    throttleMs: 100,
    download: async (onProgress) => {
      onProgress?.({ received: 2_048, total: 8_192 });
      snapshots.push({
        status: updateState().status,
        received: updateProgress().received,
        total: updateProgress().total,
      });
      // Burst within the throttle window is coalesced instead of writing every chunk.
      clock += 20;
      onProgress?.({ received: 4_096, total: 8_192 });
      expect(updateProgress().received).toBe(2_048);

      clock += 100;
      onProgress?.({ received: 6_144, total: 8_192 });
      snapshots.push({
        status: updateState().status,
        received: updateProgress().received,
        total: updateProgress().total,
      });
    },
    restart: async () => {
      restarted = true;
    },
  });

  expect(snapshots).toEqual([
    { status: "downloading", received: 2_048, total: 8_192 },
    { status: "downloading", received: 6_144, total: 8_192 },
  ]);
  // Lifecycle state only transitions available -> downloading -> ready; progress chunks never touch it.
  expect(statusEvents).toEqual(["downloading", "ready"]);
  expect(restarted).toBe(true);
  expect(updateState().status).toBe("ready");
  expect(updateProgress().received).toBe(8_192);

  // Failure during download preserves the offered release and records failedPhase="install".
  updateState.set({
    status: "available",
    update: offered,
    error: "",
  });
  await installUpdate({
    download: async () => {
      throw new Error("connection reset");
    },
    restart: async () => {},
  });
  expect(updateState().status).toBe("failed");
  expect(updateState().failedPhase).toBe("install");
  expect(updateState().error).toContain("connection reset");
  expect(updateState().update?.version).toBe("1.1.0");
});
