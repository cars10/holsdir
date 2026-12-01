<script setup lang="ts">
// The staged packages, on Add links and on the dashboard: review, merge and start them.
import { computed, ref } from 'vue'
import { api, errorMessage } from '../api/client'
import StagedPackage from './StagedPackage.vue'
import Icon from './Icon.vue'
import { bytes } from '../format'
import { useLive } from '../stores/live'
import { useBusy } from '../busy'

defineProps<{ to?: string }>()

const live = useLive()
const staged = computed(() => live.staged)
const stagedSize = computed(() => staged.value.flatMap((p) => p.files).reduce((s, f) => s + (f.size ?? 0), 0))
// Adding replies at once (background): checking the links with their hosters runs on the
// server and shows up here as an intake, then as packages.
const intakes = computed(() => [...live.intakes.values()])

// Packages ticked for merging; the first one (in list order) receives the links.
const selected = ref(new Set<string>())
function select(id: string, on: boolean) {
  const next = new Set(selected.value)
  if (on) next.add(id)
  else next.delete(id)
  selected.value = next
}
const mergeable = computed(() => staged.value.filter((p) => selected.value.has(p.id)))
const mergeError = ref<string | null>(null)
const { busy, run } = useBusy()
const merge = () =>
  run('staged', async () => {
    const [target, ...rest] = mergeable.value
    if (!target) return
    const ids = rest.flatMap((p) => p.files.map((f) => f.id))
    const { error: err } = await api.POST('/api/v1/links/move', { body: { ids, package_id: target.id } })
    mergeError.value = err ? errorMessage(err) : null
    if (!err) selected.value = new Set([target.id])
  })

// start=false puts them into Downloads paused, to be started from there. All at once: each
// package is independent.
const confirmAll = (start: boolean) =>
  run('staged', () => Promise.all(staged.value.map((p) => api.POST('/api/v1/packages/{id}/confirm', { params: { path: { id: p.id }, query: { start } } }))))
</script>

<template>
  <div class="card flex flex-col">
    <div class="card-head">
      <!-- to: the title links there, filling the header up to the Merge button. -->
      <component :is="to ? 'RouterLink' : 'div'" :to="to" class="flex flex-1 items-center gap-2 self-stretch" :class="{ 'hover:text-text': to }">
        Staged <span class="font-normal text-muted">· {{ staged.length }} package{{ staged.length === 1 ? '' : 's' }}</span>
        <div class="flex-1" />
        <span v-if="to" aria-hidden="true">→</span>
      </component>
      <button v-if="mergeable.length > 1" class="btn h-[28px] px-2.5 text-xs font-medium" :disabled="busy('staged')" :title="`All links into ${mergeable[0]!.name}`" @click="merge">
        Merge {{ mergeable.length }} packages
      </button>
    </div>
    <p v-if="mergeError" class="px-5 pb-2 text-xs text-red" role="alert">{{ mergeError }}</p>
    <StagedPackage
      v-for="p in staged"
      :key="p.id"
      :pkg="p"
      :selected="selected.has(p.id)"
      :selectable="staged.length > 1"
      @update:selected="(on) => select(p.id, on)"
    />
    <!-- Links still with their hosters: listed, checked or decrypted before they're grouped.
         Below the staged packages, where its packages will appear, and as tall as a package
         row, so the list doesn't jump when it turns into packages. -->
    <div v-for="i in intakes" :key="i.id" class="flex items-start gap-3 border-t border-line px-5 py-3 text-muted" aria-live="polite">
      <span class="mt-0.5 grid size-5 shrink-0 place-items-center"><Icon name="refresh" :size="14" class="motion-safe:animate-spin" /></span>
      <div class="min-w-0 flex-1">
        <div class="flex h-6 items-center truncate text-[14px] font-semibold" :class="i.name ? 'text-text' : ''" :title="i.name ?? undefined">{{ i.name ?? (i.links ? 'New links' : 'Container') }}</div>
        <div class="mt-1 truncate text-xs">{{ i.links ? `checking ${i.links} link${i.links === 1 ? '' : 's'} with the hosters…` : 'decrypting…' }}</div>
      </div>
      <span class="h-[30px]" aria-hidden="true" />
    </div>
    <div v-if="!staged.length && !intakes.length" class="border-t border-line px-5 py-10 text-center text-muted">
      Added links are checked and grouped here for review.
    </div>
    <!-- Already there while the first links are checked, so it doesn't pop in under them. -->
    <div v-if="staged.length || intakes.length" class="flex items-center gap-3 rounded-b-md border-t border-line bg-panel-2 px-5 py-3">
      <span class="num text-muted">{{ bytes(stagedSize) }} total</span>
      <div class="flex-1" />
      <button class="btn" title="Add to Downloads paused" :disabled="busy('staged') || !staged.length" @click="confirmAll(false)">Add all</button>
      <button class="btn btn-primary" :disabled="busy('staged') || !staged.length" @click="confirmAll(true)">Start all</button>
    </div>
  </div>
</template>
