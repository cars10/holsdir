<script setup lang="ts">
// One staged package on the Add links page: review and edit before it starts.
import { computed, nextTick, ref, watch } from 'vue'
import { api, errorMessage, type Schemas } from '../api/client'
import { bytes } from '../format'
import HosterIcon from './HosterIcon.vue'
import { useLive } from '../stores/live'
import Icon from './Icon.vue'
import { useBusy } from '../busy'

type Package = Schemas['PackageView']

// selectable: show the merge checkbox (only useful with more than one package).
const props = defineProps<{
  pkg: Package
  downloadDir: string
  organizeDefault: boolean
  extractDefault: boolean
  selected: boolean
  selectable: boolean
}>()
const emit = defineEmits<{ 'update:selected': [value: boolean] }>()

const live = useLive()
const error = ref<string | null>(null)
const size = computed(() => props.pkg.files.reduce((s, f) => s + (f.size ?? 0), 0))
const organizes = computed(() => props.pkg.organize ?? props.organizeDefault)
const extracts = computed(() => props.pkg.extract ?? props.extractDefault)
const offline = computed(() => props.pkg.files.filter((f) => f.online === false))
const hosters = computed(() => [...new Set(props.pkg.files.map((f) => f.hoster))])
// Collapsed by default: the summary below the name says what matters without opening it.
const open = ref(false)
const hosterSummary = computed(() =>
  hosters.value.map((h) => {
    const files = props.pkg.files.filter((f) => f.hoster === h)
    return { name: h, url: files[0]!.url, count: files.length }
  }),
)
const online = computed(() => {
  const n = props.pkg.files.length
  const off = offline.value.length
  const pending = props.pkg.files.filter((f) => live.checking.has(f.id)).length
  const unchecked = props.pkg.files.filter((f) => f.online == null).length
  if (pending) return { text: `checking ${n - pending} of ${n}${off ? ` · ${off} offline` : ''}`, cls: off ? 'text-red' : 'text-muted', dot: 'bg-faint animate-pulse' }
  if (off) return { text: `${off} of ${n} offline`, cls: 'text-red', dot: 'bg-red' }
  if (unchecked) return { text: `${n - unchecked} of ${n} online · ${unchecked} not checked`, cls: 'text-muted', dot: 'bg-faint' }
  return { text: n === 1 ? 'online' : `all ${n} online`, cls: 'text-green', dot: 'bg-green' }
})

// One key for everything that moves or removes links or the package: they change the same
// rows, so one at a time. Settings each have their own key.
const { busy, run: act } = useBusy()
const run = (key: string, req: () => Promise<{ error?: unknown }>) =>
  act(key, async () => {
    const { error: err } = await req()
    error.value = err ? errorMessage(err) : null
  })

const patch = (body: Schemas['UpdatePackage']) => run(Object.keys(body)[0]!, () => api.PATCH('/api/v1/packages/{id}', { params: { path: { id: props.pkg.id } }, body }))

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
  if (name && name !== props.pkg.name) await patch({ name })
}

// --- Password: saved when the field loses focus or on Enter.
const password = ref(props.pkg.password ?? '')
watch(
  () => props.pkg.password,
  (v) => (password.value = v ?? ''),
)
async function savePassword() {
  if (password.value !== (props.pkg.password ?? '')) await patch({ password: password.value })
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
    const groups = hosters.value.map((h) => props.pkg.files.filter((f) => f.hoster === h)).sort((a, b) => b.length - a.length)
    for (const g of groups.slice(1)) {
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

const chip = 'inline-flex h-[24px] items-center gap-1 rounded-xs px-2.5 text-[11.5px] font-semibold'
const chipOff = 'bg-panel-2 text-muted ring-1 ring-line-2 ring-inset'
const linkBtn = 'text-xs font-medium text-muted hover:text-text disabled:opacity-50'
</script>

<template>
  <div class="border-t border-line">
    <div class="flex items-start gap-3 px-5 pt-3">
      <button class="mt-0.5 grid size-5 shrink-0 place-items-center rounded text-faint hover:text-text" :aria-expanded="open" :aria-label="open ? `Hide links of ${pkg.name}` : `Show links of ${pkg.name}`" @click="open = !open">
        <svg class="size-3.5 transition-transform" :class="{ 'rotate-90': open }" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" aria-hidden="true"><path d="M9 6l6 6-6 6" /></svg>
      </button>
      <input v-if="selectable" type="checkbox" class="mt-1 accent-accent" :checked="selected" :aria-label="`Select ${pkg.name} for merging`" @change="emit('update:selected', ($event.target as HTMLInputElement).checked)" />
      <div class="min-w-0 flex-1 cursor-pointer" @click="open = !open">
        <input
          v-if="editing"
          ref="nameInput"
          v-model="nameDraft"
          class="input h-[30px] font-semibold"
          :aria-label="`New name for ${pkg.name}`"
          @keydown.enter.prevent="rename"
          @keydown.esc="editing = false"
          @blur="rename"
          @click.stop
        />
        <div v-else class="flex max-w-full items-center gap-2">
          <span class="truncate text-[14px] font-semibold">{{ pkg.name }}</span>
          <button
            class="grid size-6 shrink-0 place-items-center rounded-md text-muted hover:bg-panel-2 hover:text-accent"
            title="Rename"
            :aria-label="`Rename ${pkg.name}`"
            @click.stop="startRename"
          >
            <Icon name="edit" :size="15" />
          </button>
        </div>
        <!-- Visible while collapsed: size, where from, are the links alive. One line that never
             wraps, fixed size width, and the parts that change while links are checked last, so
             nothing shifts while results come in. -->
        <div class="mt-1 flex min-w-0 items-center gap-x-3 overflow-hidden text-xs whitespace-nowrap">
          <span class="num w-[10ch] shrink-0 text-muted">{{ bytes(size) }}</span>
          <span v-for="h in hosterSummary" :key="h.name" class="inline-flex shrink-0 items-center gap-1.5 text-muted">
            <HosterIcon :url="h.url" />{{ h.name }}<span v-if="hosterSummary.length > 1" class="num text-faint">×{{ h.count }}</span>
          </span>
          <span class="inline-flex min-w-0 items-center gap-1.5 truncate font-medium" :class="online.cls"><span class="size-2 shrink-0 rounded-xs" :class="online.dot" />{{ online.text }}</span>
          <button
            v-if="offline.length || pkg.files.some((f) => f.online == null)"
            class="shrink-0 font-medium text-muted underline decoration-dotted underline-offset-2 hover:text-text disabled:opacity-60"
            :disabled="checking || busy('check')"
            @click.stop="recheck"
          >
            {{ checking ? 'Checking…' : 'Check again' }}
          </button>
        </div>
      </div>
      <button class="btn h-[30px] px-2.5" title="Add to Downloads paused" :disabled="moving" @click="confirm(false)">Add</button>
      <button class="btn h-[30px] px-2.5" :disabled="moving" @click="confirm(true)">Start</button>
      <button class="btn h-[30px] px-2 text-muted" :disabled="moving" :aria-label="`Discard ${pkg.name}`" title="Discard" @click="discard"><Icon name="trash" :size="14" /></button>
    </div>

    <!-- Collapsed: package-wide fixes stay reachable without opening it. -->
    <div v-if="!open && (hosters.length > 1 || offline.length)" class="flex flex-wrap items-center gap-x-4 gap-y-1 px-5 pt-2 pl-[68px]">
      <button v-if="hosters.length > 1" :class="linkBtn" :disabled="moving" @click="splitByHoster">Split by hoster ({{ hosters.length }})</button>
      <button v-if="offline.length" :class="linkBtn" :disabled="moving" @click="removeLinks(offline.map((f) => f.id))">Remove {{ offline.length }} offline</button>
    </div>
    <p v-if="error" class="px-5 pt-2 pl-[68px] text-xs text-red" role="alert">{{ error }}</p>
    <div class="pb-3" />

    <template v-if="open">
      <!-- Settings, labelled like the expanded rows on Downloads. -->
      <dl class="grid grid-cols-[88px_minmax(0,1fr)] items-center gap-x-4 gap-y-2.5 border-t border-line bg-panel-2 px-5 py-3 pl-10 text-[12.5px]">
        <dt class="caps">Save to</dt>
        <dd class="num min-w-0 truncate text-muted" :title="`${downloadDir}/${pkg.dir_name}`">{{ downloadDir ? `${downloadDir}/` : '' }}{{ pkg.dir_name }}</dd>
        <dt class="caps">When done</dt>
        <dd class="flex flex-wrap gap-2">
          <button type="button" :class="[chip, extracts ? 'bg-violet/12 text-violet' : chipOff]" :aria-pressed="extracts" :disabled="busy('extract')" title="Extract archives" @click="patch({ extract: !extracts })">
            <Icon :name="extracts ? 'check' : 'x'" :size="12" />Extract
          </button>
          <button type="button" :class="[chip, organizes ? 'bg-accent/12 text-accent' : chipOff]" :aria-pressed="organizes" :disabled="busy('organize')" title="Organize into the media library when finished" @click="patch({ organize: !organizes })">
            <Icon :name="organizes ? 'check' : 'x'" :size="12" />Organize
          </button>
        </dd>
        <dt class="caps"><label :for="`pw-${pkg.id}`">Password</label></dt>
        <dd>
          <input
            :id="`pw-${pkg.id}`"
            v-model="password"
            class="input num h-[28px] w-56 max-w-full text-xs"
            placeholder="none"
            autocomplete="off"
            @keydown.enter.prevent="savePassword"
            @blur="savePassword"
          />
        </dd>
      </dl>

      <!-- List header: select all, and the actions that apply right now. -->
      <div class="flex min-h-[36px] flex-wrap items-center gap-x-4 gap-y-1 border-t border-line px-5 pl-10 text-xs">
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
          class="group grid cursor-pointer grid-cols-[16px_minmax(0,1fr)_auto_20px] items-center gap-x-3 border-t border-line/60 px-5 py-1.5 pl-10 text-[12.5px] hover:bg-panel-2"
          :class="{ 'bg-accent/5': picked.has(f.id) }"
          @click="pick(f.id, !picked.has(f.id))"
        >
          <input type="checkbox" class="accent-accent" :checked="picked.has(f.id)" :aria-label="`Select ${f.name}`" @click.stop @change="pick(f.id, ($event.target as HTMLInputElement).checked)" />
          <span class="flex min-w-0 items-center gap-2">
            <span v-if="live.checking.has(f.id)" class="size-1.5 shrink-0 animate-pulse rounded-xs bg-faint" title="checking…" />
            <span v-else class="size-1.5 shrink-0 rounded-xs" :class="onlineDot(f.online)" :title="f.online === false ? 'offline' : f.online ? 'online' : 'not checked'" />
            <HosterIcon :url="f.url" :title="f.hoster" />
            <span class="num truncate" :class="f.online === false ? 'text-red line-through' : ''">{{ f.name }}</span>
            <a :href="f.url" target="_blank" rel="noopener noreferrer" class="shrink-0 rounded p-0.5 text-faint opacity-0 group-hover:opacity-100 hover:text-accent focus-visible:opacity-100" :title="f.url" :aria-label="`Open link for ${f.name}`" @click.stop><Icon name="external" :size="13" /></a>
          </span>
          <span class="num w-[10ch] text-right text-muted">{{ f.size != null ? bytes(f.size) : '–' }}</span>
          <button class="rounded p-0.5 text-faint opacity-0 group-hover:opacity-100 hover:text-red focus-visible:opacity-100" :disabled="moving" :aria-label="`Remove ${f.name}`" title="Remove link" @click.stop="removeLinks([f.id])"><Icon name="x" :size="13" /></button>
        </li>
      </ul>
    </template>
  </div>
</template>
