<script setup lang="ts">
import { onBeforeUnmount, ref } from 'vue';
import { CheckIcon, CopyIcon, SquareIcon, Volume2Icon } from '@lucide/vue';
import { Button } from '@/components/ui/button';
import { t } from '@/lib/i18n';
import { vHold } from '@/lib/mobile-gestures';
import AssistantText from '../chat/AssistantText.vue';
import MobileSheet from './MobileSheet.vue';
const props=defineProps<{text:string; speakable?:boolean; playing?:boolean}>();
const emit=defineEmits<{speak:[]}>();
const menu=ref(false);
const copied=ref(false);
const failed=ref(false);
let timer:ReturnType<typeof setTimeout> | undefined;
function open(){menu.value=true;}
async function copy(){
  menu.value=false;
  failed.value=false;
  try {
    await navigator.clipboard.writeText(props.text);
    copied.value=true;
    clearTimeout(timer);
    timer=setTimeout(()=>{copied.value=false;},1600);
  } catch { failed.value=true; }
}
function read(){menu.value=false;emit('speak');}
onBeforeUnmount(()=>clearTimeout(timer));
</script>
<template>
  <div v-hold="open" class="m-reply min-w-0 [overflow-wrap:anywhere]">
    <AssistantText :text="text" remote />
    <div class="-ms-2 mt-1 flex items-center text-muted-foreground">
      <Button variant="ghost" class="size-11" :aria-label="t('message.copy')" @click="copy">
        <CheckIcon v-if="copied" class="text-primary" /><CopyIcon v-else />
      </Button>
      <Button v-if="speakable" variant="ghost" class="h-11 px-2 text-xs" :aria-pressed="playing" @click="read">
        <SquareIcon v-if="playing" class="fill-current" /><Volume2Icon v-else />{{ t(playing?'mobile.chat.stopListening':'mobile.chat.listen') }}
      </Button>
      <span v-if="copied" role="status" class="ms-2 text-xs text-primary">{{ t('tools.preview.copied') }}</span>
    </div>
    <p v-if="failed" role="alert" class="text-xs text-muted-foreground">{{ t('mobile.chat.cannotCopy') }}</p>
    <MobileSheet v-if="menu" :title="t('mobile.chat.options')" @close="menu=false">
      <Button variant="outline" class="h-12 w-full justify-start" @click="copy"><CopyIcon />{{ t('message.copy') }}</Button>
      <Button v-if="speakable" variant="outline" class="h-12 w-full justify-start" @click="read"><Volume2Icon />{{ t(playing?'mobile.chat.stopListening':'mobile.chat.listen') }}</Button>
    </MobileSheet>
  </div>
</template>
