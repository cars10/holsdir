<script setup lang="ts">
// One package in a list, staged (StagedPackage) or not (PackageRow): the shell both share. The
// top row (arrow, checkbox, hoster icons, name, actions), and when open the tabs: links, archives
// and organized files (the callers' slots; a tab only when its slot is given) and settings.
//
// --pkg-indent is where the name starts. The arrow and checkbox sit in a box that wide, and
// everything under the name (`pkg-pad`) is indented by the same variable, so it all lines up
// whatever the browser makes of the checkbox.
import { computed, ref, useSlots } from 'vue'
import type { Schemas } from '../api/client'
import { byHoster, packageTab, type PackageTab } from '../packageState'
import { useSwipe } from '../swipe'
import HosterIcon from './HosterIcon.vue'
import Icon from './Icon.vue'
import PackageSettings from './PackageSettings.vue'

// flat: never expands, no arrow. selectable: a checkbox for acting on several packages at once
// (only useful with more than one in the list).
const props = defineProps<{ pkg: Schemas['PackageView']; flat?: boolean; selectable?: boolean; selected?: boolean }>()
const emit = defineEmits<{ 'update:selected': [value: boolean] }>()
const open = defineModel<boolean>('open', { required: true })
const hosters = computed(() => byHoster(props.pkg).map((g) => g[0]!))
// Padding 20, then arrow 14 + gap 8, then checkbox 13 + gap 8 (rounded up for its border).
const indent = computed(() => (props.flat ? '20px' : props.selectable ? '63px' : '40px'))

// One thing at a time: opening a package shows its links, the rest is a click away.
const slots = useSlots()
const tabs = computed(() => {
  const all: { key: PackageTab; label: string; count: number }[] = [
    { key: 'links', label: 'Links', count: props.pkg.files.length },
    { key: 'archives', label: 'Archives', count: props.pkg.archives.length },
    { key: 'organized', label: 'Organized', count: props.pkg.moves.length },
  ]
  return all.filter((t) => slots[t.key])
})
// A tab can go away (redownload drops the archives): back to the links then.
const tab = computed({
  get: () => {
    const t = packageTab.get(props.pkg.id)
    return t === 'settings' || tabs.value.some((x) => x.key === t) ? t! : 'links'
  },
  set: (t) => packageTab.set(props.pkg.id, t),
})
// Phones: swipe sideways inside an open package to change its tab.
const area = ref<HTMLElement | null>(null)
const strip = ref<HTMLElement | null>(null)
const pane = ref<HTMLElement | null>(null)
useSwipe({ area, strip, pane, keys: () => [...tabs.value.map((t) => t.key), 'settings'], current: () => tab.value, go: (k) => (tab.value = k as PackageTab) })
const tabClass = (on: boolean) =>
  ['-mb-px inline-flex items-center gap-1.5 border-b-2 py-2 font-medium', on ? 'border-accent text-text' : 'border-transparent text-muted hover:text-text']
</script>

<template>
  <div class="group border-t border-line transition-colors first:border-t-0" :class="{ 'hover:bg-panel-2/60': !open }" :style="{ '--pkg-indent': indent }">
    <!-- No hover tint while open: it would blur the header into its links. -->
    <div class="flex items-center gap-x-3 py-3 pr-4 sm:gap-x-5 sm:pr-5">
      <div class="flex min-w-0 flex-1 items-start" :class="{ 'cursor-pointer': !flat }" @click="flat || (open = !open)">
        <div class="flex w-(--pkg-indent) shrink-0 items-start gap-2 pl-4 sm:pl-5">
          <button v-if="!flat" class="mt-[5px] shrink-0 text-faint hover:text-text" :aria-expanded="open" :aria-label="open ? `Collapse ${pkg.name}` : `Expand ${pkg.name}`" @click.stop="open = !open">
            <svg class="size-3.5 transition-transform" :class="{ 'rotate-90': open }" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" aria-hidden="true"><path d="M9 6l6 6-6 6" /></svg>
          </button>
          <input v-if="selectable" type="checkbox" class="mt-[5px] accent-accent" :checked="selected" :aria-label="`Select ${pkg.name}`" @click.stop @change="emit('update:selected', ($event.target as HTMLInputElement).checked)" />
        </div>
        <div class="min-w-0 flex-1">
          <div class="flex h-6 min-w-0 items-center gap-2">
            <HosterIcon v-for="f in hosters" :key="f.hoster" :url="f.url" :title="f.hoster" class="shrink-0" />
            <slot name="name"><span class="truncate font-semibold" :title="pkg.name">{{ pkg.name }}</span></slot>
          </div>
          <!-- Status line, progress bar. -->
          <slot />
        </div>
      </div>
      <slot name="side" />
      <div class="flex shrink-0 justify-end gap-1.5">
        <slot name="actions" />
      </div>
    </div>

    <!-- Open or not: errors, quick fixes. -->
    <slot name="below" />

    <div v-if="open" ref="area" data-swipe class="overflow-hidden">
      <!-- pkg-pad: indented to the package name. -->
      <div ref="strip" role="tablist" class="pkg-pad flex items-center gap-5 border-t border-line text-xs">
        <button v-for="t in tabs" :key="t.key" role="tab" :aria-selected="tab === t.key" :class="tabClass(tab === t.key)" @click="tab = t.key">
          {{ t.label }}<span class="num text-faint">{{ t.count }}</span>
        </button>
        <button role="tab" :aria-selected="tab === 'settings'" :class="tabClass(tab === 'settings')" class="ml-auto" :aria-label="`Settings for ${pkg.name}`" @click="tab = 'settings'">
          <Icon name="settings" :size="13" /><span class="hidden sm:inline">Settings</span>
        </button>
      </div>
      <!-- One block on the lighter panel, rows with faint separators (`link-row`). @container:
           rows lay out by this block's width (PackageRow). -->
      <div role="tabpanel" class="border-t border-line bg-panel-2">
        <div ref="pane" class="@container">
          <PackageSettings v-if="tab === 'settings'" :pkg="pkg" />
          <slot v-else :name="tab" />
        </div>
      </div>
    </div>
  </div>
</template>
