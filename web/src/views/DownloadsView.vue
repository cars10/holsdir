<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { api } from '../api/client'
import PackageRow from '../components/PackageRow.vue'
import { packageState } from '../packageState'
import { useLive } from '../stores/live'

const live = useLive()
const organizeDefault = ref(false)
onMounted(async () => (organizeDefault.value = (await api.GET('/api/v1/settings')).data?.organize ?? false))
const filter = ref<'all' | 'active' | 'finished' | 'attention'>('all')

const groups = computed(() => {
  const all = live.list.filter((p) => !p.staged)
  return {
    all,
    active: all.filter((p) => packageState(p).active),
    finished: all.filter((p) => p.finished_at),
    attention: all.filter((p) => ['red'].includes(packageState(p).tone)),
  }
})
const shown = computed(() => groups.value[filter.value])
const paused = computed(() => groups.value.all.filter((p) => !p.finished_at && p.files.some((f) => f.status === 'paused')))

async function startAll() {
  for (const p of paused.value) await api.POST('/api/v1/packages/{id}/resume', { params: { path: { id: p.id } } })
}
const tabs = [
  { key: 'all', label: 'All' },
  { key: 'active', label: 'Active' },
  { key: 'attention', label: 'Needs attention' },
  { key: 'finished', label: 'Finished' },
] as const
</script>

<template>
  <div class="flex flex-wrap items-center gap-2">
    <button
      v-for="t in tabs"
      :key="t.key"
      class="inline-flex h-[30px] items-center gap-1.5 rounded-md border px-3 font-medium transition-colors"
      :class="filter === t.key ? 'border-accent/50 bg-accent/10 text-accent' : 'border-line bg-panel text-muted hover:text-text'"
      @click="filter = t.key"
    >
      {{ t.label }} <span class="num text-[11px] text-faint">{{ groups[t.key].length }}</span>
    </button>
    <div class="flex-1" />
    <button v-if="paused.length" class="btn" @click="startAll">Start {{ paused.length }} paused</button>
    <RouterLink to="/add" class="btn btn-primary hidden md:inline-flex">Add links</RouterLink>
  </div>

  <div class="card overflow-hidden">
    <div class="hidden h-[38px] grid-cols-[minmax(0,1fr)_170px_200px_160px_90px_70px_120px] items-center gap-4 border-b border-line bg-panel-2 px-4 caps md:grid">
      <span class="pl-6">Package</span><span>Status</span><span>Progress</span><span class="text-right">Size</span><span class="text-right">Speed</span><span class="text-right">ETA</span><span />
    </div>
    <PackageRow v-for="p in shown" :key="p.id" :pkg="p" :organize-default="organizeDefault" />
    <div v-if="!shown.length" class="px-4 py-10 text-center text-muted">
      <template v-if="!live.connected">Connecting…</template>
      <template v-else-if="filter === 'all'">No downloads yet. <RouterLink to="/add" class="text-accent">Add links</RouterLink> to get started.</template>
      <template v-else>Nothing here.</template>
    </div>
  </div>
</template>
