import { Channel, invoke } from '@tauri-apps/api/core'
import { icons, padLevelChoices } from '../controls'
import { t } from '../i18n'
import type { PadAudio } from '../padAudio'
import { isBusyProcess, tx } from '../render'
import { state } from '../state'
import type { PadLevel } from '../types'
import { attachPadInput, type PadButton } from './input'
import { esc } from '../ui'
import { blocker, Guide, isTrigger, wiredPad, zones, type Reading, type Zone } from './guide'
import { model } from './model'
import './dialog.css'

type Pads = PadAudio[] | null | undefined
export type PadGuide = ReturnType<typeof showGuide>
export type SaveLevel = (key: 'dsSpeakerLevel' | 'dsHapticLevel', value: PadLevel) => void

const playIcon = '<svg viewBox="0 0 20 20" aria-hidden="true"><path fill="currentColor" d="M5 3.8a1 1 0 0 1 1.55-.83l9.2 6.2a1 1 0 0 1 0 1.66l-9.2 6.2A1 1 0 0 1 5 16.2Z"/></svg>'
const stopIcon = '<svg viewBox="0 0 20 20" aria-hidden="true"><rect x="4" y="4" width="12" height="12" fill="currentColor" rx="2"/></svg>'
const controllerIcon = '<svg viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M7 5.5h10q3 0 4 5l1 6c.6 3.9-2.5 4.3-4.5 1.9l-2-2.4h-7l-2 2.4C4.5 20.8 1.4 20.4 2 16.5l1-6q1-5 4-5Z"/><path d="M5.6 10.8H10M7.8 8.6V13M15 11.8h.2M17.7 9.3h.2"/></svg>'
const issueIcon = '<svg viewBox="0 0 20 20" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M10 5v6M10 15h.01"/></svg>'

function help(code: string, zone: Zone): string {
  switch (code) {
    case 'busy': return t('Stop the game before testing.')
    case 'checking': return t('Checking…')
    case 'usb': return t('Connect one controller by USB to test feedback.')
    case 'missing': return t('Waiting for controller audio. Check the USB data cable.')
    case 'disabled': return t('Enable the controller playback device in Windows.')
    case 'muted': return t('Unmute the controller and raise its volume above zero.')
    case 'format': return t('USB haptics need four channels at 48 kHz.')
    case 'unknown': return t('Could not check controller audio.')
    case 'routing': return t('Windows sends audio to the controller. Choose your speakers or headphones and keep the controller enabled.')
    case 'audio': return t('Check controller audio in Sound settings.')
    case 'press': return t('No press detected. Try again and reach 35% travel.')
    case 'release': return t('Release {0} fully, then try again.', zone.toUpperCase())
    case 'early': return t('Hold a little longer until the pulse ends.')
    case 'stopped': return t('Test stopped.')
    default: return t('Test failed. Close other controller apps and reconnect by USB.')
  }
}

function instructions(zone: Zone, confirm: boolean): string {
  if (isTrigger(zone)) return confirm
    ? t('Did you feel resistance followed by a pulse?')
    : t('Gently press {0} to 35%. Hold for a second, then release after the pulse.', zone.toUpperCase())
  if (zone === 'speaker') return confirm
    ? t('Did the sound come from the controller?')
    : t('Listen for one short beep below the touchpad.')
  return confirm
    ? t('Did you feel two crisp taps on the highlighted side?')
    : t('Hold both grips. Only the blue side should tap twice, without a long buzz.')
}

function prompt(phase: Reading['phase'], zone: Zone): string {
  const label = zone.toUpperCase()
  switch (phase) {
    case 'rest':
    case 'release': return t('Release {0}', label)
    case 'press': return t('Press {0} slowly', label)
    case 'hold': return t('Keep holding')
    case 'pulse': return t('Trigger pulse')
    default: return t('Trigger travel')
  }
}

// The outline and symbol share a single 24 × 24 viewBox. Text baselines
// and fallback fonts must never affect the position of a pad symbol.
const faces = {
  cross: '<path d="M7.4 7.4 16.6 16.6 M16.6 7.4 7.4 16.6"/>',
  circle: '<circle cx="12" cy="12" r="5.8"/>',
  triangle: '<path d="M12 6.5 18.3 17.5H5.7Z"/>',
  square: '<rect x="6.8" y="6.8" width="10.4" height="10.4" rx=".65"/>',
}

function command(id: string, label: string, primary = false, icon = ''): string {
  const key = primary ? 'cross' : id === 'stop' ? 'circle' : id === 'issue' ? 'triangle' : 'square'
  return `<button type="button" data-cmd="${id}" data-pad="${key}" class="pt-btn${primary ? ' pt-primary' : ''}">
    <span class="pt-key" aria-hidden="true"><svg viewBox="0 0 24 24" fill="none">
      <circle class="pt-disc" cx="12" cy="12" r="11.4" stroke-width="1.2"/>
      <g stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">${faces[key]}</g>
    </svg></span>${icon}${label}</button>`
}

function signalDiagram(speaker: boolean) {
  const heights = Array.from({ length: 58 }, (_, i) => {
    const dist = Math.min(Math.abs(i - 14), Math.abs(i - 43))
    return speaker ? 3 + 26 * Math.exp(-(((i - 28) / 14) ** 2)) * (.38 + .62 * Math.abs(Math.sin(i * .77)))
      : dist < 3 ? [31, 17, 7][dist] : 3
  })
  return `<div class="pt-wave" aria-hidden="true">${heights.map(h => `<i style="height:${Math.round(h)}px"></i>`).join('')}</div>`
}

export function showGuide(initial: Pads, refresh: () => Promise<void>, closed: () => void, save: SaveLevel) {
  const g = new Guide()
  let pads = initial
  let disposed = false
  let previous = ''
  const names = { l2: 'L2', r2: 'R2', left: t('Left grip'), right: t('Right grip'), speaker: t('Speaker') }
  const dialog = document.createElement('dialog')
  dialog.className = 'pt-dialog'
  dialog.setAttribute('aria-labelledby', 'pt-title')
  dialog.innerHTML = `<div class="pt-header">
    <h2 id="pt-title" tabindex="-1" autofocus>${controllerIcon}${tx('Controller feedback test')}</h2>
    <span class="pt-device" dir="ltr"></span>
    <button type="button" data-cmd="exit" class="pt-exit" aria-label="${tx('Close')}">${icons.close}</button>
  </div>
  <div class="pt-content">
    <div class="pt-figure">
      <div class="pt-stage">${model(names)}</div>
      <div class="pt-steps" role="group" aria-label="${tx('Controller feedback test')}" dir="ltr">
        ${zones.map((zone, i) => `<button type="button" data-select="${zone}" class="pt-step">
          <span class="pt-index">${i + 1}</span><span dir="auto">${esc(names[zone])}</span>
        </button>`).join('')}
      </div>
    </div>
    <section class="pt-info" aria-labelledby="pt-name">
      <div class="pt-count" dir="ltr"><b></b><div>${zones.map(() => '<i></i>').join('')}</div></div>
      <div class="pt-message" aria-live="polite" aria-atomic="true">
        <h3 id="pt-name"></h3><p id="pt-description"></p>
      </div>
      <div class="pt-readout">
        <div class="pt-travel">
          <div><span id="pt-prompt" role="status"></span><strong dir="ltr">0%</strong></div>
          <div class="pt-track" role="meter" aria-label="${tx('Trigger travel')}" aria-valuemin="0" aria-valuemax="100" aria-valuenow="0"><i></i></div>
        </div>
        <div class="pt-audio"></div>
        <div class="pt-prep" role="status" hidden>${tx('Hold both grips')} <b></b></div>
        <div class="pt-verdict"></div>
      </div>
      <div class="pt-level" role="group" aria-labelledby="pt-strength" hidden>
        <div><span id="pt-strength"></span><span class="pt-arrows" aria-hidden="true">↑ ↓</span></div>
        <div class="pt-level-options">${padLevelChoices.map(([value, label]) =>
          `<button type="button" data-level="${value}">${tx(label)}</button>`).join('')}</div>
        <small>${tx('Saved for the next game launch.')}</small>
      </div>
      <div class="pt-switch"><span aria-hidden="true" dir="ltr">← →</span> ${tx('Switch test')}</div>
      <div class="pt-actions"></div>
    </section>
  </div>`

  const get = <T extends HTMLElement = HTMLElement>(selector: string) => dialog.querySelector<T>(selector)!
  const node = {
    device: get('.pt-device'), title: get('#pt-name'), copy: get('#pt-description'),
    count: get('.pt-count b'), prep: get('.pt-prep'), second: get('.pt-prep b'), buttons: get('.pt-actions'),
    travel: get('.pt-travel'), track: get('.pt-track'), percent: get('.pt-travel strong'),
    prompt: get('#pt-prompt'), audio: get('.pt-audio'), verdict: get('.pt-verdict'),
    level: get('.pt-level'), strength: get('#pt-strength'), change: get('.pt-switch'),
    levels: [...dialog.querySelectorAll<HTMLButtonElement>('[data-level]')],
    steps: [...dialog.querySelectorAll<HTMLButtonElement>('.pt-step')],
    parts: [...dialog.querySelectorAll<SVGGElement>('[data-part]')],
    segments: [...dialog.querySelectorAll<HTMLElement>('.pt-count i')],
  }
  const check = () => blocker(pads, g.current, isBusyProcess() || state.runtimeBusy || state.updateInstalling)
  const field = () => g.current === 'speaker' ? 'dsSpeakerLevel' : 'dsHapticLevel'
  const level = () => state.config?.launch?.[field()] ?? (g.current === 'speaker' ? 'strong' : 'original')
  function meter() {
    const { phase, travel } = g.reading
    dialog.dataset.phase = phase
    const countdown = phase === 'two' ? 2 : phase === 'one' ? 1 : 0
    node.prep.hidden = !countdown
    if (countdown) node.second.textContent = String(countdown)
    const percent = Math.floor(travel * 100 / 255)
    node.percent.textContent = percent + '%'
    node.track.setAttribute('aria-valuenow', String(percent))
    node.track.style.setProperty('--travel', percent + '%')
    const caption = prompt(phase, g.current)
    if (node.prompt.textContent !== caption) node.prompt.textContent = caption
  }

  function actions(block: string) {
    const run = command('start', tx('Start test'), true, playIcon)
    const retry = command('start', tx('Test again'), false, icons.refresh)
    const fail = command('issue', tx('Did not work'))
    if (g.running) return command('stop', tx('Stop'), false, stopIcon)
    if (g.mode === 'summary') {
      return command('exit', tx('Finish'), true, icons.check)
        + (g.issues.length ? command('review', tx('Retest problems'), false, icons.refresh)
          : command('restart', tx('Start over'), false, icons.refresh))
    }
    if (block) return command('refresh', tx('Recheck'), true, icons.refresh)
      + (!['busy', 'usb', 'checking'].includes(block) ? command('audio', tx('Sound settings')) : '')
    if (g.mode === 'confirm') return command('ok', tx('Works as expected'), true, icons.check)
      + `<div>${fail}${retry}</div>`
    if (g.mode === 'error') return command('start', tx('Retry'), true, icons.refresh) + fail
    return g.answers[g.current] ? command('start', tx('Test again'), true, icons.refresh) : run
  }

  function draw(focus = false) {
    if (disposed) return
    const pad = wiredPad(pads)
    const block = check()
    const summary = g.mode === 'summary'
    const showBlock = !summary && !g.running && block
    const zone = g.current
    const index = zones.indexOf(zone)
    const issues = g.issues
    const code = showBlock || g.error
    const key = JSON.stringify([pad?.edge, g.session, zone, g.mode, g.answers, code, block, level()])
    if (key === previous) return
    previous = key
    const restore = node.buttons.contains(document.activeElement)
    dialog.dataset.mode = g.mode
    dialog.dataset.tone = summary ? (issues.length ? 'issue' : 'ok') : code ? 'warning' : ''
    node.device.textContent = pad ? (pad.edge ? 'DualSense Edge · USB' : 'DualSense · USB') : 'DualSense'
    node.device.classList.toggle('is-connected', !!pad)
    node.count.textContent = summary ? '5 / 5' : `0${index + 1} / 05`
    zones.forEach((id, i) => {
      const selected = !summary && zone === id
      const status = g.answers[id] || ''
      const button = node.steps[i]
      button.disabled = g.running
      button.setAttribute('aria-pressed', String(selected))
      const caption = status === 'ok' ? t('Works as expected') : status === 'issue' ? t('Needs review') : ''
      button.setAttribute('aria-label', [names[id], caption].filter(Boolean).join(' · '))
      const mark = button.querySelector('.pt-index')!
      mark.innerHTML = status === 'ok' ? icons.check : status === 'issue' ? issueIcon : String(i + 1)
      for (const element of [node.parts[i], button, node.segments[i]]) {
        element.dataset.result = status
        element.classList.toggle('is-selected', selected)
      }
    })
    for (const hot of dialog.querySelectorAll<HTMLButtonElement>('.pt-hot')) hot.disabled = g.running
    node.title.textContent = summary
      ? issues.length ? t('Needs review') : t('All five tests passed')
      : isTrigger(zone) ? t('{0} adaptive trigger', names[zone]) : names[zone]
    node.copy.textContent = summary ? (issues.length
      ? issues.map(id => names[id]).join(' · ') : t('You confirmed the triggers, both grips and the speaker.'))
      : code ? help(code, zone) : instructions(zone, g.mode === 'confirm')
    node.travel.hidden = !!(summary || showBlock || !isTrigger(zone) || g.mode === 'confirm')
    node.audio.hidden = !!(summary || showBlock || isTrigger(zone) || g.mode === 'confirm')
    node.verdict.hidden = !!showBlock || (!summary && g.mode !== 'confirm')
    node.level.hidden = !!(summary || showBlock || isTrigger(zone) || g.running || g.mode === 'confirm')
    node.change.hidden = summary || !!showBlock || g.running || g.mode === 'confirm' || !node.level.hidden
    node.strength.textContent = zone === 'speaker' ? t('Controller speaker volume') : t('Grip haptics')
    for (const option of node.levels) option.setAttribute('aria-pressed', String(option.dataset.level === level()))
    if (!node.audio.hidden) node.audio.innerHTML = signalDiagram(zone === 'speaker')
    if (!node.verdict.hidden) node.verdict.innerHTML = summary
      ? `<b>${5 - issues.length} / 5</b> ${tx('Works as expected')}`
      : `<span class="pt-sent" aria-hidden="true"></span> ${tx('Signal sent')}`
    meter()
    node.buttons.innerHTML = actions(block)
    const stop = dialog.querySelector<HTMLButtonElement>('[data-cmd="stop"]')
    if (stop) stop.disabled = g.mode === 'stopping'
    // Never focus a positive verdict as a side effect of sending output.
    if (focus || restore) {
      if (g.mode === 'confirm') get('#pt-title').focus({ preventScroll: true })
      else node.buttons.querySelector('button')?.focus({ preventScroll: true })
    }
  }

  function stop(request = g.stop()) {
    if (request === undefined) return
    void invoke('stop_pad_feedback', { request }).catch(() => {})
    draw()
  }

  function sync(next: Pads) {
    if (disposed) return
    pads = next
    const stale = g.connect(wiredPad(pads)?.session)
    input.sync(g.session)
    if (stale !== undefined) stop(stale)
    if (g.running && check()) stop()
    if (g.mode === 'confirm' && check()) g.select(g.current)
    draw()
  }

  async function start() {
    if (disposed || check() || !dialog.open || document.hidden) return
    const request = crypto.getRandomValues(new Uint32Array(1))[0]
    if (!g.begin(request)) return
    draw(true)
    const progress = new Channel<Reading>(reading => {
      if (!disposed && g.update(request, reading)) meter()
    })
    let result: boolean | string
    try {
      result = await invoke<boolean>('test_pad_feedback', { request, session: g.session, kind: g.current, level: level(), progress })
    } catch (error) {
      result = String(error)
    }
    if (!disposed && g.finish(request, result)) {
      draw(true)
      void refresh()
    }
  }

  function indicate(online: boolean) {
    dialog.classList.toggle('is-wired', online)
  }

  function press(key: PadButton) {
    if (disposed || !dialog.open || !document.hasFocus() || document.hidden) return
    if (key === 'circle') {
      if (g.running) stop()
      else dialog.close()
      return
    }
    if (g.running) return
    if (key === 'left' || key === 'right') {
      if (g.mode === 'confirm') return
      const step = zones.indexOf(g.current) + (key === 'left' ? -1 : 1)
      node.steps[(step + zones.length) % zones.length].click()
    } else if (key === 'up' || key === 'down') {
      if (node.level.hidden) return
      const index = padLevelChoices.findIndex(([value]) => value === level())
      node.levels[index + (key === 'up' ? 1 : -1)]?.click()
    } else {
      node.buttons.querySelector<HTMLButtonElement>(`[data-pad="${key}"]`)?.click()
    }
  }

  function onBlur() { stop() }
  function visibility() {
    if (document.hidden) stop()
    else void refresh()
  }
  dialog.addEventListener('keydown', event => {
    if (event.repeat && (event.key === 'Enter' || event.key === ' ')) event.preventDefault()
  })
  dialog.addEventListener('click', event => {
    const button = (event.target as Element).closest('button')
    if (!button || button.disabled || disposed) return
    event.stopPropagation()
    if (button.dataset.level) {
      const selected = padLevelChoices.find(([name]) => name === button.dataset.level)
      if (selected && !node.level.hidden && selected[0] !== level()) {
        save(field(), selected[0])
        draw()
      }
      return
    }
    if (button.dataset.select) {
      g.select(button.dataset.select as Zone)
      draw()
      return
    }
    switch (button.dataset.cmd) {
      case 'start': void start(); return
      case 'stop': stop(); return
      case 'exit': dialog.close(); return
      case 'ok': if (!check()) g.record('ok'); break
      case 'issue': g.record('issue'); break
      case 'review': if (g.issues.length) g.select(g.issues[0]); break
      case 'restart': g.restart(); break
      case 'refresh': void refresh(); return
      case 'audio': void invoke('open_link', { name: 'sound-settings' }).catch(() => {}); return
    }
    draw(true)
  })
  dialog.addEventListener('cancel', () => stop())
  const input = attachPadInput(
    () => dialog.open && dialog.isConnected && !state.updateInstalling && !state.runtimeBusy && !isBusyProcess(),
    press, indicate,
  )
  dialog.addEventListener('close', () => {
    disposed = true
    input.dispose()
    stop()
    window.removeEventListener('blur', onBlur)
    document.removeEventListener('visibilitychange', visibility)
    dialog.remove()
    closed()
  }, { once: true })
  window.addEventListener('blur', onBlur)
  document.addEventListener('visibilitychange', visibility)
  document.body.append(dialog)
  dialog.showModal()
  sync(initial)
  void refresh()
  return { sync }
}
