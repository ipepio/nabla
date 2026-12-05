<script setup lang="ts">
import { computed, ref, watch, onBeforeUnmount, inject, type Ref } from 'vue'
import { artifactPaths } from './artifact-paths'
import { fsReadPreviewBytes } from '@/contracts/commands'

const props = defineProps<{ text: string }>()

const root = inject<Ref<string>>('artifactRoot')
const enabled = inject<Ref<boolean>>('artifactsEnabled', ref(false))
const openArtifact = inject<(root: string, rel: string) => void>('openArtifact')

interface ArtifactEntry {
  relativePath: string
  displayName: string
  isImage: boolean
  isPdf: boolean
  previewUrl: string | null
}

const entries = ref<ArtifactEntry[]>([])
let generation = 0
const activeUrls: string[] = []

function revokeAll() {
  for (const url of activeUrls) {
    URL.revokeObjectURL(url)
  }
  activeUrls.length = 0
}

function classify(name: string): { isImage: boolean; isPdf: boolean } {
  const ext = name.toLowerCase().split('.').pop() ?? ''
  return {
    isImage: ext === 'png' || ext === 'jpg' || ext === 'jpeg',
    isPdf: ext === 'pdf',
  }
}

async function loadPreviews(gen: number) {
  if (!enabled.value || !root?.value) return

  const currentRoot = root.value
  const paths = artifactPaths(props.text, currentRoot).slice(0, 6)

  const nextEntries: ArtifactEntry[] = paths.map((rel) => {
    const name = rel.split('/').pop() ?? rel
    const { isImage, isPdf } = classify(name)
    return { relativePath: rel, displayName: name, isImage, isPdf, previewUrl: null }
  })

  entries.value = nextEntries

  for (let i = 0; i < nextEntries.length; i++) {
    const entry = nextEntries[i]
    if (!entry.isImage) continue

    try {
      const buffer: ArrayBuffer = await fsReadPreviewBytes(currentRoot, entry.relativePath)
      if (gen !== generation) return

      const blob = new Blob([buffer], { type: /\.(jpe?g)$/i.test(entry.relativePath) ? 'image/jpeg' : 'image/png' })
      const url = URL.createObjectURL(blob)
      activeUrls.push(url)

      if (gen !== generation) {
        URL.revokeObjectURL(url)
        return
      }

      entries.value[i].previewUrl = url
    } catch {
      // safe failure – leave previewUrl as null
    }
  }
}

const joinedKey = computed(() => {
  if (!enabled.value || !root?.value) return ''
  return root.value + '\x00' + artifactPaths(props.text, root.value).slice(0, 6).join('\x00')
})

watch(joinedKey, (newKey) => {
  generation++
  const gen = generation
  revokeAll()
  entries.value = []
  if (newKey) {
    loadPreviews(gen)
  }
}, { immediate: true })

onBeforeUnmount(() => {
  generation++
  revokeAll()
})

function handleOpen(rel: string) {
  if (!root?.value || !openArtifact) return
  openArtifact(root.value, rel)
}
</script>

<template>
  <section
    v-if="entries.length"
    class="artifact-previews"
    role="region"
    aria-label="Artifact previews"
  >
    <ul class="artifact-list">
      <li
        v-for="entry in entries"
        :key="entry.relativePath"
        class="artifact-item"
      >
        <button
          type="button"
          class="artifact-button"
          @click="handleOpen(entry.relativePath)"
        >
          <img
            v-if="entry.previewUrl"
            :src="entry.previewUrl"
            :alt="entry.displayName"
            class="artifact-image"
          />
          <span v-else class="artifact-icon" aria-hidden="true">
            {{ entry.isPdf ? '📄' : '🖼️' }}
          </span>
          <span class="artifact-name">{{ entry.displayName }}</span>
        </button>
      </li>
    </ul>
  </section>
</template>

<style scoped>
.artifact-previews {
  padding: var(--spacing-sm, 0.5rem);
}

.artifact-list {
  display: flex;
  flex-wrap: wrap;
  gap: var(--spacing-sm, 0.5rem);
  list-style: none;
  margin: 0;
  padding: 0;
}

.artifact-item {
  flex: 0 0 auto;
}

.artifact-button {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 0.25rem;
  padding: 0.5rem;
  border: 1px solid var(--border-color, #ccc);
  border-radius: var(--radius-md, 6px);
  background: var(--surface-bg, #f9f9f9);
  color: var(--text-color, inherit);
  cursor: pointer;
  transition: background 0.15s ease;
  max-width: 140px;
}

.artifact-button:hover {
  background: var(--surface-hover, #eee);
}

.artifact-image {
  width: 80px;
  height: 80px;
  object-fit: cover;
  border-radius: var(--radius-sm, 4px);
}

.artifact-icon {
  font-size: 2rem;
  line-height: 1;
}

.artifact-name {
  font-size: 0.75rem;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  max-width: 100%;
  text-align: center;
}
</style>
