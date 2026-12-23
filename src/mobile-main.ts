import { createApp } from 'vue';
import './mobile.css';
import { remoteResume } from './contracts/commands';
import { appLock, backgrounded, loadMobileSettings, settings, watchVoiceDownloads } from './lib/mobile-app';
import { installForegroundGate } from './lib/mobile-foreground';
import MobileApp from './MobileApp.vue';

// No desktop boot, local runtime, usage polling or credential lookup.
// Device preferences first: theme, language and lock apply before anything renders.
// An unreadable file keeps the lock closed (no silent downgrade of a lock setting).
void loadMobileSettings().then(ok => {
  if (!ok || settings.value.appLock) appLock.lock();
  // Before mount, so this listener runs ahead of the remote layer's.
  const gate = installForegroundGate(document, window, {
    locked: () => appLock.status.value !== 'unlocked',
    hidden: backgrounded,
  });
  // The transport only resumes once the phone is open; MobileApp resumes it after unlock.
  if (appLock.status.value === 'unlocked') void remoteResume().catch(() => {});
  // Local only: download progress of on-device voice models, kept from the start.
  void watchVoiceDownloads();
  createApp(MobileApp, { gate }).mount('#app');
});
