import { ref } from 'vue'
import type { Router } from 'vue-router'

// Links or a container picked up anywhere in the app, waiting for the Add links view to take them.
export const incoming = ref<{ text?: string; file?: File } | null>(null)
export const dragging = ref(false)

export function editable(t: EventTarget | null) {
  return t instanceof HTMLElement && (t.isContentEditable || ['INPUT', 'TEXTAREA', 'SELECT'].includes(t.tagName))
}

function take(router: Router, data: DataTransfer | null, kind: 'paste' | 'drop') {
  if (!data) return false
  const file = data.files[0]
  const text = (kind === 'drop' && data.getData('text/uri-list')) || data.getData('text/plain')
  if (!file && !text.trim()) return false
  incoming.value = file ? { file } : { text }
  if (router.currentRoute.value.path !== '/add') router.push('/add')
  return true
}

// The paste event covers Ctrl+V, Cmd+V and the browser's Paste menu alike.
// Returns the cleanup for onUnmounted.
export function listenGlobally(router: Router) {
  const onPaste = (e: ClipboardEvent) => {
    if (editable(e.target)) return // normal pasting into fields stays untouched
    if (take(router, e.clipboardData, 'paste')) e.preventDefault()
  }
  const onDragOver = (e: DragEvent) => {
    const types = e.dataTransfer?.types ?? []
    if (!types.includes('Files') && !types.includes('text/uri-list')) return
    e.preventDefault() // needed so the browser allows the drop instead of opening the file
    dragging.value = true
  }
  const onDragLeave = (e: DragEvent) => {
    if (!e.relatedTarget) dragging.value = false // left the window
  }
  const onDrop = (e: DragEvent) => {
    dragging.value = false
    if (take(router, e.dataTransfer, 'drop')) e.preventDefault()
  }
  window.addEventListener('paste', onPaste)
  window.addEventListener('dragover', onDragOver)
  window.addEventListener('dragleave', onDragLeave)
  window.addEventListener('drop', onDrop)
  return () => {
    window.removeEventListener('paste', onPaste)
    window.removeEventListener('dragover', onDragOver)
    window.removeEventListener('dragleave', onDragLeave)
    window.removeEventListener('drop', onDrop)
  }
}
