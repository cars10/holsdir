<script setup lang="ts">
// One package in a list, staged (StagedPackage) or not (PackageRow): the shell both share. The
// top row (arrow, checkbox, hoster icons, name, actions), and when open the settings line and
// the block of links. The callers fill in the status line, actions and link rows.
//
// --pkg-indent is where the name starts. The arrow and checkbox sit in a box that wide, and
// everything under the name (`pkg-pad`) is indented by the same variable, so it all lines up
// whatever the browser makes of the checkbox.
import { computed } from 'vue'
import type { Schemas } from '../api/client'
import { byHoster } from '../packageState'
import HosterIcon from './HosterIcon.vue'
import PackageSettings from './PackageSettings.vue'

// flat: never expands, no arrow. selectable: a checkbox for acting on several packages at once
// (only useful with more than one in the list).
const props = defineProps<{ pkg: Schemas['PackageView']; flat?: boolean; selectable?: boolean; selected?: boolean }>()
const emit = defineEmits<{ 'update:selected': [value: boolean] }>()
const open = defineModel<boolean>('open', { required: true })
const hosters = computed(() => byHoster(props.pkg).map((g) => g[0]!))
// Padding 20, then arrow 14 + gap 8, then checkbox 13 + gap 8 (rounded up for its border).
const indent = computed(() => (props.flat ? '20px' : props.selectable ? '63px' : '40px'))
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

    <template v-if="open">
      <PackageSettings :pkg="pkg"><slot name="results" /></PackageSettings>
      <!-- Links (and archives): one block on the lighter panel, rows with faint separators
           (`link-row`). -->
      <div class="border-t border-line bg-panel-2"><slot name="links" /></div>
    </template>
  </div>
</template>
