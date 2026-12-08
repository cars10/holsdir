<script setup lang="ts">
// How a link row starts, staged (StagedPackage) or not (PackageRow): check result, hoster, name,
// and the link itself on hover. Sits in a `group/link`. dot: show the check result.
import type { Schemas } from '../api/client'
import { onlineDot } from '../packageState'
import { useLive } from '../stores/live'
import HosterIcon from './HosterIcon.vue'
import Icon from './Icon.vue'
import MidTruncate from './MidTruncate.vue'

defineProps<{ file: Schemas['FileView']; dot?: boolean; struck?: boolean }>()
const live = useLive()
</script>

<template>
  <div class="flex min-w-0 items-center gap-2">
    <span v-if="dot" class="size-1.5 shrink-0 rounded-xs" :class="onlineDot(file, live.checking).cls" :title="onlineDot(file, live.checking).title" />
    <HosterIcon :url="file.url" :title="file.hoster" />
    <MidTruncate class="num" :class="{ 'text-red line-through': struck }" :text="file.name" />
    <a :href="file.url" target="_blank" rel="noopener noreferrer" class="shrink-0 rounded p-0.5 text-faint opacity-0 group-hover/link:opacity-100 pointer-coarse:opacity-100 hover:text-accent focus-visible:opacity-100" :title="file.url" :aria-label="`Open link for ${file.name}`" @click.stop><Icon name="external" :size="13" /></a>
  </div>
</template>
