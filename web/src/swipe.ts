import { nextTick, onMounted, onUnmounted, type Ref } from 'vue'

interface Swipe {
  /** The tab bar: the new tab is scrolled into view there, since on phones it is cut off. */
  strip: Ref<HTMLElement | null>
  /** What moves with the finger: the tab's content. */
  pane: Ref<HTMLElement | null>
  keys: readonly string[]
  current: () => string
  go: (key: string) => unknown
}

const MS = 100
const SLIDE = `transform ${MS}ms ease-out`

/**
 * Switches tabs with a sideways swipe anywhere on the page: the content follows the finger, and
 * past a threshold slides out while the next tab (left) or the previous one (right) slides in.
 */
export function useSwipe({ strip, pane, keys, current, go }: Swipe) {
  let x = 0
  let y = 0
  let dx = 0
  // null until the finger has moved enough to tell a swipe from a scroll.
  let axis: 'x' | 'y' | null = null
  let skip = true
  let sliding = false

  const neighbour = (by: number) => keys[keys.indexOf(current()) + by]
  const moveTo = (px: number, transition = '') => {
    if (!pane.value) return
    pane.value.style.transition = transition
    pane.value.style.transform = px ? `translateX(${px}px)` : ''
  }

  const start = (e: TouchEvent) => {
    const t = e.touches[0]!
    x = t.clientX
    y = t.clientY
    dx = 0
    axis = null
    // Screen edges belong to the browser's back/forward gesture.
    skip = sliding || e.touches.length > 1 || x < 24 || x > innerWidth - 24 || ownsSideways(e.target as Element)
  }
  const move = (e: TouchEvent) => {
    if (skip || axis === 'y') return
    const t = e.touches[0]!
    dx = t.clientX - x
    const dy = t.clientY - y
    if (!axis) {
      if (Math.abs(dx) > 10 && Math.abs(dx) > 1.5 * Math.abs(dy)) axis = 'x'
      else if (Math.abs(dy) > 10) axis = 'y'
      if (axis !== 'x') return
    }
    // No tab that way: resist, so it's clear nothing is there.
    moveTo(neighbour(dx < 0 ? 1 : -1) ? dx : dx / 4)
  }
  const end = async () => {
    if (skip || axis !== 'x') return
    const by = dx < 0 ? 1 : -1
    const next = neighbour(by)
    if (!next || Math.abs(dx) < 60) return moveTo(0, SLIDE)
    const width = pane.value?.offsetWidth ?? innerWidth
    const instant = matchMedia('(prefers-reduced-motion: reduce)').matches
    sliding = true
    try {
      if (!instant) {
        moveTo(-by * width, SLIDE)
        await wait()
      }
      await go(next)
      await nextTick()
      strip.value?.querySelector('[aria-selected="true"], [aria-current="page"]')?.scrollIntoView({ block: 'nearest', inline: 'nearest' })
      if (!instant) {
        moveTo(by * width)
        pane.value?.getBoundingClientRect() // commit the start position before sliding in
        moveTo(0, SLIDE)
        await wait()
      }
    } finally {
      moveTo(0)
      sliding = false
    }
  }

  onMounted(() => {
    addEventListener('touchstart', start, { passive: true })
    addEventListener('touchmove', move, { passive: true })
    addEventListener('touchend', end, { passive: true })
    addEventListener('touchcancel', end, { passive: true })
  })
  onUnmounted(() => {
    removeEventListener('touchstart', start)
    removeEventListener('touchmove', move)
    removeEventListener('touchend', end)
    removeEventListener('touchcancel', end)
  })
}

const wait = () => new Promise((r) => setTimeout(r, MS))

// Text fields, menus and anything that scrolls sideways (the tab bar itself) keep their own swipes.
function ownsSideways(el: Element | null): boolean {
  for (; el && el !== document.documentElement; el = el.parentElement) {
    if (el.matches('input, textarea, select, [popover]')) return true
    if (el.scrollWidth > el.clientWidth && /auto|scroll/.test(getComputedStyle(el).overflowX)) return true
  }
  return false
}
