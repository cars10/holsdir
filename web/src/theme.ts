import { ref } from 'vue'

type Theme = 'dark' | 'light'

const KEY = 'holsdir-theme'

// index.html sets data-theme before first paint; start from there.
export const theme = ref<Theme>(document.documentElement.dataset.theme === 'light' ? 'light' : 'dark')

export function toggleTheme() {
  theme.value = theme.value === 'dark' ? 'light' : 'dark'
  document.documentElement.dataset.theme = theme.value
  try {
    localStorage.setItem(KEY, theme.value)
  } catch {
    // Storage blocked: the toggle still works for this page view.
  }
}
