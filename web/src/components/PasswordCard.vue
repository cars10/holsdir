<script setup lang="ts">
import { ref } from 'vue'
import { useRouter } from 'vue-router'
import { useBusy } from '../busy'
import { useAuth } from '../stores/auth'

const auth = useAuth()
const router = useRouter()
const { busy, run } = useBusy()
const current = ref('')
const next = ref('')
const confirm = ref('')
const error = ref<string | null>(null)
const logoutError = ref<string | null>(null)
const saved = ref(false)

// One key: both replace or end this session.
const change = () =>
  run('session', async () => {
    saved.value = false
    error.value = next.value === confirm.value ? await auth.changePassword(current.value, next.value) : 'Passwords do not match'
    if (error.value) return
    saved.value = true
    current.value = next.value = confirm.value = ''
  })

const logoutAll = () =>
  run('session', async () => {
    logoutError.value = await auth.logoutAll()
    if (!logoutError.value) await router.push({ name: 'login' })
  })
</script>

<template>
  <div class="card">
    <form @submit.prevent="change">
      <div class="px-5 pt-5 font-semibold">Admin password</div>
      <p class="px-5 pt-1 text-muted">Changing it logs out all other browsers. API tokens keep working.</p>
      <div class="grid gap-6 p-5 sm:grid-cols-3">
        <div>
          <label class="label" for="pw-current">Current password</label>
          <input id="pw-current" v-model="current" type="password" class="input" autocomplete="current-password" required />
        </div>
        <div>
          <label class="label" for="pw-new">New password</label>
          <input id="pw-new" v-model="next" type="password" class="input" autocomplete="new-password" minlength="8" required />
          <p class="hint">8+ characters</p>
        </div>
        <div>
          <label class="label" for="pw-confirm">Confirm new password</label>
          <input id="pw-confirm" v-model="confirm" type="password" class="input" autocomplete="new-password" required />
        </div>
      </div>
      <div class="flex flex-wrap items-center gap-3 px-5 pb-5">
        <button class="btn btn-primary" :disabled="busy('session')">Change password</button>
        <span v-if="saved" class="text-green">Password changed</span>
        <span v-if="error" class="text-red" role="alert">{{ error }}</span>
      </div>
    </form>
    <div class="flex flex-wrap items-center gap-3 border-t border-line p-5">
      <p class="min-w-0 flex-1 text-muted">End every session, including this one.</p>
      <span v-if="logoutError" class="text-red" role="alert">{{ logoutError }}</span>
      <button class="btn" :disabled="busy('session')" @click="logoutAll">Log out everywhere</button>
    </div>
  </div>
</template>
