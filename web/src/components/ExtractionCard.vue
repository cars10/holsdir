<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { useBusy } from '../busy'
import { api, errorMessage, type Schemas } from '../api/client'
import Switch from './Switch.vue'
import DiskUsage from './DiskUsage.vue'

const { busy, run } = useBusy()
const form = ref<Schemas['Settings'] | null>(null)
const passwords = ref('')
const saved = ref(false)
const error = ref<string | null>(null)
const extractor = ref<string | null | undefined>(undefined)
const disk = ref<Schemas['Disk'] | undefined>()

onMounted(async () => {
  const [s, p, sys] = await Promise.all([api.GET('/api/v1/settings'), api.GET('/api/v1/passwords'), api.GET('/api/v1/system')])
  form.value = s.data ?? null
  passwords.value = (p.data ?? []).join('\n')
  extractor.value = sys.data?.extractor ?? null
  disk.value = sys.data?.disks.find((d) => d.role === 'extract')
})

const save = () =>
  run('save', async () => {
    if (!form.value) return
    error.value = null
    const { extract, extract_cleanup, extract_max_depth, max_parallel_extractions, extract_threads, extract_priority } = form.value
    const extract_dir = form.value.extract_dir?.trim() || null
    const [s, p] = await Promise.all([
      api.PATCH('/api/v1/settings', { body: { extract, extract_dir, extract_cleanup, extract_max_depth, max_parallel_extractions, extract_threads, extract_priority } }),
      api.PUT('/api/v1/passwords', { body: passwords.value.split('\n') }),
    ])
    if (s.error || p.error) {
      error.value = errorMessage(s.error ?? p.error)
      return
    }
    form.value = s.data
    passwords.value = p.data.join('\n')
    disk.value = (await api.GET('/api/v1/system')).data?.disks.find((d) => d.role === 'extract')
    saved.value = true
    setTimeout(() => (saved.value = false), 1500)
  })

const priorityHint = {
  normal: 'shares CPU and disk equally',
  low: 'yields to downloads and other apps',
  lowest: 'only uses idle CPU and disk',
}
</script>

<template>
  <form v-if="form" class="card" @submit.prevent="save">
    <div class="px-5 pt-5 font-semibold">Extraction</div>
    <p class="px-5 pt-1 text-muted">
      Archives are extracted as soon as all their parts are downloaded, including archives inside archives.
      <span v-if="extractor === null" class="text-red">7-Zip was not found on the server — extraction is off.</span>
    </p>
    <div class="px-5 pt-5">
      <Switch v-model="form.extract" label="Extract automatically" />
    </div>
    <template v-if="form.extract">
    <div class="px-5 pt-5">
      <label class="label" for="extract-dir">Extract to <span class="font-normal text-faint">· empty = next to the downloads</span></label>
      <input id="extract-dir" v-model="form.extract_dir" class="input num" placeholder="next to the downloads" autocomplete="off" spellcheck="false" />
      <DiskUsage v-if="disk && form.extract_dir === disk.path" :disk="disk" class="mt-1" />
    </div>
    <div class="grid gap-6 p-5 sm:grid-cols-2 xl:grid-cols-5">
      <div>
        <label class="label" for="cleanup">After extraction</label>
        <select id="cleanup" v-model="form.extract_cleanup" class="input">
          <option value="delete">Delete archives</option>
          <option value="trash">Move archives to .trash</option>
          <option value="keep">Keep archives</option>
        </select>
      </div>
      <div>
        <label class="label" for="depth">Nested depth</label>
        <input id="depth" v-model.number="form.extract_max_depth" type="number" min="0" max="10" class="input num" required />
      </div>
      <div>
        <label class="label" for="par">Parallel extractions</label>
        <input id="par" v-model.number="form.max_parallel_extractions" type="number" min="1" max="8" class="input num" required />
      </div>
      <div>
        <label class="label" for="threads">Threads per extraction</label>
        <input id="threads" v-model.number="form.extract_threads" type="number" min="0" max="64" class="input num" required />
        <div class="mt-1 text-xs text-faint">0 = all cores · RAR and zip use one</div>
      </div>
      <div>
        <label class="label" for="prio">Priority</label>
        <select id="prio" v-model="form.extract_priority" class="input">
          <option value="normal">Normal</option>
          <option value="low">Low</option>
          <option value="lowest">Lowest</option>
        </select>
        <div class="mt-1 text-xs text-faint">{{ priorityHint[form.extract_priority] }}</div>
      </div>
    </div>
    <div class="px-5">
      <label class="label" for="pws">Archive passwords <span class="font-normal text-faint">· one per line</span></label>
      <textarea id="pws" v-model="passwords" class="num min-h-28 w-full resize-y rounded-md border border-line bg-panel-2 p-3 text-[12px] outline-none focus:border-accent" />
    </div>
    </template>
    <div class="flex flex-wrap items-center gap-3 p-5">
      <button class="btn btn-primary" :disabled="busy('save')">{{ busy('save') ? 'Saving…' : 'Save' }}</button>
      <span v-if="saved" class="text-green">Saved</span>
      <span v-if="error" class="text-red" role="alert">{{ error }}</span>
    </div>
  </form>
</template>
