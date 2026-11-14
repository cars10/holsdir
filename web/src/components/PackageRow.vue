<script setup lang="ts">
import { computed, ref } from 'vue'
import { api, errorMessage, type Schemas } from '../api/client'
import { bytes, duration, speed } from '../format'
import { barClass, packageState, toneClass, type Tone } from '../packageState'
import { useLive } from '../stores/live'
import Icon from './Icon.vue'

const props = defineProps<{ pkg: Schemas['PackageView'] }>()
const live = useLive()
const open = ref(false)
const confirmRemove = ref(false)

const state = computed(() => packageState(props.pkg))
const total = computed(() => props.pkg.files.reduce((s, f) => s + (f.size ?? 0), 0))
const done = computed(() => props.pkg.files.reduce((s, f) => s + live.fileDone(f), 0))
const rate = computed(() => props.pkg.files.reduce((s, f) => s + (live.progress.get(f.id)?.speed ?? 0), 0))
const pct = computed(() => (total.value ? Math.min(100, (done.value / total.value) * 100) : 0))
const eta = computed(() => (rate.value ? (total.value - done.value) / rate.value : null))
const sizeKnown = computed(() => props.pkg.files.every((f) => f.size != null))
const canToggle = computed(() => !props.pkg.finished_at && props.pkg.files.some((f) => !['done', 'offline'].includes(f.status)))
const blocked = computed(() => props.pkg.archives.filter((a) => a.status === 'failed' || a.status === 'needs_password'))
const password = ref('')
const retryError = ref<string | null>(null)

async function retry() {
  retryError.value = null
  const { error } = await api.POST('/api/v1/packages/{id}/extract', {
    params: { path: { id: props.pkg.id } },
    body: { password: password.value || null },
  })
  if (error) retryError.value = errorMessage(error)
  else password.value = ''
}

const archiveTone: Record<Schemas['ArchiveStatus'], Tone> = {
  pending: 'gray',
  extracting: 'violet',
  done: 'green',
  failed: 'red',
  needs_password: 'red',
}

const fileTone: Record<Schemas['FileStatus'], Tone> = {
  queued: 'gray',
  downloading: 'blue',
  waiting: 'amber',
  paused: 'gray',
  done: 'green',
  offline: 'red',
  failed: 'red',
}

function filePct(f: Schemas['FileView']) {
  return f.size ? Math.min(100, (live.fileDone(f) / f.size) * 100) : 0
}

function fileNote(f: Schemas['FileView']) {
  const p = live.progress.get(f.id)
  const via = f.route ? ` · via ${f.route}` : ''
  if (f.status === 'downloading' && p) return `${p.connections} conn · ${speed(p.speed)}${via}`
  if (f.status === 'waiting' && f.retry_at) return `retry in ${duration(f.retry_at - Date.now() / 1000)} · ${f.error ?? ''}`
  if (f.error) return f.error
  return f.status
}

async function toggle() {
  const path = state.value.active ? '/api/v1/packages/{id}/pause' : '/api/v1/packages/{id}/resume'
  await api.POST(path, { params: { path: { id: props.pkg.id } } })
}

async function remove() {
  if (!confirmRemove.value) {
    confirmRemove.value = true
    setTimeout(() => (confirmRemove.value = false), 3000)
    return
  }
  await api.DELETE('/api/v1/packages/{id}', { params: { path: { id: props.pkg.id }, query: { delete_files: false } } })
}
</script>

<template>
  <div class="border-b border-line last:border-b-0">
    <div class="grid grid-cols-[1fr_auto] items-center gap-x-4 gap-y-2 px-4 py-3 md:grid-cols-[minmax(0,1fr)_150px_180px_160px_90px_70px_120px]">
      <button class="flex min-w-0 items-center gap-2 text-left" :aria-expanded="open" @click="open = !open">
        <svg class="size-3.5 shrink-0 text-faint transition-transform" :class="{ 'rotate-90': open }" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4"><path d="M9 6l6 6-6 6" /></svg>
        <span class="min-w-0">
          <span class="block truncate font-semibold">{{ pkg.name }}</span>
          <span class="block truncate text-xs text-muted">{{ pkg.files.length }} file{{ pkg.files.length === 1 ? '' : 's' }} · {{ pkg.dir_name }}</span>
        </span>
      </button>
      <span class="inline-flex h-[22px] w-fit items-center gap-1.5 rounded-full px-2 text-[11.5px] font-semibold whitespace-nowrap md:order-none" :class="toneClass[state.tone]">
        <span class="size-1.5 rounded-full bg-current" />{{ state.label }}
      </span>
      <div class="col-span-2 md:col-span-1">
        <div class="h-1.5 overflow-hidden rounded-full bg-line"><div class="h-full rounded-full transition-[width] duration-500" :class="barClass[state.tone]" :style="{ width: `${pct}%` }" /></div>
        <div class="num mt-1 text-[11px] text-muted">{{ sizeKnown ? `${pct.toFixed(0)}%` : '…' }}</div>
      </div>
      <span class="num hidden text-right whitespace-nowrap md:block">{{ sizeKnown ? `${bytes(done)} / ${bytes(total)}` : bytes(done) }}</span>
      <span class="num hidden text-right md:block">{{ speed(rate) }}</span>
      <span class="num hidden text-right text-muted md:block">{{ duration(eta) }}</span>
      <div class="col-span-2 flex justify-end gap-1.5 md:col-span-1">
        <button v-if="canToggle" class="btn h-[30px] px-2.5" @click="toggle">{{ state.active ? 'Pause' : 'Resume' }}</button>
        <button class="btn h-[30px] px-2" :class="confirmRemove ? 'border-red text-red' : 'text-muted'" :aria-label="`Remove ${pkg.name}`" @click="remove">
          <Icon name="trash" :size="14" /><span v-if="confirmRemove" class="text-xs">Remove?</span>
        </button>
      </div>
    </div>
    <form v-if="blocked.length" class="flex flex-wrap items-center gap-2 border-t border-line bg-red/5 px-4 py-2.5 pl-10" @submit.prevent="retry">
      <span class="text-xs text-red">{{ blocked[0]?.error }}</span>
      <div class="flex-1" />
      <input v-model="password" class="input num h-[30px] w-48" placeholder="archive password" autocomplete="off" />
      <button class="btn h-[30px] px-2.5">Retry extraction</button>
      <span v-if="retryError" class="w-full text-xs text-red">{{ retryError }}</span>
    </form>
    <ul v-if="open && pkg.archives.length" class="border-t border-line bg-panel-2">
      <li v-for="a in pkg.archives" :key="a.id" class="grid grid-cols-[1fr_auto] items-center gap-x-4 gap-y-1 px-4 py-2 pl-10 text-[12.5px] md:grid-cols-[minmax(0,1fr)_200px_110px]">
        <div class="min-w-0">
          <div class="num truncate">{{ '↳ '.repeat(a.depth) }}{{ a.first_part }}</div>
          <div class="truncate text-xs" :class="a.error ? 'text-red' : 'text-muted'">{{ a.error ?? (a.status === 'extracting' ? 'extracting' : a.status) }}</div>
        </div>
        <div class="col-span-2 h-1.5 overflow-hidden rounded-full bg-line md:col-span-1">
          <div class="h-full rounded-full" :class="barClass[archiveTone[a.status]]" :style="{ width: `${a.status === 'done' ? 100 : (live.archiveProgress.get(a.id) ?? 0)}%` }" />
        </div>
        <span class="hidden text-right text-xs text-muted md:block">archive</span>
      </li>
    </ul>
    <ul v-if="open" class="bg-panel-2">
      <li v-for="f in pkg.files" :key="f.id" class="grid grid-cols-[1fr_auto] items-center gap-x-4 gap-y-1 border-t border-line px-4 py-2.5 pl-10 text-[12.5px] md:grid-cols-[minmax(0,1fr)_200px_110px]">
        <div class="min-w-0">
          <div class="num truncate">{{ f.name }}</div>
          <div class="truncate text-xs" :class="f.error && f.status !== 'downloading' ? 'text-red' : 'text-muted'">{{ fileNote(f) }}</div>
        </div>
        <div class="col-span-2 h-1.5 overflow-hidden rounded-full bg-line md:col-span-1">
          <div class="h-full rounded-full" :class="barClass[fileTone[f.status]]" :style="{ width: `${filePct(f)}%` }" />
        </div>
        <span class="num hidden text-right text-muted md:block">{{ f.size != null ? bytes(f.size) : '–' }}</span>
      </li>
    </ul>
  </div>
</template>
