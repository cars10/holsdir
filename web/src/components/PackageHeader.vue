<script setup lang="ts">
// The top row of a package, staged (StagedPackage) or not (PackageRow): arrow, hoster icons,
// name, and below it whatever the caller puts in (status line, progress bar). Clicking the
// row opens it, unless flat.
import { computed } from 'vue'
import type { Schemas } from '../api/client'
import { byHoster } from '../packageState'
import HosterIcon from './HosterIcon.vue'

const props = defineProps<{ pkg: Schemas['PackageView']; flat?: boolean }>()
const open = defineModel<boolean>('open', { required: true })
const hosters = computed(() => byHoster(props.pkg).map((g) => g[0]!))
</script>

<template>
  <div class="flex items-center gap-x-3 px-4 py-3 sm:gap-x-5 sm:px-5">
    <div class="flex min-w-0 flex-1 items-start gap-2" :class="{ 'cursor-pointer': !flat }" @click="flat || (open = !open)">
      <button v-if="!flat" class="mt-[5px] shrink-0 text-faint hover:text-text" :aria-expanded="open" :aria-label="open ? `Collapse ${pkg.name}` : `Expand ${pkg.name}`" @click.stop="open = !open">
        <svg class="size-3.5 transition-transform" :class="{ 'rotate-90': open }" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" aria-hidden="true"><path d="M9 6l6 6-6 6" /></svg>
      </button>
      <slot name="lead" />
      <div class="min-w-0 flex-1">
        <div class="flex h-6 min-w-0 items-center gap-2">
          <HosterIcon v-for="f in hosters" :key="f.hoster" :url="f.url" :title="f.hoster" class="shrink-0" />
          <slot name="name"><span class="truncate font-semibold" :title="pkg.name">{{ pkg.name }}</span></slot>
        </div>
        <slot />
      </div>
    </div>
    <slot name="side" />
    <div class="flex shrink-0 justify-end gap-1.5">
      <slot name="actions" />
    </div>
  </div>
</template>
