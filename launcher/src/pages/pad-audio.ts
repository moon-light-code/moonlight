import { invoke } from '@tauri-apps/api/core'
import { icons } from '../controls'
import { padAudioRows, type PadAudio } from '../padAudio'
import { el, replaceContent, tx } from '../render'
import { state } from '../state'
import { showGuide, type PadGuide, type SaveLevel } from '../pad-test/dialog'
import { thumbnail } from '../pad-test/model'

let guide: PadGuide | undefined

export function openPadGuide(save: SaveLevel): void {
  if (guide || state.tab !== 'Settings' || !state.boot.platform.padAudio) return
  state.capturingBind = null
  guide = showGuide(pads, () => refreshPadAudio(true), () => {
    guide = undefined
    el('pad-guide-open')?.focus({ preventScroll: true })
  }, save)
}

let busy = false
let lastCheck = 0
let pads: PadAudio[] | null | undefined
// An Edge can replace a standard controller between scans. Give each model
// its own enumeration window without exposing device IDs to the webview.
let missingSince = new Map<boolean, number>()
let dismissed = ''
// Keep focus and avoid repeating unchanged announcements during polling.
const content = new WeakMap<HTMLElement, string>()

function drawPadAudio(): void {
  guide?.sync(pads)
  const host = el('pad-audio')
  if (!host) return
  const play = state.tab === 'Play'
  const enabled = state.config.launch.dsHaptics
  const warning = padAudioRows(pads ?? null, enabled, true, tx,
    pad => lastCheck - (missingSince.get(pad.edge) ?? lastCheck))
  if (warning !== dismissed) dismissed = ''
  const rows = play ? warning
    : pads === undefined ? tx('Checking…') : padAudioRows(pads, enabled, false, tx)
  host.hidden = !rows || (play && dismissed === warning)
  if (host.hidden) return

  const sound = pads?.some(pad => pad.state !== 'bluetooth')
  const html = `<div class="callout pad-audio-panel">
    <div class="callout-text">${rows}</div>
    <div class="callout-actions">
      ${sound ? `<button id="pad-sound" type="button" class="btn sm" data-action="open-link" data-link="sound-settings">${tx('Sound settings')}</button>` : ''}
      ${play
        ? `<button type="button" class="btn sm ghost" data-action="dismiss-pad-audio">${tx('Dismiss')}</button>`
        : `<button id="pad-recheck" type="button" class="btn sm ghost" data-action="recheck-pad-audio">${icons.refresh}${tx('Recheck')}</button>`}
    </div></div>${play ? '' : `
    <button type="button" class="pad-guide-open" id="pad-guide-open" data-action="open-pad-guide" aria-haspopup="dialog">
      <span class="pad-guide-mini" aria-hidden="true">${thumbnail}</span>
      <span><strong>${tx('Controller feedback test')}</strong>
        <span>${tx('Adaptive triggers, grip haptics and speaker')}</span></span>
      <svg viewBox="0 0 20 20" aria-hidden="true"><path d="m7 4 6 6-6 6" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/></svg>
    </button>`}`
  if (content.get(host) !== html) {
    content.set(host, html)
    replaceContent(host, html)
  }
  host.dataset.warning = warning
}

export function dismissPadAudio(): void {
  dismissed = el('pad-audio')?.dataset.warning ?? ''
  drawPadAudio()
}

export function mountPadAudio(parent: HTMLElement | null): void {
  if (!parent || !state.boot?.platform?.padAudio || el('pad-audio')) return
  const host = document.createElement('div')
  host.id = 'pad-audio'
  host.setAttribute('role', 'status')
  parent.prepend(host)
  drawPadAudio()
  void refreshPadAudio()
}

export async function refreshPadAudio(force = false): Promise<void> {
  if (!state.boot?.platform?.padAudio || !el('pad-audio') || document.hidden || busy) return
  // Use the existing 2.5 s settings timer, skipping every other tick.
  if (!force && Date.now() - lastCheck < 4500) return
  busy = true
  try {
    pads = await invoke<PadAudio[]>('dualsense_audio')
  } catch {
    pads = null
  } finally {
    lastCheck = Date.now()
    const waiting = new Map<boolean, number>()
    for (const pad of pads ?? []) {
      if (pad.state === 'missing') waiting.set(pad.edge, missingSince.get(pad.edge) ?? lastCheck)
    }
    missingSince = waiting
    busy = false
    drawPadAudio()
  }
}
