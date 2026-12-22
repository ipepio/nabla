import { createApp } from 'vue';
import './assets/index.css';
import { setThemeMode } from './lib/theme';
import { setLocale } from './lib/i18n';
import { remoteResume } from './contracts/commands';
import MobileApp from './MobileApp.vue';

// No desktop boot, local runtime, usage polling or credential lookup.
setThemeMode('system');
void remoteResume().catch(()=>{});
void setLocale(navigator.language.split('-')[0]).finally(()=>createApp(MobileApp).mount('#app'));
