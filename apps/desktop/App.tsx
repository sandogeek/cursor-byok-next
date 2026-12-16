import { mount, appInfo, platform } from "nsh";
import type { WindowRef } from "nsh/desktop";
import { Backup, Harness, Calls, Desktop, ImageGen, Models, Providers, WebTools } from "cursor-byok-next/native";
import { Cursor } from "./src/screens/Cursor";
import { restoreLocale } from "./src/screens/Language";
import { restoreUpdatePreferences, startUpdateScheduler } from "./src/screens/updates";
import { restoreAppearance } from "./src/ui/appearance";
import { restoreInterfaceFont } from "./src/ui/fonts";
import { installScrollbarTheme } from "./src/ui/ScrollArea";
import trayIcon from "./assets/tray.svg";

// Native objects own sockets and database handles; keep them for the app's lifetime.
const takeover = new Harness();
const calls = new Calls();
const desktop = new Desktop();
const models = new Models();
const providers = new Providers();
const webTools = new WebTools();
const imageGen = new ImageGen();
const backup = new Backup();

void Promise.all([
  restoreAppearance().then(async (appearance) => {
    // A fixed appearance also reaches the title bar the platform draws; the
    // screens took it already. Following the system is AppKit's default.
    if (appearance) await desktop.setAppearance(appearance);
  }),
  restoreLocale(),
  restoreUpdatePreferences(),
  desktop.snapshot(),
]).then(async ([, , , desktopState]) => {
  await restoreInterfaceFont(desktop, desktopState);
  const development = appInfo().development;
  const silentStart = !development && desktopState.silentStart;
  let mainWindow: WindowRef | undefined;
  installScrollbarTheme();
  mount(() => (
    <Cursor
      takeover={takeover}
      calls={calls}
      desktop={desktop}
      models={models}
      providers={providers}
      webTools={webTools}
      imageGen={imageGen}
      backup={backup}
      trayIcon={trayIcon}
      silentStart={silentStart}
      development={development}
      onWindow={(value) => { mainWindow = value; }}
    />
  ));
  if (platform.os === "macos" && !development) await desktop.restore();
  if (!silentStart) mainWindow?.focus();
  // A packaged app checks its signed manifest at launch and periodically; a
  // development run resolves `null` without a request, so skip the scheduler.
  if (!development) startUpdateScheduler();
});
