<script setup lang="ts">
import { onBeforeUnmount, watch } from 'vue'
import type { SidebarProps } from '.'
import { cn } from 'cn'
import { Sheet, SheetContent } from '@/components/ui/sheet'
import SheetDescription from '@/components/ui/sheet/SheetDescription.vue'
import SheetHeader from '@/components/ui/sheet/SheetHeader.vue'
import SheetTitle from '@/components/ui/sheet/SheetTitle.vue'
import { SIDEBAR_MIN_WIDTH, SIDEBAR_WIDTH_MOBILE, useSidebar } from './utils'

defineOptions({
  inheritAttrs: false,
})

const props = withDefaults(defineProps<SidebarProps>(), {
  side: 'left',
  variant: 'sidebar',
  collapsible: 'offcanvas',
})

const KEYBOARD_STEP = 16
const { isMobile, state, openMobile, setOpenMobile, width, maxWidth, isResizing, setWidth, resetWidth, setResizing } = useSidebar()

function onResizePointerDown(event: PointerEvent) {
  if (event.button !== 0 || state.value === 'collapsed') return
  const handle = event.currentTarget as HTMLElement
  setResizing(true)
  handle.setPointerCapture(event.pointerId)
  document.body.style.userSelect = 'none'
  event.preventDefault()
}

function onResizePointerMove(event: PointerEvent) {
  if (!isResizing.value) return
  const candidate = props.side === 'left' ? event.clientX : window.innerWidth - event.clientX
  setWidth(candidate)
}

function endResize(event: PointerEvent) {
  if (!isResizing.value) return
  setResizing(false)
  const handle = event.currentTarget as HTMLElement
  if (handle.hasPointerCapture(event.pointerId)) {
    handle.releasePointerCapture(event.pointerId)
  }
  document.body.style.userSelect = ''
}

function onResizeKeyDown(event: KeyboardEvent) {
  if (state.value === 'collapsed') return
  const delta = props.side === 'left' ? KEYBOARD_STEP : -KEYBOARD_STEP
  if (event.key === 'ArrowRight') {
    event.preventDefault()
    setWidth(width.value + delta)
  } else if (event.key === 'ArrowLeft') {
    event.preventDefault()
    setWidth(width.value - delta)
  } else if (event.key === 'Home') {
    event.preventDefault()
    resetWidth()
  }
}

watch([isMobile, state], ([mobile, nextState]) => {
  if ((mobile || nextState === 'collapsed') && isResizing.value) {
    setResizing(false)
    document.body.style.userSelect = ''
  }
})

onBeforeUnmount(() => {
  setResizing(false)
  document.body.style.userSelect = ''
})
</script>

<template>
  <div
    v-if="collapsible === 'none'"
    data-slot="sidebar"
    :class="cn('bg-sidebar text-sidebar-foreground flex w-(--sidebar-width) flex-col', props.class)"
    v-bind="$attrs"
  >
    <slot />
  </div>

  <Sheet v-else-if="isMobile" :open="openMobile" v-bind="$attrs" @update:open="setOpenMobile">
    <SheetContent
      data-sidebar="sidebar"
      data-slot="sidebar"
      data-mobile="true"
      :side="side"
      class="bg-sidebar text-sidebar-foreground w-(--sidebar-width) p-0 [&>button]:hidden"
      :style="{
        '--sidebar-width': SIDEBAR_WIDTH_MOBILE,
      }"
    >
      <SheetHeader class="sr-only">
        <SheetTitle>Sidebar</SheetTitle>
        <SheetDescription>Displays the mobile sidebar.</SheetDescription>
      </SheetHeader>
      <div class="flex h-full w-full flex-col">
        <slot />
      </div>
    </SheetContent>
  </Sheet>

  <div
    v-else
    class="group peer text-sidebar-foreground hidden md:block"
    data-slot="sidebar"
    :data-state="state"
    :data-collapsible="state === 'collapsed' ? collapsible : ''"
    :data-variant="variant"
    :data-side="side"
  >
    <!-- This is what handles the sidebar gap on desktop  -->
    <div
      data-slot="sidebar-gap"
      :class="cn(
        'relative w-(--sidebar-width) bg-transparent',
        isResizing ? 'transition-none' : 'transition-[width] duration-200 ease-linear',
        'group-data-[collapsible=offcanvas]:w-0',
        'group-data-[side=right]:rotate-180',
        variant === 'floating' || variant === 'inset'
          ? 'group-data-[collapsible=icon]:w-[calc(var(--sidebar-width-icon)+(--spacing(4)))]'
          : 'group-data-[collapsible=icon]:w-(--sidebar-width-icon)',
      )"
    />
    <div
      data-slot="sidebar-container"
      :data-side="side"
      :class="cn(
        'fixed inset-y-0 z-10 hidden h-svh w-(--sidebar-width) md:flex',
        isResizing ? 'transition-none' : 'transition-[left,right,width] duration-200 ease-linear',
        side === 'left'
          ? 'left-0 group-data-[collapsible=offcanvas]:left-[calc(var(--sidebar-width)*-1)]'
          : 'right-0 group-data-[collapsible=offcanvas]:right-[calc(var(--sidebar-width)*-1)]',
        // Adjust the padding for floating and inset variants.
        variant === 'floating' || variant === 'inset'
          ? 'p-2 group-data-[collapsible=icon]:w-[calc(var(--sidebar-width-icon)+(--spacing(4))+2px)]'
          : 'group-data-[collapsible=icon]:w-(--sidebar-width-icon) group-data-[side=left]:border-r group-data-[side=right]:border-l',
        props.class,
      )"
      v-bind="$attrs"
    >
      <div
        data-sidebar="sidebar"
        data-slot="sidebar-inner"
        class="bg-sidebar group-data-[variant=floating]:ring-sidebar-border group-data-[variant=floating]:rounded-lg group-data-[variant=floating]:shadow-sm group-data-[variant=floating]:ring-1 flex size-full flex-col overflow-hidden"
      >
        <slot />
      </div>
      <!-- Drag handle to resize the sidebar; hidden when collapsed to the icon rail. -->
      <div
        role="separator"
        aria-orientation="vertical"
        aria-label="Resize sidebar"
        :aria-valuenow="width"
        :aria-valuemin="SIDEBAR_MIN_WIDTH"
        :aria-valuemax="maxWidth"
        tabindex="0"
        :class="cn(
          'group/resizer absolute inset-y-0 z-20 w-2 cursor-col-resize touch-pan-y outline-none group-data-[collapsible=icon]:hidden group-data-[collapsible=offcanvas]:hidden',
          side === 'left' ? 'right-0 translate-x-1/2' : 'left-0 -translate-x-1/2',
        )"
        @pointerdown="onResizePointerDown"
        @pointermove="onResizePointerMove"
        @pointerup="endResize"
        @pointercancel="endResize"
        @lostpointercapture="endResize"
        @keydown="onResizeKeyDown"
        @dblclick="resetWidth"
      >
        <span
          class="pointer-events-none absolute inset-y-0 left-1/2 w-0.5 -translate-x-1/2 transition-colors group-hover/resizer:bg-primary group-focus-visible/resizer:bg-primary"
          :class="isResizing ? 'bg-primary' : 'bg-transparent'"
          aria-hidden="true"
        />
      </div>
    </div>
  </div>
</template>
