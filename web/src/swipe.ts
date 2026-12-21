import { nextTick, watchEffect, type Ref } from 'vue'

interface Swipe {
  /** The tab bar: the new tab is scrolled into view there, since on phones it is cut off. */
  strip: Ref<HTMLElement | null>
  /** What moves with the finger: the tab's content. */
  pane: Ref<HTMLElement | null>
  keys: () => readonly string[]
  current: () => string
  go: (key: string) => unknown
  /** Where swipes count: the page if not given. Areas are marked `data-swipe`, so the page's
   *  own swipe leaves them alone (a package's tabs inside the Downloads tabs). */
  area?: Ref<HTMLElement | null>
}

// Short and front-loaded: the tab should feel thrown, not carried.
const OUT_MS = 70
const IN_MS = 130
const slide = (ms: number) => `transform ${ms}ms cubic-bezier(0.2, 0.8, 0.2, 1)`

/**
 * Switches tabs with a sideways swipe anywhere on the page: the content follows the finger, and
 * past a threshold slides out while the next tab (left) or the previous one (right) slides in.
 */
export function useSwipe({ strip, pane, keys, current, go, area }: Swipe) {
  let x = 0
  let y = 0
  let dx = 0
  let t0 = 0
  // null until the finger has moved enough to tell a swipe from a scroll.
  let axis: 'x' | 'y' | null = null
  let skip = true
  let sliding = false

  const neighbour = (by: number) => keys()[keys().indexOf(current()) + by]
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
    t0 = e.timeStamp
    axis = null
    // Screen edges belong to the browser's back/forward gesture.
    skip = sliding || e.touches.length > 1 || x < 24 || x > innerWidth - 24 || ownsSideways(e.target as Element, !area)
  }
  const move = (e: TouchEvent) => {
    if (skip || axis === 'y') return
    const t = e.touches[0]!
    dx = t.clientX - x
    const dy = t.clientY - y
    if (!axis) {
      if (Math.abs(dx) > 6 && Math.abs(dx) > 1.5 * Math.abs(dy)) axis = 'x'
      else if (Math.abs(dy) > 8) axis = 'y'
      if (axis !== 'x') return
    }
    // Sideways now: keep the page from also scrolling up and down under the finger.
    if (e.cancelable) e.preventDefault()
    // No tab that way: resist, so it's clear nothing is there.
    moveTo(neighbour(dx < 0 ? 1 : -1) ? dx : dx / 4)
  }
  const end = async (e: Event) => {
    if (skip || axis !== 'x') return
    const by = dx < 0 ? 1 : -1
    const next = neighbour(by)
    // Far enough, or a quick flick (px per ms).
    const flick = Math.abs(dx) > 24 && Math.abs(dx) / Math.max(1, e.timeStamp - t0) > 0.3
    if (!next || (Math.abs(dx) < 60 && !flick)) return moveTo(0, slide(IN_MS))
    const width = pane.value?.offsetWidth ?? innerWidth
    const instant = matchMedia('(prefers-reduced-motion: reduce)').matches
    sliding = true
    try {
      if (!instant) {
        moveTo(-by * width, slide(OUT_MS))
        await wait(OUT_MS)
      }
      await go(next)
      await nextTick()
      strip.value?.querySelector('[aria-selected="true"], [aria-current="page"]')?.scrollIntoView({ block: 'nearest', inline: 'nearest' })
      if (!instant) {
        moveTo(by * width)
        pane.value?.getBoundingClientRect() // commit the start position before sliding in
        moveTo(0, slide(IN_MS))
        await wait(IN_MS)
      }
    } finally {
      moveTo(0)
      sliding = false
    }
  }

  // An area can come and go (a package's tabs only while it's open).
  watchEffect((onCleanup) => {
    const el: EventTarget | null = area ? area.value : window
    if (!el) return
    el.addEventListener('touchstart', start as EventListener, { passive: true })
    // Not passive: a sideways drag stops the page scrolling (see move).
    el.addEventListener('touchmove', move as EventListener, { passive: false })
    el.addEventListener('touchend', end, { passive: true })
    el.addEventListener('touchcancel', end, { passive: true })
    onCleanup(() => {
      el.removeEventListener('touchstart', start as EventListener)
      el.removeEventListener('touchmove', move as EventListener)
      el.removeEventListener('touchend', end)
      el.removeEventListener('touchcancel', end)
    })
  })
}

const wait = (ms: number) => new Promise((r) => setTimeout(r, ms))

// Text fields, menus and anything that scrolls sideways (the tab bar itself) keep their own swipes;
// for the page's swipe, so do swipe areas.
function ownsSideways(el: Element | null, page: boolean): boolean {
  for (; el && el !== document.documentElement; el = el.parentElement) {
    if (el.matches('input, textarea, select, [popover]') || (page && el.matches('[data-swipe]'))) return true
    if (el.scrollWidth > el.clientWidth && /auto|scroll/.test(getComputedStyle(el).overflowX)) return true
  }
  return false
}
