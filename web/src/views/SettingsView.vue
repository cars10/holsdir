<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useRoute } from 'vue-router'
import { api, errorMessage, type Schemas } from '../api/client'
import Icon from '../components/Icon.vue'
import ExtractionCard from '../components/ExtractionCard.vue'
import HooksCard from '../components/HooksCard.vue'
import LimitsCard from '../components/LimitsCard.vue'
import OrganizeCard from '../components/OrganizeCard.vue'

const tokens = ref<Schemas['ApiToken'][]>([])
const version = ref<string | null>(null)
const name = ref('')
const created = ref<string | null>(null)
const error = ref<string | null>(null)

async function load() {
  const { data } = await api.GET('/api/v1/tokens')
  tokens.value = data ?? []
}

async function create() {
  error.value = null
  const { data, error: err } = await api.POST('/api/v1/tokens', { body: { name: name.value } })
  if (err) {
    error.value = errorMessage(err)
    return
  }
  created.value = data.token
  name.value = ''
  await load()
}

async function revoke(id: string) {
  await api.DELETE('/api/v1/tokens/{id}', { params: { path: { id } } })
  await load()
}

function date(ts: number | null | undefined) {
  return ts ? new Date(ts * 1000).toLocaleString() : 'never'
}

// One section at a time; the open one is in the URL (?s=organize) so it can be linked.
const sections = [
  { key: 'downloads', label: 'Downloads' },
  { key: 'extraction', label: 'Extraction' },
  { key: 'organize', label: 'Organize' },
  { key: 'hooks', label: 'Hooks' },
  { key: 'tokens', label: 'API tokens' },
] as const
const route = useRoute()
const section = computed(() => sections.find((x) => x.key === route.query.s)?.key ?? 'downloads')

onMounted(async () => {
  load()
  version.value = (await api.GET('/api/v1/system')).data?.version ?? null
})
</script>

<template>
  <div class="grid items-start gap-4 lg:grid-cols-[180px_minmax(0,1fr)] lg:gap-6">
    <nav class="-mx-4 flex gap-1 overflow-x-auto px-4 lg:sticky lg:top-[76px] lg:mx-0 lg:flex-col lg:px-0" aria-label="Settings sections">
      <RouterLink
        v-for="x in sections"
        :key="x.key"
        :to="{ query: { s: x.key } }"
        replace
        class="focus-inset shrink-0 rounded-md px-3 py-2 font-medium whitespace-nowrap transition-colors"
        :class="section === x.key ? 'bg-accent/10 text-accent' : 'text-muted hover:bg-panel-2 hover:text-text'"
        :aria-current="section === x.key ? 'page' : undefined"
      >
        {{ x.label }}
      </RouterLink>
      <p v-if="version" class="num mt-4 hidden px-3 text-xs text-faint lg:block">holsdir {{ version }}</p>
    </nav>

    <div class="min-w-0">
      <LimitsCard v-if="section === 'downloads'" />
      <ExtractionCard v-if="section === 'extraction'" />
      <OrganizeCard v-if="section === 'organize'" />
      <HooksCard v-if="section === 'hooks'" />
      <div v-if="section === 'tokens'" class="card">
        <div class="px-4 pt-4 font-semibold">API tokens</div>
        <p class="px-4 pt-1 text-muted">
          For scripts and integrations: send
          <code class="num">Authorization: Bearer &lt;token&gt;</code>. API reference at <a href="/api/docs" class="text-accent" target="_blank">/api/docs</a>.
        </p>
        <form class="flex gap-2 p-4" @submit.prevent="create">
          <input v-model="name" class="input" placeholder="Token name, e.g. sonarr" maxlength="64" required />
          <button class="btn btn-primary shrink-0">Create token</button>
        </form>
        <p v-if="error" class="px-4 pb-3 text-red" role="alert">{{ error }}</p>
        <div v-if="created" class="mx-4 mb-4 rounded-lg border border-accent/40 bg-accent/10 p-3">
          <div class="mb-1 text-xs font-medium text-muted">Copy this token now. It won't be shown again.</div>
          <code class="num break-all">{{ created }}</code>
        </div>
        <ul>
          <li v-for="t in tokens" :key="t.id" class="flex items-center gap-3 border-t border-line px-4 py-3">
            <div class="min-w-0 flex-1">
              <div class="font-medium">{{ t.name }}</div>
              <div class="text-xs text-muted">
                Created {{ date(t.created_at) }} · last used
                {{ date(t.last_used_at) }}
              </div>
            </div>
            <button class="btn text-red" :aria-label="`Revoke ${t.name}`" @click="revoke(t.id)">
              <Icon name="trash" />
            </button>
          </li>
          <li v-if="!tokens.length" class="border-t border-line px-4 py-3 text-muted">No tokens yet.</li>
        </ul>
      </div>
    </div>
  </div>
  <p v-if="version" class="num text-xs text-faint lg:hidden">holsdir {{ version }}</p>
</template>
