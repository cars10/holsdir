<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { api, type Schemas } from '../api/client'
import { duration } from '../format'
import { useLive } from '../stores/live'
import FolderStatus from './FolderStatus.vue'
import HosterIcon from './HosterIcon.vue'
import MidTruncate from './MidTruncate.vue'
import Icon from './Icon.vue'

// What holsdir runs with: the setup summary and Settings → System. Accounts come from the
// live store, so the parent must have the WebSocket connected.
const live = useLive()
const system = ref<Schemas['SystemInfo'] | null>(null)
const settings = ref<Schemas['Settings'] | null>(null)
const services = ref<Schemas['ServiceInfo'][]>([])
const service = (id: string) => services.value.find((x) => x.id === id)

onMounted(async () => {
  const [sys, s, svc] = await Promise.all([api.GET('/api/v1/system'), api.GET('/api/v1/settings'), api.GET('/api/v1/services')])
  system.value = sys.data ?? null
  settings.value = s.data ?? null
  services.value = svc.data ?? []
})

const features = computed(() => [
  { label: 'Extraction', on: !!settings.value?.extract && !!system.value?.extractor, note: settings.value?.extract && !system.value?.extractor ? '7-Zip not found' : '' },
  { label: 'Organize', on: !!settings.value?.organize, note: '' },
])
const tools = computed(() => [
  { label: '7-Zip', path: system.value?.extractor, version: system.value?.extractor_version, missing: 'not found, extraction is off' },
  { label: 'MediaInfo', path: system.value?.mediainfo, version: system.value?.mediainfo_version, missing: 'not found, quality tags come from release names' },
])

const roleLabel: Record<string, string> = { data: 'Data', downloads: 'Downloads', extract: 'Extraction', movies: 'Movies', series: 'Series', unsorted: 'Unsorted' }
</script>

<template>
  <div v-if="system && settings" class="card">
    <div class="flex items-start gap-4 border-b border-line px-5 py-3">
      <span class="w-28 shrink-0 text-muted">Version</span>
      <span class="num">holsdir {{ system.version }} <span class="text-muted">· up {{ duration(system.uptime_secs) }} ·</span> <a href="https://holsdir.dev" target="_blank" rel="noopener noreferrer" class="text-accent hover:underline">holsdir.dev</a></span>
    </div>
    <div class="flex items-start gap-4 border-b border-line px-5 py-3">
      <span class="w-28 shrink-0 text-muted">Accounts</span>
      <ul v-if="live.accountList.length" class="flex min-w-0 flex-col gap-1">
        <li v-for="a in live.accountList" :key="a.id" class="flex items-center gap-2">
          <HosterIcon v-if="service(a.service)?.site" :url="service(a.service)!.site!" />
          <span class="font-medium">{{ service(a.service)?.name ?? a.service }}</span>
          <span v-if="a.login" class="truncate text-muted" :title="a.login">{{ a.login }}</span>
        </li>
      </ul>
      <span v-else class="text-muted">None (free mode)</span>
    </div>
    <div v-for="d in system.disks" :key="d.role" class="flex items-start gap-4 border-b border-line px-5 py-3">
      <span class="w-28 shrink-0 text-muted">{{ roleLabel[d.role] ?? d.role }}</span>
      <div class="min-w-0 flex-1">
        <MidTruncate class="num" :text="d.path" />
        <FolderStatus :disk="d" detailed />
      </div>
    </div>
    <div v-for="f in features" :key="f.label" class="flex items-center gap-4 border-b border-line px-5 py-3">
      <span class="w-28 shrink-0 text-muted">{{ f.label }}</span>
      <Icon :name="f.on ? 'check' : 'x'" :size="16" :class="f.on ? 'text-green' : 'text-faint'" />
      <!-- Text, since Icon drops an aria-label. -->
      <span class="sr-only">{{ f.on ? 'on' : 'off' }}</span>
      <span v-if="f.note" class="text-red">{{ f.note }}</span>
    </div>
    <div v-for="t in tools" :key="t.label" class="flex items-start gap-4 border-b border-line px-5 py-3 last:border-b-0">
      <span class="w-28 shrink-0 text-muted">{{ t.label }}</span>
      <template v-if="t.path">
        <span v-if="t.version" class="num shrink-0">{{ t.version }}</span>
        <MidTruncate class="num text-muted" :text="t.path" />
      </template>
      <span v-else class="text-amber">{{ t.missing }}</span>
    </div>
  </div>
</template>
