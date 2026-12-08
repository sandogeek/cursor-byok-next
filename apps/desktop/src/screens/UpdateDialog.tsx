import { locale, openUrl, Text, View } from "nsh";
import { t } from "nsh/i18n";
import { Dialog } from "../ui/Dialog";
import { Markdown } from "../ui/Markdown";
import {
  closeUpdateDialog,
  formatReleaseNotes,
  installUpdate,
  installedVersion,
  updateDialogOpen,
  updateState,
} from "./updates";

/**
 * Changelog for an offered release: markdown notes in a dialog the check
 * opens, with install (or the release page) in the footer.
 */
export function UpdateDialog() {
  const update = () => updateState().update;
  const status = () => updateState().status;
  const busy = () => status() === "checking" || status() === "downloading";
  const canInstall = () => Boolean(update()?.canInstall);
  const open = () => updateDialogOpen() && update() !== null;
  const current = () => installedVersion();
  const notes = () => formatReleaseNotes(update()?.notes ?? "", locale());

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
      confirmLabel={canInstall() ? t("settings.updates.install") : t("settings.updates.open")}
      confirmTestID="update-dialog-install"
      confirmDisabled={canInstall() && (busy() || status() === "ready")}
      confirmLoading={status() === "downloading"}
      onCancel={closeUpdateDialog}
      onConfirm={confirm}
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
        <If when={status() === "downloading"}>
          <Text class="text-xs text-muted-foreground">
            {t("settings.updates.downloading", {
              received: String(updateState().received),
              total: updateState().total == null ? "?" : String(updateState().total),
            })}
          </Text>
        </If>
        <If when={status() === "ready"}>
          <Text class="text-xs text-success">{t("settings.updates.ready")}</Text>
        </If>
        <If when={status() === "failed"}>
          <Text role="alert" class="text-xs text-destructive">
            {t("settings.updates.failed", { message: updateState().error })}
          </Text>
        </If>
        <If when={update() !== null && !canInstall()}>
          <Text class="text-xs text-muted-foreground">{t("settings.updates.unavailable")}</Text>
        </If>
      </View>
    </Dialog>
  );
}
