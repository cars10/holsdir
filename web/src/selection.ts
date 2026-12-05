import { computed, ref } from 'vue'

// Ticked packages in a list (staged, Up next, Downloads). Ids that left the list stay in the set
// but never count: `chosen` only has what is still listed.
export function useSelection<T extends { id: string }>(items: () => T[]) {
  const selected = ref(new Set<string>())
  const chosen = computed(() => items().filter((p) => selected.value.has(p.id)))
  const all = computed(() => items().length > 0 && chosen.value.length === items().length)
  const some = computed(() => chosen.value.length > 0 && !all.value)

  function set(id: string, on: boolean) {
    const next = new Set(selected.value)
    if (on) next.add(id)
    else next.delete(id)
    selected.value = next
  }
  const setAll = (on: boolean) => (selected.value = new Set(on ? items().map((p) => p.id) : []))
  const has = (id: string) => selected.value.has(id)

  return { selected, chosen, all, some, set, setAll, has }
}
