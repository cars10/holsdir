<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { useBusy } from '../busy'
import { api, errorMessage, type Schemas } from '../api/client'
import Switch from './Switch.vue'
import DiskUsage from './DiskUsage.vue'

const { busy, run } = useBusy()
const form = ref<Schemas['Settings'] | null>(null)
const mediainfo = ref<string | null | undefined>(undefined)
const disk = ref<Schemas['Disk'] | undefined>()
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
  disk.value = sys.data?.disks.find((d) => d.role === 'media')
})

// Re-render the examples a moment after typing stops.
let timer: ReturnType<typeof setTimeout> | undefined
watch(
  () => form.value && [form.value.media_dir, form.value.movie_template, form.value.series_template, form.value.unsorted_template],
  () => {
    clearTimeout(timer)
    timer = setTimeout(async () => {
      if (!form.value) return
      const { media_dir, movie_template, series_template, unsorted_template } = form.value
      preview.value = (await api.POST('/api/v1/organize/preview', { body: { media_dir, movie_template, series_template, unsorted_template } })).data ?? null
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
        media_dir: f.media_dir?.trim() || null,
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
    disk.value = (await api.GET('/api/v1/system')).data?.disks.find((d) => d.role === 'media')
    saved.value = true
    setTimeout(() => (saved.value = false), 1500)
  })

// Shown next to the templates; examples use the title Nosferatu: A Symphony of Horror.
const modifiers = [
  { syntax: '{title.dots}', does: 'spaces → dots', example: 'Nosferatu.A.Symphony.of.Horror' },
  { syntax: '{title.underscores}', does: 'spaces → underscores', example: 'Nosferatu_A_Symphony_of_Horror' },
  { syntax: '{title.lower}', does: 'lower case', example: 'nosferatu - a symphony of horror' },
  { syntax: '{title.upper}', does: 'upper case', example: 'NOSFERATU - A SYMPHONY OF HORROR' },
  { syntax: '{season:02}', does: 'pad with zeros', example: '02' },
  { syntax: '{ - episode_title}', does: 'text before the name only if there is a value', example: ' - A Rose for Lotta' },
  { syntax: '/path/…', does: 'leading / ignores the media folder', example: '' },
]

const templates = [
  { key: 'movie_template', label: 'Movies', example: 'movie' },
  { key: 'series_template', label: 'Series', example: 'series' },
  { key: 'unsorted_template', label: 'Not recognised', example: 'unsorted' },
] as const

// Same rule as the server: templates starting with / don't need the media folder.
const needsMediaDir = computed(() => !!form.value && templates.some((t) => !form.value![t.key].startsWith('/')))
</script>

<template>
  <div v-if="form" class="grid items-start gap-6 xl:grid-cols-[minmax(0,1fr)_360px]">
    <form class="card min-w-0" @submit.prevent="save">
      <div class="px-5 pt-5 font-semibold">Organize</div>
      <p class="px-5 pt-1 text-muted">
        Renames finished videos into your media library. Titles are looked up on TMDB (with an API key) or TVmaze (series only), quality tags are
        read from the file with MediaInfo. Videos and subtitles move into the media folder as the templates below say; then the package folder and
        its leftovers (samples, .nfo…) are deleted, unless extraction keeps archives.
        <span v-if="mediainfo === null" class="text-amber">MediaInfo was not found: quality tags come from release names only.</span>
      </p>

      <div class="px-5 pt-5">
        <Switch v-model="form.organize" label="Organize finished packages" />
      </div>
      <template v-if="form.organize">
      <div class="grid gap-6 p-5 sm:grid-cols-[1fr_200px]">
        <div>
          <label class="label" for="media-dir">Media folder</label>
          <input id="media-dir" v-model="form.media_dir" class="input num" placeholder="/opt/media" autocomplete="off" spellcheck="false" :required="needsMediaDir" />
          <DiskUsage v-if="disk && form.media_dir === disk.path" :disk="disk" class="mt-1" />
        </div>
        <div>
          <label class="label" for="org-lang">Name language</label>
          <select id="org-lang" v-model="form.organize_language" class="input">
            <option :value="null">From release name</option>
            <option v-for="[code, name] in languages" :key="code" :value="code">{{ name }}</option>
          </select>
        </div>
      </div>

      <div class="flex flex-col gap-3 px-5">
        <div v-for="t in templates" :key="t.key">
          <label class="label" :for="t.key">{{ t.label }}</label>
          <input :id="t.key" v-model="form[t.key]" class="input num" autocomplete="off" spellcheck="false" required />
          <p class="num mt-1 truncate text-xs" :class="preview?.[t.example].error ? 'text-red' : 'text-faint'" :title="preview?.[t.example].path ?? ''">
            {{ preview?.[t.example].error ?? (preview?.[t.example].path ? `→ ${preview[t.example].path}` : '') }}
          </p>
        </div>
      </div>

      <div class="px-5 pt-5">
        <label class="label" for="tmdb">TMDB API key <span class="font-normal text-faint">· optional: movie names, and names in your language</span></label>
        <input id="tmdb" v-model="form.tmdb_api_key" type="password" class="input num" autocomplete="off" placeholder="v3 key or v4 read token" />
        <p class="mt-1 text-xs text-faint">
          Free key at <a href="https://www.themoviedb.org/settings/api" target="_blank" rel="noopener noreferrer" class="text-accent">themoviedb.org</a>.
          This product uses the TMDB API but is not endorsed or certified by TMDB.
        </p>
      </div>
      </template>

      <div class="flex flex-wrap items-center gap-3 p-5">
        <button class="btn btn-primary" :disabled="busy('save')">{{ busy('save') ? 'Saving…' : 'Save' }}</button>
        <span v-if="saved" class="text-green">Saved</span>
        <span v-if="error" class="text-red" role="alert">{{ error }}</span>
      </div>
    </form>

    <!-- Reference: next to the templates on wide screens, below them otherwise. -->
    <aside v-if="form.organize" class="card text-xs xl:sticky xl:top-[104px] xl:max-h-[calc(100dvh-240px)] xl:overflow-y-auto">
      <div>
        <div class="caps px-5 pt-5 pb-2">Placeholders</div>
        <dl class="px-5">
          <div v-for="p in preview?.placeholders ?? []" :key="p.name" class="border-t border-line py-1.5 first:border-t-0">
            <dt class="num text-text select-all">{{ '{' + p.name + '}' }}</dt>
            <dd class="text-muted">{{ p.description }}</dd>
          </div>
        </dl>
        <div class="caps px-5 pt-5 pb-2">Modifiers</div>
        <dl class="px-5 pb-5">
          <div v-for="m in modifiers" :key="m.syntax" class="border-t border-line py-1.5 first:border-t-0">
            <dt class="num text-text select-all">{{ m.syntax }}</dt>
            <dd class="text-muted">
              {{ m.does }}<template v-if="m.example"> · <span class="num text-faint">{{ m.example }}</span></template>
            </dd>
          </div>
        </dl>
      </div>
    </aside>
  </div>
</template>
