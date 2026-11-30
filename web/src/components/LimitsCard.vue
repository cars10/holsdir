<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { useBusy } from '../busy'
import { api, errorMessage, type Schemas } from '../api/client'
import DiskUsage from './DiskUsage.vue'
import Switch from './Switch.vue'

const { busy, run } = useBusy()
const form = ref<Schemas['Settings'] | null>(null)
const saved = ref(false)
const error = ref<string | null>(null)
const disk = ref<Schemas['Disk'] | undefined>()
const loadDisk = async () => (disk.value = (await api.GET('/api/v1/system')).data?.disks.find((d) => d.role === 'downloads'))

onMounted(async () => {
  const { data } = await api.GET('/api/v1/settings')
  form.value = data ?? null
  loadDisk()
})

const save = () =>
  run('save', async () => {
    if (!form.value) return
    error.value = null
    const { max_parallel_downloads, max_conns_per_file, speed_limit_kib, max_retries, auto_confirm } = form.value
    const download_dir = form.value.download_dir?.trim() || null
    const { data, error: err } = await api.PATCH('/api/v1/settings', {
      body: { download_dir, max_parallel_downloads, max_conns_per_file, speed_limit_kib, max_retries, auto_confirm },
    })
    if (err) {
      error.value = errorMessage(err)
      return
    }
    form.value = data
    loadDisk()
    saved.value = true
    setTimeout(() => (saved.value = false), 1500)
  })

const fields = [
  { key: 'max_parallel_downloads', label: 'Parallel downloads', hint: '1–64' },
  { key: 'max_conns_per_file', label: 'Connections per file', hint: '1–32, hosters may lower it' },
  { key: 'speed_limit_kib', label: 'Speed limit (KiB/s)', hint: '0 = unlimited' },
  { key: 'max_retries', label: 'Retries', hint: 'for server errors; network errors retry forever' },
] as const
</script>

<template>
  <form v-if="form" class="card" @submit.prevent="save">
    <div class="px-5 pt-5 font-semibold">Downloads</div>
    <p class="px-5 pt-1 text-muted">Changes apply immediately, also to running downloads.</p>
    <div class="px-5 pt-5">
      <label class="label" for="download-dir">Download folder <span class="font-normal text-faint">· make sure to mount your volume to this path, e.g. path/to/my/local/dir:{{form.download_dir?.trim()}}</span></label>
      <input id="download-dir" v-model="form.download_dir" class="input num" placeholder="/opt/downloads" autocomplete="off" spellcheck="false" />
      <DiskUsage v-if="disk && (form.download_dir?.trim() || disk.path) === disk.path" :disk="disk" class="mt-1" />
    </div>
    <div class="grid gap-6 p-5 sm:grid-cols-2 xl:grid-cols-4">
      <div v-for="f in fields" :key="f.key">
        <label class="label" :for="f.key">{{ f.label }}</label>
        <input :id="f.key" v-model.number="form[f.key]" type="number" min="0" class="input num" />
        <div class="mt-1 text-xs text-faint">{{ f.hint }}</div>
      </div>
    </div>
    <div class="flex flex-col gap-2 px-5 pb-5 text-muted">
      <Switch v-model="form.auto_confirm" label="Start added links immediately (skip review)" />
    </div>
    <div class="flex flex-wrap items-center gap-3 px-5 pb-5">
      <button class="btn btn-primary" :disabled="busy('save')">{{ busy('save') ? 'Saving…' : 'Save' }}</button>
      <span v-if="saved" class="text-green">Saved</span>
      <span v-if="error" class="text-red" role="alert">{{ error }}</span>
    </div>
  </form>
</template>
