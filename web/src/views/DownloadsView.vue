<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { api } from '../api/client'
import { queueOf, swapInQueue } from '../queue'
import PackageRow from '../components/PackageRow.vue'
import { packageState } from '../packageState'
import { useLive } from '../stores/live'
import { useBusy } from '../busy'

const live = useLive()
const organizeDefault = ref(false)
const extractDefault = ref(false)
onMounted(async () => {
  const s = (await api.GET('/api/v1/settings')).data
  organizeDefault.value = s?.organize ?? false
  extractDefault.value = s?.extract ?? false
})
// The tab lives in ?tab= so a reload lands on the same one; replace, so tabs don't fill the history.
const route = useRoute()
const router = useRouter()
const filter = computed({
  get: () => tabs.find((t) => t.key === route.query.tab)?.key ?? 'unfinished',
  set: (tab) => router.replace({ query: tab === 'unfinished' ? {} : { tab } }),
})

const groups = computed(() => {
  // Newest first. Ids are UUIDv7 (time-ordered), so they also break ties within one second.
  const all = live.list.filter((p) => !p.staged).sort((a, b) => b.created_at - a.created_at || (a.id < b.id ? 1 : -1))
  return {
    all,
    // Still downloading (offline links don't count) or still extracting: what the server hasn't
    // moved out of .incomplete yet. In download order, so ↑/↓ match what you see.
    unfinished: queueOf(live.list).filter(
      (p) => p.files.some((f) => f.status !== 'done' && f.status !== 'offline') || p.archives.some((a) => a.status === 'pending' || a.status === 'extracting'),
    ),
    active: all.filter((p) => packageState(p).active),
    finished: all.filter((p) => p.finished_at),
    attention: all.filter((p) => ['red'].includes(packageState(p).tone)),
  }
})
const shown = computed(() => groups.value[filter.value])
const paused = computed(() => groups.value.all.filter((p) => !p.finished_at && p.files.some((f) => f.status === 'paused')))

const { busy, run } = useBusy()
// Moves a package past its neighbour in the Unfinished list. One move at a time: a second one
// before the first is stored would swap stale priorities.
const move = (i: number, by: -1 | 1) =>
  run('move', () => swapInQueue(queueOf(live.list), groups.value.unfinished[i]!.id, groups.value.unfinished[i + by]!.id))

const startAll = () => run('start', () => Promise.all(paused.value.map((p) => api.POST('/api/v1/packages/{id}/resume', { params: { path: { id: p.id } } }))))
const tabs = [
  { key: 'unfinished', label: 'Unfinished' },
  { key: 'active', label: 'Active' },
  { key: 'attention', label: 'Needs attention' },
  { key: 'finished', label: 'Finished' },
  { key: 'all', label: 'All' },
] as const
</script>

<template>
  <div class="flex flex-wrap items-center gap-2">
    <div class="flex overflow-x-auto rounded-md border border-line bg-panel p-0.5" role="tablist">
      <button
        v-for="t in tabs"
        :key="t.key"
        role="tab"
        :aria-selected="filter === t.key"
        class="focus-inset inline-flex h-[30px] shrink-0 items-center gap-1.5 rounded-[3px] px-3 font-medium transition-colors duration-100"
        :class="filter === t.key ? 'bg-panel-2 text-text shadow-[inset_0_-2px_0_var(--accent)]' : 'text-muted hover:text-text'"
        @click="filter = t.key"
      >
        {{ t.label }} <span class="num text-[11px]" :class="filter === t.key ? 'text-accent' : 'text-faint'">{{ groups[t.key].length }}</span>
      </button>
    </div>
    <div class="flex-1" />
    <button v-if="paused.length" class="btn" :disabled="busy('start')" @click="startAll">Start {{ paused.length }} paused</button>
    <RouterLink to="/add" class="btn btn-primary hidden md:inline-flex">Add links</RouterLink>
  </div>

  <div class="card overflow-hidden">
    <PackageRow
      v-for="(p, i) in shown"
      :key="p.id"
      :pkg="p"
      :organize-default="organizeDefault"
      :extract-default="extractDefault"
      :order="filter === 'unfinished' ? { up: i > 0 && !busy('move'), down: i < shown.length - 1 && !busy('move') } : undefined"
      @move="(by) => move(i, by)"
    />
    <div v-if="!shown.length" class="px-5 py-10 text-center text-muted">
      <template v-if="!live.connected">Connecting…</template>
      <template v-else-if="filter === 'unfinished'">Nothing left to download.</template>
      <template v-else-if="filter === 'all'">No downloads yet. <RouterLink to="/add" class="text-accent">Add links</RouterLink> to get started.</template>
      <template v-else>Nothing here.</template>
    </div>
  </div>
</template>
