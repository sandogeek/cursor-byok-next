import { signal, Text, View } from "nsh";
import { t } from "nsh/i18n";
import type {
  BackupClientState,
  BackupImportMode,
  BackupImportResult,
  BackupImportScope,
  BackupInspectResult,
  BackupSection,
} from "cursor-byok-next/native";
import { Button } from "../ui/Button";
import { ChoiceGroup } from "../ui/ChoiceGroup";
import { Dialog } from "../ui/Dialog";
import { SecretInput } from "../ui/Field";
import { RadioCard, RadioCardGroup } from "../ui/RadioCard";
import { SettingGroup, SettingRow } from "../ui/SettingRow";
import { StatusBadge } from "../ui/Surface";
import { Switch } from "../ui/Switch";
import type { BackupPreferences } from "./services";

function errorText(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause);
}

function pad2(value: number): string {
  return String(value).padStart(2, "0");
}

function suggestedBackupFilename(): string {
  const now = new Date();
  const date = `${now.getFullYear()}${pad2(now.getMonth() + 1)}${pad2(now.getDate())}`;
  const time = `${pad2(now.getHours())}${pad2(now.getMinutes())}${pad2(now.getSeconds())}`;
  return `cursor-byok-next-backup-${date}-${time}.json`;
}

function formatExportedAt(raw: string): string {
  const parsed = new Date(raw);
  if (Number.isNaN(parsed.getTime())) return raw;
  return `${parsed.getFullYear()}-${pad2(parsed.getMonth() + 1)}-${pad2(parsed.getDate())} ${pad2(parsed.getHours())}:${pad2(parsed.getMinutes())}`;
}

function sectionLabel(section: BackupSection): string {
  switch (section) {
    case "providers":
      return t("settings.backup.sections.providers");
    case "local-magpie":
      return t("settings.backup.sections.localMagpie");
    case "catalog":
      return t("settings.backup.sections.catalog");
    case "web-tools":
      return t("settings.backup.sections.webTools");
    case "image-gen":
      return t("settings.backup.sections.imageGen");
    case "grok-cli":
      return t("settings.backup.sections.grokCli");
    case "preferred-port":
      return t("settings.backup.sections.preferredPort");
    case "desktop":
      return t("settings.backup.sections.desktop");
    case "ui":
      return t("settings.backup.sections.ui");
  }
}

function isProviderSection(section: BackupSection): boolean {
  return section === "providers" || section === "local-magpie";
}

export function BackupSettings(props: {
  backup: BackupPreferences;
  appVersion: () => string;
  busy: () => boolean;
  staggerIndex?: number;
  collectClientState: () => Promise<BackupClientState>;
  onImported: (result: BackupImportResult) => Promise<string | null>;
  onError: (message: string) => void;
}) {
  const exportNotice = signal("");
  const importNotice = signal("");
  const importNoticeTone = signal<"muted" | "warning">("muted");
  const working = signal(false);

  // Export dialog state
  const exportOpen = signal(false);
  const includeSecrets = signal(true);
  const encryptEnabled = signal(false);
  const exportPassword = signal("");
  const exportConfirmPassword = signal("");
  const exportError = signal("");

  // Import dialog state
  const importPath = signal<string | null>(null);
  const importInspect = signal<BackupInspectResult | null>(null);
  const importPassword = signal("");
  const importScope = signal<BackupImportScope>("all");
  const importMode = signal<BackupImportMode>("merge");
  const importError = signal("");

  const controlsDisabled = () => props.busy() || working();

  const resetExportDialog = () => {
    exportOpen.set(false);
    exportPassword.set("");
    exportConfirmPassword.set("");
    exportError.set("");
  };

  const closeExportDialog = () => {
    if (working()) return;
    resetExportDialog();
  };

  const openExportDialog = () => {
    includeSecrets.set(true);
    encryptEnabled.set(false);
    exportPassword.set("");
    exportConfirmPassword.set("");
    exportError.set("");
    exportOpen.set(true);
  };

  const resetImportDialog = () => {
    importPath.set(null);
    importInspect.set(null);
    importPassword.set("");
    importError.set("");
  };

  const closeImportDialog = () => {
    if (working()) return;
    resetImportDialog();
  };

  const exportPasswordValidation = () => {
    if (!encryptEnabled()) return "";
    if (exportPassword().length === 0) return t("settings.backup.exportDialog.passwordRequired");
    if (exportConfirmPassword().length > 0 && exportPassword() !== exportConfirmPassword()) {
      return t("settings.backup.exportDialog.passwordMismatch");
    }
    return "";
  };

  const exportConfirmDisabled = () => {
    if (controlsDisabled()) return true;
    if (!encryptEnabled()) return false;
    return exportPassword().length === 0 || exportPassword() !== exportConfirmPassword();
  };

  const submitExport = async () => {
    if (exportConfirmDisabled()) return;
    const reqIncludeSecrets = includeSecrets();
    const reqPassword = encryptEnabled() ? exportPassword() : null;
    const reqAppVersion = props.appVersion();
    working.set(true);
    exportError.set("");
    props.onError("");
    try {
      const path = await props.backup.pickExportPath(suggestedBackupFilename());
      if (!path) return;
      const clientState = await props.collectClientState();
      const result = await props.backup.exportBackup({
        path,
        includeSecrets: reqIncludeSecrets,
        password: reqPassword,
        appVersion: reqAppVersion,
        clientState,
      });
      resetExportDialog();
      exportNotice.set(
        t(
          result.encrypted
            ? "settings.backup.exportSuccessEncrypted"
            : "settings.backup.exportSuccess",
          {
            fileName: result.fileName,
            providers: String(result.customProviderCount),
            models: String(result.modelCount),
          },
        ),
      );
    } catch (cause) {
      exportError.set(errorText(cause));
    } finally {
      working.set(false);
    }
  };

  const startImport = async () => {
    if (controlsDisabled()) return;
    working.set(true);
    props.onError("");
    importNotice.set("");
    importNoticeTone.set("muted");
    try {
      const path = await props.backup.pickImportPath();
      if (!path) return;
      const inspected = await props.backup.inspectBackup(path, null);
      importPath.set(path);
      importInspect.set(inspected);
      importPassword.set("");
      importScope.set("all");
      importMode.set("merge");
      importError.set("");
    } catch (cause) {
      props.onError(errorText(cause));
    } finally {
      working.set(false);
    }
  };

  const decryptImport = async () => {
    const path = importPath();
    const password = importPassword();
    if (!path || password.length === 0 || controlsDisabled()) return;
    working.set(true);
    importError.set("");
    try {
      const inspected = await props.backup.inspectBackup(path, password);
      importInspect.set(inspected);
      if (inspected.status === "wrong-password") {
        importError.set(t("settings.backup.passwordDialog.wrongPassword"));
      } else if (inspected.status === "ready") {
        importScope.set("all");
        importMode.set("merge");
      }
    } catch (cause) {
      importError.set(errorText(cause));
    } finally {
      working.set(false);
    }
  };

  const confirmImport = async () => {
    const path = importPath();
    const inspected = importInspect();
    const scope = importScope();
    const mode = importMode();
    const password = inspected?.encrypted ? importPassword() : null;
    if (!path || !inspected || inspected.status !== "ready" || controlsDisabled()) return;
    working.set(true);
    importError.set("");
    try {
      const result = await props.backup.importBackup({
        path,
        expectedDigest: inspected.contentDigest,
        scope,
        mode,
        password,
      });
      const partialWarning = await props.onImported(result);
      resetImportDialog();
      if (partialWarning) {
        importNoticeTone.set("warning");
        importNotice.set(t("settings.backup.importPartialWarning", { message: partialWarning }));
      } else {
        importNoticeTone.set("muted");
        if (result.scope === "providers-only") {
          importNotice.set(
            t("settings.backup.importSuccessProvidersOnly", {
              providers: String(result.customProviderCount),
              added: String(result.addedProviders),
              updated: String(result.updatedProviders),
              preserved: String(result.preservedProviders),
              models: String(result.modelCount),
            }),
          );
        } else if (!result.providersIncluded) {
          importNotice.set(t("settings.backup.importSuccessSettingsOnly"));
        } else {
          importNotice.set(
            t("settings.backup.importSuccessAll", {
              providers: String(result.customProviderCount),
              added: String(result.addedProviders),
              updated: String(result.updatedProviders),
              preserved: String(result.preservedProviders),
              models: String(result.modelCount),
            }),
          );
        }
      }
    } catch (cause) {
      importError.set(errorText(cause));
    } finally {
      working.set(false);
    }
  };

  const passwordDialogOpen = () => {
    const inspected = importInspect();
    return inspected !== null && inspected.status !== "ready";
  };

  const previewDialogOpen = () => {
    const inspected = importInspect();
    return inspected !== null && inspected.status === "ready" && inspected.preview != null;
  };

  const previewSections = () => importInspect()?.preview?.sections ?? [];
  const previewHasProviders = () => previewSections().includes("providers");

  const scopeOptions = () => [
    {
      value: "all",
      title: t("settings.backup.importDialog.scopeAll"),
      testID: "backup-import-scope-all",
    },
    {
      value: "providers-only",
      title: t("settings.backup.importDialog.scopeProvidersOnly"),
      testID: "backup-import-scope-providers-only",
      disabled: !previewHasProviders(),
    },
  ];

  const metaSubtitle = () => {
    const inspected = importInspect();
    if (!inspected) return "";
    const formatted = formatExportedAt(inspected.exportedAt);
    return inspected.appVersion
      ? t("settings.backup.importDialog.metaLine", {
          exportedAt: formatted,
          appVersion: inspected.appVersion,
        })
      : t("settings.backup.importDialog.metaTimeOnly", { exportedAt: formatted });
  };

  const noSecretsHint = () => {
    const inspected = importInspect();
    if (!inspected || inspected.includesSecrets) return "";
    const providersOnly = importScope() === "providers-only";
    if (importMode() === "merge") {
      return t(
        providersOnly
          ? "settings.backup.importDialog.noSecretsMergeProvidersHint"
          : "settings.backup.importDialog.noSecretsMergeHint",
      );
    }
    return t(
      providersOnly
        ? "settings.backup.importDialog.noSecretsReplaceProvidersHint"
        : "settings.backup.importDialog.noSecretsReplaceHint",
    );
  };

  const importConfirmDisabled = () =>
    controlsDisabled() || (importScope() === "providers-only" && !previewHasProviders());

  return (
    <>
      <SettingGroup
        label={t("settings.backup.title")}
        icon="archive"
        staggerIndex={props.staggerIndex}
      >
        <SettingRow
          title={t("settings.backup.exportTitle")}
          description={t("settings.backup.exportDescription")}
          status={exportNotice() || undefined}
          statusTone="muted"
        >
          <Button
            label={t("settings.backup.exportAction")}
            testID="settings-backup-export"
            size="sm"
            disabled={controlsDisabled()}
            onPress={openExportDialog}
          />
        </SettingRow>
        <SettingRow
          title={t("settings.backup.importTitle")}
          description={t("settings.backup.importDescription")}
          status={importNotice() || undefined}
          statusTone={importNoticeTone()}
          divided
        >
          <Button
            label={t("settings.backup.importAction")}
            testID="settings-backup-import"
            size="sm"
            disabled={controlsDisabled()}
            onPress={() => void startImport()}
          />
        </SettingRow>
      </SettingGroup>

      <Dialog
        open={exportOpen()}
        size="lg"
        title={t("settings.backup.exportDialog.title")}
        titleIcon="archive"
        description={t("settings.backup.exportDialog.description")}
        cancelLabel={t("common.cancel")}
        cancelTestID="backup-export-cancel"
        cancelDisabled={working()}
        closeOnEscape={!working()}
        closeOnBackdropPress={!working()}
        confirmLabel={t("settings.backup.exportDialog.confirm")}
        confirmTestID="backup-export-confirm"
        confirmDisabled={exportConfirmDisabled()}
        confirmLoading={working()}
        onCancel={closeExportDialog}
        onConfirm={() => void submitExport()}
      >
        <View class="gap-3">
          <View class="rounded-(--radius) border border-border/75 bg-card px-3.5">
            <SettingRow
              title={t("settings.backup.exportDialog.includeSecrets")}
              description={
                includeSecrets()
                  ? t("settings.backup.exportDialog.includeSecretsHintOn")
                  : t("settings.backup.exportDialog.includeSecretsHintOff")
              }
            >
              <Switch
                checked={includeSecrets()}
                testID="backup-export-include-secrets"
                label={t("settings.backup.exportDialog.includeSecrets")}
                disabled={controlsDisabled()}
                onChange={({ checked }) => includeSecrets.set(checked)}
              />
            </SettingRow>
            <SettingRow
              title={t("settings.backup.exportDialog.encrypt")}
              description={t("settings.backup.exportDialog.encryptHint")}
              divided
            >
              <Switch
                checked={encryptEnabled()}
                testID="backup-export-encrypt"
                label={t("settings.backup.exportDialog.encrypt")}
                disabled={controlsDisabled()}
                onChange={({ checked }) => {
                  encryptEnabled.set(checked);
                  if (!checked) {
                    exportPassword.set("");
                    exportConfirmPassword.set("");
                  }
                  exportError.set("");
                }}
              />
            </SettingRow>
          </View>

          <If when={encryptEnabled()}>
            <View class="gap-2.5">
              <View class="gap-1.5">
                <Text class="text-xs text-muted-foreground">
                  {t("settings.backup.exportDialog.password")}
                </Text>
                <SecretInput
                  value={exportPassword()}
                  placeholder={t("settings.backup.exportDialog.passwordPlaceholder")}
                  testID="backup-export-password"
                  disabled={controlsDisabled()}
                  accessibilityLabel={t("settings.backup.exportDialog.password")}
                  onChange={(value) => {
                    exportPassword.set(value);
                    exportError.set("");
                  }}
                />
              </View>
              <View class="gap-1.5">
                <Text class="text-xs text-muted-foreground">
                  {t("settings.backup.exportDialog.confirmPassword")}
                </Text>
                <SecretInput
                  value={exportConfirmPassword()}
                  placeholder={t("settings.backup.exportDialog.confirmPasswordPlaceholder")}
                  testID="backup-export-password-confirm"
                  disabled={controlsDisabled()}
                  accessibilityLabel={t("settings.backup.exportDialog.confirmPassword")}
                  onChange={(value) => {
                    exportConfirmPassword.set(value);
                    exportError.set("");
                  }}
                />
              </View>
              <If when={exportPasswordValidation() !== ""}>
                <Text
                  role="alert"
                  class={`text-xs ${
                    exportPassword().length > 0 && exportPassword() !== exportConfirmPassword()
                      ? "text-destructive"
                      : "text-muted-foreground"
                  }`}
                >
                  {exportPasswordValidation()}
                </Text>
              </If>
            </View>
          </If>

          <If when={exportError() !== ""}>
            <Text role="alert" class="text-xs text-destructive">
              {exportError()}
            </Text>
          </If>
        </View>
      </Dialog>

      <Dialog
        open={passwordDialogOpen()}
        size="lg"
        title={t("settings.backup.passwordDialog.title")}
        titleIcon="lock"
        description={t("settings.backup.passwordDialog.description", {
          fileName: importInspect()?.fileName ?? "",
        })}
        cancelLabel={t("common.cancel")}
        cancelTestID="backup-import-password-cancel"
        cancelDisabled={working()}
        closeOnEscape={!working()}
        closeOnBackdropPress={!working()}
        confirmLabel={t("settings.backup.passwordDialog.confirm")}
        confirmTestID="backup-import-decrypt"
        confirmDisabled={controlsDisabled() || importPassword().length === 0}
        confirmLoading={working()}
        onCancel={closeImportDialog}
        onConfirm={() => void decryptImport()}
      >
        <View class="gap-2.5">
          <View class="gap-1.5">
            <Text class="text-xs text-muted-foreground">
              {t("settings.backup.passwordDialog.password")}
            </Text>
            <SecretInput
              value={importPassword()}
              placeholder={t("settings.backup.passwordDialog.passwordPlaceholder")}
              testID="backup-import-password"
              disabled={controlsDisabled()}
              accessibilityLabel={t("settings.backup.passwordDialog.password")}
              onChange={(value) => {
                importPassword.set(value);
                importError.set("");
              }}
            />
          </View>
          <If when={importError() !== ""}>
            <Text role="alert" class="text-xs text-destructive">
              {importError()}
            </Text>
          </If>
        </View>
      </Dialog>

      <Dialog
        open={previewDialogOpen()}
        size="lg"
        scroll
        title={t("settings.backup.importDialog.title")}
        titleIcon="archive"
        description={t("settings.backup.importDialog.description")}
        cancelLabel={t("common.cancel")}
        cancelTestID="backup-import-cancel"
        cancelDisabled={working()}
        closeOnEscape={!working()}
        closeOnBackdropPress={!working()}
        confirmLabel={t("settings.backup.importDialog.confirm")}
        confirmTestID="backup-import-confirm"
        confirmDisabled={importConfirmDisabled()}
        confirmLoading={working()}
        onCancel={closeImportDialog}
        onConfirm={() => void confirmImport()}
      >
        <View class="gap-3.5">
          <View class="gap-2 rounded-(--radius) border border-border/75 bg-muted/25 p-3">
            <View class="flex-row items-center justify-between gap-2">
              <Text class="min-w-0 flex-1 truncate font-mono text-xs font-medium text-foreground">
                {importInspect()?.fileName ?? ""}
              </Text>
              <View class="shrink-0 flex-row items-center gap-1.5">
                <StatusBadge
                  label={
                    importInspect()?.encrypted
                      ? t("settings.backup.importDialog.encryptedBadge")
                      : t("settings.backup.importDialog.plaintextBadge")
                  }
                  tone={importInspect()?.encrypted ? "success" : "neutral"}
                />
                <StatusBadge
                  label={
                    importInspect()?.includesSecrets
                      ? t("settings.backup.importDialog.secretsIncludedBadge")
                      : t("settings.backup.importDialog.secretsOmittedBadge")
                  }
                  tone={importInspect()?.includesSecrets ? "neutral" : "warning"}
                />
              </View>
            </View>

            <Text class="text-xs text-muted-foreground">{metaSubtitle()}</Text>

            <Text class="text-xs font-medium tabular-nums text-foreground">
              {t("settings.backup.importDialog.providerSummary", {
                providers: String(importInspect()?.preview?.customProviderCount ?? 0),
                models: String(importInspect()?.preview?.modelCount ?? 0),
                keys: String(importInspect()?.preview?.keyCount ?? 0),
              })}
            </Text>

            <View class="gap-1.5 pt-0.5">
              <Text class="text-xs text-muted-foreground">
                {t("settings.backup.importDialog.sectionsLabel")}
              </Text>
              <View class="flex-row flex-wrap gap-1.5">
                <Each of={previewSections()} key={(section) => section}>
                  {(section) => {
                    const skipped = () =>
                      importScope() === "providers-only" && !isProviderSection(section());
                    return (
                      <View
                        class={`rounded-full border px-2 py-0.5 ${
                          skipped()
                            ? "border-border/50 bg-transparent opacity-45"
                            : "border-border/80 bg-card"
                        }`}
                      >
                        <Text class="text-xs text-foreground">{sectionLabel(section())}</Text>
                      </View>
                    );
                  }}
                </Each>
              </View>
            </View>

            <If when={importScope() === "providers-only"}>
              <Text class="text-xs text-muted-foreground">
                {t("settings.backup.importDialog.providersOnlySkippedHint")}
              </Text>
            </If>
            <If when={noSecretsHint() !== ""}>
              <Text role="alert" class="text-xs text-warning">
                {noSecretsHint()}
              </Text>
            </If>
          </View>

          <View class="gap-1.5">
            <Text class="text-xs font-medium text-muted-foreground">
              {t("settings.backup.importDialog.scopeLabel")}
            </Text>
            <ChoiceGroup
              label={t("settings.backup.importDialog.scopeLabel")}
              value={importScope()}
              options={scopeOptions()}
              disabled={controlsDisabled()}
              onChange={(next) => {
                importScope.set(next as BackupImportScope);
                importError.set("");
              }}
            />
            <If when={!previewHasProviders()}>
              <Text class="text-xs text-muted-foreground">
                {t("settings.backup.importDialog.noProvidersInBackup")}
              </Text>
            </If>
          </View>

          <View class="gap-1.5">
            <Text class="text-xs font-medium text-muted-foreground">
              {t("settings.backup.importDialog.modeLabel")}
            </Text>
            <RadioCardGroup label={t("settings.backup.importDialog.modeLabel")}>
              <RadioCard
                title={t("settings.backup.importDialog.modeMergeTitle")}
                description={
                  importScope() === "providers-only"
                    ? t("settings.backup.importDialog.modeMergeProvidersDescription")
                    : t("settings.backup.importDialog.modeMergeAllDescription")
                }
                checked={importMode() === "merge"}
                disabled={controlsDisabled()}
                testID="backup-import-mode-merge"
                onSelect={() => importMode.set("merge")}
              />
              <RadioCard
                title={t("settings.backup.importDialog.modeReplaceTitle")}
                description={
                  importScope() === "providers-only"
                    ? t("settings.backup.importDialog.modeReplaceProvidersDescription")
                    : t("settings.backup.importDialog.modeReplaceAllDescription")
                }
                checked={importMode() === "replace"}
                disabled={controlsDisabled()}
                testID="backup-import-mode-replace"
                onSelect={() => importMode.set("replace")}
              />
            </RadioCardGroup>
          </View>

          <If when={importError() !== ""}>
            <Text role="alert" class="text-xs text-destructive">
              {importError()}
            </Text>
          </If>
        </View>
      </Dialog>
    </>
  );
}
