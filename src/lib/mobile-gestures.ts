import { ref, type Directive } from 'vue';
import { mobileHaptic } from '../contracts/commands';
import { swipeAction } from './mobile-presentation';

// Start at the edge for back, or at the very top of the actual scroll owner for refresh.
// A drag on a field, code block, dialog, or a horizontally scrolling control is not navigation.
export function usePhoneGestures(refresh: () => void, canPull: () => boolean) {
  const pulled = ref(false);
  let start: { x:number; y:number; atTop:boolean } | undefined;
  function reset() { start=undefined; pulled.value=false; }
  function begin(e: TouchEvent) {
    reset();
    const target=e.target;
    if(e.touches.length!==1 || !(target instanceof Element) || target.closest('dialog,input,textarea,select,pre,.m-composer,[inert]')) return;
    const point=e.touches[0];
    const scroll=target.closest('.overflow-y-auto');
    start={ x:point.clientX, y:point.clientY, atTop:canPull() && !!scroll && scroll.scrollTop<=0 };
  }
  function move(e: TouchEvent) {
    if(!start || e.touches.length!==1) return reset();
    const p=e.touches[0];
    pulled.value=swipeAction(start.x,p.clientX-start.x,p.clientY-start.y,start.atTop)==='refresh';
  }
  function end(e: TouchEvent) {
    const from=start;
    reset();
    if(!from || e.touches.length || !e.changedTouches.length) return;
    const p=e.changedTouches[0];
    const action=swipeAction(from.x,p.clientX-from.x,p.clientY-from.y,from.atTop);
    if(action==='refresh' && canPull()) refresh();
    if(action==='back') {
      const root=e.currentTarget as HTMLElement;
      const button=[...root.querySelectorAll<HTMLButtonElement>('[data-m-back]')].find(el=>el.getClientRects().length);
      button?.click();
    }
  }
  return {pulled,begin,move,end,reset};
}

// Long press is a shortcut, never the only way to reach an action. Cancel on
// movement and consume the release click so the row doesn't also navigate.
const holds=new WeakMap<HTMLElement,()=>void>();
export const vHold: Directive<HTMLElement,()=>void>={
  mounted(el,binding){
    let timer: ReturnType<typeof setTimeout> | undefined;
    let pressed=false;
    const cancel=()=>{
      clearTimeout(timer);
      document.removeEventListener('visibilitychange',cancel);
    };
    el.addEventListener('touchstart',e=>{
      cancel();pressed=false;
      if(e.touches.length!==1 || (e.target as Element).closest('button:not([data-hold]),input,pre,a'))return;
      document.addEventListener('visibilitychange',cancel);
      timer=setTimeout(()=>{pressed=true;void mobileHaptic();binding.value();},520);
    },{passive:true});
    // Opening the dialog changes the release target: its backdrop or a destructive
    // button could otherwise receive the synthetic click from the original press.
    el.addEventListener('touchend',e=>{
      cancel();
      if(pressed && e.cancelable)e.preventDefault();
    },{passive:false});
    for(const name of ['touchmove','touchcancel'])el.addEventListener(name,cancel,{passive:true});
    el.addEventListener('click',e=>{if(pressed){pressed=false;e.preventDefault();e.stopImmediatePropagation();}},true);
    holds.set(el,cancel);
  },
  unmounted(el){holds.get(el)?.();holds.delete(el);},
};
