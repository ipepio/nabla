// Device-only preferences of the iPhone client (S1 of `odd/tasks/mobile-settings-voice.md`).
// Pure: no contracts, no DOM. The Rust side owns validation and the file; this module
// only knows defaults, how a patch merges and how a stored value maps onto the UI.
import type { MobileSettings, VoicePreferences } from '../contracts/types';

export type MobileLanguage = MobileSettings['language'];
export type MobileTheme = MobileSettings['theme'];
export type MobileTextSize = MobileSettings['textSize'];

export const MOBILE_LANGUAGES: readonly MobileLanguage[] = ['system', 'es', 'en'];
export const MOBILE_THEMES: readonly MobileTheme[] = ['system', 'light', 'dark'];
export const MOBILE_TEXT_SIZES: readonly MobileTextSize[] = ['small', 'normal', 'large'];
/** Reading speeds offered on the phone; the Rust side accepts 0.5–2. */
export const TTS_SPEED_MIN = 0.5;
export const TTS_SPEED_MAX = 2;
export const TTS_SPEEDS: readonly number[] = [0.75, 0.85, 1, 1.15, 1.3, 1.5];

export function clampSpeed(speed: number): number {
  return Number.isFinite(speed) ? Math.min(TTS_SPEED_MAX, Math.max(TTS_SPEED_MIN, speed)) : 1;
}

/** Multiplier applied to every Tailwind text size under the mobile root. */
export const TEXT_SCALE: Record<MobileTextSize, number> = { small: 0.9, normal: 1, large: 1.15 };

export const DEFAULT_VOICE: VoicePreferences = {
  sttModel: '',
  ttsModel: '',
  ttsVoice: '',
  ttsSpeed: 1,
  autoRead: false,
};

export const DEFAULT_MOBILE_SETTINGS: MobileSettings = {
  language: 'system',
  theme: 'system',
  textSize: 'normal',
  notifications: false,
  appLock: false,
  voice: DEFAULT_VOICE,
};

export interface MobileSettingsPatch extends Partial<Omit<MobileSettings, 'voice'>> {
  voice?: Partial<VoicePreferences>;
}

/** A new settings value; `voice` merges field by field so one change never clears another. */
export function patchMobileSettings(current: MobileSettings, patch: MobileSettingsPatch): MobileSettings {
  const { voice, ...rest } = patch;
  return { ...current, ...rest, voice: { ...current.voice, ...voice } };
}

/** The UI locale for a stored language: `system` follows the phone, anything but Spanish is English. */
export function resolveMobileLocale(language: MobileLanguage, phoneLanguage: string | undefined): 'es' | 'en' {
  const wanted = language === 'system' ? (phoneLanguage ?? '') : language;
  return wanted.toLowerCase().split('-')[0] === 'es' ? 'es' : 'en';
}

export function textScale(size: MobileTextSize): number {
  return TEXT_SCALE[size] ?? 1;
}
