<script setup lang="ts">
// The top of an expanded package, staged or not: one summary line (where it goes, what happens
// when it is downloaded) with a Settings button that opens the controls for those and the
// password. The slot adds label/value rows below (what was extracted and organized).
import { computed, ref, watch } from 'vue'
import { api, errorMessage, type Schemas } from '../api/client'
import { bytes } from '../format'
import { chip, chipOff, packageSteps, stepNames, stepStyle } from '../packageState'
import { useDefaults } from '../stores/defaults'
import { useBusy } from '../busy'
import Icon from './Icon.vue'
import MidTruncate from './MidTruncate.vue'

const props = defineProps<{ pkg: Schemas['PackageView'] }>()
const defaults = useDefaults()
const { busy, run } = useBusy()
const error = ref<string | null>(null)

const patch = (key: string, body: Schemas['UpdatePackage']) =>
  run(key, async () => {
    const { error: err } = await api.PATCH('/api/v1/packages/{id}', { params: { path: { id: props.pkg.id } }, body })
    error.value = err ? errorMessage(err) : null
  })

const saveTo = computed(() => props.pkg.download_path ?? `${defaults.downloadDir ? `${defaults.downloadDir}/` : ''}${props.pkg.dir_name}`)
const total = computed(() => props.pkg.files.reduce((s, f) => s + (f.size ?? 0), 0))
const doneFiles = computed(() => props.pkg.files.filter((f) => f.status === 'done').length)
const offlineFiles = computed(() => props.pkg.files.filter((f) => f.status === 'offline').length)

// Extract and Organize are choices (a chip that toggles them) until their step begins, then
// its state. Organizing that is off in the settings is not set up: no chip, and no step unless
// the package was organized anyway (Organize now).
const extracts = computed(() => props.pkg.extract ?? defaults.extract)
const organizes = computed(() => props.pkg.organize ?? defaults.organize)
const steps = computed(() => {
  const [, ex, org] = packageSteps(props.pkg, organizes.value)
  const open = !props.pkg.finished_at
  return [
    { step: ex!, toggle: open && !props.pkg.archives.length ? { on: extracts.value, flip: () => patch('EX', { extract: !extracts.value }) } : undefined },
    ...(defaults.organize || props.pkg.organize_status
      ? [{ step: org!, toggle: open && !props.pkg.organize_status ? { on: organizes.value, flip: () => patch('ORG', { organize: !organizes.value }) } : undefined }]
      : []),
  ]
})

// Password: editable until it finished, saved when the field loses focus or on Enter.
const password = ref(props.pkg.password ?? '')
watch(
  () => props.pkg.password,
  (v) => (password.value = v ?? ''),
)
// Behind a button: occasional changes, and the links are what an open package is for.
const editing = ref(false)
// Text colours of the step chips' states, for the summary line.
const stateText: Record<string, string> = { done: 'text-green', running: 'text-blue', waiting: 'text-amber', paused: 'text-muted', warn: 'text-amber', failed: 'text-red', skipped: 'text-faint' }
const pathTitle = computed(() => {
  if (!props.pkg.download_path) return `Saves to ${saveTo.value}`
  const parts = [`Downloaded to ${saveTo.value}`, bytes(total.value), `${doneFiles.value} file${doneFiles.value === 1 ? '' : 's'}`]
  if (offlineFiles.value) parts.push(`${offlineFiles.value} offline`)
  if (props.pkg.folder_removed) parts.push('folder deleted after organizing')
  return parts.join(' · ')
})

const savePassword = () => password.value !== (props.pkg.password ?? '') && patch('password', { password: password.value })
</script>

<template>
  <div>
    <!-- pkg-pad: indented to the package name (see PackageItem). -->
    <!-- Right under the package's status line, so it reads as part of the header. -->
    <div class="pkg-pad -mt-1 flex min-w-0 items-center gap-x-3 pb-3 text-xs text-muted">
      <span class="flex min-w-0 items-center gap-1.5" :title="pathTitle">
        <!-- The glyph starts 2/16 into its box: pulled left so it lines up with the status dot above. -->
        <Icon name="folder" :size="13" class="-ml-[1.5px] text-faint" />
        <MidTruncate class="num" :text="saveTo" />
      </span>
      <span v-for="{ step, toggle } in steps" :key="step.label" class="inline-flex shrink-0 items-center gap-1" :title="toggle ? `${stepNames[step.label]} when done: ${toggle.on ? 'on' : 'off'}` : step.note">
        <template v-if="toggle">
          <Icon :name="toggle.on ? 'check' : 'x'" :size="12" :class="toggle.on ? (step.label === 'EX' ? 'text-violet' : 'text-accent') : 'text-faint'" />
          <span :class="{ 'text-faint line-through': !toggle.on }">{{ stepNames[step.label] }}</span>
        </template>
        <template v-else>
          <Icon v-if="stepStyle[step.state].icon" :name="stepStyle[step.state].icon!" :size="12" :class="[stateText[step.state], { 'motion-safe:animate-spin': step.state === 'running' }]" />
          <span :class="stateText[step.state]">{{ stepNames[step.label] }}</span>
        </template>
      </span>
      <span v-if="pkg.password" class="shrink-0 text-faint" title="Has an archive password"><Icon name="key" :size="13" /></span>
      <button
        type="button"
        class="ml-auto inline-flex shrink-0 items-center gap-1 rounded px-1 font-medium hover:text-text"
        :class="{ 'text-text': editing }"
        :aria-expanded="editing"
        :aria-label="`Settings for ${pkg.name}`"
        @click="editing = !editing"
      >
        <Icon name="settings" :size="13" /><span class="hidden sm:inline">Settings</span>
      </button>
    </div>

    <div v-if="editing" class="pkg-pad flex flex-wrap items-center gap-x-4 gap-y-2 border-t border-line bg-panel-2 py-2.5 text-xs text-muted">
      <span class="caps">When done</span>
      <span v-for="{ step, toggle } in steps" :key="step.label" class="inline-flex items-center gap-1.5">
        <button
          v-if="toggle"
          type="button"
          :class="[chip, toggle.on ? (step.label === 'EX' ? 'bg-violet/12 text-violet' : 'bg-accent/12 text-accent') : chipOff]"
          :aria-pressed="toggle.on"
          :disabled="busy(step.label)"
          :title="`Click to turn ${stepNames[step.label]?.toLowerCase()} ${toggle.on ? 'off' : 'on'} for this package`"
          @click="toggle.flip()"
        >
          <Icon :name="toggle.on ? 'check' : 'x'" :size="12" />{{ stepNames[step.label] }}
        </button>
        <template v-else>
          <span :class="[chip, stepStyle[step.state].cls]">
            <Icon v-if="stepStyle[step.state].icon" :name="stepStyle[step.state].icon!" :size="12" :class="{ 'motion-safe:animate-spin': step.state === 'running' }" />{{ stepNames[step.label] }}
          </span>
          {{ step.note }}
        </template>
      </span>
      <label v-if="!pkg.finished_at || pkg.password" class="inline-flex items-center gap-2">
        <span class="caps">Password</span>
        <input
          v-if="!pkg.finished_at"
          v-model="password"
          class="input num h-[26px] w-44 max-w-full text-xs"
          placeholder="none"
          autocomplete="off"
          @keydown.enter.prevent="savePassword"
          @blur="savePassword"
        />
        <span v-else class="num">{{ pkg.password }}</span>
      </label>
    </div>
    <p v-if="error" class="pkg-pad border-t border-line bg-panel-2 py-2 text-xs text-red" role="alert">{{ error }}</p>

    <!-- What was extracted and organized. empty: the slot's rows are all conditional. -->
    <dl class="pkg-pad grid grid-cols-1 items-baseline gap-x-4 gap-y-1 border-t border-line bg-panel-2 py-3 text-[12.5px] empty:hidden sm:grid-cols-[88px_minmax(0,1fr)] sm:gap-y-2.5"><slot /></dl>
  </div>
</template>
