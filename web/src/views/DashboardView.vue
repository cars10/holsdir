<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { api, type Schemas } from '../api/client'
import { bytes, speed } from '../format'
import { useLive } from '../stores/live'

const live = useLive()
const info = ref<Schemas['SystemInfo'] | null>(null)

onMounted(async () => {
  const { data } = await api.GET('/api/v1/system')
  info.value = data ?? null
})

const files = computed(() => live.list.flatMap((p) => p.files))
const count = (s: Schemas['FileStatus']) => files.value.filter((f) => f.status === s).length
const doneBytes = computed(() => files.value.filter((f) => f.status === 'done').reduce((s, f) => s + (f.size ?? 0), 0))
</script>

<template>
  <section class="grid gap-4 sm:grid-cols-2 lg:grid-cols-4">
    <div class="card p-4">
      <div class="font-medium text-muted">Total speed</div>
      <div class="num mt-1.5 text-3xl font-semibold tracking-tight">{{ speed(live.totalSpeed) }}</div>
      <div class="mt-1 text-xs text-muted">{{ live.paused ? 'Queue paused' : live.connected ? 'Live' : 'Connecting…' }}</div>
    </div>
    <div class="card p-4">
      <div class="font-medium text-muted">Queue</div>
      <div class="num mt-1.5 text-3xl font-semibold tracking-tight">{{ count('downloading') }} <span class="text-sm font-medium text-muted">active</span></div>
      <div class="mt-1 text-xs text-muted">
        <span class="num">{{ count('queued') }}</span> queued · <span class="num text-amber">{{ count('waiting') }}</span> waiting ·
        <span class="num text-red">{{ count('failed') + count('offline') }}</span> failed
      </div>
    </div>
    <div class="card p-4">
      <div class="font-medium text-muted">Downloaded</div>
      <div class="num mt-1.5 text-3xl font-semibold tracking-tight">{{ bytes(doneBytes) }}</div>
      <div class="mt-1 text-xs text-muted"><span class="num">{{ count('done') }}</span> files in the list</div>
    </div>
    <div class="card p-4">
      <div class="font-medium text-muted">Server</div>
      <div class="num mt-1.5 text-3xl font-semibold tracking-tight">{{ info?.version ?? '–' }}</div>
      <div class="mt-1 text-xs text-muted">holsdir version</div>
    </div>
  </section>
</template>
