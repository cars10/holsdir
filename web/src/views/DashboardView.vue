<script setup lang="ts">
// Things to act on. Live speed and totals are in the always-visible download bar, not here.
import { computed, onMounted, onUnmounted, ref } from 'vue'
import { api, type Schemas } from '../api/client'
import MidTruncate from '../components/MidTruncate.vue'
import PackageRow from '../components/PackageRow.vue'
import StagedList from '../components/StagedList.vue'
import Icon from '../components/Icon.vue'
import DiskUsage from '../components/DiskUsage.vue'
import { bytes, duration } from '../format'
import { problems } from '../packageState'
import { queueOf, swapInQueue } from '../queue'
import { useLive } from '../stores/live'
import { useBusy } from '../busy'
import { useSelection } from '../selection'
import SelectAllBox from '../components/SelectAllBox.vue'
import BulkRemove from '../components/BulkRemove.vue'

type Package = Schemas['PackageView']

const live = useLive()
const info = ref<Schemas['SystemInfo'] | null>(null)
const now = ref(Date.now() / 1000)

async function loadInfo() {
  info.value = (await api.GET('/api/v1/system')).data ?? null
}

let ticks: ReturnType<typeof setInterval>[] = []
onMounted(() => {
  loadInfo()
  ticks = [setInterval(() => (now.value = Date.now() / 1000), 1000), setInterval(loadInfo, 30_000)]
})
onUnmounted(() => ticks.forEach(clearInterval))

// --- Up next: unfinished packages in download order (live.list is sorted like the scheduler).
const queue = computed(() => queueOf(live.list))

const { busy, run } = useBusy()
// Ticked for removing several at once.
const picked = useSelection(() => queue.value)
// One key for all rows: a second move before the first is stored would swap stale priorities.
const move = (index: number, by: -1 | 1) => run('move', () => swapInQueue(queue.value, queue.value[index]!.id, queue.value[index + by]!.id))

// --- Needs attention
// What and why; the fixes are on the package itself.
const issues = computed(() =>
  live.list.flatMap((p) => {
    const out: { key: string; pkg: Package; title: string; note: string; tone: 'red' | 'amber' }[] = problems(p).map((x) => ({
      key: `${p.id}-${x.kind}`,
      pkg: p,
      title: x.title,
      note: x.kind === 'offline' ? '' : x.items.map((i) => (i.note ? `${i.name}: ${i.note}` : i.name)).join(', '),
      tone: 'red',
    }))
    if (p.staged) return out
    if (p.organize_status === 'partial') out.push({ key: `${p.id}-partial`, pkg: p, title: 'Partly unsorted', note: p.organize_note ?? 'some files not recognised', tone: 'amber' })
    // One line for all of them: a hoster's limit holds back every link of the package at once.
    const waiting = p.files.filter((f) => f.status === 'waiting')
    if (waiting.length) {
      const next = Math.min(...waiting.map((f) => f.retry_at ?? Infinity))
      const why = [...new Set(waiting.map((f) => f.error).filter(Boolean))].join(', ')
      const what = waiting.length === 1 ? waiting[0]!.name : ''
      const count = `${waiting.length} link${waiting.length === 1 ? '' : 's'} waiting`
      out.push({ key: `${p.id}-waiting`, pkg: p, title: next < Infinity ? `${count}, retry in ${duration(next - now.value)}` : count, note: [what, why].filter(Boolean).join(': '), tone: 'amber' })
    }
    return out
  }),
)

// --- Recently finished
const finished = computed(() =>
  live.list
    .filter((p) => p.finished_at)
    .sort((a, b) => b.finished_at! - a.finished_at!)
    .slice(0, 6),
)


// --- Accounts
const accountDot: Record<Schemas['AccountStatus'], string> = {
  ok: 'bg-green',
  unchecked: 'bg-faint',
  unavailable: 'bg-amber',
  expired: 'bg-red',
  invalid: 'bg-red',
}

function accountNote(a: Schemas['Account']) {
  if (!a.enabled) return 'disabled'
  if (a.status !== 'ok') return a.status_message ?? a.status
  const parts = [a.premium ? 'premium' : 'free']
  if (a.expires_at) parts.push(`${Math.max(0, Math.floor((a.expires_at - now.value) / 86400))} days left`)
  return parts.join(' · ')
}

const diskLabel: Record<string, string> = { downloads: 'Downloads', extract: 'Extract to', movies: 'Movies', series: 'Series', unsorted: 'Unsorted' }
</script>

<template>
  <div class="grid items-start gap-6 lg:grid-cols-[minmax(0,1fr)_380px]">
    <div class="flex min-w-0 flex-col gap-6">
      <!-- Links that came in while nobody was looking (Click'n'Load, the API). -->
      <StagedList v-if="live.staged.length || live.intakes.size" to="/add" />

      <!-- Up next -->
      <section class="card overflow-hidden">
        <!-- Rows' padding, so the select-all box lines up with theirs. -->
        <div class="card-head px-4 sm:px-5">
          <SelectAllBox v-if="queue.length > 1" :all="picked.all.value" :some="picked.some.value" label="Select all queued packages" @change="picked.setAll" />
          <RouterLink to="/downloads" class="flex flex-1 items-center gap-2 self-stretch hover:text-text">
            <h2>Up next</h2>
            <span class="text-muted">· {{ queue.length }} package{{ queue.length === 1 ? '' : 's' }}</span>
            <div class="flex-1" />
            <span aria-hidden="true">→</span>
          </RouterLink>
          <BulkRemove v-if="queue.length > 1 && picked.chosen.value.length" :packages="picked.chosen.value" />
        </div>
        <div v-if="queue.length" class="border-t border-line">
          <PackageRow
            v-for="(p, i) in queue"
            :key="p.id"
            :pkg="p"
            :order="{ up: i > 0 && !busy('move'), down: i < queue.length - 1 && !busy('move') }"
            :selectable="queue.length > 1"
            :selected="picked.has(p.id)"
            @move="(by) => move(i, by)"
            @update:selected="(on) => picked.set(p.id, on)"
          />
        </div>
        <p v-if="!queue.length" class="border-t border-line px-5 py-8 text-center text-muted">
          Nothing queued. <RouterLink to="/add" class="text-accent">Add links</RouterLink> or paste them anywhere.
        </p>
      </section>

      <!-- Recently finished -->
      <section class="card overflow-hidden">
        <RouterLink to="/downloads?tab=finished" class="card-head hover:text-text">
          <h2>Recently finished</h2>
          <div class="flex-1" />
          <span aria-hidden="true">→</span>
        </RouterLink>
        <div v-if="finished.length" class="border-t border-line">
          <PackageRow v-for="p in finished" :key="p.id" :pkg="p" flat />
        </div>
        <p v-if="!finished.length" class="border-t border-line px-5 py-8 text-center text-muted">Finished packages show up here.</p>
      </section>
    </div>

    <div class="flex min-w-0 flex-col gap-6">
      <!-- Needs attention: a full card only when something does. -->
      <p v-if="!issues.length" class="card flex items-center gap-2 px-5 py-3 text-muted"><Icon name="check" :size="14" class="text-green" />Nothing needs attention</p>
      <section v-else class="card overflow-hidden">
        <RouterLink to="/downloads?tab=attention" class="card-head hover:text-text">
          <h2 class="flex items-center gap-2"><Icon name="alert" :size="15" class="text-red" />Needs attention</h2>
          <span class="num inline-flex h-[20px] items-center rounded-xs bg-red/12 px-2 text-[11px] font-semibold text-red">{{ issues.length }}</span>
          <div class="flex-1" />
          <span aria-hidden="true">→</span>
        </RouterLink>
        <ul>
          <li v-for="i in issues" :key="i.key" class="border-t border-line">
            <RouterLink :to="i.tone === 'red' ? '/downloads?tab=attention' : '/downloads?tab=all'" class="block px-5 py-3 hover:bg-panel-2/60">
              <MidTruncate class="text-[12.5px] font-medium" :text="i.pkg.name" />
              <div class="text-xs" :class="i.tone === 'red' ? 'text-red' : 'text-amber'">{{ i.title }}</div>
              <div class="truncate text-xs text-muted" :title="i.note">{{ i.note }}</div>
            </RouterLink>
          </li>
        </ul>
      </section>

      <!-- System: accounts and disks, one line each. -->
      <section class="card overflow-hidden">
        <RouterLink to="/settings/accounts" class="card-head hover:text-text">
          <h2>System</h2>
          <div class="flex-1" />
          <span aria-hidden="true">→</span>
        </RouterLink>
        <ul class="border-t border-line py-1.5">
          <li v-for="a in live.accountList" :key="a.id" class="flex items-center gap-2.5 px-5 py-1.5" :title="accountNote(a)">
            <span class="size-2 shrink-0 rounded-xs" :class="a.enabled ? accountDot[a.status] : 'bg-faint'" />
            <span class="min-w-0 flex-1 truncate">
              <span class="font-medium">{{ a.service }}</span>
              <span class="text-xs text-muted"> · {{ accountNote(a) }}</span>
            </span>
            <span class="num shrink-0 text-xs" :class="a.traffic_left != null ? 'text-text' : 'text-faint'" title="Traffic left">
              {{ a.traffic_left != null ? bytes(a.traffic_left) : 'unlimited' }}
            </span>
          </li>
          <li v-if="!live.accountList.length" class="px-5 py-1.5 text-xs text-muted">
            No accounts. <RouterLink to="/settings/accounts" class="text-accent">Add one</RouterLink> for premium speed.
          </li>
        </ul>
        <!-- The data folder only matters for the setup checks, not for space planning. -->
        <ul v-if="info?.disks.length" class="border-t border-line py-1.5">
          <li v-for="d in info.disks.filter((x) => x.role !== 'data')" :key="d.role" class="px-5 py-1.5">
            <DiskUsage :disk="d" :label="diskLabel[d.role] ?? d.role" />
          </li>
        </ul>
      </section>
    </div>
  </div>
</template>
