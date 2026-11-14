<script setup lang="ts">
import { onMounted, onUnmounted, ref } from 'vue'
import { api, type Schemas } from '../api/client'
import { useLive } from '../stores/live'

const live = useLive()
const entries = ref<Schemas['LogEntry'][]>([])
let timer: ReturnType<typeof setInterval> | undefined

async function load() {
  const { data } = await api.GET('/api/v1/log', { params: { query: { limit: 300 } } })
  entries.value = data ?? []
}

const tone: Record<string, string> = { error: 'text-red', warn: 'text-amber', hook: 'text-violet', info: 'text-muted' }

function time(ts: number) {
  return new Date(ts * 1000).toLocaleString()
}

onMounted(() => {
  load()
  timer = setInterval(load, 5000)
})
onUnmounted(() => clearInterval(timer))
</script>

<template>
  <div class="card overflow-hidden">
    <div class="px-4 pt-4 pb-3 font-semibold">Log <span class="font-normal text-muted">· downloads, extraction and hook output</span></div>
    <div v-for="(e, i) in entries" :key="i" class="grid grid-cols-[150px_60px_160px_1fr] gap-3 border-t border-line px-4 py-2 text-[12.5px]">
      <span class="num text-faint">{{ time(e.ts) }}</span>
      <span class="font-semibold" :class="tone[e.level] ?? 'text-muted'">{{ e.level }}</span>
      <span class="truncate text-muted">{{ e.package_id ? (live.packages.get(e.package_id)?.name ?? 'removed package') : '–' }}</span>
      <span class="num break-words whitespace-pre-wrap">{{ e.message }}</span>
    </div>
    <div v-if="!entries.length" class="border-t border-line px-4 py-8 text-center text-muted">Nothing logged yet.</div>
  </div>
</template>
