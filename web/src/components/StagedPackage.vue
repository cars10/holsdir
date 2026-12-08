<script setup lang="ts">
// One staged package: review and edit before it starts. In the shell it shares with PackageRow
// (PackageItem): online status, rename, and link rows to pick, split and remove.
import { computed, nextTick, ref, watch } from 'vue'
import { api, errorMessage, type Schemas } from '../api/client'
import { bytes } from '../format'
import { byHoster, onlineSummary } from '../packageState'
import LinkName from './LinkName.vue'
import PackageItem from './PackageItem.vue'
import ReplaceLink from './ReplaceLink.vue'
import { useLive } from '../stores/live'
import Icon from './Icon.vue'
import { useBusy } from '../busy'

type Package = Schemas['PackageView']

// selectable: show the checkbox for merging and discarding (only useful with more than one package).
const props = defineProps<{ pkg: Package; selected: boolean; selectable: boolean }>()
const emit = defineEmits<{ 'update:selected': [value: boolean] }>()

const live = useLive()
const error = ref<string | null>(null)
const size = computed(() => props.pkg.files.reduce((s, f) => s + (f.size ?? 0), 0))
const offline = computed(() => props.pkg.files.filter((f) => f.online === false))
const hosters = computed(() => byHoster(props.pkg))
// Collapsed by default: the summary below the name says what matters without opening it.
const open = ref(false)
const online = computed(() => onlineSummary(props.pkg.files, live.checking))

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

/** The dead link getting a new URL. */
const replacing = ref<string | null>(null)
function replaceOffline() {
  open.value = true
  replacing.value = offline.value[0]!.id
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
</script>

<template>
  <PackageItem v-model:open="open" :pkg="pkg" :selectable="selectable" :selected="selected" @update:selected="(on) => emit('update:selected', on)">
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
    <template #below>
      <!-- Collapsed: package-wide fixes stay reachable without opening it. -->
      <div v-if="!open && (hosters.length > 1 || offline.length)" class="-mt-1 flex flex-wrap items-center gap-x-4 gap-y-1 pkg-pad pb-3">
        <button v-if="offline.length" class="quick-btn" :disabled="moving || checking" @click="replaceOffline">Replace {{ offline.length }} offline</button>
        <button v-if="hosters.length > 1" class="quick-btn" :disabled="moving" @click="splitByHoster">Split by hoster ({{ hosters.length }})</button>
        <button v-if="offline.length" class="quick-btn" :disabled="moving" @click="removeLinks(offline.map((f) => f.id))">Remove {{ offline.length }} offline</button>
      </div>
      <p v-if="error" class="-mt-1 pkg-pad pb-3 text-xs text-red" role="alert">{{ error }}</p>
    </template>
    <template #links>
      <!-- List header: select all and the count (with more than one link), and the actions that
           apply right now. A single link with nothing to do gets no header. -->
      <div v-if="pkg.files.length > 1 || picked.size || offline.length" class="flex min-h-[34px] flex-wrap items-center gap-x-4 gap-y-1 border-b border-line/50 pkg-pad text-xs">
        <label class="inline-flex items-center gap-2.5 text-muted">
          <input
            v-if="pkg.files.length > 1"
            type="checkbox"
            class="accent-accent"
            :checked="picked.size === pkg.files.length"
            :indeterminate="picked.size > 0 && picked.size < pkg.files.length"
            @change="picked = ($event.target as HTMLInputElement).checked ? new Set(pkg.files.map((f) => f.id)) : new Set()"
          />
          <span v-if="picked.size" class="text-text">{{ picked.size }} of {{ pkg.files.length }} selected</span>
          <span v-else-if="pkg.files.length > 1">{{ pkg.files.length }} links</span>
        </label>
        <template v-if="picked.size">
          <button class="quick-btn" :disabled="moving || picked.size === pkg.files.length" @click="splitPicked">Split into new package</button>
          <button class="quick-btn hover:text-red" :disabled="moving" @click="removeLinks([...picked])">Remove</button>
        </template>
        <div class="flex-1" />
        <button v-if="hosters.length > 1" class="quick-btn" :disabled="moving" @click="splitByHoster">Split by hoster ({{ hosters.length }})</button>
        <button v-if="offline.length" class="quick-btn" :disabled="moving" @click="removeLinks(offline.map((f) => f.id))">Remove {{ offline.length }} offline</button>
      </div>

      <ul>
        <li
          v-for="f in pkg.files"
          :key="f.id"
          class="group/link link-row grid cursor-pointer grid-cols-[16px_minmax(0,1fr)_auto_20px] items-center gap-x-3 hover:bg-line/30"
          :class="{ 'bg-accent/5': picked.has(f.id) }"
          @click="pick(f.id, !picked.has(f.id))"
        >
          <input type="checkbox" class="justify-self-start accent-accent" :checked="picked.has(f.id)" :aria-label="`Select ${f.name}`" @click.stop @change="pick(f.id, ($event.target as HTMLInputElement).checked)" />
          <LinkName :file="f" dot :struck="f.online === false" />
          <!-- A dead link's size doesn't matter; its replacement does. -->
          <button v-if="f.online === false && replacing !== f.id" class="text-right font-medium text-accent hover:underline disabled:opacity-50 pointer-coarse:py-2" :disabled="moving || live.checking.has(f.id)" :aria-label="`Replace link of ${f.name}`" @click.stop="replacing = f.id">Replace</button>
          <span v-else-if="f.online === false" />
          <span v-else class="num w-[10ch] text-right text-muted">{{ f.size != null ? bytes(f.size) : '–' }}</span>
          <button class="rounded p-0.5 text-faint opacity-0 group-hover/link:opacity-100 pointer-coarse:opacity-100 hover:text-red focus-visible:opacity-100" :disabled="moving" :aria-label="`Remove ${f.name}`" title="Remove link" @click.stop="removeLinks([f.id])"><Icon name="x" :size="13" /></button>
          <ReplaceLink v-if="replacing === f.id" class="col-span-full max-w-2xl cursor-default" :file="f" @click.stop @close="replacing = null" />
        </li>
      </ul>
    </template>
  </PackageItem>
</template>
