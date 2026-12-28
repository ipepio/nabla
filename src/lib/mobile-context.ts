// What the shared remote chat may use from the iPhone shell. Provided only by
// `MobileApp.vue`, so on desktop `inject(MOBILE_CHAT)` is undefined and nothing changes.
import type { ComputedRef, InjectionKey } from 'vue';
import type { Dictation } from './mobile-voice';
import type { SpeechPlayer } from './mobile-speech';

export interface MobileChatContext {
  visible: () => boolean;
  canDictate: ComputedRef<boolean>;
  canSpeak: ComputedRef<boolean>;
  dictation: Dictation;
  player: SpeechPlayer;
  /** Read a reply with the phone's chosen voice; call from a tap. */
  speak: (key: string, text: string) => void;
  /**
   * The open session's busy flag changed. Sends the opt-in generic notice and returns
   * true when the reply should be read aloud once the reloaded transcript arrives.
   */
  turnChanged: (previous: boolean | undefined, current: boolean) => boolean;
  /** From the send tap: unlock audio now so the automatic read may play later. No-op unless opted in. */
  primeForAutoRead: () => void;
  /** Read a finished reply automatically: foreground, unlocked and opted in only. */
  autoRead: (text: string) => void;
}

export const MOBILE_CHAT: InjectionKey<MobileChatContext> = Symbol('nabla-mobile-chat');
