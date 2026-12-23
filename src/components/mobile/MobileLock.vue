<script setup lang="ts">
// Opaque cover while the app lock is closed: nothing of the chat shows through, and the
// screens underneath stay mounted so drafts survive. The phone's own prompt decides.
import { computed, onMounted, ref } from 'vue';
import { Loader2Icon, LockIcon } from '@lucide/vue';
import { Alert, AlertDescription } from '@/components/ui/alert';
import { Button } from '@/components/ui/button';
import { useAppearance } from '@/lib/appearance';
import { themedBrand } from '@/lib/brand';
import { t } from '@/lib/i18n';
import { appLock, loadError } from '@/lib/mobile-app';

const { isDark } = useAppearance();
const mark = computed(() => themedBrand('mark', isDark.value));
const markFailed = ref(false);
const busy = computed(() => appLock.status.value === 'authenticating');
// Ask once on show; after a cancel the owner retries with the button.
onMounted(() => { if (!document.hidden) void appLock.unlock(); });
</script>
<template>
  <section class="absolute inset-0 z-50 flex flex-col items-center justify-center gap-5 bg-background px-8 text-center text-sm"
    role="dialog" aria-modal="true" :aria-label="t('mobile.lock.title')">
    <img v-if="!markFailed" :src="mark" alt="" aria-hidden="true" class="size-14 rounded-xl object-contain" @error="markFailed=true" />
    <LockIcon v-else class="size-10 text-muted-foreground" />
    <h1 class="text-lg font-semibold">{{ t('mobile.lock.title') }}</h1>
    <Alert v-if="loadError" variant="destructive" class="text-start"><AlertDescription>{{ t('mobile.settings.loadFailed') }}</AlertDescription></Alert>
    <Button size="lg" class="h-12 w-full max-w-xs text-base" :disabled="busy" @click="appLock.unlock()">
      <Loader2Icon v-if="busy" class="animate-spin" /><LockIcon v-else />{{ t('mobile.lock.unlock') }}
    </Button>
    <p v-if="appLock.failed.value && !busy" role="alert" class="text-destructive">{{ t('mobile.lock.failed') }}</p>
  </section>
</template>
