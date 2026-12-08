<script setup lang="ts">
// A failed extraction or organize run: what and why, and the buttons that fix it (full width on
// phones). Shown under the package's row, open or not. Missing files are PackageRow's.
import { computed, ref } from 'vue'
import { api, errorMessage, type Schemas } from '../api/client'
import { useBusy } from '../busy'
import { problems, type Problem } from '../packageState'
import Icon from './Icon.vue'
import MidTruncate from './MidTruncate.vue'

const props = defineProps<{ pkg: Schemas['PackageView'] }>()
// One key: everything here changes the same package.
const { busy, run } = useBusy()
const list = computed(() => problems(props.pkg).filter((x) => x.kind !== 'offline' && x.kind !== 'failed'))
const error = ref<string | null>(null)
const password = ref('')
const canFinish = computed(
  () =>
    !props.pkg.finished_at &&
    // With files missing, PackageRow has the button.
    props.pkg.files.every((f) => f.status === 'done') &&
    !props.pkg.archives.some((a) => ['pending', 'extracting', 'organizing'].includes(a.status)),
)
const has = (kind: Problem['kind']) => list.value.find((x) => x.kind === kind)

/** Runs the request; returns whether it worked. */
async function send(request: () => Promise<{ error?: unknown }>) {
  let ok = false
  await run('fix', async () => {
    error.value = null
    const res = await request()
    ok = !res.error
    if (res.error) error.value = errorMessage(res.error)
  })
  return ok
}

const id = () => ({ params: { path: { id: props.pkg.id } } })
const finish = () => send(() => api.POST('/api/v1/packages/{id}/finish', id()))
const organize = () => send(() => api.POST('/api/v1/packages/{id}/organize', id()))
async function extract() {
  if (await send(() => api.POST('/api/v1/packages/{id}/extract', { ...id(), body: { password: password.value || null } }))) password.value = ''
}
// Phones: full width and tall enough for a thumb.
const action = 'btn h-10 w-full px-3 text-[13px] sm:h-8 sm:w-auto'
</script>

<template>
  <div v-if="list.length" class="border-t border-line pkg-pad pt-3 pb-4 text-[13px]">
    <div class="flex max-w-2xl flex-col gap-4">
      <section v-for="x in list" :key="x.kind" class="flex flex-col gap-2">
        <div class="flex gap-2">
          <Icon name="alert" :size="14" class="mt-[3px] text-red" />
          <div class="min-w-0">
            <div class="font-semibold text-red">{{ x.title }}</div>
            <p class="text-muted">{{ x.hint }}</p>
          </div>
        </div>
        <ul class="divide-y divide-line rounded-md border border-line bg-panel-2">
          <li v-for="i in x.items" :key="i.id" class="px-3 py-2">
            <!-- Organizing: a sentence, not a file name. -->
            <p v-if="x.kind === 'organize'" class="break-words">{{ i.name }}</p>
            <MidTruncate v-else class="num" :text="i.name" />
            <p v-if="i.note" class="text-xs break-words text-muted">{{ i.note }}</p>
          </li>
        </ul>
        <form v-if="x.kind === 'password'" class="flex flex-col gap-2 sm:flex-row" @submit.prevent="extract">
          <input v-model="password" class="input num h-10 text-base sm:h-8 sm:w-64 sm:text-[13px]" required placeholder="Archive password" autocomplete="off" :aria-label="`Archive password for ${pkg.name}`" />
          <button :class="action" class="btn-primary" :disabled="busy('fix')">Extract</button>
        </form>
      </section>
      <div class="flex flex-col gap-2 empty:hidden sm:flex-row sm:flex-wrap">
        <button v-if="has('extract')" :class="action" :disabled="busy('fix')" @click="extract">Retry extraction</button>
        <button v-if="has('organize')" :class="action" :disabled="busy('fix')" @click="organize">Organize again</button>
        <button v-if="canFinish" :class="action" :disabled="busy('fix')" title="Keeps what is there. Single links can't be fixed afterwards." @click="finish">Finish without extracting</button>
      </div>
      <p v-if="error" class="text-red" role="alert">{{ error }}</p>
    </div>
  </div>
</template>
