import type { PadAudio } from '../padAudio'

export const zones = ['l2', 'r2', 'left', 'right', 'speaker'] as const
export type Zone = typeof zones[number]
export type Reading = {
  phase: 'idle' | 'rest' | 'press' | 'hold' | 'pulse' | 'release' | 'signal' | 'two' | 'one'
  travel: number
}
type Mode = 'ready' | 'running' | 'stopping' | 'confirm' | 'error' | 'summary'
type Verdict = 'ok' | 'issue'
type Pads = PadAudio[] | null | undefined

export function isTrigger(zone: Zone): boolean {
  return zone === 'l2' || zone === 'r2'
}

export function wiredPad(pads: Pads): PadAudio | undefined {
  const usb = pads?.filter(pad => pad.state !== 'bluetooth')
  return usb?.length === 1 && usb[0].session ? usb[0] : undefined
}

export function blocker(pads: Pads, zone: Zone, busy: boolean) {
  if (busy) return 'busy'
  if (pads === undefined) return 'checking'
  if (pads === null) return 'unknown'
  const pad = wiredPad(pads)
  if (!pad) return 'usb'
  // HID still works while Windows is enumerating the four-channel endpoint.
  if (isTrigger(zone)) return ''
  if (pad.state !== 'active') return pad.state
  if (pad.muted || pad.volume === 0) return 'muted'
  if (pad.muted === null || pad.volume === null || pad.channels === null || pad.rate === null) return 'unknown'
  if (pad.channels !== 4 || pad.rate !== 48000) return 'format'
  if (zone === 'speaker' && pad.primary) return 'routing'
  return ''
}

// The device reports trigger travel and attempted output only. No native
// completion is evidence that the player actually felt or heard the effect.
export class Guide {
  session?: number
  current: Zone = 'l2'
  mode: Mode = 'ready'
  request?: number
  reading: Reading = { phase: 'idle', travel: 0 }
  error = ''
  answers: Partial<Record<Zone, Verdict>> = {}

  get total() { return Object.keys(this.answers).length }
  get issues() { return zones.filter(zone => this.answers[zone] === 'issue') }
  get running() { return this.request !== undefined }

  connect(session: number | undefined) {
    if (session === this.session) return
    const stale = this.request
    this.session = session
    this.request = undefined
    this.restart()
    return stale
  }

  restart() {
    if (this.running) return
    this.answers = {}
    this.select('l2')
  }

  select(zone: Zone) {
    if (this.running || !zones.includes(zone)) return
    this.current = zone
    this.mode = 'ready'
    this.error = ''
    this.reading = { phase: 'idle', travel: 0 }
  }

  begin(request: number) {
    if (!this.session || this.running || this.mode === 'summary') return false
    this.select(this.current)
    delete this.answers[this.current]
    this.request = request
    this.mode = 'running'
    return true
  }

  update(request: number, reading: Reading) {
    if (this.request !== request || this.mode !== 'running') return false
    this.reading = reading
    return true
  }

  stop() {
    if (this.mode !== 'running') return
    this.mode = 'stopping'
    return this.request
  }

  finish(request: number, result: boolean | string) {
    if (request !== this.request) return false
    this.request = undefined
    this.reading = { phase: 'idle', travel: 0 }
    if (this.mode === 'stopping' || result === false || result === 'stopped') {
      this.mode = 'ready'
      this.error = 'stopped'
    } else if (result === true) {
      this.mode = 'confirm'
    } else {
      this.mode = 'error'
      this.error = result
    }
    return true
  }

  record(answer: Verdict) {
    if (!this.session || (this.mode !== 'confirm' && !(answer === 'issue' && this.mode === 'error'))) return
    this.answers[this.current] = answer
    const start = zones.indexOf(this.current) + 1
    const next = [...zones.slice(start), ...zones.slice(0, start)].find(zone => !this.answers[zone])
    if (next) this.select(next)
    else this.mode = 'summary'
  }
}
