<script setup lang="ts">
// Things to act on. Live speed and totals are in the always-visible download bar, not here.
import { computed, onMounted, onUnmounted, ref } from 'vue'
import { api, errorMessage, type Schemas } from '../api/client'
import HosterIcon from '../components/HosterIcon.vue'
import MidTruncate from '../components/MidTruncate.vue'
import PackageRow from '../components/PackageRow.vue'
import StagedList from '../components/StagedList.vue'
import Icon from '../components/Icon.vue'
import DiskUsage from '../components/DiskUsage.vue'
import { bytes, duration } from '../format'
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
interface Issue {
  key: string
  pkg: Package
  title: string
  note: string
  tone: 'red' | 'amber'
  kind: 'password' | 'extract' | 'failed' | 'offline' | 'waiting' | 'organize'
  url?: string
}

const issues = computed<Issue[]>(() => {
  const out: Issue[] = []
  for (const p of live.list) {
    if (p.staged) continue
    if (p.organize_status === 'failed' || p.organize_status === 'partial')
      out.push({
        key: `org-${p.id}`,
        pkg: p,
        title: p.name,
        note: p.organize_note ?? (p.organize_status === 'failed' ? 'organizing failed' : 'some files not recognised'),
        tone: p.organize_status === 'failed' ? 'red' : 'amber',
        kind: 'organize',
      })
    for (const a of p.archives) {
      if (a.status === 'needs_password') out.push({ key: a.id, pkg: p, title: a.first_part, note: 'needs a password', tone: 'red', kind: 'password' })
      if (a.status === 'failed') out.push({ key: a.id, pkg: p, title: a.first_part, note: a.error ?? 'extraction failed', tone: 'red', kind: 'extract' })
    }
    for (const f of p.files) {
      if (f.status === 'failed') out.push({ key: f.id, pkg: p, title: f.name, note: f.error ?? 'failed', tone: 'red', kind: 'failed', url: f.url })
      if (f.status === 'offline') out.push({ key: f.id, pkg: p, title: f.name, note: 'link is offline', tone: 'red', kind: 'offline', url: f.url })
      if (f.status === 'waiting')
        out.push({
          key: f.id,
          pkg: p,
          title: f.name,
          note: `${f.retry_at ? `retry in ${duration(f.retry_at - now.value)}` : 'waiting'}${f.error ? ` · ${f.error}` : ''}`,
          tone: 'amber',
          kind: 'waiting',
          url: f.url,
        })
    }
  }
  return out
})

const passwords = ref<Record<string, string>>({})
const issueError = ref<Record<string, string>>({})

const retryExtract = (i: Issue) =>
  run(i.key, async () => {
    const { error } = await api.POST('/api/v1/packages/{id}/extract', {
      params: { path: { id: i.pkg.id } },
      body: { password: passwords.value[i.key] || null },
    })
    issueError.value[i.key] = error ? errorMessage(error) : ''
    if (!error) passwords.value[i.key] = ''
  })

const organizeAgain = (i: Issue) =>
  run(i.key, async () => {
    const { error } = await api.POST('/api/v1/packages/{id}/organize', { params: { path: { id: i.pkg.id } } })
    issueError.value[i.key] = error ? errorMessage(error) : ''
  })

const retryFiles = (i: Issue) => run(i.key, () => api.POST('/api/v1/packages/{id}/resume', { params: { path: { id: i.pkg.id } } }))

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
          <li v-for="i in issues" :key="i.key" class="border-t border-line px-5 py-3">
            <div class="flex items-center gap-2">
              <HosterIcon v-if="i.url" :url="i.url" />
              <Icon v-else name="archive" :size="14" class="shrink-0 text-violet" />
              <MidTruncate class="num flex-1 text-[12.5px]" :text="i.title" />
              <a v-if="i.url" :href="i.url" target="_blank" rel="noopener noreferrer" class="shrink-0 text-faint hover:text-accent" :aria-label="`Open link for ${i.title}`"><Icon name="external" :size="13" /></a>
              <button v-if="i.kind === 'failed' || i.kind === 'extract'" class="btn h-[24px] px-2 text-xs" :disabled="busy(i.key)" @click="i.kind === 'failed' ? retryFiles(i) : retryExtract(i)">Retry</button>
              <button v-if="i.kind === 'organize' && i.tone === 'red'" class="btn h-[24px] px-2 text-xs" :disabled="busy(i.key)" @click="organizeAgain(i)">Retry</button>
            </div>
            <div class="truncate pl-[22px] text-xs" :class="i.tone === 'red' ? 'text-red' : 'text-amber'" :title="`${i.note} · ${i.pkg.name}`">{{ i.note }} <span class="text-faint">· {{ i.pkg.name }}</span></div>
            <form v-if="i.kind === 'password'" class="mt-2 flex gap-2 pl-[22px]" @submit.prevent="retryExtract(i)">
              <input v-model="passwords[i.key]" class="input num h-[28px] flex-1" placeholder="archive password" autocomplete="off" :aria-label="`Password for ${i.title}`" />
              <button class="btn h-[28px] px-2.5 text-xs" :disabled="busy(i.key)">Extract</button>
            </form>
            <p v-if="issueError[i.key]" class="pl-[22px] text-xs text-red" role="alert">{{ issueError[i.key] }}</p>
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
