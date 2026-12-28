<script setup lang="ts">
// No focus grab or default selection. Only a deliberate tap can send consent.
import { computed, ref } from 'vue';
import { MessageCircleQuestionIcon } from '@lucide/vue';
import { Button } from '@/components/ui/button';
import type { RemoteQuestion, UiAnswer } from '@/contracts/types';
import { t } from '@/lib/i18n';
import { mobileHaptic } from '@/contracts/commands';

const props=defineProps<{ question: RemoteQuestion; busy: boolean }>();
const writing=ref(false);
const custom=computed(()=>props.question.method==='select' && props.question.allowCustom===true && !props.question.id.startsWith('acp-perm-'));
const emit = defineEmits<{ answer: [value: UiAnswer] }>();
const answer = ref('');
function decide(confirmed: boolean) {
  void mobileHaptic();
  emit('answer',{confirmed});
}
</script>
<template>
  <section class="space-y-2 rounded-2xl border border-primary/30 bg-card p-3 text-sm" role="group" :aria-label="t('mobile.chat.pending')">
    <div class="flex items-center gap-2 text-xs font-medium text-primary">
      <MessageCircleQuestionIcon class="size-4" />{{ t('mobile.chat.pending') }}
    </div>
    <p v-if="question.title" class="font-semibold whitespace-pre-wrap [overflow-wrap:anywhere]">{{ question.title }}</p>
    <p v-if="question.message && question.message!==question.title" class="leading-relaxed whitespace-pre-wrap [overflow-wrap:anywhere] text-muted-foreground">{{ question.message }}</p>
    <div v-if="question.method==='confirm'" class="grid grid-cols-2 gap-2 pt-1">
      <Button variant="outline" class="min-h-11" :disabled="busy" @click="decide(false)">{{ t('mobile.chat.reject') }}</Button>
      <Button class="min-h-11" :disabled="busy" @click="decide(true)">{{ t('mobile.chat.accept') }}</Button>
    </div>
    <template v-else-if="question.method==='select' && !writing">
      <Button v-for="(choice,i) in question.options" :key="i" variant="outline" class="h-auto min-h-11 w-full justify-start py-2 text-start whitespace-normal [overflow-wrap:anywhere]" :disabled="busy" @click="emit('answer',{value:choice})">{{ choice }}</Button>
      <Button v-if="custom" variant="outline" class="min-h-11 w-full justify-start text-primary" :disabled="busy" @click="writing=true">{{ t('chat.question.other') }}</Button>
    </template>
    <template v-else>
      <textarea v-model="answer" :maxlength="writing?4096:undefined" @keydown.esc.stop="writing=false" :disabled="busy" :rows="question.method==='editor'?4:2" :aria-label="t('mobile.chat.answer')" :placeholder="question.placeholder || t('mobile.chat.answer')" class="block w-full rounded-lg border bg-background p-2" />
      <Button v-if="writing" variant="ghost" class="min-h-11 w-full" :disabled="busy" @click="writing=false">{{ t('chat.question.back') }}</Button>
      <Button class="min-h-11 w-full" :disabled="busy || !answer.trim()" @click="emit('answer',{value:answer.trim()})">{{ t('remote.send') }}</Button>
    </template>
    <Button class="min-h-11 w-full text-muted-foreground" variant="ghost" :disabled="busy" @click="emit('answer',{cancelled:true})">{{ t('mobile.chat.dismiss') }}</Button>
  </section>
</template>
