<script setup lang="ts">
// The first rows of an expanded package, staged or not: where it goes, what happens when it is
// downloaded, its password. The slot adds rows below (what was extracted and organized).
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
const savePassword = () => password.value !== (props.pkg.password ?? '') && patch('password', { password: password.value })
</script>

<template>
  <dl class="grid grid-cols-1 items-baseline gap-x-4 gap-y-1 sm:grid-cols-[88px_minmax(0,1fr)] sm:gap-y-2.5 border-t border-line bg-panel-2 px-4 sm:px-5 py-3 sm:pl-10 text-[12.5px]">
    <dt class="caps">{{ pkg.download_path ? 'Downloaded' : 'Save to' }}</dt>
    <dd class="min-w-0">
      <MidTruncate class="num" :class="{ 'text-muted': !pkg.download_path }" :text="saveTo" />
      <div v-if="pkg.download_path" class="text-xs text-muted">
        {{ bytes(total) }} · {{ doneFiles }} file{{ doneFiles === 1 ? '' : 's' }}<template v-if="offlineFiles"> · {{ offlineFiles }} offline</template>
        <span v-if="pkg.folder_removed" class="text-faint"> · folder deleted after organizing</span>
      </div>
    </dd>

    <dt class="caps">When done</dt>
    <dd class="flex flex-wrap items-center gap-x-4 gap-y-1.5 text-xs text-muted">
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
    </dd>

    <template v-if="!pkg.finished_at || pkg.password">
      <dt class="caps"><label :for="`pw-${pkg.id}`">Password</label></dt>
      <dd>
        <input
          v-if="!pkg.finished_at"
          :id="`pw-${pkg.id}`"
          v-model="password"
          class="input num h-[28px] w-56 max-w-full text-xs"
          placeholder="none"
          autocomplete="off"
          @keydown.enter.prevent="savePassword"
          @blur="savePassword"
        />
        <span v-else class="num text-muted">{{ pkg.password }}</span>
      </dd>
    </template>

    <slot />
    <p v-if="error" class="text-xs sm:col-span-2 text-red" role="alert">{{ error }}</p>
  </dl>
</template>
