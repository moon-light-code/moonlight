import type { ProcessStatus } from './types'

const key = 'vodka.playtime.ms'

// Count launcher-observed Play sessions, including loading and menus. Persist
// elapsed time only, so a launcher restart can never count time spent closed.
export class Playtime {
  private saved = 0
  private since: number | null = null

  constructor() {
    try {
      const ms = Number(localStorage.getItem(key))
      if (Number.isSafeInteger(ms) && ms > 0) this.saved = ms
    } catch { /* Storage can be disabled. Keep tracking in memory. */ }
  }

  total(now = performance.now()): number {
    return this.saved + (this.since === null ? 0 : Math.max(0, now - this.since))
  }

  status({ active, kind }: Pick<ProcessStatus, 'active' | 'kind'>, now = performance.now()): void {
    if (active && kind === 'play') {
      this.since ??= now
    } else {
      this.checkpoint(now)
      this.since = null
    }
  }

  checkpoint(now = performance.now()): void {
    if (this.since === null) return
    this.saved = this.total(now)
    this.since = now
    try {
      localStorage.setItem(key, String(Math.floor(this.saved)))
    } catch { /* A failed write must not interrupt process status updates. */ }
  }
}
