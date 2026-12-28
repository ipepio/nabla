// One voice library view. Downloads survive navigation in mobile-app, but recording,
// preview, search and destructive confirmation belong only to the current screen.
import { computed, onBeforeUnmount, onMounted, ref } from 'vue';
import { commandErrorMessage, mobileHaptic, voiceCancelDownload, voiceDeleteModel, voiceDownloadModel } from '@/contracts/commands';
import type { VoiceModelEntry, VoicePackStatus } from '@/contracts/types';
import { locale, t } from '@/lib/i18n';
import { dictation, downloadError, downloads, loadError, player, refreshVoiceModels, saveError, saving, settings, updateMobileSettings, voiceModels } from '@/lib/mobile-app';
import { appendTranscript, defaultVoicePack } from '@/lib/mobile-voice';

export function useMobileLibrary(){
  const loading=ref(true);
  const error=ref<string|null>(null);
  const starting=ref<Record<string,boolean>>({});
  const removing=ref<{model:VoiceModelEntry; pack?:VoicePackStatus}|null>(null);
  const transcript=ref('');
  const voice=computed(()=>settings.value.voice);
  const blocked=computed(()=>!!loadError.value || saving.value);
  const selected=computed(()=>voiceModels.value.find(m=>m.id===voice.value.ttsModel));
  const pack=computed(()=>selected.value?.voices.find(p=>p.id===voice.value.ttsVoice && p.installed));
  const stt=computed(()=>voiceModels.value.find(m=>m.id===voice.value.sttModel));
  const used=computed(()=>voiceModels.value.reduce((sum,m)=>sum+m.installedBytes,0));
  const errors=computed(()=>[...new Set([error.value,downloadError.value,player.error.value,dictation.error.value,
    saveError.value?t('mobile.settings.saveFailed'):null,loadError.value?t('mobile.settings.loadFailed'):null].filter((s):s is string=>!!s))]);

  async function refresh(){
    if(!voiceModels.value.length)error.value=null;
    try { await refreshVoiceModels(); }
    catch(cause){error.value=commandErrorMessage(cause);}
    finally{loading.value=false;}
  }
  function stop(){
    if(player.speaking.value?.startsWith('preview:'))player.stop();
    dictation.cancel();
    transcript.value='';
    removing.value=null;
  }
  function toggleDictation(){
    void mobileHaptic();
    if(dictation.state.value!=='idle'){void dictation.stop();return;}
    player.stop();
    void dictation.start(text=>{transcript.value=appendTranscript(transcript.value,text);});
  }
  function preview(model:VoiceModelEntry,p:VoicePackStatus){
    const sample=p.language.toLowerCase().startsWith('es')
      ? 'Hola, esta es la voz de Nabla funcionando en este móvil.'
      : "Hello, this is Nabla's voice running on this phone.";
    void player.speak(`preview:${model.id}:${p.id}`,sample,{
      modelId:model.id,voiceId:p.id,speed:voice.value.ttsSpeed,language:p.language,
    });
  }
  function use(patch:Parameters<typeof updateMobileSettings>[0]){void updateMobileSettings(patch);}
  function busy(m:VoiceModelEntry){return !!starting.value[m.id] || m.status==='downloading' || !!downloads.value[m.id];}
  async function download(model:VoiceModelEntry,p?:VoicePackStatus){
    if(busy(model))return;
    const voices=p?[p.id]:model.kind==='tts'?[defaultVoicePack(model,locale.value)].filter((id):id is string=>!!id):undefined;
    starting.value[model.id]=true;
    error.value=null;
    downloadError.value=null;
    try {await voiceDownloadModel(model.id,voices);}
    catch(cause){error.value=commandErrorMessage(cause);}
    finally{await refresh();starting.value[model.id]=false;}
  }
  async function cancel(model:VoiceModelEntry){
    try{await voiceCancelDownload(model.id);}
    catch(cause){error.value=commandErrorMessage(cause);}
    await refresh();
  }
  async function remove(){
    const pending=removing.value;
    if(!pending || busy(pending.model))return;
    stop();
    error.value=null;
    try{await voiceDeleteModel(pending.model.id,pending.pack?.id);}
    catch(cause){error.value=commandErrorMessage(cause);}
    await refresh();
  }
  onMounted(refresh);
  onBeforeUnmount(stop);
  return {loading,blocked,errors,voice,selected,pack,stt,used,transcript,removing,stop,toggleDictation,
    preview,use,busy,download,cancel,remove,refresh};
}
