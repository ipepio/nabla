<template>
  <div class="mermaid-preview">
    <div v-if="error" class="mermaid-error">
      <CodeBlock language="mermaid" :source="source" />
    </div>

    <div v-else class="mermaid-content">
      <div class="mermaid-toggle" role="tablist" aria-label="Diagram view toggle">
        <button
          role="tab"
          :aria-selected="view === 'diagram'"
          :tabindex="view === 'diagram' ? 0 : -1"
          @click="view = 'diagram'"
        >
          Diagram
        </button>
        <button
          role="tab"
          :aria-selected="view === 'code'"
          :tabindex="view === 'code' ? 0 : -1"
          @click="view = 'code'"
        >
          Code
        </button>
      </div>

      <div v-show="view === 'diagram'" role="tabpanel" aria-label="Rendered diagram">
        <img
          v-if="blobUrl"
          :src="blobUrl"
          alt="Mermaid diagram"
          class="mermaid-svg-img"
        />
        <p v-else class="mermaid-placeholder">Rendering…</p>
      </div>

      <div v-show="view === 'code'" role="tabpanel" aria-label="Diagram source code">
        <CodeBlock language="mermaid" :source="source" />
      </div>
    </div>
  </div>
</template>

<script setup lang="ts">
import { ref, watch, onMounted, onBeforeUnmount } from 'vue'
import CodeBlock from './CodeBlock.vue'

const props = defineProps<{
  source: string
}>()

const blobUrl = ref<string | null>(null)
const error = ref(false)
const view = ref<'diagram' | 'code'>('diagram')

let mermaidModule: typeof import('mermaid').default | null = null
let renderId = 0
let activeBlobUrl: string | null = null
let tempDiv: HTMLDivElement | null = null

function cleanup(): void {
  if (activeBlobUrl) {
    URL.revokeObjectURL(activeBlobUrl)
    activeBlobUrl = null
  }
  blobUrl.value = null
  if (tempDiv && tempDiv.parentNode) {
    tempDiv.parentNode.removeChild(tempDiv)
  }
  tempDiv = null
}

async function render(): Promise<void> {
  const currentId = ++renderId
  cleanup()
  error.value = false

  try {
    if (!mermaidModule) {
      const mod = await import('mermaid')
      // Guard stale async: check after await
      if (currentId !== renderId) return
      mermaidModule = mod.default
      mermaidModule.initialize({
        startOnLoad: false,
        securityLevel: 'strict',
        htmlLabels: false,
        suppressErrorRendering: true
      })
    }

    if (currentId !== renderId) return

    const uid = `mermaid-${Date.now()}-${Math.random().toString(36).slice(2, 9)}`

    tempDiv = document.createElement('div')
    tempDiv.style.position = 'absolute'
    tempDiv.style.left = '-9999px'
    document.body.appendChild(tempDiv)

    const { svg } = await mermaidModule.render(uid, props.source)

    // Guard stale async after second await
    if (currentId !== renderId) return

    const svgBlob = new Blob([svg], { type: 'image/svg+xml' })
    activeBlobUrl = URL.createObjectURL(svgBlob)
    blobUrl.value = activeBlobUrl
  } catch {
    if (currentId !== renderId) return
    error.value = true
  } finally {
    if (currentId === renderId && tempDiv && tempDiv.parentNode) {
      tempDiv.parentNode.removeChild(tempDiv)
      tempDiv = null
    }
  }
}

onMounted(() => {
  render()
})

watch(
  () => props.source,
  () => {
    render()
  }
)

onBeforeUnmount(() => {
  renderId++
  cleanup()
})
</script>

<style scoped>
.mermaid-preview {
  position: relative;
}
.mermaid-toggle {
  display: flex;
  gap: 0.25rem;
  margin-bottom: 0.5rem;
}
.mermaid-toggle button {
  padding: 0.25rem 0.75rem;
  border: 1px solid currentColor;
  border-radius: 4px;
  background: transparent;
  cursor: pointer;
  font-size: 0.85rem;
}
.mermaid-toggle button[aria-selected='true'] {
  background: currentColor;
  color: var(--bg, #fff);
}
.mermaid-svg-img {
  max-width: 100%;
  height: auto;
}
.mermaid-placeholder {
  opacity: 0.6;
  font-style: italic;
}
</style>
