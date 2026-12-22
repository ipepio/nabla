import { createApp } from "vue";
import App from "./App.vue";
// Tailwind v4 entry (design tokens + base layer). The `.dark` class on <html>
// decides the palette; index.html ships it as the default.
import "./assets/index.css";
import { getSettings } from "./contracts/commands";
import { applyWindowMinimums } from "./contracts/window";
import { rememberBootSettings } from "./lib/boot-settings";
import { setLocale } from "./lib/i18n";
import { APP_MIN_HEIGHT, APP_MIN_WIDTH } from "./lib/layout";
import { prefetchUsage } from "./lib/usage-store";

/**
 * S2 of `odd/tasks/i18n-and-settings-polish.md`: the persisted language is read
 * and applied before the first mount, so the window never paints a frame of the
 * wrong language. A missing file — or a plain browser during `vite dev` — keeps
 * the catalogue default (English): a preference must never block the boot.
 *
 * S2 of `odd/tasks/drawer-responsiveness-oauth.md`: the payload this read already
 * produced is handed to the chat (`rememberBootSettings`), so the panel's startup
 * load applies the theme and the chat preferences from ONE read instead of
 * issuing a second identical command. Nothing else is cached: later reads still
 * go to the file.
 */
async function boot(): Promise<void> {
  try {
    const settings = await getSettings();
    rememberBootSettings(settings);
    await setLocale(settings.language);
  } catch {
    // English stays applied; the settings dialog reports read failures itself.
  }
  createApp(App).mount("#app");
  // Usage snapshot prefetch: runs after the first paint and fills the shared
  // cache without blocking the shell; the same store owns the single 5-minute
  // refresh timer while the app is visible.
  void prefetchUsage();
  void import('./lib/remote-host').then(m=>m.startRemoteHost()).catch(() => {
    // An unavailable transport is reported by Linked Devices, never a desktop boot failure.
  });
}

void boot();

// The prompt box's half width sets the floor for the chat, the tools panel and
// therefore the window itself (see `src/lib/layout.ts`).
void applyWindowMinimums(APP_MIN_WIDTH, APP_MIN_HEIGHT);
