// "PROGRESS" counts all containers. "prepared" counts successful containers
// in its numerator and lists skipped containers separately.
export class ShaderStats {
  done: number | null = null
  total: number | null = null
  cached: number | null = null
  newlyTranslated: number | null = null
  pipelines: number | null = null
  skipped: number | null = null
  workers: number | null = null
  history: 'listing' | 'empty' | 'replay' | null = null
  pso: { done: number, total: number, cached: number, built: number, slots: number } | null = null
  psoSkipped = 0
  compatibility = false
  compileLimit: { reason: 'commit' | 'ram', workers: number } | null = null

  ingest(text: string): boolean {
    // Keep the original shader denominator for readiness and compatibility checks.
    const pool = text.match(/^PREPARE_WORKERS (\d+)$/)
    if (pool) {
      this.workers = Number(pool[1])
      return true
    }
    if (text === 'PSO_LISTING' || text === 'PSO_EMPTY') {
      this.history = text === 'PSO_LISTING' ? 'listing' : 'empty'
      return true
    }
    const replay = text.match(/^PSO_PROGRESS (\d+) (\d+) (\d+) (\d+) (\d+)$/)
    if (replay) {
      const [done, total, cached, built, slots] = replay.slice(1).map(Number)
      if (![done, total, cached, built, slots].every(Number.isSafeInteger) || done > total) return false
      this.history = 'replay'
      this.pso = { done, total, cached, built, slots }
      return true
    }
    const gaps = text.match(/^PSO_SKIPPED (\d+)$/)
    if (gaps) {
      this.psoSkipped = Number(gaps[1])
      return true
    }
    if (this.history) return false
    // This is the cap for new work, independent of progress and the size of the worker pool.
    if (text === 'COMPILE_LIMIT none 0') {
      this.compileLimit = null
      return true
    }
    const limit = text.match(/^COMPILE_LIMIT (commit|ram) ([12])$/)
    if (limit) {
      this.compileLimit = { reason: limit[1] === 'commit' ? 'commit' : 'ram', workers: Number(limit[2]) }
      return true
    }

    const prepared = text.match(/^\s*prepared\s+(\d+)\/(\d+) shaders \((\d+) cached, (\d+) newly translated, (\d+) pipelines, (\d+) skipped\)/i)
    if (prepared) {
      const [ok, total, cached, translated, pipelines, skipped] = prepared.slice(1).map(Number)
      this.compileLimit = null
      this.compatibility = false
      this.done = ok + skipped
      this.total = total
      this.cached = cached
      this.newlyTranslated = translated
      this.pipelines = pipelines
      this.skipped = skipped
      return true
    }

    const progress = text.match(/^\s*PROGRESS\s+(\d+)\/(\d+)/i)
    const counts = progress ?? text.match(/^\s*programs\s+(\d+)\s+translated\s+of\s+(\d+)/i)
    if (counts) {
      this.done = Number(counts[1])
      this.total = Number(counts[2])
      this.compatibility = !progress
      return true
    }

    // Legacy translate reports pipelines per stage. Duplicate input containers
    // say nothing about disk cache hits.
    const hits = text.match(/\b(?:cached|cache\s*hits?)[=:\s]+(\d+)/i)
    const pipes = text.match(/\bpipelines[=:\s]+(\d+)/i)
    const stage = text.match(/\bvalidated,\s+(\d+) pipelines\b/i)
    if (hits) this.cached = Number(hits[1])
    if (pipes) this.pipelines = Number(pipes[1])
    else if (stage) this.pipelines = (this.pipelines ?? 0) + Number(stage[1])
    return !!(hits || pipes || stage)
  }

  get label(): string {
    return this.compatibility ? 'Translated' : 'Processed'
  }

  summary(interrupted: boolean, t: (text: string) => string = text => text, locale?: string): string {
    const incomplete = interrupted || (!this.compatibility && this.done != null && this.total != null && this.done < this.total)
    const parts = [incomplete ? t('Shader preparation incomplete') : t('Shader preparation finished')]
    if (this.done != null && this.total != null) {
      parts.push(t(this.label) + ' ' + this.done.toLocaleString(locale) + ' / ' + this.total.toLocaleString(locale))
    }
    if (this.cached != null) parts.push(t('Cached') + ' ' + this.cached.toLocaleString(locale))
    if (this.newlyTranslated != null) parts.push(t('Newly translated') + ' ' + this.newlyTranslated.toLocaleString(locale))
    if (this.pipelines != null && !this.history) parts.push(t('Pipelines') + ' ' + this.pipelines.toLocaleString(locale))
    if (this.skipped != null) parts.push(t('Skipped') + ' ' + this.skipped.toLocaleString(locale))
    if (this.history === 'empty') parts.push(t('No recorded PSOs yet. Play once, then prepare again.'))
    if (this.pso) {
      const p = this.pso
      parts.push('PSO ' + p.done + '/' + p.total, t('Cached') + ' ' + p.cached,
        t('Compiled') + ' ' + p.built, t('Skipped') + ' ' + this.psoSkipped)
    }
    return parts.join(' · ')
  }
}
