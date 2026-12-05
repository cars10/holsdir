<script setup lang="ts">
import { computed, ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { api } from '../api/client'
import { queueOf, swapInQueue } from '../queue'
import PackageRow from '../components/PackageRow.vue'
import { packageState } from '../packageState'
import { useLive } from '../stores/live'
import { useBusy } from '../busy'
import { useSwipe } from '../swipe'
import { useSelection } from '../selection'
import SelectAllBox from '../components/SelectAllBox.vue'
import BulkRemove from '../components/BulkRemove.vue'

const live = useLive()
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
    // finished yet. In download order, so ↑/↓ match what you see.
    unfinished: queueOf(live.list).filter(
      (p) => p.files.some((f) => f.status !== 'done' && f.status !== 'offline') || p.archives.some((a) => a.status === 'pending' || a.status === 'extracting' || a.status === 'organizing'),
    ),
    active: all.filter((p) => packageState(p).active),
    finished: all.filter((p) => p.finished_at),
    attention: all.filter((p) => ['red'].includes(packageState(p).tone)),
  }
})
const shown = computed(() => groups.value[filter.value])
const paused = computed(() => groups.value.all.filter((p) => !p.finished_at && p.files.some((f) => f.status === 'paused')))

// Ticked for removing several at once; only what the current tab shows counts.
const picked = useSelection(() => shown.value)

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

const strip = ref<HTMLElement | null>(null)
const pane = ref<HTMLElement | null>(null)
useSwipe({ strip, pane, keys: tabs.map((t) => t.key), current: () => filter.value, go: (key) => (filter.value = key as typeof filter.value) })
</script>

<template>
  <div class="flex flex-wrap items-center gap-2">
    <div ref="strip" class="no-scrollbar flex max-w-full overflow-x-auto rounded-md border border-line bg-panel p-0.5" role="tablist">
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

  <div ref="pane" class="card overflow-hidden">
    <!-- Select several to remove them at once. Rows' padding, so the box lines up with theirs. -->
    <div v-if="shown.length > 1" class="card-head px-4 sm:px-5">
      <SelectAllBox :all="picked.all.value" :some="picked.some.value" label="Select all packages in this tab" @change="picked.setAll" />
      <span class="flex-1 truncate">
        <template v-if="picked.chosen.value.length">{{ picked.chosen.value.length }} of {{ shown.length }} selected</template>
        <template v-else>{{ shown.length }} packages</template>
      </span>
      <BulkRemove v-if="picked.chosen.value.length" :packages="picked.chosen.value" />
    </div>
    <PackageRow
      v-for="(p, i) in shown"
      :key="p.id"
      :pkg="p"
      :order="filter === 'unfinished' ? { up: i > 0 && !busy('move'), down: i < shown.length - 1 && !busy('move') } : undefined"
      :selectable="shown.length > 1"
      :selected="picked.has(p.id)"
      @move="(by) => move(i, by)"
      @update:selected="(on) => picked.set(p.id, on)"
    />
    <div v-if="!shown.length" class="px-5 py-10 text-center text-muted">
      <template v-if="!live.connected">Connecting…</template>
      <template v-else-if="filter === 'unfinished'">Nothing left to download.</template>
      <template v-else-if="filter === 'all'">No downloads yet. <RouterLink to="/add" class="text-accent">Add links</RouterLink> to get started.</template>
      <template v-else>Nothing here.</template>
    </div>
  </div>
</template>
