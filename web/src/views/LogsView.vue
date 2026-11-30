<script setup lang="ts">
import { onMounted, onUnmounted, ref } from 'vue'
import { api, type Schemas } from '../api/client'
import Icon from '../components/Icon.vue'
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

function packageName(id: string | null | undefined) {
  return id ? (live.packages.get(id)?.name ?? 'removed package') : '–'
}

// shortcut: the API caps a request at 1000 entries; add a streaming export endpoint if logs need to go further back.
async function download() {
  const { data } = await api.GET('/api/v1/log', { params: { query: { limit: 1000 } } })
  const lines = (data ?? [])
    .slice()
    .reverse()
    .map((e) => `${new Date(e.ts * 1000).toISOString()}\t${e.level}\t${packageName(e.package_id)}\t${e.message}`)
  const a = document.createElement('a')
  a.href = URL.createObjectURL(new Blob([lines.join('\n') + '\n'], { type: 'text/plain' }))
  a.download = `holsdir-log-${new Date().toISOString().slice(0, 10)}.txt`
  a.click()
  URL.revokeObjectURL(a.href)
}

onMounted(() => {
  load()
  timer = setInterval(load, 5000)
})
onUnmounted(() => clearInterval(timer))
</script>

<template>
  <div class="card overflow-hidden">
    <div class="card-head gap-3">
      <span class="font-semibold">Log <span class="hidden font-normal text-muted sm:inline">· downloads, extraction and hook output</span></span>
      <div class="flex-1" />
      <button class="btn h-[30px] px-2.5" :disabled="!entries.length" @click="download"><Icon name="downloads" :size="14" />Download</button>
    </div>
    <div v-for="(e, i) in entries" :key="i" class="grid grid-cols-[auto_auto_minmax(0,1fr)] gap-x-3 gap-y-0.5 border-t md:grid-cols-[150px_60px_160px_1fr] md:gap-y-3 border-line px-5 py-2 text-[12.5px]">
      <span class="num text-faint">{{ time(e.ts) }}</span>
      <span class="font-semibold" :class="tone[e.level] ?? 'text-muted'">{{ e.level }}</span>
      <span class="truncate text-muted" :title="packageName(e.package_id)">{{ packageName(e.package_id) }}</span>
      <span class="num col-span-3 break-words whitespace-pre-wrap md:col-span-1">{{ e.message }}</span>
    </div>
    <div v-if="!entries.length" class="border-t border-line px-5 py-8 text-center text-muted">Nothing logged yet.</div>
  </div>
</template>
