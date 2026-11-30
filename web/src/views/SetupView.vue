<script setup lang="ts">
import { ref } from 'vue'
import { useRouter } from 'vue-router'
import AuthLayout from '../components/AuthLayout.vue'
import { useAuth } from '../stores/auth'

const auth = useAuth()
const router = useRouter()
const setupToken = ref('')
const password = ref('')
const confirm = ref('')
const error = ref<string | null>(null)
const busy = ref(false)

async function submit() {
  if (password.value !== confirm.value) {
    error.value = 'Passwords do not match'
    return
  }
  busy.value = true
  error.value = await auth.setup(setupToken.value.trim(), password.value)
  busy.value = false
  if (!error.value) router.push({ name: 'wizard', params: { step: auth.status?.onboarding ?? 'accounts' } })
}
</script>

<template>
  <AuthLayout title="Welcome to holsdir" subtitle="Set the admin password.">
    <form class="flex flex-col gap-6" @submit.prevent="submit">
      <div>
        <label class="label" for="token">Setup token</label>
        <input id="token" v-model="setupToken" class="input num" autocomplete="off" spellcheck="false" required />
        <p class="hint">From the server log:</p>
        <code class="num mt-2 block rounded-md border border-line-2 bg-bg px-3 py-2 text-[12px] text-text select-all">docker compose logs holsdir | grep token</code>
      </div>
      <div>
        <label class="label" for="pw">Password</label>
        <input id="pw" v-model="password" type="password" class="input" autocomplete="new-password" minlength="8" required />
        <p class="hint">8+ characters</p>
      </div>
      <div>
        <label class="label" for="pw2">Confirm password</label>
        <input id="pw2" v-model="confirm" type="password" class="input" autocomplete="new-password" required />
      </div>
      <p v-if="error" class="text-red" role="alert">{{ error }}</p>
      <button class="btn btn-primary h-10" :disabled="busy">{{ busy ? 'Saving…' : 'Create password' }}</button>
    </form>
  </AuthLayout>
</template>
