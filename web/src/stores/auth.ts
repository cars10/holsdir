import { defineStore } from 'pinia'
import { ref } from 'vue'
import { api, errorMessage, type Schemas } from '../api/client'

export const useAuth = defineStore('auth', () => {
  const status = ref<Schemas['AuthStatus'] | null>(null)

  async function refresh() {
    const { data } = await api.GET('/api/v1/auth/status')
    status.value = data ?? null
    return status.value
  }

  /** Returns an error message, or null on success. */
  async function setup(setupToken: string, password: string) {
    const { error } = await api.POST('/api/v1/auth/setup', {
      body: { setup_token: setupToken, password },
    })
    if (error) return errorMessage(error)
    await refresh()
    return null
  }

  async function login(password: string) {
    const { error, response } = await api.POST('/api/v1/auth/login', { body: { password } })
    if (response.status === 401) return 'Wrong password'
    if (error) return errorMessage(error)
    await refresh()
    return null
  }

  async function logout() {
    await api.POST('/api/v1/auth/logout')
    await refresh()
  }

  /** Ends all other sessions; this one goes on with the new cookie. */
  async function changePassword(current: string, next: string) {
    const { error } = await api.PUT('/api/v1/auth/password', { body: { current_password: current, new_password: next } })
    return error ? errorMessage(error) : null
  }

  async function logoutAll() {
    const { error } = await api.POST('/api/v1/auth/logout-all')
    if (error) return errorMessage(error)
    await refresh()
    return null
  }

  return { status, refresh, setup, login, logout, changePassword, logoutAll }
})
