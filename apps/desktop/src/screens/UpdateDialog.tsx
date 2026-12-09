import { computed, locale, openUrl, Text, View } from "nsh";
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
  updateProgress,
  updateState,
} from "./updates";

/** Button label for the primary install action, reflecting live download progress. */
export function updateInstallLabel(): string {
  const status = updateState().status;
  if (status === "downloading") {
    const progress = updateProgress();
    const percent = downloadPercent(progress.received, progress.total);
    return percent === null
      ? t("settings.updates.downloadingShort")
      : t("settings.updates.downloadingPercent", { percent: String(percent) });
  }
  if (status === "ready") {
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
  const status = computed(() => updateState().status);
  const percent = computed(() => {
    const progress = updateProgress();
    return downloadPercent(progress.received, progress.total);
  });
  const indeterminate = computed(() => percent() === null);
  const preparing = computed(() => updateProgress().received <= 0 && indeterminate());
  const detail = computed(() => {
    const progress = updateProgress();
    const pct = percent();
    if (pct !== null && progress.total != null) {
      return `${formatBytes(progress.received)} / ${formatBytes(progress.total)} · ${pct}%`;
    }
    if (progress.received > 0) {
      return formatBytes(progress.received);
    }
    return "";
  });
  const hasDetail = computed(() => detail() !== "");
  const failedMessage = computed(() => {
    const state = updateState();
    return state.failedPhase === "install"
      ? t("settings.updates.installFailed", { message: state.error })
      : t("settings.updates.failed", { message: state.error });
  });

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
            <If when={hasDetail()}>
              <Text class="text-xs tabular-nums text-muted-foreground">{detail()}</Text>
            </If>
          </View>
          <Progress
            testID={props.progressTestID}
            indeterminate={indeterminate()}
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
  const update = computed(() => updateState().update);
  const status = computed(() => updateState().status);
  const busy = computed(() => status() === "checking" || status() === "downloading");
  const canInstall = computed(() => Boolean(update()?.canInstall));
  const open = computed(() => updateDialogOpen() && update() !== null);
  const current = computed(() => installedVersion());
  const notes = computed(() => formatReleaseNotes(update()?.notes ?? "", locale()));
  const showBanner = computed(() =>
    status() === "downloading" ||
    status() === "ready" ||
    status() === "failed" ||
    (update() !== null && !canInstall()),
  );
  const renderFooterBanner = () => (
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
  );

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
      footerBanner={showBanner() ? renderFooterBanner : undefined}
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
