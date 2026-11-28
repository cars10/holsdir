<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { api, errorMessage, type Schemas } from '../api/client'

const form = ref<Schemas['Settings'] | null>(null)
const passwords = ref('')
const saved = ref(false)
const error = ref<string | null>(null)
const extractor = ref<string | null | undefined>(undefined)

onMounted(async () => {
  const [s, p, sys] = await Promise.all([api.GET('/api/v1/settings'), api.GET('/api/v1/passwords'), api.GET('/api/v1/system')])
  form.value = s.data ?? null
  passwords.value = (p.data ?? []).join('\n')
  extractor.value = sys.data?.extractor ?? null
})

async function save() {
  if (!form.value) return
  error.value = null
  const { extract, extract_cleanup, extract_max_depth, max_parallel_extractions } = form.value
  const extract_dir = form.value.extract_dir?.trim() || null
  const [s, p] = await Promise.all([
    api.PATCH('/api/v1/settings', { body: { extract, extract_dir, extract_cleanup, extract_max_depth, max_parallel_extractions } }),
    api.PUT('/api/v1/passwords', { body: passwords.value.split('\n') }),
  ])
  if (s.error || p.error) {
    error.value = errorMessage(s.error ?? p.error)
    return
  }
  form.value = s.data
  passwords.value = p.data.join('\n')
  saved.value = true
  setTimeout(() => (saved.value = false), 1500)
}
</script>

<template>
  <form v-if="form" class="card max-w-3xl" @submit.prevent="save">
    <div class="px-4 pt-4 font-semibold">Extraction</div>
    <p class="px-4 pt-1 text-muted">
      Archives are extracted as soon as all their parts are downloaded, including archives inside archives.
      <span v-if="extractor === null" class="text-red">7-Zip was not found on the server — extraction is off.</span>
      <span v-else-if="extractor" class="text-faint">Using <code class="num">{{ extractor }}</code>.</span>
    </p>
    <div class="px-4 pt-4">
      <label class="label" for="extract-dir">Extract to <span class="font-normal text-faint">· absolute path on the server, a folder per package is created inside; empty = next to the downloaded files</span></label>
      <input id="extract-dir" v-model="form.extract_dir" class="input num" placeholder="next to the downloads" autocomplete="off" spellcheck="false" />
    </div>
    <div class="grid gap-4 p-4 sm:grid-cols-3">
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
        <input id="depth" v-model.number="form.extract_max_depth" type="number" min="0" max="10" class="input num" />
      </div>
      <div>
        <label class="label" for="par">Parallel extractions</label>
        <input id="par" v-model.number="form.max_parallel_extractions" type="number" min="1" max="8" class="input num" />
      </div>
    </div>
    <div class="px-4">
      <label class="label" for="pws">Archive passwords <span class="font-normal text-faint">· one per line, tried in this order after the package password; successful ones move up</span></label>
      <textarea id="pws" v-model="passwords" class="num min-h-28 w-full resize-y rounded-[10px] border border-line bg-panel-2 p-3 text-[12px] outline-none focus:border-accent" />
    </div>
    <div class="flex items-center gap-3 p-4">
      <label class="flex items-center gap-2 text-muted"><input v-model="form.extract" type="checkbox" class="accent-accent" /> Extract automatically</label>
      <div class="flex-1" />
      <span v-if="saved" class="text-accent">Saved</span>
      <span v-if="error" class="text-red" role="alert">{{ error }}</span>
      <button class="btn btn-primary">Save</button>
    </div>
  </form>
</template>
