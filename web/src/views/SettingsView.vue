<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { useBusy } from '../busy'
import { useSwipe } from '../swipe'
import { api, errorMessage, type Schemas } from '../api/client'
import Icon from '../components/Icon.vue'
import AccountsView from './AccountsView.vue'
import ExtractionCard from '../components/ExtractionCard.vue'
import HooksCard from '../components/HooksCard.vue'
import LogsView from './LogsView.vue'
import LimitsCard from '../components/LimitsCard.vue'
import OrganizeCard from '../components/OrganizeCard.vue'
import PasswordCard from '../components/PasswordCard.vue'
import SystemOverview from '../components/SystemOverview.vue'

const { busy, run } = useBusy()
const tokens = ref<Schemas['ApiToken'][]>([])
const name = ref('')
const created = ref<string | null>(null)
const error = ref<string | null>(null)

async function load() {
  const { data } = await api.GET('/api/v1/tokens')
  tokens.value = data ?? []
}

const create = () =>
  run('create', async () => {
    error.value = null
    const { data, error: err } = await api.POST('/api/v1/tokens', { body: { name: name.value } })
    if (err) {
      error.value = errorMessage(err)
      return
    }
    created.value = data.token
    name.value = ''
    await load()
  })

const revoke = (id: string) =>
  run(`revoke-${id}`, async () => {
    await api.DELETE('/api/v1/tokens/{id}', { params: { path: { id } } })
    await load()
  })

function date(ts: number | null | undefined) {
  return ts ? new Date(ts * 1000).toLocaleString() : 'never'
}

// One section at a time; the open one is in the path (/settings/organize) so it can be linked.
const sections = [
  { key: 'accounts', label: 'Accounts' },
  { key: 'downloads', label: 'Downloads' },
  { key: 'extraction', label: 'Extraction' },
  { key: 'organize', label: 'Organize' },
  { key: 'hooks', label: 'Hooks' },
  { key: 'tokens', label: 'API tokens' },
  { key: 'password', label: 'Password' },
  { key: 'logs', label: 'Logs' },
  { key: 'system', label: 'System' },
] as const
const route = useRoute()
const router = useRouter()
const section = computed(() => sections.find((x) => x.key === route.params.section)?.key ?? sections[0].key)

onMounted(load)

const strip = ref<HTMLElement | null>(null)
const pane = ref<HTMLElement | null>(null)
useSwipe({ strip, pane, keys: () => sections.map((x) => x.key), current: () => section.value, go: (key) => router.push(`/settings/${key}`) })
</script>

<template>
  <div class="grid items-start gap-6 lg:grid-cols-[200px_minmax(0,1fr)] lg:gap-10">
    <nav ref="strip" class="no-scrollbar -mx-4 flex gap-1 overflow-x-auto px-4 lg:sticky lg:top-[104px] lg:mx-0 lg:flex-col lg:px-0" aria-label="Settings sections">
      <RouterLink
        v-for="x in sections"
        :key="x.key"
        :to="`/settings/${x.key}`"
        class="focus-inset flex h-9 shrink-0 items-center rounded-md px-3 font-medium whitespace-nowrap transition-colors duration-100"
        :class="section === x.key ? 'bg-panel-2 text-text shadow-[inset_2px_0_0_var(--accent)]' : 'text-muted hover:bg-panel-2 hover:text-text'"
        :aria-current="section === x.key ? 'page' : undefined"
      >
        {{ x.label }}
      </RouterLink>
    </nav>

    <div ref="pane" class="min-w-0">
      <LimitsCard v-if="section === 'downloads'" />
      <AccountsView v-if="section === 'accounts'" />
      <ExtractionCard v-if="section === 'extraction'" />
      <OrganizeCard v-if="section === 'organize'" />
      <HooksCard v-if="section === 'hooks'" />
      <PasswordCard v-if="section === 'password'" />
      <LogsView v-if="section === 'logs'" />
      <template v-if="section === 'system'">
        <SystemOverview />
        <p class="mt-3 text-xs text-faint">This product uses the TMDB API but is not endorsed or certified by TMDB.</p>
      </template>
      <div v-if="section === 'tokens'" class="card">
        <div class="px-5 pt-5 font-semibold">API tokens</div>
        <p class="px-5 pt-1 text-muted">
          For scripts and integrations: send
          <code class="num">Authorization: Bearer &lt;token&gt;</code>. API reference at <a href="/api/docs" class="text-accent" target="_blank">/api/docs</a>.
        </p>
        <form class="flex gap-2 p-5" @submit.prevent="create">
          <input v-model="name" class="input" placeholder="Token name, e.g. sonarr" maxlength="64" required />
          <button class="btn btn-primary shrink-0" :disabled="busy('create')">Create token</button>
        </form>
        <p v-if="error" class="px-5 pb-3 text-red" role="alert">{{ error }}</p>
        <div v-if="created" class="mx-4 mb-4 rounded-lg border border-accent/40 bg-accent/10 p-3">
          <div class="mb-1 text-xs font-medium text-muted">Copy this token now. It won't be shown again.</div>
          <code class="num break-all">{{ created }}</code>
        </div>
        <ul>
          <li v-for="t in tokens" :key="t.id" class="flex items-center gap-3 border-t border-line px-5 py-3">
            <div class="min-w-0 flex-1">
              <div class="font-medium">{{ t.name }}</div>
              <div class="text-xs text-muted">
                Created {{ date(t.created_at) }} · last used
                {{ date(t.last_used_at) }}
              </div>
            </div>
            <button class="btn text-red" :disabled="busy(`revoke-${t.id}`)" :aria-label="`Revoke ${t.name}`" @click="revoke(t.id)">
              <Icon name="trash" />
            </button>
          </li>
          <li v-if="!tokens.length" class="border-t border-line px-5 py-3 text-muted">No tokens yet.</li>
        </ul>
      </div>
    </div>
  </div>
</template>
