import { appInfo, createMotion, openUrl, resource, signal, Text, View } from "nsh";
import { Application, currentWindow } from "nsh/desktop";
import { t } from "nsh/i18n";
import { shellInfo } from "nsh/updater";
import type { AskQuestionSettings as AskQuestionConfig, BackupClientState, BackupImportResult, CallsSnapshot, CustomProviderView, DesktopState, GrokCliSettings as GrokCliConfig, ImageGenPatch, InterfaceFont, ModelsState, ContextPreset, ProviderModelView, ProvidersSnapshot, SubagentMode, WebToolsPatch } from "cursor-byok-next/native";
import { useAppServices } from "./services";
import { AskQuestionSettings, defaultAskQuestionSettings } from "./AskQuestionSettings";
import { BackupSettings } from "./BackupSettings";
import { defaultGrokCliSettings, GrokCliSettings } from "./GrokCliSettings";
import { defaultImageGenState, ImageGenSettings } from "./ImageGenSettings";
import { defaultWebToolsState, WebToolsSettings } from "./WebToolsSettings";
import { chooseAppearance, readAppearance, type Appearance } from "../ui/appearance";
import {
  chooseInterfaceFont,
  clearCachedInterfaceFont,
  enhancedFontBytes,
  enhancedFontCached,
  fontDownloadError,
  fontDownloadStatus,
  formatFontCacheSize,
  interfaceFontPreference,
  syncFontStateFromDesktop,
} from "../ui/fonts";
import { Button } from "../ui/Button";
import { ChoiceGroup } from "../ui/ChoiceGroup";
import { Dialog } from "../ui/Dialog";
import { NumberField } from "../ui/NumberField";
import { copyText } from "../ui/Record";
import { PageScroll } from "../ui/ScrollArea";
import { SelectField } from "../ui/Select";
import { SettingGroup, SettingRow } from "../ui/SettingRow";
import { StatusBadge } from "../ui/Surface";
import { Switch } from "../ui/Switch";
import { Tabs } from "../ui/Tabs";
import { playDirectionalReveal } from "../ui/motion";
import { chooseLocale, languageItems, localePreference, readLocale } from "./Language";
import {
  autoUpdateCheck,
  checkForUpdates,
  hasCheckedUpdates,
  installUpdate,
  installedVersion,
  openUpdateDialog,
  setAutoUpdateCheck,
  updateState,
} from "./updates";
import { UpdateStatusBanner, updateInstallLabel } from "./UpdateDialog";

/** What the settings page needs of the call log: counts, mode and clearing. */
export interface SettingsCallLog {
  snapshot(): Promise<CallsSnapshot>;
  setDetailed(enabled: boolean): Promise<CallsSnapshot>;
  clearDetails(): Promise<CallsSnapshot>;
  clearAll(): Promise<CallsSnapshot>;
}

/** Present only when the desktop crate is compiled with `cursor-capture`. */
interface CaptureControls {
  captureEnabled(): boolean;
  setCaptureEnabled(enabled: boolean): Promise<void>;
  clearCaptures(): Promise<void> | void;
  debuggerUrl(): string | null;
}

function captureControls(takeover: object): CaptureControls | null {
  const candidate = takeover as Partial<CaptureControls>;
  if (
    typeof candidate.captureEnabled === "function" &&
    typeof candidate.setCaptureEnabled === "function" &&
    typeof candidate.clearCaptures === "function" &&
    typeof candidate.debuggerUrl === "function"
  ) {
    return candidate as CaptureControls;
  }
  return null;
}

const initialDesktop: DesktopState = {
  showDockIcon: true,
  silentStart: false,
  interfaceFont: "system",
  enhancedFontCached: false,
  enhancedFontBytes: 0,
};
const emptyCalls: CallsSnapshot = {
  calls: [],
  detailed: false,
  storage: { callCount: 0, requestCount: 0, chunkCount: 0 },
  degraded: false,
};

const initialModels: ModelsState = {
  defaultContext: "200k",
  autoReviewModel: null,
  autoReviewReasoningEffort: null,
  commitMessageModel: null,
  commitMessageReasoningEffort: null,
  askQuestion: defaultAskQuestionSettings,
  subagentMode: "sync",
  hideOfficialModels: false,
};
const emptyProviders: ProvidersSnapshot = { providers: [] };
const MODEL_OFF = "__off__";
const EFFORT_DEFAULT = "__default__";
const CANONICAL_EFFORTS = ["low", "medium", "high", "xhigh", "max"] as const;
export type SettingsCategory = "all" | "general" | "models" | "tools" | "cli" | "network" | "about";
const CATEGORY_ORDER: readonly SettingsCategory[] = ["all", "general", "models", "tools", "cli", "network", "about"];

const FLASH_MODEL_PATTERN = /(?:^|[^a-z0-9])flash(?:[^a-z0-9]|$)/i;

function autoReviewModelRank(provider: CustomProviderView, model: ProviderModelView): 0 | 1 | 2 {
  if ((model.protocol ?? provider.protocol) === "system-one") return 0;
  if (FLASH_MODEL_PATTERN.test(model.id) || FLASH_MODEL_PATTERN.test(model.displayName)) return 1;
  return 2;
}
/** The context presets, in the order the picker offers them. */
const contextPresets: ContextPreset[] = ["200k", "356k", "500k", "800k", "1m"];

function errorText(cause: unknown) {
  return cause instanceof Error ? cause.message : String(cause);
}

/** Ports are 0–65535, an empty field clears the choice, and `0` asks the OS. */
function parsePort(text: string): number | null | undefined {
  const trimmed = text.trim();
  if (trimmed === "") return null;
  if (!/^\d{1,5}$/.test(trimmed)) return undefined;
  const port = Number(trimmed);
  return port <= 65_535 ? port : undefined;
}

export function SystemSettings(props: { initialCategory?: SettingsCategory }) {
  const {
    takeover,
    takeoverController,
    calls: callsService,
    desktop: desktopService,
    models: modelsService,
    providers: providersService,
    webTools: webToolsService,
    imageGen: imageGenService,
    backup: backupService,
  } = useAppServices();
  const calls = resource(() => callsService.snapshot(), { initialValue: emptyCalls });
  const models = resource(() => modelsService.snapshot(), { initialValue: initialModels });
  const providers = resource(() => providersService.snapshot(), { initialValue: emptyProviders });
  const webTools = resource(
    () => (webToolsService ? webToolsService.snapshot() : Promise.resolve(defaultWebToolsState)),
    { initialValue: defaultWebToolsState },
  );
  const imageGen = resource(
    () => (imageGenService ? imageGenService.snapshot() : Promise.resolve(defaultImageGenState)),
    { initialValue: defaultImageGenState },
  );
  const isDev = () => appInfo().development;
  const autostart = resource(
    () => (isDev() ? Promise.resolve(false) : Application.launchAtLogin()),
    { initialValue: false },
  );
  const desktop = resource(
    () =>
      desktopService.snapshot().then((state) => {
        syncFontStateFromDesktop(state);
        return state;
      }),
    { initialValue: initialDesktop },
  );
  const appearance = signal<Appearance>("system");
  const busy = signal(false);
  const error = signal("");
  const portNotice = signal("");
  const callsNotice = signal("");
  const aboutNotice = signal("");
  const autostartApprovalPending = signal(false);
  const portDraft = signal<string | null>(null);
  const confirmClear = signal<"details" | "all" | "captures" | null>(null);
  const capture = captureControls(takeover);
  const captureEnabled = signal(capture?.captureEnabled() ?? false);
  const category = signal<SettingsCategory>(props.initialCategory ?? "all");
  const categoryMotion = createMotion();
  const selectCategory = (next: SettingsCategory) => {
    const prev = category();
    if (next === prev) return;
    category.set(next);
    const direction = CATEGORY_ORDER.indexOf(next) > CATEGORY_ORDER.indexOf(prev) ? 1 : -1;
    playDirectionalReveal(categoryMotion, {
      axis: "x",
      direction,
      distance: 16,
      duration: 240,
    });
  };

  currentWindow().on("focusChange", ({ focused }) => {
    if (focused && !isDev()) autostart.refetch();
  });

  const current = () => takeoverController.current();
  const log = () => calls() ?? emptyCalls;
  const modelSettings = () => models() ?? initialModels;
  /** The edit, or the saved port while the user has not typed. */
  const savedPortText = () => current().preferredProxyPort == null ? "" : String(current().preferredProxyPort);
  const portText = () => portDraft() ?? savedPortText();
  const portEdited = () => portDraft() !== null && portDraft() !== savedPortText();
  const portInvalid = () => portEdited() && parsePort(portText()) === undefined;
  const version = () => shownVersion();

  /** The appearance the app starts with was restored in `App.tsx`; mirror it. */
  void readAppearance().then(appearance.set);

  /**
   * Applies the choice to the screens and to the title bar the platform draws;
   * the latter is the desktop shell's, as NSH's `setColorScheme` stops at the
   * views. Failing to tint the bar must not undo the choice itself.
   */
  const applyAppearance = async (value: Appearance): Promise<void> => {
    appearance.set(value);
    desktopService.setAppearance(value).catch((cause: unknown) => {
      console.warn("the native window appearance did not change", cause);
    });
    await chooseAppearance(value);
  };

  const perform = async (operation: () => Promise<void>) => {
    if (busy()) return;
    busy.set(true);
    error.set("");
    portNotice.set("");
    callsNotice.set("");
    aboutNotice.set("");
    try {
      await operation();
    } catch (cause) {
      error.set(errorText(cause));
    } finally {
      busy.set(false);
    }
  };

  const savePort = () => {
    const port = parsePort(portText());
    if (port === undefined) return;
    void perform(async () => {
      takeoverController.mutate(await takeover.setPreferredPort(port));
      portDraft.set(null);
      portNotice.set(t("settings.port.saved"));
    });
  };

  const toggleDetailed = (enabled: boolean) => {
    void perform(async () => {
      calls.mutate(await callsService.setDetailed(enabled));
    });
  };

  const toggleCapture = (enabled: boolean) => {
    const controls = captureControls(takeover);
    if (!controls) return;
    void perform(async () => {
      await controls.setCaptureEnabled(enabled);
      captureEnabled.set(controls.captureEnabled());
    });
  };

  const openDebugger = async () => {
    const controls = captureControls(takeover);
    const url = controls?.debuggerUrl();
    if (!url) {
      error.set(t("settings.debug.open_debugger_unavailable"));
      return;
    }
    try {
      error.set("");
      const { opened } = await openUrl(url);
      if (!opened) error.set(t("settings.debug.open_debugger_unavailable"));
    } catch (cause) {
      error.set(errorText(cause));
    }
  };

  const clearCaptures = () => {
    confirmClear.set(null);
    const controls = captureControls(takeover);
    if (!controls) return;
    void perform(async () => {
      await controls.clearCaptures();
    });
  };

  const chooseDefaultContext = (preset: string) => {
    const next = preset as ContextPreset;
    if (!contextPresets.includes(next) || next === modelSettings().defaultContext) return;
    void perform(async () => {
      models.mutate(await modelsService.setDefaultContext(next));
    });
  };

  const toggleHideOfficialModels = (hide: boolean) => {
    if (hide === modelSettings().hideOfficialModels) return;
    void perform(async () => {
      models.mutate(await modelsService.setHideOfficialModels(hide));
    });
  };

  const effortTitle = (effort: string) => {
    switch (effort) {
      case "low":
      case "medium":
      case "high":
      case "xhigh":
      case "max":
        return t(`providers.models.settings.effort.${effort}`);
      default:
        return effort;
    }
  };

  const modelEffortsFor = (modelId: string | null, includeSystemOne: boolean): string[] | null => {
    if (!modelId) return null;
    const entry = callableProviderModels(includeSystemOne).find((item) => item.value === modelId);
    if (!entry || entry.systemOne) return null;
    return entry.efforts && entry.efforts.length > 0 ? entry.efforts : [...CANONICAL_EFFORTS];
  };

  const chooseAutoReviewModel = (value: string) => {
    const next = value === MODEL_OFF || value === "" ? null : value;
    const saved = modelSettings().autoReviewModel ?? null;
    if (next === saved) return;
    const savedEffort = modelSettings().autoReviewReasoningEffort ?? null;
    const allowed = modelEffortsFor(next, true);
    const shouldClearEffort = Boolean(savedEffort && (!allowed || !allowed.includes(savedEffort)));
    void perform(async () => {
      let updated = await modelsService.setAutoReviewModel(next);
      if (shouldClearEffort) {
        updated = await modelsService.setAutoReviewReasoningEffort(null);
      }
      models.mutate(updated);
    });
  };

  const chooseAutoReviewEffort = (value: string) => {
    const next = value === EFFORT_DEFAULT || value === "" ? null : value;
    const saved = modelSettings().autoReviewReasoningEffort ?? null;
    if (next === saved) return;
    void perform(async () => {
      models.mutate(await modelsService.setAutoReviewReasoningEffort(next));
    });
  };

  const chooseCommitMessageModel = (value: string) => {
    const next = value === MODEL_OFF || value === "" ? null : value;
    const saved = modelSettings().commitMessageModel ?? null;
    if (next === saved) return;
    const savedEffort = modelSettings().commitMessageReasoningEffort ?? null;
    const allowed = modelEffortsFor(next, false);
    const shouldClearEffort = Boolean(savedEffort && (!allowed || !allowed.includes(savedEffort)));
    void perform(async () => {
      let updated = await modelsService.setCommitMessageModel(next);
      if (shouldClearEffort) {
        updated = await modelsService.setCommitMessageReasoningEffort(null);
      }
      models.mutate(updated);
    });
  };

  const chooseCommitMessageEffort = (value: string) => {
    const next = value === EFFORT_DEFAULT || value === "" ? null : value;
    const saved = modelSettings().commitMessageReasoningEffort ?? null;
    if (next === saved) return;
    void perform(async () => {
      models.mutate(await modelsService.setCommitMessageReasoningEffort(next));
    });
  };

  const saveAskQuestion = (next: AskQuestionConfig) => {
    void perform(async () => {
      models.mutate(await modelsService.setAskQuestion(next));
    });
  };

  const chooseSubagentMode = (value: string) => {
    const next = value as SubagentMode;
    if (next === modelSettings().subagentMode) return;
    void perform(async () => {
      models.mutate(await modelsService.setSubagentMode(next));
    });
  };

  const saveGrokCliSettings = (next: GrokCliConfig) => {
    void perform(async () => {
      takeoverController.mutate(await takeover.setGrokCliSettings(next));
    });
  };

  const saveWebTools = (patch: WebToolsPatch) => {
    if (!webToolsService) return Promise.resolve();
    const client = webToolsService;
    return perform(async () => {
      webTools.mutate(await client.update(patch));
    });
  };

  const saveImageGen = (patch: ImageGenPatch) => {
    if (!imageGenService) return Promise.resolve();
    const client = imageGenService;
    return perform(async () => {
      imageGen.mutate(await client.update(patch));
    });
  };

  const toggleDock = (visible: boolean) => {
    void perform(async () => {
      desktop.mutate(await desktopService.setDockIconVisible(visible));
    });
  };

  const toggleAutostart = (enabled: boolean) => {
    if (isDev()) return;
    void perform(async () => {
      autostartApprovalPending.set(false);
      await Application.setLaunchAtLogin(enabled);
      const actual = await Application.launchAtLogin();
      autostart.mutate(actual);
      if (enabled && !actual) {
        autostartApprovalPending.set(true);
      }
    });
  };

  const toggleSilentStart = (enabled: boolean) => {
    void perform(async () => {
      desktop.mutate(await desktopService.setSilentStart(enabled));
    });
  };

  const applyInterfaceFont = (next: InterfaceFont) => {
    if (next === interfaceFontPreference() && !(next === "enhanced" && fontDownloadStatus() === "error")) {
      return;
    }
    void perform(async () => {
      const updated = await chooseInterfaceFont(desktopService, next);
      if (updated) desktop.mutate(updated);
    });
  };

  const clearFontCache = () => {
    void perform(async () => {
      desktop.mutate(await clearCachedInterfaceFont(desktopService));
    });
  };

  const clear = (scope: "details" | "all") => {
    confirmClear.set(null);
    void perform(async () => {
      calls.mutate(scope === "all" ? await callsService.clearAll() : await callsService.clearDetails());
      callsNotice.set(scope === "all" ? t("settings.storage.clearedAll") : t("settings.storage.clearedDetails"));
    });
  };

  const copyDataDir = async () => {
    try {
      await copyText(current().dataDir);
      aboutNotice.set(t("settings.about.copied"));
    } catch (cause) {
      error.set(errorText(cause));
    }
  };

  const collectBackupClientState = async (): Promise<BackupClientState> => {
    const [savedAppearance, savedLocale, desktopState, harnessState] = await Promise.all([
      readAppearance(),
      readLocale(),
      desktopService.snapshot(),
      takeover.status(),
    ]);
    syncFontStateFromDesktop(desktopState);
    desktop.mutate(desktopState);
    takeoverController.mutate(harnessState);
    return {
      preferredProxyPort: harnessState.preferredProxyPort ?? null,
      grokCli: harnessState.grokCli.settings ?? defaultGrokCliSettings,
      desktop: {
        showDockIcon: desktopState.showDockIcon,
        silentStart: desktopState.silentStart,
        interfaceFont: desktopState.interfaceFont,
      },
      ui: {
        appearance: savedAppearance,
        locale: savedLocale,
        autoUpdateCheck: autoUpdateCheck(),
      },
    };
  };

  const applyImportedBackup = async (result: BackupImportResult): Promise<string | null> => {
    await providers.refetch();
    if (result.scope === "providers-only") {
      return null;
    }

    await Promise.all([
      models.refetch(),
      webTools.refetch(),
      imageGen.refetch(),
    ]);

    const warnings: string[] = [];
    const imported = result.importedClientState;

    if (imported.harness != null) {
      try {
        takeoverController.mutate(
          await takeover.setPreferredPort(imported.harness.preferredProxyPort ?? null),
        );
        portDraft.set(null);
      } catch (cause) {
        warnings.push(errorText(cause));
      }
    }

    if (imported.grokCli != null) {
      try {
        takeoverController.mutate(await takeover.setGrokCliSettings(imported.grokCli));
      } catch (cause) {
        warnings.push(errorText(cause));
      }
    }

    if (imported.desktop != null) {
      try {
        let nextDesktop = await desktopService.setSilentStart(imported.desktop.silentStart);
        nextDesktop = await desktopService.setDockIconVisible(imported.desktop.showDockIcon);
        if (current().platform === "windows") {
          const updatedFont = await chooseInterfaceFont(
            desktopService,
            imported.desktop.interfaceFont,
          );
          if (updatedFont != null) {
            nextDesktop = updatedFont;
          } else {
            warnings.push(
              t("settings.font.downloadFailed", { message: fontDownloadError() }),
            );
          }
        } else {
          nextDesktop = await desktopService.setInterfaceFont(imported.desktop.interfaceFont);
          syncFontStateFromDesktop(nextDesktop);
        }
        desktop.mutate(nextDesktop);
      } catch (cause) {
        warnings.push(errorText(cause));
      }
    }

    if (imported.ui != null) {
      try {
        await applyAppearance(imported.ui.appearance);
      } catch (cause) {
        warnings.push(errorText(cause));
      }
      try {
        await chooseLocale(imported.ui.locale ?? null);
      } catch (cause) {
        warnings.push(errorText(cause));
      }
      try {
        await setAutoUpdateCheck(imported.ui.autoUpdateCheck);
      } catch (cause) {
        warnings.push(errorText(cause));
      }
    }

    return warnings.length > 0 ? warnings.join("; ") : null;
  };

  const openReleasePage = async () => {
    const update = updateState().update;
    if (!update) return;
    try {
      await openUrl(update.url);
    } catch (cause) {
      error.set(errorText(cause));
    }
  };

  /** The offered version, or the installed one when nothing newer is known. */
  const shownVersion = () => shellInfo().version ?? appInfo().version ?? "";
  const updateBusy = () => updateState().status === "checking" || updateState().status === "downloading";

  const appearanceOptions = () => [
    { value: "system", title: t("settings.appearance.system") },
    { value: "light", title: t("settings.appearance.light") },
    { value: "dark", title: t("settings.appearance.dark") },
  ];

  const interfaceFontOptions = () => [
    { value: "system", title: t("settings.font.system"), testID: "settings-font-system" },
    { value: "enhanced", title: t("settings.font.enhanced"), testID: "settings-font-enhanced" },
  ];

  const subagentModeOptions = () => [
    { value: "sync", title: t("settings.subagent.sync"), testID: "settings-subagent-mode-sync" },
    { value: "async", title: t("settings.subagent.async"), testID: "settings-subagent-mode-async" },
  ];

  const interfaceFontStatus = (): { text?: string; tone: "muted" | "warning" } => {
    if (fontDownloadStatus() === "downloading") {
      return { text: t("settings.font.downloading"), tone: "muted" };
    }
    if (fontDownloadStatus() === "error") {
      return {
        text: t("settings.font.downloadFailed", { message: fontDownloadError() }),
        tone: "warning",
      };
    }
    if (enhancedFontCached()) {
      return {
        text: t("settings.font.cached", { size: formatFontCacheSize(enhancedFontBytes()) }),
        tone: "muted",
      };
    }
    return { tone: "muted" };
  };

  /** The preset's picker label (`500K`, `1M`), the same strings Cursor shows. */
  const presetTitles: Record<ContextPreset, string> = { "200k": "200K", "356k": "356K", "500k": "500K", "800k": "800K", "1m": "1M" };
  const contextItems = () =>
    contextPresets.map((preset) => ({ value: preset, title: presetTitles[preset] }));

  const callableProviderModels = (includeSystemOne: boolean) =>
    (providers() ?? emptyProviders).providers.flatMap((provider) => {
      const callableProvider =
        provider.enabled && (provider.kind === "local-magpie" || provider.keys.some((key) => key.enabled));
      if (!callableProvider) return [];
      return provider.models
        .filter((model) => model.enabled && (includeSystemOne || (model.protocol ?? provider.protocol) !== "system-one"))
        .map((model) => ({
          value: `custom:${provider.id}/${model.id}`,
          title: `${model.displayName} · ${provider.name}`,
          efforts: model.efforts,
          systemOne: (model.protocol ?? provider.protocol) === "system-one",
          rank: autoReviewModelRank(provider, model),
        }));
    });

  const callableAutoReviewModels = () =>
    callableProviderModels(true)
      .sort((left, right) => left.rank - right.rank)
      .map(({ value, title }) => ({ value, title }));

  const callableChatModels = () =>
    callableProviderModels(false).map(({ value, title, efforts }) => ({ value, title, efforts }));

  const callableProviders = () =>
    (providers() ?? emptyProviders).providers
      .filter(
        (provider) =>
          provider.enabled &&
          (provider.kind === "local-magpie" || provider.keys.some((key) => key.enabled)),
      )
      .map((provider) => ({ value: provider.id, title: provider.name }));

  const magpieImageSource = () => {
    const magpie = (providers() ?? emptyProviders).providers.find(
      (provider) => provider.kind === "local-magpie" && provider.enabled,
    );
    const models = magpie?.localMagpie?.imageModels ?? [];
    if (!magpie || models.length === 0) return null;
    return {
      providerId: magpie.id,
      providerName: magpie.name,
      models,
    };
  };

  const optionalModelSelect = (
    saved: string | null,
    candidates: { value: string; title: string }[],
    copy: { off: string; unavailable: string; missingNotice: string; emptyHint: string },
  ) => {
    const items = [{ value: MODEL_OFF, title: copy.off }, ...candidates];
    if (saved && !items.some((item) => item.value === saved)) {
      items.push({ value: saved, title: `${saved} (${copy.unavailable})` });
    }
    const missing = Boolean(saved && !providers.loading() && !candidates.some((item) => item.value === saved));
    const status = missing
      ? { text: copy.missingNotice, tone: "warning" as const }
      : !saved && !providers.loading() && candidates.length === 0
        ? { text: copy.emptyHint, tone: "muted" as const }
        : { text: undefined, tone: "muted" as const };
    return {
      value: saved ?? MODEL_OFF,
      items,
      status,
    };
  };

  const autoReviewSelect = () =>
    optionalModelSelect(modelSettings().autoReviewModel ?? null, callableAutoReviewModels(), {
      off: t("settings.autoReview.off"),
      unavailable: t("settings.autoReview.unavailable"),
      missingNotice: t("settings.autoReview.missingNotice"),
      emptyHint: t("settings.autoReview.emptyHint"),
    });

  const commitMessageSelect = () =>
    optionalModelSelect(modelSettings().commitMessageModel ?? null, callableChatModels(), {
      off: t("settings.commitMessage.off"),
      unavailable: t("settings.commitMessage.unavailable"),
      missingNotice: t("settings.commitMessage.missingNotice"),
      emptyHint: t("settings.commitMessage.emptyHint"),
    });

  const optionalEffortSelect = (
    modelId: string | null,
    savedEffort: string | null,
    includeSystemOne: boolean,
  ) => {
    const allowed = modelEffortsFor(modelId, includeSystemOne);
    if (!allowed) {
      return {
        visible: false,
        value: EFFORT_DEFAULT,
        items: [] as { value: string; title: string }[],
      };
    }
    const items = [
      { value: EFFORT_DEFAULT, title: t("settings.reasoningEffort.inlineDefault") },
      ...allowed.map((effort) => ({
        value: effort,
        title: t("settings.reasoningEffort.inlineOption", { level: effortTitle(effort) }),
      })),
    ];
    if (savedEffort && !items.some((item) => item.value === savedEffort)) {
      items.push({
        value: savedEffort,
        title: t("settings.reasoningEffort.inlineOption", { level: effortTitle(savedEffort) }),
      });
    }
    return {
      visible: true,
      value: savedEffort ?? EFFORT_DEFAULT,
      items,
    };
  };

  const autoReviewEffortSelect = () =>
    optionalEffortSelect(
      modelSettings().autoReviewModel ?? null,
      modelSettings().autoReviewReasoningEffort ?? null,
      true,
    );

  const commitMessageEffortSelect = () =>
    optionalEffortSelect(
      modelSettings().commitMessageModel ?? null,
      modelSettings().commitMessageReasoningEffort ?? null,
      false,
    );

  const modelIndicator = (
    saved: string | null,
    statusTone: "muted" | "warning",
  ): "active" | "warning" | "off" => {
    if (!saved) return "off";
    return statusTone === "warning" ? "warning" : "active";
  };

  const categoryItems = () => [
    { value: "all", title: t("settings.categories.all"), testID: "settings-tab-all" },
    { value: "general", title: t("settings.categories.general"), testID: "settings-tab-general" },
    { value: "models", title: t("settings.categories.models"), testID: "settings-tab-models" },
    { value: "tools", title: t("settings.categories.tools"), testID: "settings-tab-tools" },
    { value: "cli", title: t("settings.categories.cli"), testID: "settings-tab-cli" },
    { value: "network", title: t("settings.categories.network"), testID: "settings-tab-network" },
    { value: "about", title: t("settings.categories.about"), testID: "settings-tab-about" },
  ];

  const showCategory = (target: Exclude<SettingsCategory, "all">) =>
    category() === "all" || category() === target;
  const sectionIndex = (allIndex: number, tabIndex: number) =>
    category() === "all" ? allIndex : tabIndex;

  return (
    <View class="min-h-0 flex-1">
      <View class="shrink-0 border-b border-border/60 px-5 pb-3 pt-0.5">
        <View class="w-full max-w-[820px]">
          <Tabs
            label={t("settings.categories.label")}
            value={category()}
            items={categoryItems()}
            onChange={(value) => selectCategory(value as SettingsCategory)}
          />
        </View>
      </View>

      <PageScroll contentClass="px-5" bottomClass="pb-8">
        <View class="w-full max-w-[820px] gap-6 pt-4" style={categoryMotion.style}>
          <If when={showCategory("general")}>
            <SettingGroup label={t("settings.interface.title")} icon="settings" staggerIndex={0}>
              <SettingRow title={t("settings.appearance.title")} description={t("settings.appearance.description")}>
                <ChoiceGroup
                  label={t("settings.appearance.title")}
                  value={appearance()}
                  options={appearanceOptions()}
                  onChange={(next) => {
                    void applyAppearance(next as Appearance).catch((cause: unknown) => {
                      error.set(errorText(cause));
                    });
                  }}
                />
              </SettingRow>
              <SettingRow title={t("settings.language.title")} description={t("settings.language.description")} divided>
                <View class="w-36">
                  <SelectField
                    accessibilityLabel={t("settings.language.field")}
                    testID="settings-language"
                    value={localePreference()}
                    items={languageItems()}
                    onChange={(value) => {
                      void chooseLocale(value === "system" ? null : value).catch((cause: unknown) => {
                        error.set(errorText(cause));
                      });
                    }}
                  />
                </View>
              </SettingRow>
              <If when={current().platform === "windows"}>
                <SettingRow
                  title={t("settings.font.title")}
                  description={t("settings.font.description")}
                  status={interfaceFontStatus().text}
                  statusTone={interfaceFontStatus().tone}
                  divided
                >
                  <If when={enhancedFontCached()}>
                    <Button
                      label={t("settings.font.clearCache")}
                      testID="settings-font-clear-cache"
                      size="sm"
                      disabled={busy() || desktop.loading() || fontDownloadStatus() === "downloading"}
                      onPress={clearFontCache}
                    />
                  </If>
                  <ChoiceGroup
                    label={t("settings.font.title")}
                    value={interfaceFontPreference()}
                    options={interfaceFontOptions()}
                    disabled={busy() || desktop.loading() || fontDownloadStatus() === "downloading"}
                    onChange={(next) => applyInterfaceFont(next as InterfaceFont)}
                  />
                </SettingRow>
              </If>
            </SettingGroup>

            <SettingGroup label={t("settings.startup.title")} icon="cursor" staggerIndex={1}>
              <SettingRow
                title={t("settings.autostart.title")}
                description={isDev() ? t("settings.autostart.devDescription") : t("settings.autostart.description")}
                status={autostartApprovalPending() && !autostart() ? t("settings.autostart.approvalHint") : undefined}
                statusTone="warning"
              >
                <Switch
                  checked={autostart()}
                  testID="settings-autostart"
                  label={t("settings.autostart.title")}
                  disabled={busy() || autostart.loading() || isDev()}
                  onChange={({ checked }) => toggleAutostart(checked)}
                />
              </SettingRow>
              <SettingRow title={t("settings.silentStart.title")} description={t("settings.silentStart.description")} divided>
                <Switch
                  checked={desktop().silentStart}
                  testID="settings-silent-start"
                  label={t("settings.silentStart.title")}
                  disabled={busy() || desktop.loading()}
                  onChange={({ checked }) => toggleSilentStart(checked)}
                />
              </SettingRow>
              <If when={current().platform === "macos"}>
                <SettingRow title={t("settings.dock.title")} description={t("settings.dock.description")} divided>
                  <Switch
                    checked={desktop().showDockIcon}
                    testID="settings-dock"
                    label={t("settings.dock.title")}
                    disabled={busy() || desktop.loading()}
                    onChange={({ checked }) => toggleDock(checked)}
                  />
                </SettingRow>
              </If>
            </SettingGroup>
          </If>

          <If when={showCategory("models")}>
            <SettingGroup label={t("settings.models.title")} icon="layers" staggerIndex={sectionIndex(2, 0)}>
              <SettingRow title={t("settings.models.defaultContext")} description={t("settings.models.defaultContextHint")}>
                <View class="w-24">
                  <SelectField
                    accessibilityLabel={t("settings.models.defaultContext")}
                    testID="settings-default-context"
                    value={modelSettings().defaultContext}
                    items={contextItems()}
                    disabled={busy() || models.loading()}
                    onChange={chooseDefaultContext}
                  />
                </View>
              </SettingRow>
              <SettingRow
                title={t("settings.models.hideOfficial")}
                description={t("settings.models.hideOfficialHint")}
                divided
              >
                <Switch
                  checked={modelSettings().hideOfficialModels}
                  testID="settings-hide-official-models"
                  label={t("settings.models.hideOfficial")}
                  disabled={busy() || models.loading()}
                  onChange={({ checked }) => toggleHideOfficialModels(checked)}
                />
              </SettingRow>
            </SettingGroup>

            <SettingGroup label={t("settings.autoReview.title")} icon="zap" staggerIndex={sectionIndex(3, 1)}>
              <SettingRow
                title={t("settings.autoReview.model")}
                description={t("settings.autoReview.modelHint")}
                indicator={modelIndicator(modelSettings().autoReviewModel ?? null, autoReviewSelect().status.tone)}
                status={autoReviewSelect().status.text}
                statusTone={autoReviewSelect().status.tone}
              >
                <View class="flex-row items-center">
                  <View class="w-56">
                    <SelectField
                      accessibilityLabel={t("settings.autoReview.model")}
                      testID="settings-auto-review-model"
                      value={autoReviewSelect().value}
                      items={autoReviewSelect().items}
                      muted={autoReviewSelect().value === MODEL_OFF}
                      disabled={busy() || models.loading()}
                      joined={autoReviewEffortSelect().visible ? "start" : undefined}
                      onChange={chooseAutoReviewModel}
                    />
                  </View>
                  <If when={autoReviewEffortSelect().visible}>
                    <View class="w-32">
                      <SelectField
                        accessibilityLabel={t("settings.reasoningEffort.label")}
                        testID="settings-auto-review-effort"
                        value={autoReviewEffortSelect().value}
                        items={autoReviewEffortSelect().items}
                        muted={autoReviewEffortSelect().value === EFFORT_DEFAULT}
                        disabled={busy() || models.loading()}
                        joined="end"
                        onChange={chooseAutoReviewEffort}
                      />
                    </View>
                  </If>
                </View>
              </SettingRow>
            </SettingGroup>

            <SettingGroup label={t("settings.commitMessage.title")} icon="pencil" staggerIndex={sectionIndex(4, 2)}>
              <SettingRow
                title={t("settings.commitMessage.model")}
                description={t("settings.commitMessage.modelHint")}
                indicator={modelIndicator(modelSettings().commitMessageModel ?? null, commitMessageSelect().status.tone)}
                status={commitMessageSelect().status.text}
                statusTone={commitMessageSelect().status.tone}
              >
                <View class="flex-row items-center">
                  <View class="w-56">
                    <SelectField
                      accessibilityLabel={t("settings.commitMessage.model")}
                      testID="settings-commit-message-model"
                      value={commitMessageSelect().value}
                      items={commitMessageSelect().items}
                      muted={commitMessageSelect().value === MODEL_OFF}
                      disabled={busy() || models.loading()}
                      joined={commitMessageEffortSelect().visible ? "start" : undefined}
                      onChange={chooseCommitMessageModel}
                    />
                  </View>
                  <If when={commitMessageEffortSelect().visible}>
                    <View class="w-32">
                      <SelectField
                        accessibilityLabel={t("settings.reasoningEffort.label")}
                        testID="settings-commit-message-effort"
                        value={commitMessageEffortSelect().value}
                        items={commitMessageEffortSelect().items}
                        muted={commitMessageEffortSelect().value === EFFORT_DEFAULT}
                        disabled={busy() || models.loading()}
                        joined="end"
                        onChange={chooseCommitMessageEffort}
                      />
                    </View>
                  </If>
                </View>
              </SettingRow>
            </SettingGroup>

            <AskQuestionSettings
              value={() => modelSettings().askQuestion}
              disabled={() => busy() || models.loading()}
              staggerIndex={sectionIndex(5, 3)}
              onChange={saveAskQuestion}
            />

            <SettingGroup
              label={t("settings.subagent.title")}
              icon="box"
              staggerIndex={sectionIndex(6, 4)}
            >
              <SettingRow
                title={t("settings.subagent.mode")}
                description={
                  modelSettings().subagentMode === "async"
                    ? t("settings.subagent.modeHintAsync")
                    : t("settings.subagent.modeHintSync")
                }
                indicator={modelSettings().subagentMode === "async" ? "active" : "off"}
              >
                <ChoiceGroup
                  label={t("settings.subagent.mode")}
                  value={modelSettings().subagentMode}
                  options={subagentModeOptions()}
                  disabled={busy() || models.loading()}
                  onChange={chooseSubagentMode}
                />
              </SettingRow>
            </SettingGroup>
          </If>

          <If when={showCategory("tools")}>
            <If when={webToolsService !== undefined}>
              <WebToolsSettings
                state={() => webTools() ?? defaultWebToolsState}
                loading={() => webTools.loading()}
                busy={busy}
                callableModels={callableChatModels}
                staggerIndex={sectionIndex(7, 0)}
                onSave={saveWebTools}
              />
            </If>

            <If when={imageGenService !== undefined}>
              <ImageGenSettings
                state={() => imageGen() ?? defaultImageGenState}
                loading={() => imageGen.loading()}
                busy={busy}
                callableProviders={callableProviders}
                providersLoaded={() => !providers.loading()}
                magpieImages={magpieImageSource}
                staggerIndex={sectionIndex(8, 1)}
                onSave={saveImageGen}
              />
            </If>
          </If>

          <If when={showCategory("cli")}>
            <GrokCliSettings
              value={() => current().grokCli.settings ?? defaultGrokCliSettings}
              callableModels={callableChatModels}
              providersLoaded={() => !providers.loading()}
              disabled={() => busy() || takeoverController.loading()}
              staggerIndex={sectionIndex(9, 0)}
              onChange={saveGrokCliSettings}
            />
          </If>

          <If when={showCategory("network")}>
            <SettingGroup
              label={t("settings.port.title")}
              icon="settings"
              staggerIndex={sectionIndex(10, 0)}
              detail={t("settings.port.current", { port: current().proxyPort ? String(current().proxyPort) : t("settings.port.unbound") })}
            >
              <SettingRow
                title={t("settings.port.field")}
                description={t("settings.port.description")}
                status={portInvalid() ? t("settings.port.invalid") : portNotice()}
                statusTone={portInvalid() ? "destructive" : "muted"}
              >
                <View class="w-24">
                  <NumberField
                    accessibilityLabel={t("settings.port.title")}
                    testID="settings-port"
                    value={portText()}
                    placeholder="0"
                    invalid={portInvalid()}
                    disabled={busy()}
                    onChange={(value) => {
                      portNotice.set("");
                      portDraft.set(value);
                    }}
                  />
                </View>
                <Button
                  label={t("settings.port.save")}
                  variant="primary"
                  size="sm"
                  loading={busy()}
                  disabled={!portEdited() || portInvalid()}
                  onPress={savePort}
                />
              </SettingRow>
            </SettingGroup>

            <SettingGroup
              label={t("settings.calls.title")}
              icon="list"
              staggerIndex={sectionIndex(10, 1)}
              detail={t("settings.calls.count", {
                calls: log().storage.callCount,
                requests: log().storage.requestCount,
                chunks: log().storage.chunkCount,
              })}
            >
              <SettingRow title={t("settings.calls.detailed")} description={t("settings.calls.detailedHint")}>
                <Switch
                  checked={log().detailed}
                  label={t("settings.calls.detailed")}
                  disabled={busy() || calls.loading()}
                  onChange={({ checked }) => toggleDetailed(checked)}
                />
              </SettingRow>
              <SettingRow title={t("settings.calls.cleanup")} description={t("settings.calls.retention")} divided status={callsNotice()} statusTone="muted">
                <Button
                  label={t("settings.calls.clearDetails")}
                  size="sm"
                  disabled={busy() || calls.loading() || (log().storage.requestCount === 0 && log().storage.chunkCount === 0)}
                  onPress={() => confirmClear.set("details")}
                />
                <Button
                  label={t("settings.calls.clearAll")}
                  size="sm"
                  disabled={busy() || calls.loading() || log().storage.callCount === 0}
                  onPress={() => confirmClear.set("all")}
                />
              </SettingRow>
              <If when={log().degraded}>
                <View class="border-t border-border/55 py-2.5">
                  <Text role="alert" class="text-xs text-warning">{t("settings.calls.degraded")}</Text>
                </View>
              </If>
            </SettingGroup>

            <If when={backupService !== undefined}>
              <BackupSettings
                backup={backupService!}
                appVersion={version}
                busy={busy}
                staggerIndex={sectionIndex(11, 2)}
                collectClientState={collectBackupClientState}
                onImported={applyImportedBackup}
                onError={(message) => error.set(message)}
              />
            </If>

            <If when={capture !== null}>
              <SettingGroup label={t("settings.debug.title")} icon="search" staggerIndex={sectionIndex(12, 3)}>
                <SettingRow title={t("settings.debug.capture_enabled")} description={t("settings.debug.capture_enabled_hint")}>
                  <Switch
                    checked={captureEnabled()}
                    testID="settings-capture"
                    label={t("settings.debug.capture_enabled")}
                    disabled={busy()}
                    onChange={({ checked }) => toggleCapture(checked)}
                  />
                </SettingRow>
                <SettingRow title={t("settings.debug.open_debugger")} divided>
                  <Button
                    label={t("settings.debug.open_debugger")}
                    size="sm"
                    testID="settings-open-debugger"
                    disabled={busy() || !captureEnabled()}
                    onPress={() => void openDebugger()}
                  />
                </SettingRow>
                <SettingRow title={t("settings.debug.clear_captures")} divided>
                  <Button
                    label={t("settings.debug.clear_captures")}
                    size="sm"
                    testID="settings-clear-captures"
                    disabled={busy()}
                    onPress={() => confirmClear.set("captures")}
                  />
                </SettingRow>
              </SettingGroup>
            </If>
          </If>

          <If when={showCategory("about")}>
            <SettingGroup
              label={t("settings.updates.title")}
              icon="refresh"
              staggerIndex={sectionIndex(11, 0)}
              trailing={
                <If when={updateState().update !== null || updateState().status === "failed"}>
                  <StatusBadge
                    label={updateState().update ? updateState().update!.version : t("settings.updates.failedShort")}
                    tone={updateState().status === "failed" ? "warning" : "success"}
                  />
                </If>
              }
            >
              <SettingRow
                title={t("settings.updates.current", { version: version() })}
                description={
                  updateState().status === "idle" && hasCheckedUpdates()
                    ? t("settings.updates.upToDate")
                    : t("settings.updates.description")
                }
              >
                <Button
                  label={updateState().status === "checking" ? t("settings.updates.checking") : t("settings.updates.check")}
                  testID="settings-check-update"
                  size="sm"
                  loading={updateState().status === "checking"}
                  disabled={updateBusy()}
                  onPress={() => void checkForUpdates()}
                />
              </SettingRow>
              <SettingRow
                title={t("settings.updates.autoCheckTitle")}
                description={t("settings.updates.autoCheckDescription")}
                divided
              >
                <Switch
                  checked={autoUpdateCheck()}
                  testID="settings-auto-update"
                  label={t("settings.updates.autoCheckTitle")}
                  onChange={({ checked }) => {
                    void setAutoUpdateCheck(checked).catch((cause: unknown) => {
                      error.set(errorText(cause));
                    });
                  }}
                />
              </SettingRow>
              <If when={updateState().update !== null && (updateState().status === "available" || updateState().status === "downloading" || updateState().status === "ready" || updateState().status === "failed")}>
                <View class="gap-1.5 border-t border-border/55 py-3">
                  <Text class="text-sm font-medium text-foreground">
                    {t("settings.updates.available", { version: updateState().update?.version ?? "" })}
                  </Text>
                  <If when={updateState().update?.shell}>
                    <Text class="text-xs text-muted-foreground">{t("settings.updates.shell")}</Text>
                  </If>
                  <If when={updateState().status === "downloading" || updateState().status === "ready" || updateState().status === "failed"}>
                    <UpdateStatusBanner progressTestID="settings-update-progress" />
                  </If>
                  <View class="flex-row items-center gap-2 pt-1">
                    <Button
                      label={updateInstallLabel()}
                      variant="primary"
                      size="sm"
                      testID="settings-install-update"
                      disabled={!updateState().update?.canInstall || updateBusy() || updateState().status === "ready"}
                      onPress={() => void installUpdate()}
                    />
                    <If when={!updateState().update?.canInstall}>
                      <Button
                        label={t("settings.updates.open")}
                        size="sm"
                        onPress={() => void openReleasePage()}
                      />
                    </If>
                    <Button
                      label={t("settings.updates.viewNotes")}
                      size="sm"
                      testID="settings-view-update"
                      onPress={openUpdateDialog}
                    />
                  </View>
                  <If when={!updateState().update?.canInstall}>
                    <Text class="text-xs text-muted-foreground">{t("settings.updates.unavailable")}</Text>
                  </If>
                </View>
              </If>
              <If when={updateState().status === "failed" && updateState().update === null}>
                <View class="border-t border-border/55 py-2.5">
                  <Text role="alert" class="text-xs text-destructive">
                    {t("settings.updates.failed", { message: updateState().error })}
                  </Text>
                </View>
              </If>
            </SettingGroup>

            <SettingGroup label={t("settings.about.title")} icon="info" staggerIndex={sectionIndex(12, 1)} trailing={<StatusBadge label={current().platform} tone="neutral" />}>
              <SettingRow title={t("settings.about.dataDir")} description={current().dataDir || t("calls.none")} descriptionClass="font-mono" status={aboutNotice()} statusTone="muted">
                <Button label={t("settings.about.copy")} size="sm" disabled={!current().dataDir} onPress={() => void copyDataDir()} />
              </SettingRow>
              <View class="border-t border-border/55 py-3">
                <Text class="text-xs leading-relaxed text-muted-foreground">{t("settings.about.body")}</Text>
              </View>
            </SettingGroup>
          </If>

          <If when={error()}>
            <Text role="alert" class="px-1 text-sm text-warning">{error()}</Text>
          </If>
        </View>

        <Dialog
          open={confirmClear() === "details"}
          title={t("settings.dialog.details.title")}
          description={t("settings.dialog.details.body")}
          cancelLabel={t("common.cancel")}
          confirmLabel={t("settings.dialog.details.confirm")}
          onCancel={() => confirmClear.set(null)}
          onConfirm={() => clear("details")}
        />
        <Dialog
          open={confirmClear() === "all"}
          title={t("settings.dialog.all.title")}
          description={t("settings.dialog.all.body")}
          cancelLabel={t("common.cancel")}
          confirmLabel={t("settings.dialog.all.confirm")}
          onCancel={() => confirmClear.set(null)}
          onConfirm={() => clear("all")}
        />
        <Dialog
          open={confirmClear() === "captures"}
          title={t("settings.debug.clear_captures_confirm")}
          cancelLabel={t("common.cancel")}
          confirmLabel={t("settings.debug.clear_captures")}
          onCancel={() => confirmClear.set(null)}
          onConfirm={clearCaptures}
        />
      </PageScroll>
    </View>
  );
}