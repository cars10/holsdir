<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { useBusy } from '../busy'
import { api, errorMessage, type Schemas } from '../api/client'
import Icon from './Icon.vue'

// A package's events in the order they happen; `alt` is the failure branch of the step above.
// Mirrors the hooks::fire calls in the engine.
const { busy, run } = useBusy()
const flow = [
  { name: 'links_added', when: 'Links were added, staged or straight into the queue' },
  { name: 'package_queued', when: 'The package entered the download queue' },
  { name: 'download_started', when: 'Its first file starts downloading' },
  { name: 'file_done', when: 'A file finished (once per file)', vars: ['HOLSDIR_FILE_NAME'] },
  { name: 'download_done', when: 'All files are downloaded' },
  { name: 'extraction_done', when: 'An archive was extracted (once per archive)', vars: ['HOLSDIR_ARCHIVE'] },
  { name: 'extraction_failed', when: 'An archive could not be extracted', vars: ['HOLSDIR_ARCHIVE', 'HOLSDIR_REASON'], alt: true },
  { name: 'package_finished', when: 'Downloaded and extracted, moved out of .incomplete' },
  { name: 'package_failed', when: 'Nothing could be downloaded, or an extraction failed', vars: ['HOLSDIR_REASON'], alt: true },
  { name: 'package_organized', when: 'Moved into the media library', vars: ['HOLSDIR_TARGETS'] },
] as { name: string; when: string; vars?: string[]; alt?: boolean }[]

const common = [
  { name: 'HOLSDIR_EVENT', what: 'Event name' },
  { name: 'HOLSDIR_PACKAGE_ID', what: 'Package id' },
  { name: 'HOLSDIR_PACKAGE_NAME', what: 'Package name' },
  { name: 'HOLSDIR_PACKAGE_DIR', what: "Package folder (where it is right now)" },
  { name: 'HOLSDIR_EXTRACT_DIR', what: 'Where its archives are extracted to' },
  { name: 'HOLSDIR_DOWNLOAD_DIR', what: 'Download folder' },
  { name: 'HOLSDIR_TARGETS', what: 'Moved files, one path per line (package_organized)' },
]

const events = ['*', ...flow.map((f) => f.name), 'queue_empty']

// The worked example below the hook list (examples/hooks/jellyfin-refresh.sh).
const example = {
  event: 'package_organized',
  command: '/scripts/jellyfin-refresh.sh',
  script: `#!/bin/sh
# Refresh Jellyfin after files were moved into the library.
echo "$HOLSDIR_PACKAGE_NAME:"
echo "$HOLSDIR_TARGETS"
curl -fsS -X POST "$JELLYFIN_URL/Library/Refresh" \\
  -H "Authorization: MediaBrowser Token=$JELLYFIN_APIKEY"`,
  env: `HOLSDIR_EVENT=package_organized
HOLSDIR_PACKAGE_ID=0193f0c2-5a1e-7c3d-9b2a-4e6f8a1b2c3d
HOLSDIR_PACKAGE_NAME=Nosferatu.1922.German.1080p.BluRay.x264-GRP
HOLSDIR_PACKAGE_DIR=/opt/downloads/Nosferatu.1922.German.1080p.BluRay.x264-GRP
HOLSDIR_EXTRACT_DIR=/opt/downloads/Nosferatu.1922.German.1080p.BluRay.x264-GRP
HOLSDIR_DOWNLOAD_DIR=/opt/downloads
HOLSDIR_TARGETS=/opt/media/Movies/Nosferatu (1922)/Nosferatu (1922).mkv`,
  stdin: `{
  "event": "package_organized",
  "package": {
    "id": "0193f0c2-…", "name": "Nosferatu.1922.German.1080p.BluRay.x264-GRP",
    "finished_at": 1795867200, "organize_status": "done",
    "files": [{ "name": "nosferatu.part1.rar", "size": 1610612736, "status": "done", … }],
    "archives": [{ "first_part": "nosferatu.part1.rar", "status": "done", … }],
    "moves": [{ "target": "/opt/media/Movies/Nosferatu (1922)/Nosferatu (1922).mkv", … }]
  },
  "targets": "/opt/media/Movies/Nosferatu (1922)/Nosferatu (1922).mkv"
}`,
  log: 'package_organized: `/scripts/jellyfin-refresh.sh` ok: Nosferatu.1922.German.1080p.BluRay.x264-GRP: /opt/media/Movies/Nosferatu (1922)/Nosferatu (1922).mkv',
}

const hooks = ref<Schemas['Hook'][]>([])
const timeout = ref(600)
const saved = ref(false)
const error = ref<string | null>(null)

onMounted(async () => {
  const { data } = await api.GET('/api/v1/settings')
  hooks.value = data?.hooks ?? []
  timeout.value = data?.hook_timeout_secs ?? 600
})

const save = () =>
  run('save', async () => {
    error.value = null
    const { data, error: err } = await api.PATCH('/api/v1/settings', {
      body: { hooks: hooks.value.filter((h) => h.command.trim()), hook_timeout_secs: timeout.value },
    })
    if (err) {
      error.value = errorMessage(err)
      return
    }
    hooks.value = data.hooks
    saved.value = true
    setTimeout(() => (saved.value = false), 1500)
  })
</script>

<template>
  <div class="grid items-start gap-6 xl:grid-cols-[minmax(0,1fr)_440px]">
    <form class="card min-w-0" @submit.prevent="save">
      <div class="px-5 pt-5 font-semibold">Hooks</div>
      <p class="px-5 pt-1 text-muted">
        Shell commands that run when something happens to a package, e.g. to notify you or refresh a media server.
        Examples are in <code class="num">examples/hooks</code>.
      </p>
      <div class="flex flex-col gap-2 p-5">
        <div v-for="(h, i) in hooks" :key="i" class="flex flex-wrap items-center gap-2 sm:flex-nowrap">
          <input v-model="h.enabled" type="checkbox" class="accent-accent" :aria-label="`Enable hook ${i + 1}`" />
          <select v-model="h.event" class="input w-auto flex-1 sm:w-44 sm:flex-none">
            <option v-for="e in events" :key="e" :value="e">{{ e === '*' ? 'every event' : e }}</option>
          </select>
          <input v-model="h.command" class="input num order-last sm:order-none" placeholder="/scripts/notify.sh" />
          <button type="button" class="btn h-[34px] px-2 text-muted" :aria-label="`Remove hook ${i + 1}`" @click="hooks.splice(i, 1)"><Icon name="trash" :size="14" /></button>
        </div>
        <div v-if="!hooks.length" class="text-faint">No hooks.</div>
      </div>
      <div class="flex flex-wrap items-center gap-3 px-5 pb-5">
        <button type="button" class="btn" @click="hooks.push({ event: 'package_finished', command: '', enabled: true })">Add hook</button>
        <label class="flex items-center gap-2 text-muted">Timeout <input v-model.number="timeout" type="number" min="1" class="input num h-[30px] w-20" /> s</label>
        <div class="flex-1" />
        <span v-if="saved" class="text-green">Saved</span>
        <span v-if="error" class="text-red" role="alert">{{ error }}</span>
        <button class="btn btn-primary" :disabled="busy('save')">{{ busy('save') ? 'Saving…' : 'Save' }}</button>
      </div>

      <section class="border-t border-line px-5 py-4 text-xs">
        <div class="mb-3 flex flex-wrap items-center gap-3">
          <span class="caps">Example: refresh Jellyfin after organizing</span>
          <div class="flex-1" />
          <button type="button" class="btn h-[28px] px-2.5 text-xs" @click="hooks.push({ event: example.event, command: example.command, enabled: true })">Add this hook</button>
        </div>
        <ol class="flex flex-col gap-3">
          <li>
            <div class="mb-1 font-medium text-text">1 · The hook</div>
            <div class="num rounded-md border border-line bg-panel-2 px-3 py-2"><span class="text-muted">{{ example.event }}</span> → {{ example.command }}</div>
          </li>
          <li>
            <div class="mb-1 font-medium text-text">2 · The script <span class="font-normal text-muted">· examples/hooks/jellyfin-refresh.sh, mounted into the container and executable</span></div>
            <pre class="num overflow-x-auto rounded-md border border-line bg-panel-2 px-3 py-2">{{ example.script }}</pre>
          </li>
          <li>
            <div class="mb-1 font-medium text-text">3 · What it receives <span class="font-normal text-muted">· environment variables</span></div>
            <pre class="num overflow-x-auto rounded-md border border-line bg-panel-2 px-3 py-2">{{ example.env }}</pre>
            <div class="mt-2 mb-1 text-muted">… and the event as JSON on stdin (shortened):</div>
            <pre class="num overflow-x-auto rounded-md border border-line bg-panel-2 px-3 py-2">{{ example.stdin }}</pre>
          </li>
          <li>
            <div class="mb-1 font-medium text-text">4 · Afterwards in Logs <span class="font-normal text-muted">· its output, or the exit code if it failed</span></div>
            <div class="num rounded-md border border-line bg-panel-2 px-3 py-2 break-all">{{ example.log }}</div>
          </li>
        </ol>
      </section>
    </form>

    <aside class="card text-xs">
      <div class="caps flex h-12 items-center px-5">Events of a package, in order</div>
      <ol class="px-5">
        <li v-for="(f, i) in flow" :key="f.name" class="relative flex gap-3 pb-3" :class="f.alt ? 'pl-5' : ''">
          <!-- Rail: a dot per step, the line runs on to the next main step. -->
          <span class="relative flex w-2.5 shrink-0 justify-center">
            <span class="mt-1 size-2.5 rounded-xs" :class="f.alt ? 'bg-red' : 'bg-green'" />
            <span v-if="i < flow.length - 1 && !f.alt" class="absolute top-4 bottom-[-12px] w-px bg-line-2" />
          </span>
          <div class="min-w-0">
            <div class="num font-medium text-text select-all">
              <span v-if="f.alt" class="font-sans font-normal text-red">or </span>{{ f.name }}
            </div>
            <div class="text-muted">{{ f.when }}</div>
            <div v-if="f.vars" class="num mt-0.5 text-accent">+ {{ f.vars.join(', ') }}</div>
          </div>
        </li>
      </ol>
      <div class="border-t border-line px-5 py-3">
        <span class="num font-medium text-text">queue_empty</span>
        <span class="text-muted"> · nothing left to download (no package variables)</span>
      </div>

      <div class="caps border-t border-line px-5 pt-5 pb-2">Every hook gets</div>
      <dl class="px-5">
        <div v-for="v in common" :key="v.name" class="flex flex-wrap justify-between gap-x-3 border-t border-line py-1.5 first:border-t-0">
          <dt class="num text-text select-all">{{ v.name }}</dt>
          <dd class="text-muted">{{ v.what }}</dd>
        </div>
      </dl>

      <div class="caps border-t border-line px-5 pt-5 pb-2">How it runs</div>
      <ul class="flex list-disc flex-col gap-1 px-5 pb-5 pl-8 text-muted">
        <li>As <code class="num text-text">sh -c "&lt;command&gt;"</code>, in the package folder (else the download folder)</li>
        <li>stdin: the event as JSON, e.g. <code class="num text-text">jq -r .package.name</code></li>
        <li>In the background; the exit code changes nothing, output goes to Logs</li>
        <li>Stopped after the timeout</li>
      </ul>
    </aside>
  </div>
</template>
