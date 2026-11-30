<script setup lang="ts">
import { onMounted, ref, watch } from 'vue'
import { useBusy } from '../busy'
import { api, errorMessage, type Schemas } from '../api/client'
import Switch from './Switch.vue'
import FolderStatus from './FolderStatus.vue'

// See LimitsCard for the `actions` slot and the `saved` event.
const emit = defineEmits<{ saved: [warn: boolean] }>()

const { busy, run } = useBusy()
const form = ref<Schemas['Settings'] | null>(null)
const mediainfo = ref<string | null | undefined>(undefined)
const disks = ref<Schemas['Disk'][]>([])
const preview = ref<Schemas['Preview'] | null>(null)
const saved = ref(false)
const error = ref<string | null>(null)

const languages = [
  ['de', 'German'],
  ['en', 'English'],
  ['fr', 'French'],
  ['es', 'Spanish'],
  ['it', 'Italian'],
  ['nl', 'Dutch'],
  ['pl', 'Polish'],
  ['ru', 'Russian'],
  ['ja', 'Japanese'],
] as const

onMounted(async () => {
  const [s, sys] = await Promise.all([api.GET('/api/v1/settings'), api.GET('/api/v1/system')])
  form.value = s.data ?? null
  mediainfo.value = sys.data?.mediainfo ?? null
  disks.value = sys.data?.disks ?? []
})

const templates = [
  { key: 'movie_template', dir: 'movies_dir', role: 'movies', placeholder: '/holsdir/media/Movies', label: 'Movies', folder: 'Movies folder', example: 'movie' },
  { key: 'series_template', dir: 'series_dir', role: 'series', placeholder: '/holsdir/media/Series', label: 'Episodes', folder: 'Series folder', example: 'series' },
  { key: 'unsorted_template', dir: 'unsorted_dir', role: 'unsorted', placeholder: '/holsdir/media/Unsorted', label: 'Other', folder: 'Unsorted folder', example: 'unsorted' },
] as const

const diskOf = (t: (typeof templates)[number]) => disks.value.find((d) => d.role === t.role && d.path === form.value?.[t.dir])

// Re-render the examples a moment after typing stops.
let timer: ReturnType<typeof setTimeout> | undefined
watch(
  () => form.value && templates.flatMap((t) => [form.value![t.dir], form.value![t.key]]),
  () => {
    clearTimeout(timer)
    timer = setTimeout(async () => {
      if (!form.value) return
      const { movies_dir, series_dir, unsorted_dir, movie_template, series_template, unsorted_template } = form.value
      const body = { movies_dir, series_dir, unsorted_dir, movie_template, series_template, unsorted_template }
      preview.value = (await api.POST('/api/v1/organize/preview', { body })).data ?? null
    }, 250)
  },
  { immediate: true },
)

const save = () =>
  run('save', async () => {
    if (!form.value) return
    error.value = null
    const f = form.value
    const { data, error: err } = await api.PATCH('/api/v1/settings', {
      body: {
        organize: f.organize,
        movies_dir: f.movies_dir?.trim() || null,
        series_dir: f.series_dir?.trim() || null,
        unsorted_dir: f.unsorted_dir?.trim() || null,
        movie_template: f.movie_template,
        series_template: f.series_template,
        unsorted_template: f.unsorted_template,
        organize_language: f.organize_language || null,
        tmdb_api_key: f.tmdb_api_key?.trim() || null,
      },
    })
    if (err) {
      error.value = errorMessage(err)
      return
    }
    form.value = data
    disks.value = (await api.GET('/api/v1/system')).data?.disks ?? []
    saved.value = true
    setTimeout(() => (saved.value = false), 1500)
    emit('saved', form.value.organize && templates.some((t) => diskOf(t)?.mounted === false))
  })

// Shown below the templates; examples use the title Nosferatu: A Symphony of Horror.
const modifiers = [
  { syntax: '{title.dots}', does: 'spaces → dots', example: 'Nosferatu.A.Symphony.of.Horror' },
  { syntax: '{title.underscores}', does: 'spaces → underscores', example: 'Nosferatu_A_Symphony_of_Horror' },
  { syntax: '{title.lower}', does: 'lower case', example: 'nosferatu - a symphony of horror' },
  { syntax: '{title.upper}', does: 'upper case', example: 'NOSFERATU - A SYMPHONY OF HORROR' },
  { syntax: '{season:02}', does: 'pad with zeros', example: '02' },
  { syntax: '{.hdr}', does: 'text before the name only if there is a value', example: '.HDR10 or nothing' },
  { syntax: '/path/…', does: 'leading / ignores the folder', example: '' },
]
</script>

<template>
  <form v-if="form" class="card min-w-0" @submit.prevent="save">
    <div class="px-5 pt-5 font-semibold">Organize</div>
    <p class="px-5 pt-1 text-muted">
      Renames finished movies and episodes and moves them into your library.
      <span v-if="mediainfo === null" class="text-amber">MediaInfo not found, quality tags come from release names only.</span>
    </p>

    <div class="p-5">
      <Switch v-model="form.organize" label="Organize finished packages" />
    </div>
    <template v-if="form.organize">
      <div class="flex flex-col gap-5 px-5 pb-5">
        <div v-for="t in templates" :key="t.dir">
          <label class="label" :for="t.dir">{{ t.folder }}</label>
          <!-- Same rule as the server: a template starting with / doesn't need its folder. -->
          <input :id="t.dir" v-model="form[t.dir]" class="input num" :placeholder="t.placeholder" autocomplete="off" spellcheck="false" :required="!form[t.key].startsWith('/')" />
          <FolderStatus v-if="diskOf(t)" :disk="diskOf(t)!" />
        </div>
        <div class="grid gap-5 sm:grid-cols-[1fr_220px]">
          <div>
            <label class="label" for="tmdb">TMDB API key <span class="font-normal text-faint">· recommended</span></label>
            <input id="tmdb" v-model="form.tmdb_api_key" type="password" class="input num" autocomplete="off" placeholder="v3 key or v4 read token" />
            <p class="hint">
              Better movie names and other languages.
              <a href="https://www.themoviedb.org/settings/api" target="_blank" rel="noopener noreferrer" class="text-accent">Get a free key</a>
            </p>
          </div>
          <div>
            <label class="label" for="org-lang">Name language</label>
            <select id="org-lang" v-model="form.organize_language" class="input">
              <option :value="null">From release name</option>
              <option v-for="[code, name] in languages" :key="code" :value="code">{{ name }}</option>
            </select>
          </div>
        </div>
      </div>

      <div class="border-t border-line p-5">
        <div class="flex flex-wrap items-baseline justify-between gap-x-4">
          <div class="font-medium">File names</div>
          <p class="text-[13px] text-muted">Relative to their folder, extension is added</p>
        </div>
        <div class="mt-4 flex flex-col gap-3">
          <div v-for="t in templates" :key="t.key" class="grid items-baseline gap-x-3 gap-y-1 sm:grid-cols-[72px_minmax(0,1fr)]">
            <label class="label mb-0" :for="t.key">{{ t.label }}</label>
            <input :id="t.key" v-model="form[t.key]" class="input num" autocomplete="off" spellcheck="false" required />
            <!-- At least one line tall, so the form doesn't jump while the example loads. -->
            <p class="num min-h-[1lh] text-[12px] break-all sm:col-start-2" :class="preview?.[t.example].error ? 'text-red' : 'text-faint'" :title="preview?.[t.example].path ?? ''">
              {{ preview?.[t.example].error ?? (preview?.[t.example].path ? `→ ${preview[t.example].path}` : '\u00a0') }}
            </p>
          </div>
        </div>
      </div>

      <details class="border-t border-line">
        <summary class="cursor-pointer px-5 py-3 font-medium text-muted select-none hover:text-text">Available placeholders</summary>
        <!-- Name above description: long examples wrap instead of pushing out of the card. -->
        <div class="grid gap-x-8 px-5 pb-5 text-[13px] md:grid-cols-2">
          <dl>
            <div v-for="p in preview?.placeholders ?? []" :key="p.name" class="border-t border-line py-1.5 first:border-t-0">
              <dt class="num text-text select-all">{{ '{' + p.name + '}' }}</dt>
              <dd class="text-muted">{{ p.description }}</dd>
            </div>
          </dl>
          <dl class="border-t border-line md:border-t-0">
            <div v-for="m in modifiers" :key="m.syntax" class="border-t border-line py-1.5 first:border-t-0">
              <dt class="num text-text select-all">{{ m.syntax }}</dt>
              <dd class="text-muted">{{ m.does }}</dd>
              <dd v-if="m.example" class="num break-all text-faint">{{ m.example }}</dd>
            </div>
          </dl>
        </div>
      </details>
    </template>

    <div class="flex flex-wrap items-center gap-3 border-t border-line p-5">
      <slot name="actions" :busy="busy('save')">
        <button class="btn btn-primary" :disabled="busy('save')">{{ busy('save') ? 'Saving…' : 'Save' }}</button>
      </slot>
      <span v-if="saved" class="text-green">Saved</span>
      <span v-if="error" class="text-red" role="alert">{{ error }}</span>
    </div>
  </form>
</template>
