<script setup lang="ts">
// One staged package: review and edit before it starts. Same header and settings rows as
// PackageRow, minus the progress bar.
import { computed, nextTick, ref, watch } from 'vue'
import { api, errorMessage, type Schemas } from '../api/client'
import { bytes } from '../format'
import { byHoster } from '../packageState'
import HosterIcon from './HosterIcon.vue'
import MidTruncate from './MidTruncate.vue'
import PackageHeader from './PackageHeader.vue'
import PackageSettings from './PackageSettings.vue'
import { useLive } from '../stores/live'
import Icon from './Icon.vue'
import { useBusy } from '../busy'

type Package = Schemas['PackageView']

// selectable: show the merge checkbox (only useful with more than one package).
const props = defineProps<{ pkg: Package; selected: boolean; selectable: boolean }>()
const emit = defineEmits<{ 'update:selected': [value: boolean] }>()

const live = useLive()
const error = ref<string | null>(null)
const size = computed(() => props.pkg.files.reduce((s, f) => s + (f.size ?? 0), 0))
const offline = computed(() => props.pkg.files.filter((f) => f.online === false))
const hosters = computed(() => byHoster(props.pkg))
// Collapsed by default: the summary below the name says what matters without opening it.
const open = ref(false)
const online = computed(() => {
  const n = props.pkg.files.length
  const off = offline.value.length
  const pending = props.pkg.files.filter((f) => live.checking.has(f.id)).length
  const unchecked = props.pkg.files.filter((f) => f.online == null).length
  if (pending) return { text: `checking ${n - pending}/${n}${off ? ` · ${off} offline` : ''}`, cls: off ? 'text-red' : 'text-muted', dot: 'bg-faint animate-pulse' }
  if (off) return { text: `${off}/${n} offline`, cls: 'text-red', dot: 'bg-red' }
  if (unchecked) return { text: `${n - unchecked}/${n} online · ${unchecked} not checked`, cls: 'text-muted', dot: 'bg-faint' }
  return { text: `${n}/${n} online`, cls: 'text-green', dot: 'bg-green' }
})

// One key for everything that moves or removes links or the package: they change the same
// rows, so one at a time. Settings each have their own key.
const { busy, run: act } = useBusy()
const run = (key: string, req: () => Promise<{ error?: unknown }>) =>
  act(key, async () => {
    const { error: err } = await req()
    error.value = err ? errorMessage(err) : null
  })

// --- Rename: click the name or the pencil, Enter saves, Escape cancels.
const editing = ref(false)
const nameDraft = ref('')
const nameInput = ref<HTMLInputElement | null>(null)
async function startRename() {
  nameDraft.value = props.pkg.name
  editing.value = true
  await nextTick()
  nameInput.value?.select()
}
async function rename() {
  editing.value = false
  const name = nameDraft.value.trim()
  if (name && name !== props.pkg.name) await run('name', () => api.PATCH('/api/v1/packages/{id}', { params: { path: { id: props.pkg.id } }, body: { name } }))
}

// --- Links: select some to split them off or remove them.
const picked = ref(new Set<string>())
watch(
  () => props.pkg.files.map((f) => f.id).join(),
  () => (picked.value = new Set([...picked.value].filter((id) => props.pkg.files.some((f) => f.id === id)))),
)
function pick(id: string, on: boolean) {
  const next = new Set(picked.value)
  if (on) next.add(id)
  else next.delete(id)
  picked.value = next
}

// Re-checks the links (e.g. after a hoster outage); results arrive per link through the live updates.
const checking = computed(() => props.pkg.files.some((f) => live.checking.has(f.id)))
const recheck = () => run('check', () => api.POST('/api/v1/packages/{id}/check', { params: { path: { id: props.pkg.id } } }))

const removeLinks = (ids: string[]) => run('links', () => api.POST('/api/v1/links/remove', { body: { ids } }))
const splitOff = (ids: string[], name: string) => api.POST('/api/v1/links/move', { body: { ids, new_name: name } })

const splitPicked = () =>
  run('links', async () => {
    const res = await splitOff([...picked.value], `${props.pkg.name} (2)`)
    picked.value = new Set()
    return res
  })

// The biggest hoster group stays; every other hoster gets its own package. One after another:
// each split changes the source package the next one reads from.
const splitByHoster = () =>
  run('links', async () => {
    for (const g of hosters.value.slice(1)) {
      const res = await splitOff(g.map((f) => f.id), `${props.pkg.name} (${g[0]!.hoster})`)
      if (res.error) return res
    }
    return {}
  })

const confirm = (start: boolean) => run('links', () => api.POST('/api/v1/packages/{id}/confirm', { params: { path: { id: props.pkg.id }, query: { start } } }))
const discard = () => run('links', () => api.DELETE('/api/v1/packages/{id}', { params: { path: { id: props.pkg.id }, query: { delete_files: false } } }))
const moving = computed(() => busy('links'))

function onlineDot(online: boolean | null | undefined) {
  if (online === true) return 'bg-green'
  if (online === false) return 'bg-red'
  return 'bg-faint'
}

const linkBtn = 'text-xs font-medium text-muted hover:text-text disabled:opacity-50'
</script>

<template>
  <div class="border-t border-line">
    <PackageHeader v-model:open="open" :pkg="pkg">
      <template #lead>
        <input v-if="selectable" type="checkbox" class="mt-[5px] accent-accent" :checked="selected" :aria-label="`Select ${pkg.name} for merging`" @click.stop @change="emit('update:selected', ($event.target as HTMLInputElement).checked)" />
      </template>
      <template #name>
        <input
          v-if="editing"
          ref="nameInput"
          v-model="nameDraft"
          class="input h-6 font-semibold"
          :aria-label="`New name for ${pkg.name}`"
          @keydown.enter.prevent="rename"
          @keydown.esc="editing = false"
          @blur="rename"
          @click.stop
        />
        <template v-else>
          <span class="truncate font-semibold" :title="pkg.name">{{ pkg.name }}</span>
          <button class="grid size-6 shrink-0 place-items-center rounded-md text-muted hover:bg-panel-2 hover:text-accent" title="Rename" :aria-label="`Rename ${pkg.name}`" @click.stop="startRename">
            <Icon name="edit" :size="13" />
          </button>
        </template>
      </template>
      <!-- Like the status line on Downloads: state first, then the size. One line that never
           wraps, so nothing shifts while check results come in. -->
      <div class="num mt-1 flex min-w-0 items-center gap-1 overflow-hidden text-xs whitespace-nowrap text-muted">
        <span class="inline-flex min-w-0 items-center gap-1.5 truncate font-medium" :class="online.cls"><span class="size-2 shrink-0 rounded-xs" :class="online.dot" />{{ online.text }}</span>
        <span class="shrink-0">· {{ bytes(size) }}</span>
        <template v-if="offline.length || pkg.files.some((f) => f.online == null)">
          <span class="shrink-0">·</span>
          <button class="shrink-0 font-medium underline decoration-dotted underline-offset-2 hover:text-text disabled:opacity-60" :disabled="checking || busy('check')" @click.stop="recheck">
            {{ checking ? 'Checking…' : 'Check again' }}
          </button>
        </template>
      </div>
      <template #actions>
        <button class="btn h-[30px] px-2.5" title="Add to Downloads paused" :disabled="moving" @click="confirm(false)">Add</button>
        <button class="btn h-[30px] w-[30px] px-0 sm:w-auto sm:px-2.5" :disabled="moving" :aria-label="`Start ${pkg.name}`" @click="confirm(true)"><Icon name="play" :size="13" /><span class="hidden sm:inline">Start</span></button>
        <button class="btn h-[30px] w-[30px] px-0 text-muted" :disabled="moving" :aria-label="`Discard ${pkg.name}`" title="Discard" @click="discard"><Icon name="trash" :size="14" /></button>
      </template>
    </PackageHeader>

    <!-- Collapsed: package-wide fixes stay reachable without opening it. -->
    <div v-if="!open && (hosters.length > 1 || offline.length)" class="-mt-1 flex flex-wrap items-center gap-x-4 gap-y-1 px-4 sm:px-5 pb-3 sm:pl-10">
      <button v-if="hosters.length > 1" :class="linkBtn" :disabled="moving" @click="splitByHoster">Split by hoster ({{ hosters.length }})</button>
      <button v-if="offline.length" :class="linkBtn" :disabled="moving" @click="removeLinks(offline.map((f) => f.id))">Remove {{ offline.length }} offline</button>
    </div>
    <p v-if="error" class="-mt-1 px-4 sm:px-5 pb-3 sm:pl-10 text-xs text-red" role="alert">{{ error }}</p>

    <template v-if="open">
      <PackageSettings :pkg="pkg" />

      <!-- List header: select all, and the actions that apply right now. -->
      <div class="flex min-h-[36px] flex-wrap items-center gap-x-4 gap-y-1 border-t border-line px-4 sm:px-5 sm:pl-10 text-xs">
        <label class="inline-flex items-center gap-2.5 text-muted">
          <input
            type="checkbox"
            class="accent-accent"
            :checked="picked.size === pkg.files.length"
            :indeterminate="picked.size > 0 && picked.size < pkg.files.length"
            @change="picked = ($event.target as HTMLInputElement).checked ? new Set(pkg.files.map((f) => f.id)) : new Set()"
          />
          <span v-if="picked.size" class="text-text">{{ picked.size }} of {{ pkg.files.length }} selected</span>
          <span v-else>{{ pkg.files.length }} link{{ pkg.files.length === 1 ? '' : 's' }}</span>
        </label>
        <template v-if="picked.size">
          <button :class="linkBtn" :disabled="moving || picked.size === pkg.files.length" @click="splitPicked">Split into new package</button>
          <button :class="[linkBtn, 'hover:text-red']" :disabled="moving" @click="removeLinks([...picked])">Remove</button>
        </template>
        <div class="flex-1" />
        <button v-if="hosters.length > 1" :class="linkBtn" :disabled="moving" @click="splitByHoster">Split by hoster ({{ hosters.length }})</button>
        <button v-if="offline.length" :class="linkBtn" :disabled="moving" @click="removeLinks(offline.map((f) => f.id))">Remove {{ offline.length }} offline</button>
      </div>

      <ul class="pb-1">
        <li
          v-for="f in pkg.files"
          :key="f.id"
          class="group grid cursor-pointer grid-cols-[16px_minmax(0,1fr)_auto_20px] items-center gap-x-3 border-t border-line/60 px-4 sm:px-5 py-1.5 sm:pl-10 text-[12.5px] hover:bg-panel-2"
          :class="{ 'bg-accent/5': picked.has(f.id) }"
          @click="pick(f.id, !picked.has(f.id))"
        >
          <input type="checkbox" class="accent-accent" :checked="picked.has(f.id)" :aria-label="`Select ${f.name}`" @click.stop @change="pick(f.id, ($event.target as HTMLInputElement).checked)" />
          <span class="flex min-w-0 items-center gap-2">
            <span v-if="live.checking.has(f.id)" class="size-1.5 shrink-0 animate-pulse rounded-xs bg-faint" title="checking…" />
            <span v-else class="size-1.5 shrink-0 rounded-xs" :class="onlineDot(f.online)" :title="f.online === false ? 'offline' : f.online ? 'online' : 'not checked'" />
            <HosterIcon :url="f.url" :title="f.hoster" />
            <MidTruncate class="num" :class="f.online === false ? 'text-red line-through' : ''" :text="f.name" />
            <a :href="f.url" target="_blank" rel="noopener noreferrer" class="shrink-0 rounded p-0.5 text-faint opacity-0 group-hover:opacity-100 pointer-coarse:opacity-100 hover:text-accent focus-visible:opacity-100" :title="f.url" :aria-label="`Open link for ${f.name}`" @click.stop><Icon name="external" :size="13" /></a>
          </span>
          <span class="num w-[10ch] text-right text-muted">{{ f.size != null ? bytes(f.size) : '–' }}</span>
          <button class="rounded p-0.5 text-faint opacity-0 group-hover:opacity-100 pointer-coarse:opacity-100 hover:text-red focus-visible:opacity-100" :disabled="moving" :aria-label="`Remove ${f.name}`" title="Remove link" @click.stop="removeLinks([f.id])"><Icon name="x" :size="13" /></button>
        </li>
      </ul>
    </template>
  </div>
</template>
