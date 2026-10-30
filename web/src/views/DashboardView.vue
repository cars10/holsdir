<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { api, type Schemas } from '../api/client'

const info = ref<Schemas['SystemInfo'] | null>(null)

onMounted(async () => {
  const { data } = await api.GET('/api/v1/system')
  info.value = data ?? null
})

function uptime(secs: number) {
  const h = Math.floor(secs / 3600)
  const m = Math.floor((secs % 3600) / 60)
  return h ? `${h}h ${m}m` : `${m}m ${secs % 60}s`
}
</script>

<template>
  <section class="grid gap-4 sm:grid-cols-2 lg:grid-cols-4">
    <div class="card p-4">
      <div class="font-medium text-muted">Version</div>
      <div class="num mt-1.5 text-3xl font-semibold tracking-tight">{{ info?.version ?? '–' }}</div>
    </div>
    <div class="card p-4">
      <div class="font-medium text-muted">Uptime</div>
      <div class="num mt-1.5 text-3xl font-semibold tracking-tight">{{ info ? uptime(info.uptime_secs) : '–' }}</div>
    </div>
  </section>
  <div class="card p-6 text-muted">
    Downloads, live throughput and accounts arrive with the download engine (M1) and hoster plugins (M2).
  </div>
</template>
