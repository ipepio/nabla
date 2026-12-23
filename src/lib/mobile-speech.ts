// Read-aloud player for the iPhone client (S3, M4). Same segmented, prefetching
// strategy as the desktop `voice-player.ts`, with two differences iOS needs:
// `prime()` creates and resumes the AudioContext inside a user gesture (send, listen,
// preview) so a later automatic read is allowed, and `stop()` keeps that context alive.
import { ref } from 'vue';
import { prepareTextForSpeech, splitTextForSpeech } from './voice-text';

export interface SpeechOptions { modelId: string; voiceId: string; speed: number; language: string | null }

interface SourceLike {
  buffer: unknown;
  playbackRate: { value: number };
  onended: (() => void) | null;
  connect(dest: unknown): void;
  disconnect(): void;
  start(when?: number): void;
  stop(): void;
}
export interface AudioContextLike {
  state: string;
  destination: unknown;
  resume(): Promise<void>;
  decodeAudioData(data: ArrayBuffer): Promise<unknown>;
  createBufferSource(): SourceLike;
}

export function base64ToArrayBuffer(b64: string): ArrayBuffer {
  const binary = atob(b64);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i);
  return bytes.buffer;
}

export function createSpeechPlayer(deps: {
  synthesize: (payload: { text: string; modelId: string; voiceId: string; speed: number; language: string | null }) => Promise<{ wavBase64: string }>;
  createContext: () => AudioContextLike;
  describe: (cause: unknown) => string;
}) {
  const speaking = ref<string | null>(null);
  const loading = ref(false);
  const error = ref<string | null>(null);
  let ctx: AudioContextLike | null = null;
  let source: SourceLike | null = null;
  let run = 0;

  /** Call synchronously from a tap: WKWebView only unlocks audio inside a gesture. */
  function prime(): AudioContextLike {
    if (!ctx || ctx.state === 'closed') ctx = deps.createContext();
    if (ctx.state === 'suspended') void ctx.resume().catch(() => {});
    return ctx;
  }

  function stop() {
    run++;
    if (source) {
      try { source.stop(); source.disconnect(); } catch { /* already stopped */ }
      source = null;
    }
    speaking.value = null;
    loading.value = false;
  }

  /** Toggle: the same key stops; another key replaces what is playing. */
  async function speak(key: string, text: string, options: SpeechOptions): Promise<void> {
    if (speaking.value === key) { stop(); return; }
    stop();
    const id = run;
    error.value = null;
    const segments = splitTextForSpeech(prepareTextForSpeech(text, { language: options.language }));
    if (!segments.length) return;
    const audio = prime();
    speaking.value = key;
    loading.value = true;
    const synth = (segment: string) => deps.synthesize({ text: segment, ...options });
    try {
      let next = synth(segments[0]);
      for (let i = 0; i < segments.length; i++) {
        const result = await next;
        if (id !== run) return;
        if (i + 1 < segments.length) { next = synth(segments[i + 1]); void next.catch(() => {}); }
        const buffer = await audio.decodeAudioData(base64ToArrayBuffer(result.wavBase64));
        if (id !== run) return;
        loading.value = false;
        await new Promise<void>(resolve => {
          const node = audio.createBufferSource();
          node.buffer = buffer;
          // Phonon produces fixed-rate PCM; Kokoro already applies speed in the model.
          if (options.modelId === 'phonon-40m-es') node.playbackRate.value = options.speed;
          node.connect(audio.destination);
          source = node;
          node.onended = () => {
            try { node.disconnect(); } catch { /* gone */ }
            if (source === node) source = null;
            resolve();
          };
          node.start(0);
        });
        if (id !== run) return;
      }
    } catch (cause) {
      if (id === run) error.value = deps.describe(cause);
    } finally {
      if (id === run) { speaking.value = null; loading.value = false; }
    }
  }

  return { speaking, loading, error, prime, stop, speak };
}

export type SpeechPlayer = ReturnType<typeof createSpeechPlayer>;
