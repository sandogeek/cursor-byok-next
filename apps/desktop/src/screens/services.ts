import { context } from "nsh";
import type {
  AskQuestionSettings as AskQuestionConfig,
  BackupExportRequest,
  BackupExportResult,
  BackupImportRequest,
  BackupImportResult,
  BackupInspectResult,
  ContextPreset,
  DesktopState,
  InterfaceFont,
  ModelsState,
  SubagentMode,
} from "cursor-byok-next/native";
import type { Appearance } from "../ui/appearance";
import type { CallLog } from "./Calls";
import type { ImageGenPreferences } from "./ImageGenSettings";
import type { CustomProvidersCatalog } from "./Providers";
import type { CursorTakeover, TakeoverController } from "./Takeover";
import type { WebToolsPreferences } from "./WebToolsSettings";

export interface DesktopPreferences {
  snapshot(): Promise<DesktopState>;
  restore(): Promise<void>;
  setDockIconVisible(visible: boolean): Promise<DesktopState>;
  setSilentStart(enabled: boolean): Promise<DesktopState>;
  setInterfaceFont(font: InterfaceFont): Promise<DesktopState>;
  readCachedFont(): Promise<Uint8Array | null>;
  installEnhancedFont(): Promise<Uint8Array>;
  clearEnhancedFontCache(): Promise<DesktopState>;
  setWindowPresence(presence: "open" | "closed"): Promise<void>;
  setAppearance(appearance: Appearance): Promise<void>;
  pickDirectory(): Promise<string | null>;
}

export interface ModelPreferences {
  snapshot(): Promise<ModelsState>;
  setDefaultContext(preset: ContextPreset): Promise<ModelsState>;
  setAutoReviewModel(modelId: string | null): Promise<ModelsState>;
  setAutoReviewReasoningEffort(effort: string | null): Promise<ModelsState>;
  setCommitMessageModel(modelId: string | null): Promise<ModelsState>;
  setCommitMessageReasoningEffort(effort: string | null): Promise<ModelsState>;
  setAskQuestion(config: AskQuestionConfig): Promise<ModelsState>;
  setSubagentMode(mode: SubagentMode): Promise<ModelsState>;
  setHideOfficialModels(hide: boolean): Promise<ModelsState>;
}

export interface BackupPreferences {
  pickExportPath(suggestedName: string): Promise<string | null>;
  pickImportPath(): Promise<string | null>;
  exportBackup(request: BackupExportRequest): Promise<BackupExportResult>;
  inspectBackup(path: string, password?: string | null): Promise<BackupInspectResult>;
  importBackup(request: BackupImportRequest): Promise<BackupImportResult>;
}

export interface AppServices {
  takeover: CursorTakeover;
  takeoverController: TakeoverController;
  calls: CallLog;
  desktop: DesktopPreferences;
  models: ModelPreferences;
  providers: CustomProvidersCatalog;
  webTools?: WebToolsPreferences;
  imageGen?: ImageGenPreferences;
  backup?: BackupPreferences;
}

/** Root dependency container provided by `Cursor` and read by descendant screens. */
export const AppServicesContext = context<AppServices | null>(null);

/** Reads the app services from the nearest `AppServicesContext.Provider`.
 *  Must be called in a component body, not inside event handlers or timers. */
export function useAppServices(): AppServices {
  const services = AppServicesContext();
  if (!services) {
    throw new Error("useAppServices must be called within AppServicesContext.Provider");
  }
  return services;
}
