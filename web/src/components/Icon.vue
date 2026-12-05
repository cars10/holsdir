<script lang="ts">
import {
  ArchiveBoxIcon,
  ArrowDownTrayIcon,
  ArrowPathIcon,
  ArrowRightStartOnRectangleIcon,
  ArrowTopRightOnSquareIcon,
  CheckIcon,
  ChevronDownIcon,
  ChevronUpIcon,
  ClockIcon,
  Cog6ToothIcon,
  DocumentTextIcon,
  EllipsisHorizontalIcon,
  ExclamationTriangleIcon,
  FolderIcon,
  KeyIcon,
  MoonIcon,
  PauseIcon,
  PencilIcon,
  PlayIcon,
  PlusIcon,
  Squares2X2Icon,
  SunIcon,
  TrashIcon,
  XMarkIcon,
} from '@heroicons/vue/24/outline'
import {
  ArchiveBoxIcon as ArchiveBoxIconMicro,
  ArrowDownTrayIcon as ArrowDownTrayIconMicro,
  ArrowPathIcon as ArrowPathIconMicro,
  ArrowRightStartOnRectangleIcon as ArrowRightStartOnRectangleIconMicro,
  ArrowTopRightOnSquareIcon as ArrowTopRightOnSquareIconMicro,
  CheckIcon as CheckIconMicro,
  ChevronDownIcon as ChevronDownIconMicro,
  ChevronUpIcon as ChevronUpIconMicro,
  ClockIcon as ClockIconMicro,
  Cog6ToothIcon as Cog6ToothIconMicro,
  DocumentTextIcon as DocumentTextIconMicro,
  EllipsisHorizontalIcon as EllipsisHorizontalIconMicro,
  ExclamationTriangleIcon as ExclamationTriangleIconMicro,
  FolderIcon as FolderIconMicro,
  KeyIcon as KeyIconMicro,
  MoonIcon as MoonIconMicro,
  PauseIcon as PauseIconMicro,
  PencilIcon as PencilIconMicro,
  PlayIcon as PlayIconMicro,
  PlusIcon as PlusIconMicro,
  Squares2X2Icon as Squares2X2IconMicro,
  SunIcon as SunIconMicro,
  TrashIcon as TrashIconMicro,
  XMarkIcon as XMarkIconMicro,
} from '@heroicons/vue/16/solid'

// Our names → Heroicons [outline 24px, solid micro 16px]; call sites stay `<Icon name="…">`.
const icons = {
  dashboard: [Squares2X2Icon, Squares2X2IconMicro],
  downloads: [ArrowDownTrayIcon, ArrowDownTrayIconMicro],
  add: [PlusIcon, PlusIconMicro],
  logs: [DocumentTextIcon, DocumentTextIconMicro],
  settings: [Cog6ToothIcon, Cog6ToothIconMicro],
  moon: [MoonIcon, MoonIconMicro],
  sun: [SunIcon, SunIconMicro],
  logout: [ArrowRightStartOnRectangleIcon, ArrowRightStartOnRectangleIconMicro],
  trash: [TrashIcon, TrashIconMicro],
  more: [EllipsisHorizontalIcon, EllipsisHorizontalIconMicro],
  external: [ArrowTopRightOnSquareIcon, ArrowTopRightOnSquareIconMicro],
  pause: [PauseIcon, PauseIconMicro],
  play: [PlayIcon, PlayIconMicro],
  edit: [PencilIcon, PencilIconMicro],
  archive: [ArchiveBoxIcon, ArchiveBoxIconMicro],
  check: [CheckIcon, CheckIconMicro],
  x: [XMarkIcon, XMarkIconMicro],
  refresh: [ArrowPathIcon, ArrowPathIconMicro],
  clock: [ClockIcon, ClockIconMicro],
  alert: [ExclamationTriangleIcon, ExclamationTriangleIconMicro],
  up: [ChevronUpIcon, ChevronUpIconMicro],
  down: [ChevronDownIcon, ChevronDownIconMicro],
  folder: [FolderIcon, FolderIconMicro],
  key: [KeyIcon, KeyIconMicro],
}

export type IconName = keyof typeof icons
</script>

<script setup lang="ts">
import { computed } from 'vue'

const props = defineProps<{ name: IconName; size?: number }>()
const px = computed(() => props.size ?? 16)
// Heroicons' own rule: outline for large icons, the micro set for small inline ones.
const icon = computed(() => icons[props.name][px.value >= 20 ? 0 : 1])
</script>

<template>
  <!-- Heroicons are functional components: only class/style fall through, width/height attrs would be dropped. -->
  <component :is="icon" :style="{ width: `${px}px`, height: `${px}px` }" class="shrink-0" />
</template>
