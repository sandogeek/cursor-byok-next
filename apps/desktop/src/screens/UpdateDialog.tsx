import { locale, openUrl, Text, View } from "nsh";
import { t } from "nsh/i18n";
import { Dialog } from "../ui/Dialog";
import { Markdown } from "../ui/Markdown";
import { Progress } from "../ui/Progress";
import {
  closeUpdateDialog,
  downloadPercent,
  formatBytes,
  formatReleaseNotes,
  installUpdate,
  installedVersion,
  updateDialogOpen,
  updateState,
} from "./updates";

/** Button label for the primary install action, reflecting live download progress. */
export function updateInstallLabel(): string {
  const state = updateState();
  if (state.status === "downloading") {
    const percent = downloadPercent(state.received, state.total);
    return percent === null
      ? t("settings.updates.downloadingShort")
      : t("settings.updates.downloadingPercent", { percent: String(percent) });
  }
  if (state.status === "ready") {
    return t("settings.updates.restarting");
  }
  return t("settings.updates.install");
}

/**
 * Live download progress bar, restart notice, and error feedback shared by
 * the release-notes dialog (pinned above its footer) and the settings card.
 */
export function UpdateStatusBanner(props: {
  progressTestID?: string;
  bordered?: boolean;
}) {
  const state = () => updateState();
  const status = () => state().status;
  const percent = () => downloadPercent(state().received, state().total);
  const preparing = () => state().received <= 0 && percent() === null;
  const detail = () => {
    const cur = state();
    const pct = percent();
    if (pct !== null && cur.total != null) {
      return `${formatBytes(cur.received)} / ${formatBytes(cur.total)} · ${pct}%`;
    }
    if (cur.received > 0) {
      return formatBytes(cur.received);
    }
    return "";
  };
  const failedMessage = () =>
    state().failedPhase === "install"
      ? t("settings.updates.installFailed", { message: state().error })
      : t("settings.updates.failed", { message: state().error });

  return (
    <View class={props.bordered ? "gap-2 border-t border-border/55 pt-3" : "gap-2 pt-1"}>
      <If when={status() === "downloading"}>
        <View class="gap-1.5">
          <View class="flex-row items-center justify-between gap-3">
            <Text class="text-xs font-medium text-foreground">
              {preparing()
                ? t("settings.updates.preparing")
                : t("settings.updates.downloadingTitle")}
            </Text>
            <If when={detail() !== ""}>
              <Text class="text-xs tabular-nums text-muted-foreground">{detail()}</Text>
            </If>
          </View>
          <Progress
            testID={props.progressTestID}
            indeterminate={percent() === null}
            value={percent() ?? 0}
            accessibilityLabel={t("settings.updates.downloadingTitle")}
          />
        </View>
      </If>
      <If when={status() === "ready"}>
        <View class="gap-1.5">
          <View class="flex-row items-center justify-between gap-3">
            <Text class="text-xs font-medium text-success">{t("settings.updates.ready")}</Text>
            <Text class="text-xs tabular-nums text-success">100%</Text>
          </View>
          <Progress
            testID={props.progressTestID}
            value={100}
            tone="success"
            accessibilityLabel={t("settings.updates.ready")}
          />
        </View>
      </If>
      <If when={status() === "failed"}>
        <Text role="alert" class="text-xs text-destructive">
          {failedMessage()}
        </Text>
      </If>
    </View>
  );
}

/**
 * Changelog for an offered release: markdown notes in a dialog the check
 * opens, with install (or the release page) in the footer. Download progress
 * and status are pinned above the footer so long release notes never hide them.
 */
export function UpdateDialog() {
  const update = () => updateState().update;
  const status = () => updateState().status;
  const busy = () => status() === "checking" || status() === "downloading";
  const canInstall = () => Boolean(update()?.canInstall);
  const open = () => updateDialogOpen() && update() !== null;
  const current = () => installedVersion();
  const notes = () => formatReleaseNotes(update()?.notes ?? "", locale());
  const showBanner = () =>
    status() === "downloading" ||
    status() === "ready" ||
    status() === "failed" ||
    (update() !== null && !canInstall());

  const confirm = () => {
    const next = update();
    if (!next) return;
    if (next.canInstall) {
      void installUpdate();
      return;
    }
    void openUrl(next.url);
  };

  return (
    <Dialog
      open={open()}
      size="xl"
      title={t("settings.updates.dialogTitle", { version: update()?.version ?? "" })}
      description={
        current()
          ? t("settings.updates.dialogSince", { version: current() })
          : t("settings.updates.notes")
      }
      cancelLabel={t("settings.updates.later")}
      cancelTestID="update-dialog-later"
      confirmLabel={canInstall() ? updateInstallLabel() : t("settings.updates.open")}
      confirmTestID="update-dialog-install"
      confirmDisabled={canInstall() && (busy() || status() === "ready")}
      onCancel={closeUpdateDialog}
      onConfirm={confirm}
      footerBanner={
        showBanner()
          ? () => (
            <View class="gap-2">
              <If when={status() === "downloading" || status() === "ready" || status() === "failed"}>
                <UpdateStatusBanner progressTestID="update-dialog-progress" bordered />
              </If>
              <If when={update() !== null && !canInstall()}>
                <Text class="border-t border-border/55 pt-2.5 text-xs text-muted-foreground">
                  {t("settings.updates.unavailable")}
                </Text>
              </If>
            </View>
          )
          : undefined
      }
    >
      <View class="gap-3">
        <If when={update()?.shell}>
          <Text class="text-xs text-muted-foreground">{t("settings.updates.shell")}</Text>
        </If>
        <If when={notes()}>
          <Markdown source={notes()} />
        </If>
        <If when={!notes()}>
          <Text class="text-sm text-muted-foreground">{t("settings.updates.emptyNotes")}</Text>
        </If>
      </View>
    </Dialog>
  );
}
