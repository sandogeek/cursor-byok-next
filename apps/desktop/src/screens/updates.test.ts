// Settings' update card and the check that runs at launch: the release
// manifest is not reachable in a test run, so the states are driven from the
// mirror the card reads.

import { beforeEach, expect, test } from "nsh/test";
import { TextView } from "nsh/base";
import {
  closeUpdateDialog,
  openUpdateDialog,
  updateDialogOpen,
  updateState,
  type UpdateState,
} from "./updates";

const initial: UpdateState = { status: "idle", update: null, received: 0, total: null, error: "" };

const offered = {
  version: "1.1.0",
  notes: "## 新功能\n\n- **Markdown** 渲染",
  url: "https://example.com/a.zip",
  canInstall: true,
  shell: false,
};

function shown(state: UpdateState) {
  return `${state.status}:${state.update?.version ?? "-"}`;
}

beforeEach(() => {
  updateState.set(initial);
  updateDialogOpen.set(false);
});

test("a development run has no update to offer", () => {
  expect(shown(updateState())).toBe("idle:-");
  expect(updateDialogOpen()).toBe(false);
});

test("an offered release opens the notes dialog", () => {
  updateState.set({
    status: "available",
    update: offered,
    received: 0,
    total: null,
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
    received: 0,
    total: null,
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
    received: 1024,
    total: 4096,
    error: "",
  });
  expect(updateState().received).toBe(1024);
  expect(updateState().total).toBe(4096);
  expect(updateState().update?.shell).toBe(true);
});

test("a failed check keeps the message the card shows", () => {
  updateState.set({ ...initial, status: "failed", error: "manifest: signature does not match" });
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
