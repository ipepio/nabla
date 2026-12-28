import { nextTick, onBeforeUnmount, onMounted, ref, watch, type Ref } from 'vue';

// Track whether the reader is following the tail, even as the iOS keyboard or
// a question resizes the transcript. Prepending a page preserves the old anchor.
export function useMobileThread(thread:Ref<HTMLElement|null>,load:(older:boolean)=>Promise<void>){
  const away=ref(false);
  const field=ref<HTMLTextAreaElement>();
  let observer:ResizeObserver|undefined;
  let paging=false;
  function scroll(){
    const el=thread.value;
    if(el && el.clientHeight && !paging)away.value=el.scrollHeight-el.scrollTop-el.clientHeight>72;
  }
  function latest(){
    const el=thread.value;
    if(el){el.scrollTop=el.scrollHeight;away.value=false;}
  }
  async function older(){
    const el=thread.value;
    if(!el || paging)return;
    paging=true;
    const offset=el.scrollHeight-el.scrollTop;
    await load(true);
    await nextTick();
    el.scrollTop=el.scrollHeight-offset;
    paging=false;
    scroll();
  }
  function fit(){
    const el=field.value;
    if(!el || !el.clientHeight || CSS.supports('field-sizing','content'))return;
    el.style.height='auto';
    el.style.height=`${el.scrollHeight}px`;
  }
  watch(field,fit,{flush:'post'});
  onMounted(()=>{
    observer=new ResizeObserver(()=>{if(!away.value&&!paging)latest();fit();});
    if(thread.value)observer.observe(thread.value);
  });
  onBeforeUnmount(()=>observer?.disconnect());
  return {away,scroll,latest,older,field,fit};
}
