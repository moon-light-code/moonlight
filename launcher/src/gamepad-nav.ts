import { icons, settingsTabs } from './controls'
import {
  RepeatTracker,
  detectGamepadFamily,
  readGamepadSnapshot,
  type Direction,
  type GamepadAction,
  type GamepadFamily,
} from './gamepad-input'
import { getLanguage, t } from './i18n'
import { el } from './render'
import { state } from './state'
import { type SettingsTab, type Tab } from './types'
import { esc } from './ui'

export interface RectLike {
  readonly left: number
  readonly top: number
  readonly right: number
  readonly bottom: number
  readonly width: number
  readonly height: number
}

export interface SpatialCandidate<T> {
  item: T
  rect: RectLike
}

export interface GamepadNavCallbacks {
  selectTab: (tab: Tab, focus?: boolean) => void
  selectSettingsSection: (section: SettingsTab) => void
  setPaletteOpen: (open: boolean) => void
  drawSettingsTabContent: () => void
}

const MAIN_TABS: readonly Tab[] = ['Play', 'Settings', 'Saves', 'Mods', 'System', 'Logs']
const EDGE_TOLERANCE = 4
const FALLBACK_PERP_WEIGHT = 2.5
const SCROLL_SPEED_PX_PER_SEC = 820
const MOUSE_EXIT_THRESHOLD_PX = 14
const ROW_CONTAINER_SELECTOR = [
  '.setting-row',
  '.quick-item',
  '.runtime-row',
  '.setup-step',
  '.mod-row',
  '.facts-bar',
  '.settings-tools',
  '.console-toolbar',
  '.console-actions',
  '.path-input-group',
  '.update-banner-actions',
].join(', ')

const FOCUSABLE_SELECTOR = [
  'button:not(:disabled)',
  'input:not(:disabled):not([type="hidden"])',
  'select:not(:disabled)',
  'textarea:not(:disabled)',
  'summary',
  'a[href]',
  '[tabindex="0"]',
].join(', ')

/**
 * Pure 2D spatial navigation selector using edge-based directional filtering:
 * prefers candidates whose perpendicular span overlaps the focused element
 * (closest primary edge gap, then smallest perpendicular center offset), and
 * falls back to weighted distance when no overlapping candidate exists.
 */
export function findSpatialCandidate<T>(
  current: RectLike,
  candidates: readonly SpatialCandidate<T>[],
  direction: Direction,
): T | null {
  const curCx = (current.left + current.right) / 2
  const curCy = (current.top + current.bottom) / 2
  const horizontal = direction === 'left' || direction === 'right'

  let bestAligned: { item: T; gap: number; perp: number } | null = null
  let bestFallback: { item: T; score: number } | null = null

  for (const { item, rect } of candidates) {
    if (rect.width <= 0 || rect.height <= 0) continue

    const candCx = (rect.left + rect.right) / 2
    const candCy = (rect.top + rect.bottom) / 2

    let gap: number
    if (direction === 'right') {
      if (rect.left < current.right - EDGE_TOLERANCE || candCx <= curCx + 1) continue
      gap = Math.max(0, rect.left - current.right)
    } else if (direction === 'left') {
      if (rect.right > current.left + EDGE_TOLERANCE || candCx >= curCx - 1) continue
      gap = Math.max(0, current.left - rect.right)
    } else if (direction === 'down') {
      if (rect.top < current.bottom - EDGE_TOLERANCE || candCy <= curCy + 1) continue
      gap = Math.max(0, rect.top - current.bottom)
    } else {
      if (rect.bottom > current.top + EDGE_TOLERANCE || candCy >= curCy - 1) continue
      gap = Math.max(0, current.top - rect.bottom)
    }

    const perpOverlap = horizontal
      ? Math.min(current.bottom, rect.bottom) - Math.max(current.top, rect.top)
      : Math.min(current.right, rect.right) - Math.max(current.left, rect.left)
    const perpOffset = horizontal ? Math.abs(candCy - curCy) : Math.abs(candCx - curCx)

    if (perpOverlap > 0) {
      if (
        !bestAligned ||
        gap < bestAligned.gap - 1 ||
        (Math.abs(gap - bestAligned.gap) <= 1 && perpOffset < bestAligned.perp)
      ) {
        bestAligned = { item, gap, perp: perpOffset }
      }
    } else {
      const score = gap + FALLBACK_PERP_WEIGHT * perpOffset
      if (!bestFallback || score < bestFallback.score) {
        bestFallback = { item, score }
      }
    }
  }

  return bestAligned?.item ?? bestFallback?.item ?? null
}

/**
 * Non-wrapping horizontal stepping for segmented radiogroups in gamepad mode.
 * Returns null at the edges so the caller can exit cleanly to adjacent controls
 * (such as a sibling `<select>` or the sidebar rail).
 */
export function stepRadioIndex(index: number, length: number, direction: 'left' | 'right', rtl: boolean): number | null {
  if (index < 0 || length < 1) return null
  const delta = direction === 'right' ? (rtl ? -1 : 1) : (rtl ? 1 : -1)
  const next = index + delta
  return next >= 0 && next < length ? next : null
}

type ScopeKind = 'dialog' | 'popover' | 'drawer' | 'main'
type MainZone =
  | 'rail-nav'
  | 'rail-footer'
  | 'settings-tools'
  | 'settings-sections'
  | 'settings-content'
  | 'canvas'
  | 'actionbar'

interface ActiveScope {
  kind: ScopeKind
  root: HTMLElement
}

function getActiveScope(): ActiveScope {
  const dialogs = [...document.querySelectorAll<HTMLDialogElement>('dialog[open]')]
  if (dialogs.length > 0) {
    return { kind: 'dialog', root: dialogs[dialogs.length - 1] }
  }
  const popover = document.querySelector<HTMLElement>(':popover-open')
  if (popover) {
    return { kind: 'popover', root: popover }
  }
  const drawer = el('palette-drawer')
  if (state.paletteOpen && drawer?.classList.contains('open')) {
    return { kind: 'drawer', root: drawer }
  }
  return { kind: 'main', root: el('app-frame') ?? document.body }
}

function getMainZone(element: HTMLElement): MainZone {
  if (element.closest('.rail-nav')) return 'rail-nav'
  if (element.closest('.rail-footer')) return 'rail-footer'
  if (element.closest('.settings-tools')) return 'settings-tools'
  if (element.closest('.settings-sections')) return 'settings-sections'
  if (element.closest('#settings-content')) return 'settings-content'
  if (element.closest('.actionbar')) return 'actionbar'
  return 'canvas'
}

function getZoneContainer(zone: MainZone): HTMLElement | null {
  switch (zone) {
    case 'rail-nav': return document.querySelector<HTMLElement>('.rail-nav')
    case 'rail-footer': return document.querySelector<HTMLElement>('.rail-footer')
    case 'settings-tools': return document.querySelector<HTMLElement>('.settings-tools')
    case 'settings-sections': return document.querySelector<HTMLElement>('.settings-sections')
    case 'settings-content': return el('settings-content')
    case 'actionbar': return document.querySelector<HTMLElement>('.actionbar')
    case 'canvas': return el('canvas')
  }
}

function isElementVisible(element: HTMLElement): boolean {
  if (!element.isConnected) return false
  if (element.closest('[inert], [hidden], [aria-hidden="true"]')) return false
  // Do not check opacity: custom toggle switches intentionally render a transparent
  // full-target checkbox above `.switch-track`.
  if (typeof element.checkVisibility === 'function') {
    if (!element.checkVisibility({ checkOpacity: false, checkVisibilityCSS: true })) return false
  } else {
    const style = window.getComputedStyle(element)
    if (style.display === 'none' || style.visibility === 'hidden') return false
  }
  const rect = element.getBoundingClientRect()
  return rect.width > 0 && rect.height > 0
}

function getCandidatesIn(root: HTMLElement, current: HTMLElement | null, excludeWinControls = true): HTMLElement[] {
  const nodes = [...root.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR)]
  const activeGroup = current?.closest('[role="radiogroup"], [role="tablist"]') ?? null
  return nodes.filter(node => {
    if (node === current) return false
    if (excludeWinControls && node.closest('.win-controls')) return false
    if (!isElementVisible(node)) return false
    // Respect roving tabindex when entering a radiogroup or tablist from outside.
    const role = node.getAttribute('role')
    if ((role === 'radio' || role === 'tab') && node.tabIndex < 0) {
      const group = node.closest('[role="radiogroup"], [role="tablist"]')
      if (group !== activeGroup) return false
    }
    return true
  })
}

function prefersReducedMotion(): boolean {
  return typeof window.matchMedia === 'function' && window.matchMedia('(prefers-reduced-motion: reduce)').matches
}

function focusElement(target: HTMLElement): void {
  target.focus({ preventScroll: true })
  target.scrollIntoView({
    block: 'nearest',
    inline: 'nearest',
    behavior: prefersReducedMotion() ? 'auto' : 'smooth',
  })
}

function isVisibleWithinCanvas(element: HTMLElement): boolean {
  const canvas = el('canvas')
  if (!canvas || !canvas.contains(element)) return true
  const cRect = canvas.getBoundingClientRect()
  const rect = element.getBoundingClientRect()
  return rect.bottom > cRect.top + 4 && rect.top < cRect.bottom - 4
}

function closestByAxis(candidates: HTMLElement[], reference: RectLike, axis: 'y' | 'x'): HTMLElement | null {
  if (candidates.length === 0) return null
  const refCenter = axis === 'y'
    ? (reference.top + reference.bottom) / 2
    : (reference.left + reference.right) / 2
  let best = candidates[0]
  let bestDist = Infinity
  for (const cand of candidates) {
    const rect = cand.getBoundingClientRect()
    const center = axis === 'y' ? (rect.top + rect.bottom) / 2 : (rect.left + rect.right) / 2
    const dist = Math.abs(center - refCenter)
    if (dist < bestDist) {
      bestDist = dist
      best = cand
    }
  }
  return best
}

function getInitialCandidate(scope: ActiveScope): HTMLElement | null {
  if (scope.kind === 'main') {
    if (state.tab === 'Settings') {
      const content = el('settings-content')
      const contentFirst = content ? getCandidatesIn(content, null)[0] : null
      if (contentFirst) return contentFirst
      const activeSection = el('category-' + state.settingsTab)
      if (activeSection && isElementVisible(activeSection)) return activeSection
    }
    const pane = el('pane')
    if (pane) {
      const paneTarget = getCandidatesIn(pane, null)[0]
      if (paneTarget) return paneTarget
    }
    const activeTab = el('tab-' + state.tab)
    if (activeTab && isElementVisible(activeTab)) return activeTab
  }
  return getCandidatesIn(scope.root, null, scope.kind === 'main')[0] ?? null
}

function getScrollContainer(scope: ActiveScope, focused: HTMLElement | null): HTMLElement | null {
  if (scope.kind === 'dialog') {
    const inner = scope.root.querySelector<HTMLElement>('.gamepad-select-list, .release-notes')
    if (inner && inner.scrollHeight > inner.clientHeight + 2) return inner
    return scope.root.scrollHeight > scope.root.clientHeight + 2 ? scope.root : null
  }
  if (scope.kind === 'drawer') {
    return el('palette-drawer-body')
  }
  if (scope.kind === 'popover') {
    return scope.root.scrollHeight > scope.root.clientHeight + 2 ? scope.root : null
  }
  if (focused?.closest('#log-console') || state.tab === 'Logs') {
    const log = el('log-console')
    if (log && log.scrollHeight > log.clientHeight + 2) return log
  }
  if (focused?.closest('.rail')) {
    const railNav = document.querySelector<HTMLElement>('.rail-nav')
    if (railNav && railNav.scrollHeight > railNav.clientHeight + 2) return railNav
  }
  return el('canvas')
}

function adjustRangeInput(input: HTMLInputElement, delta: -1 | 1): boolean {
  const min = input.min === '' ? 0 : Number(input.min)
  const max = input.max === '' ? 100 : Number(input.max)
  const step = input.step && input.step !== 'any' ? Number(input.step) : 1
  const current = Number(input.value)
  if (!Number.isFinite(min) || !Number.isFinite(max) || !Number.isFinite(step) || !Number.isFinite(current)) {
    return false
  }
  const precision = (String(step).split('.')[1] ?? '').length
  const raw = Math.min(max, Math.max(min, current + delta * step))
  const next = Number(raw.toFixed(precision))
  if (next === current) return false
  input.value = String(next)
  input.dispatchEvent(new Event('input', { bubbles: true }))
  input.dispatchEvent(new Event('change', { bubbles: true }))
  return true
}

function getSelectLabel(select: HTMLSelectElement): string {
  const aria = select.getAttribute('aria-label')
  if (aria) return aria
  if (select.id) {
    const label = document.querySelector<HTMLLabelElement>(`label[for="${CSS.escape(select.id)}"]`)
    if (label?.textContent?.trim()) return label.textContent.trim()
  }
  const rowLabel = select.closest('.setting-row, .quick-item')?.querySelector('.setting-label, .quick-label')
  return rowLabel?.textContent?.trim() || t('Select')
}

const CONTROLLER_ICON = `<svg viewBox="0 0 18 14" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4.6 2.2h8.8a3.2 3.2 0 0 1 3.1 2.5l.7 3.6a2.4 2.4 0 0 1-4.1 2l-1.5-1.5H6.4l-1.5 1.5a2.4 2.4 0 0 1-4.1-2l.7-3.6a3.2 3.2 0 0 1 3.1-2.5Z"/><path d="M5.6 5.2v2.4M4.4 6.4h2.4"/><circle cx="12.2" cy="5.6" r=".6" fill="currentColor" stroke="none"/><circle cx="13.5" cy="6.9" r=".6" fill="currentColor" stroke="none"/></svg>`

function psGlyph(kind: 'cross' | 'circle' | 'square' | 'triangle'): string {
  switch (kind) {
    case 'cross':
      return `<svg viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" aria-hidden="true"><path d="M2.6 2.6 9.4 9.4M9.4 2.6 2.6 9.4"/></svg>`
    case 'circle':
      return `<svg viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.75" aria-hidden="true"><circle cx="6" cy="6" r="3.7"/></svg>`
    case 'square':
      return `<svg viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true"><rect x="2.5" y="2.5" width="7" height="7" rx="0.7"/></svg>`
    case 'triangle':
      return `<svg viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round" aria-hidden="true"><path d="M6 2.2 10 9.4H2Z"/></svg>`
  }
}

const MENU_GLYPH = `<svg viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" aria-hidden="true"><path d="M2.5 3.3h7M2.5 6h7M2.5 8.7h7"/></svg>`
const LR_GLYPH = `<svg viewBox="0 0 14 10" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4.6 2 1.8 5l2.8 3M9.4 2l2.8 3-2.8 3"/></svg>`

type BadgeRole = 'confirm' | 'back' | 'secondary' | 'primary' | 'tabs' | 'sections' | 'launch' | 'adjust'

function badge(family: GamepadFamily, role: BadgeRole): string {
  if (role === 'adjust') {
    return `<span class="gp-key gp-lr">${LR_GLYPH}</span>`
  }
  if (family === 'playstation') {
    switch (role) {
      case 'confirm': return `<span class="gp-key gp-face gp-ps-cross">${psGlyph('cross')}</span>`
      case 'back': return `<span class="gp-key gp-face gp-ps-circle">${psGlyph('circle')}</span>`
      case 'secondary': return `<span class="gp-key gp-face gp-ps-square">${psGlyph('square')}</span>`
      case 'primary': return `<span class="gp-key gp-face gp-ps-triangle">${psGlyph('triangle')}</span>`
      case 'tabs': return `<span class="gp-bumper-pair"><span class="gp-key gp-bumper">L1</span><span class="gp-key gp-bumper">R1</span></span>`
      case 'sections': return `<span class="gp-bumper-pair"><span class="gp-key gp-trigger">L2</span><span class="gp-key gp-trigger">R2</span></span>`
      case 'launch': return `<span class="gp-key gp-menu">${MENU_GLYPH}</span>`
    }
  }
  switch (role) {
    case 'confirm': return `<span class="gp-key gp-face gp-xb-a">A</span>`
    case 'back': return `<span class="gp-key gp-face gp-xb-b">B</span>`
    case 'secondary': return `<span class="gp-key gp-face gp-xb-x">X</span>`
    case 'primary': return `<span class="gp-key gp-face gp-xb-y">Y</span>`
    case 'tabs': return `<span class="gp-bumper-pair"><span class="gp-key gp-bumper">LB</span><span class="gp-key gp-bumper">RB</span></span>`
    case 'sections': return `<span class="gp-bumper-pair"><span class="gp-key gp-trigger">LT</span><span class="gp-key gp-trigger">RT</span></span>`
    case 'launch': return `<span class="gp-key gp-menu">${MENU_GLYPH}</span>`
  }
}

function openSelectPicker(select: HTMLSelectElement, family: GamepadFamily): void {
  if (select.disabled || document.querySelector('dialog.gamepad-select-dialog')) return
  const options = [...select.options].filter(opt => !opt.disabled)
  if (options.length === 0) return

  const heading = getSelectLabel(select)
  const activeIndex = Math.max(0, options.findIndex(opt => opt.value === select.value))
  const dialog = document.createElement('dialog')
  dialog.className = 'gamepad-select-dialog'
  dialog.setAttribute('aria-labelledby', 'gamepad-select-title')
  dialog.innerHTML = `
    <div class="gamepad-select-head">
      <h2 id="gamepad-select-title">${esc(heading)}</h2>
      <span class="gamepad-select-count">${activeIndex + 1} / ${options.length}</span>
    </div>
    <div class="gamepad-select-list" role="listbox" aria-labelledby="gamepad-select-title">
      ${options.map((opt, idx) => `
        <button type="button" class="gamepad-select-opt" role="option"
          data-opt-index="${idx}" aria-selected="${opt.value === select.value}">
          <span class="gamepad-select-opt-label">${esc(opt.textContent ?? opt.value)}</span>
          <span class="gamepad-select-opt-check" aria-hidden="true">${icons.check}</span>
        </button>`).join('')}
    </div>
    <div class="gamepad-select-foot" aria-hidden="true">
      <span class="gp-hint">${badge(family, 'confirm')}<span>${esc(t('Select'))}</span></span>
      <span class="gp-hint">${badge(family, 'back')}<span>${esc(t('Cancel'))}</span></span>
    </div>`

  const buttons = [...dialog.querySelectorAll<HTMLButtonElement>('.gamepad-select-opt')]
  const countEl = dialog.querySelector<HTMLElement>('.gamepad-select-count')

  dialog.addEventListener('focusin', event => {
    const btn = (event.target as Element).closest<HTMLButtonElement>('.gamepad-select-opt')
    if (btn && countEl) {
      countEl.textContent = `${Number(btn.dataset.optIndex) + 1} / ${options.length}`
    }
  })

  const commit = (value: string) => {
    const changed = select.value !== value
    dialog.close('confirm')
    if (changed) {
      select.value = value
      select.dispatchEvent(new Event('change', { bubbles: true }))
    }
  }

  dialog.addEventListener('click', event => {
    if (event.target === dialog) {
      dialog.close('cancel')
      return
    }
    const btn = (event.target as Element).closest<HTMLButtonElement>('.gamepad-select-opt')
    if (!btn) return
    const opt = options[Number(btn.dataset.optIndex)]
    if (opt) commit(opt.value)
  })

  dialog.addEventListener('close', () => {
    dialog.remove()
    if (select.isConnected && !select.disabled) focusElement(select)
  }, { once: true })

  document.body.append(dialog)
  dialog.showModal()

  const initialBtn = buttons[activeIndex] ?? buttons[0]
  if (initialBtn) focusElement(initialBtn)
}

interface HintContext {
  family: GamepadFamily
  scope: ScopeKind
  focusedKind: 'slider' | 'radio' | 'default'
  showSections: boolean
  canLaunch: boolean
  canOpenMore: boolean
}

function renderHintStrip(ctx: HintContext): string {
  const items: string[] = []

  if (ctx.scope !== 'main') {
    items.push(`<span class="gp-hint">${badge(ctx.family, 'confirm')}<span>${esc(t('Select'))}</span></span>`)
    items.push(`<span class="gp-hint">${badge(ctx.family, 'back')}<span>${esc(t('Close'))}</span></span>`)
    return items.join('')
  }

  if (ctx.focusedKind === 'slider' || ctx.focusedKind === 'radio') {
    items.push(`<span class="gp-hint">${badge(ctx.family, 'adjust')}<span>${esc(t('Change'))}</span></span>`)
  } else {
    items.push(`<span class="gp-hint">${badge(ctx.family, 'confirm')}<span>${esc(t('Select'))}</span></span>`)
  }

  items.push(`<span class="gp-hint">${badge(ctx.family, 'back')}<span>${esc(t('Back'))}</span></span>`)

  if (state.tab === 'Settings') {
    items.push(`<span class="gp-hint gp-hint-secondary">${badge(ctx.family, 'secondary')}<span>${esc(t('Changed'))}</span></span>`)
  }

  items.push(`<span class="gp-hint gp-hint-tabs">${badge(ctx.family, 'tabs')}<span>${esc(t('Tabs'))}</span></span>`)

  if (ctx.showSections) {
    items.push(`<span class="gp-hint gp-hint-sections">${badge(ctx.family, 'sections')}<span>${esc(t('Sections'))}</span></span>`)
  } else if (ctx.canOpenMore) {
    items.push(`<span class="gp-hint gp-hint-more">${badge(ctx.family, 'primary')}<span>${esc(t('Menu'))}</span></span>`)
  }

  if (ctx.canLaunch) {
    items.push(`<span class="gp-hint gp-hint-launch">${badge(ctx.family, 'launch')}<span>${esc(t('Play'))}</span></span>`)
  }

  return items.join('')
}

export function initGamepadNavigation(callbacks: GamepadNavCallbacks): () => void {
  if (typeof navigator === 'undefined' || typeof navigator.getGamepads !== 'function') {
    return () => {}
  }

  const trackers = new Map<number, RepeatTracker>()
  let rafId: number | null = null
  let lastFrameTime = 0
  let activeMode = false
  let activeFamily: GamepadFamily = 'xbox'
  let lastHintSignature = ''
  let lastChromeSignature = ''
  let lastPointerX: number | null = null
  let lastPointerY: number | null = null

  function setInputMode(gamepad: boolean, family?: GamepadFamily): void {
    const root = document.documentElement
    if (family) activeFamily = family
    if (gamepad) {
      if (!activeMode || root.dataset.inputMode !== 'gamepad') {
        activeMode = true
        root.dataset.inputMode = 'gamepad'
      }
      if (root.dataset.gamepadFamily !== activeFamily) {
        root.dataset.gamepadFamily = activeFamily
      }
      syncGamepadChrome(true)
    } else if (activeMode) {
      activeMode = false
      delete root.dataset.inputMode
      lastHintSignature = ''
      lastChromeSignature = ''
    }
  }

  function syncInlineBadges(force: boolean): void {
    const lang = getLanguage()
    const rail = document.querySelector<HTMLElement>('.rail')
    const railNav = document.querySelector<HTMLElement>('.rail-nav')
    const sectionsEl = document.querySelector<HTMLElement>('.settings-sections')
    const sig = `${activeFamily}|${lang}|${state.tab}|${sectionsEl ? '1' : '0'}`
    const railBar = el('gp-rail-bar')
    const sectionsBar = el('gp-sections-bar')

    if (!force && sig === lastChromeSignature && (!railNav || railBar) && (!sectionsEl || sectionsBar)) {
      return
    }
    lastChromeSignature = sig

    if (rail && railNav) {
      const bar = railBar ?? document.createElement('div')
      bar.id = 'gp-rail-bar'
      bar.className = 'gp-rail-bar'
      bar.setAttribute('aria-hidden', 'true')
      const familyLabel = activeFamily === 'playstation' ? 'PlayStation' : 'Xbox'
      bar.innerHTML = `
        <span class="gp-rail-pad">${CONTROLLER_ICON}<span>${esc(familyLabel)}</span></span>
        ${badge(activeFamily, 'tabs')}`
      if (!bar.isConnected) rail.insertBefore(bar, railNav)
    }

    if (sectionsEl) {
      const sbar = sectionsBar ?? document.createElement('div')
      sbar.id = 'gp-sections-bar'
      sbar.className = 'gp-sections-bar'
      sbar.setAttribute('aria-hidden', 'true')
      sbar.innerHTML = `${badge(activeFamily, 'sections')}<span>${esc(t('Sections'))}</span>`
      if (!sbar.isConnected) sectionsEl.prepend(sbar)
    }
  }

  function syncGamepadChrome(force = false): void {
    if (!activeMode) return
    syncInlineBadges(force)

    const host = el('gamepad-hints')
    if (!host) return

    const scope = getActiveScope()
    const active = document.activeElement instanceof HTMLElement ? document.activeElement : null
    const isSlider = active instanceof HTMLInputElement && active.type === 'range'
    const isRadio = active instanceof HTMLButtonElement && active.getAttribute('role') === 'radio'

    const launchBtn = el<HTMLButtonElement>('topbar-launch')
    const canLaunch = Boolean(!state.process?.active && launchBtn && !launchBtn.disabled && isElementVisible(launchBtn))

    const moreBtn = el<HTMLButtonElement>('launch-more')
    const canOpenMore = Boolean(moreBtn && !moreBtn.hidden && !moreBtn.disabled && isElementVisible(moreBtn))

    const showSections = state.tab === 'Settings' && !state.search.trim() && !state.changedOnly
    const focusedKind: HintContext['focusedKind'] = isSlider ? 'slider' : isRadio ? 'radio' : 'default'

    const signature = [
      activeFamily,
      scope.kind,
      state.tab,
      focusedKind,
      showSections ? '1' : '0',
      canLaunch ? '1' : '0',
      canOpenMore ? '1' : '0',
      getLanguage(),
    ].join('|')

    if (force || signature !== lastHintSignature || host.childElementCount === 0) {
      lastHintSignature = signature
      host.innerHTML = renderHintStrip({
        family: activeFamily,
        scope: scope.kind,
        focusedKind,
        showSections,
        canLaunch,
        canOpenMore,
      })
    }
  }

  function pickViewportTarget(container: HTMLElement, reference: RectLike, axis: 'x' | 'y', edge?: 'first' | 'last'): HTMLElement | null {
    const all = getCandidatesIn(container, null)
    if (all.length === 0) return null
    const visible = all.filter(isVisibleWithinCanvas)
    const pool = visible.length > 0 ? visible : all
    if (edge === 'first') return pool[0]
    if (edge === 'last') {
      // Pick the bottom-most row's horizontally nearest control so Up from the actionbar feels exact.
      const bottomMost = Math.max(...pool.map(item => item.getBoundingClientRect().bottom))
      const bottomRow = pool.filter(item => item.getBoundingClientRect().bottom >= bottomMost - 48)
      return closestByAxis(bottomRow, reference, 'x') ?? pool[pool.length - 1]
    }
    return closestByAxis(pool, reference, axis)
  }

  function resolveMainZoneTransition(
    zone: MainZone,
    current: HTMLElement,
    direction: Direction,
    rtl: boolean,
  ): HTMLElement | null {
    const rect = current.getBoundingClientRect()
    const isForwardInline = rtl ? direction === 'left' : direction === 'right'
    const isBackInline = rtl ? direction === 'right' : direction === 'left'

    const activeRailTab = () => {
      const tab = el('tab-' + state.tab)
      return tab && isElementVisible(tab) ? tab : getCandidatesIn(getZoneContainer('rail-nav') ?? document.body, null)[0] ?? null
    }

    const activeSettingsTab = () => {
      const btn = el('category-' + state.settingsTab)
      return btn && isElementVisible(btn) ? btn : null
    }

    const firstActionbar = () => {
      const bar = getZoneContainer('actionbar')
      if (!bar) return null
      const items = getCandidatesIn(bar, null)
      if (items.length === 0) return null
      const launch = el<HTMLButtonElement>('topbar-launch')
      if (launch && !launch.disabled && isElementVisible(launch) && direction === 'down') {
        return closestByAxis(items, rect, 'x') ?? launch
      }
      return closestByAxis(items, rect, 'x') ?? items[0]
    }

    switch (zone) {
      case 'rail-nav': {
        if (isForwardInline) {
          if (state.tab === 'Settings') {
            const sec = activeSettingsTab()
            if (sec) return sec
          }
          const canvas = getZoneContainer('canvas')
          return canvas ? pickViewportTarget(canvas, rect, 'y') : null
        }
        if (direction === 'down') {
          const footer = getZoneContainer('rail-footer')
          return footer ? getCandidatesIn(footer, null)[0] ?? null : null
        }
        return null
      }

      case 'rail-footer': {
        if (isForwardInline) {
          if (state.tab === 'Settings') {
            const content = getZoneContainer('settings-content')
            const target = content ? pickViewportTarget(content, rect, 'y') : null
            if (target) return target
          }
          const canvas = getZoneContainer('canvas')
          return canvas ? pickViewportTarget(canvas, rect, 'y') : null
        }
        if (direction === 'up') {
          const nav = getZoneContainer('rail-nav')
          if (!nav) return null
          const tabs = [...nav.querySelectorAll<HTMLButtonElement>('button:not(:disabled)')].filter(isElementVisible)
          return tabs[tabs.length - 1] ?? activeRailTab()
        }
        if (direction === 'down') {
          return firstActionbar()
        }
        return null
      }

      case 'settings-tools': {
        if (isBackInline) return activeRailTab()
        if (direction === 'down') {
          const content = getZoneContainer('settings-content')
          const first = content ? pickViewportTarget(content, rect, 'x', 'first') : null
          return first ?? activeSettingsTab() ?? firstActionbar()
        }
        return null
      }

      case 'settings-sections': {
        if (isBackInline) return activeRailTab()
        if (isForwardInline) {
          const content = getZoneContainer('settings-content')
          return content ? pickViewportTarget(content, rect, 'y') : null
        }
        if (direction === 'up') {
          const tools = getZoneContainer('settings-tools')
          return tools ? closestByAxis(getCandidatesIn(tools, null), rect, 'x') : null
        }
        if (direction === 'down') {
          return firstActionbar()
        }
        return null
      }

      case 'settings-content': {
        if (isBackInline) return activeSettingsTab() ?? activeRailTab()
        if (direction === 'up') {
          const tools = getZoneContainer('settings-tools')
          return tools ? closestByAxis(getCandidatesIn(tools, null), rect, 'x') : null
        }
        if (direction === 'down') {
          return firstActionbar()
        }
        return null
      }

      case 'canvas': {
        if (isBackInline) return activeRailTab()
        if (direction === 'down') {
          return firstActionbar()
        }
        return null
      }

      case 'actionbar': {
        if (isBackInline) {
          const footer = getZoneContainer('rail-footer')
          const items = footer ? getCandidatesIn(footer, null) : []
          return items[items.length - 1] ?? activeRailTab()
        }
        if (direction === 'up') {
          if (state.tab === 'Settings') {
            const content = getZoneContainer('settings-content')
            const target = content ? pickViewportTarget(content, rect, 'x', 'last') : null
            if (target) return target
          }
          const canvas = getZoneContainer('canvas')
          const target = canvas ? pickViewportTarget(canvas, rect, 'x', 'last') : null
          return target ?? activeRailTab()
        }
        return null
      }
    }
  }

  function moveDirection(direction: Direction): void {
    const scope = getActiveScope()
    const rawActive = document.activeElement
    const current = rawActive instanceof HTMLElement && scope.root.contains(rawActive) && isElementVisible(rawActive)
      ? rawActive
      : null

    if (!current) {
      const initial = getInitialCandidate(scope)
      if (initial) focusElement(initial)
      return
    }

    const rtl = document.documentElement.dir === 'rtl'
    const horizontal = direction === 'left' || direction === 'right'
    const vertical = direction === 'up' || direction === 'down'

    // Range sliders consume Left/Right directly to adjust their value.
    if (current instanceof HTMLInputElement && current.type === 'range' && horizontal) {
      adjustRangeInput(current, direction === 'right' ? 1 : -1)
      return
    }

    // Segmented radiogroups step horizontally without wrapping, exiting cleanly at edges.
    if (current instanceof HTMLButtonElement && horizontal) {
      const radioGroup = current.closest('[role="radiogroup"]')
      if (radioGroup) {
        const items = [...radioGroup.querySelectorAll<HTMLButtonElement>('button:not(:disabled)')].filter(isElementVisible)
        const nextIdx = stepRadioIndex(items.indexOf(current), items.length, direction, rtl)
        if (nextIdx !== null && items[nextIdx] !== current) {
          focusElement(items[nextIdx])
          items[nextIdx].click()
          return
        }
      }
    }

    // Vertical tablists (primary rail and Settings categories) navigate smoothly with Up/Down.
    if (current instanceof HTMLButtonElement && vertical) {
      const tablist = current.closest('[role="tablist"][aria-orientation="vertical"]')
      if (tablist) {
        const items = [...tablist.querySelectorAll<HTMLButtonElement>('button:not(:disabled)')].filter(isElementVisible)
        const idx = items.indexOf(current)
        const nextIdx = direction === 'up' ? idx - 1 : idx + 1
        if (nextIdx >= 0 && nextIdx < items.length) {
          focusElement(items[nextIdx])
          items[nextIdx].click()
          return
        }
      }
    }

    const currentRect = current.getBoundingClientRect()

    // In the main launcher workspace, search inside the current zone first so
    // scrolling pages never jump prematurely into the fixed footer or sidebar.
    if (scope.kind === 'main') {
      const zone = getMainZone(current)
      const zoneRoot = getZoneContainer(zone)

      if (zoneRoot) {
        // Prefer same-row siblings when moving horizontally inside multi-control rows.
        if (horizontal) {
          const row = current.closest<HTMLElement>(ROW_CONTAINER_SELECTOR)
          if (row && zoneRoot.contains(row)) {
            const rowCands = getCandidatesIn(row, current).map(item => ({ item, rect: item.getBoundingClientRect() }))
            const rowNext = findSpatialCandidate(currentRect, rowCands, direction)
            if (rowNext) {
              focusElement(rowNext)
              return
            }
          }
        }

        const zoneCands = getCandidatesIn(zoneRoot, current).map(item => ({ item, rect: item.getBoundingClientRect() }))
        const zoneNext = findSpatialCandidate(currentRect, zoneCands, direction)
        if (zoneNext) {
          // Avoid accidental diagonal jumps when pressing Left/Right on a single-control settings row.
          const sameRowHorizontal =
            !horizontal ||
            zone === 'actionbar' ||
            zone === 'settings-tools' ||
            Math.abs(
              (zoneNext.getBoundingClientRect().top + zoneNext.getBoundingClientRect().bottom) / 2 -
              (currentRect.top + currentRect.bottom) / 2,
            ) < 42
          if (sameRowHorizontal) {
            focusElement(zoneNext)
            return
          }
        }
      }

      const crossZone = resolveMainZoneTransition(zone, current, direction, rtl)
      if (crossZone) {
        focusElement(crossZone)
        return
      }
    } else {
      // Dialogs, popovers, and Palette Studio drawer navigate spatially within their isolated scope.
      const candidates = getCandidatesIn(scope.root, current, false)
      const spatialCandidates = candidates.map(item => ({ item, rect: item.getBoundingClientRect() }))
      const next = findSpatialCandidate(currentRect, spatialCandidates, direction)
      if (next) {
        focusElement(next)
        return
      }
    }

    // Preserve boundary scrolling when no further element exists in the vertical direction.
    if (vertical) {
      const scroller = getScrollContainer(scope, current)
      if (scroller) {
        scroller.scrollBy({
          top: direction === 'down' ? 160 : -160,
          behavior: prefersReducedMotion() ? 'auto' : 'smooth',
        })
      }
    }
  }

  function activateFocused(): void {
    const scope = getActiveScope()
    const active = document.activeElement
    const current = active instanceof HTMLElement && scope.root.contains(active) && isElementVisible(active)
      ? active
      : null

    if (!current) {
      const initial = getInitialCandidate(scope)
      if (initial) focusElement(initial)
      return
    }

    if (current instanceof HTMLSelectElement) {
      openSelectPicker(current, activeFamily)
      return
    }

    if (current instanceof HTMLInputElement) {
      if (current.type === 'checkbox' || current.type === 'radio' || current.type === 'color') {
        current.click()
      } else {
        focusElement(current)
      }
      return
    }

    if (current instanceof HTMLButtonElement && current.popoverTargetElement instanceof HTMLElement) {
      const popover = current.popoverTargetElement
      const wasOpen = popover.matches(':popover-open')
      current.click()
      if (!wasOpen && popover.matches(':popover-open')) {
        const first = getCandidatesIn(popover, null, false)[0]
        if (first) focusElement(first)
      }
      return
    }

    current.click()
  }

  function handleBack(): void {
    if (state.capturingBind) {
      state.capturingBind = null
      callbacks.drawSettingsTabContent()
      return
    }

    const scope = getActiveScope()
    if (scope.kind === 'dialog') {
      ;(scope.root as HTMLDialogElement).close('cancel')
      return
    }
    if (scope.kind === 'popover') {
      const popoverId = scope.root.id
      scope.root.hidePopover()
      if (popoverId) {
        const trigger = document.querySelector<HTMLElement>(`[popovertarget="${CSS.escape(popoverId)}"]`)
        if (trigger && isElementVisible(trigger)) focusElement(trigger)
      }
      return
    }
    if (scope.kind === 'drawer') {
      callbacks.setPaletteOpen(false)
      return
    }

    const active = document.activeElement
    if (active instanceof HTMLInputElement && ['text', 'search', 'number'].includes(active.type)) {
      if (active.id === 'setting-search' && state.search) {
        state.search = ''
        active.value = ''
        callbacks.drawSettingsTabContent()
        return
      }
      active.blur()
      const activeTab = el('tab-' + state.tab)
      if (activeTab) focusElement(activeTab)
      return
    }

    if (state.tab === 'Settings' && state.search) {
      state.search = ''
      const inp = el<HTMLInputElement>('setting-search')
      if (inp) inp.value = ''
      callbacks.drawSettingsTabContent()
      return
    }

    if (active instanceof HTMLElement && active.closest('#settings-content')) {
      const activeSection = el('category-' + state.settingsTab)
      if (activeSection && isElementVisible(activeSection)) {
        focusElement(activeSection)
        return
      }
    }

    if (active instanceof HTMLElement && !active.closest('.rail')) {
      const activeTab = el('tab-' + state.tab)
      if (activeTab && isElementVisible(activeTab)) {
        focusElement(activeTab)
        return
      }
    }

    if (state.tab !== 'Play') {
      callbacks.selectTab('Play', true)
    }
  }

  function cycleMainTab(delta: -1 | 1): void {
    if (getActiveScope().kind !== 'main' || state.capturingBind) return
    const idx = MAIN_TABS.indexOf(state.tab)
    const next = MAIN_TABS[(idx + delta + MAIN_TABS.length) % MAIN_TABS.length]
    callbacks.selectTab(next, false)
    const initial = getInitialCandidate({ kind: 'main', root: el('app-frame') ?? document.body })
    if (initial) focusElement(initial)
  }

  function cycleSettingsSectionOrScroll(delta: -1 | 1): void {
    const scope = getActiveScope()
    if (scope.kind === 'main' && state.tab === 'Settings' && !state.search.trim() && !state.changedOnly && !state.capturingBind) {
      const idx = settingsTabs.findIndex(tab => tab.id === state.settingsTab)
      const next = settingsTabs[(idx + delta + settingsTabs.length) % settingsTabs.length]
      callbacks.selectSettingsSection(next.id)
      const content = el('settings-content')
      const firstControl = content ? getCandidatesIn(content, null)[0] : null
      if (firstControl) focusElement(firstControl)
      return
    }
    const scroller = getScrollContainer(scope, document.activeElement instanceof HTMLElement ? document.activeElement : null)
    if (scroller) {
      scroller.scrollBy({
        top: delta * Math.max(220, Math.round(scroller.clientHeight * 0.65)),
        behavior: prefersReducedMotion() ? 'auto' : 'smooth',
      })
    }
  }

  function handleSecondaryAction(): void {
    const scope = getActiveScope()
    if (scope.kind !== 'main' || state.capturingBind) return
    if (state.tab === 'Settings') {
      const changed = el<HTMLButtonElement>('changed-filter')
      if (changed && !changed.disabled && isElementVisible(changed)) changed.click()
    }
  }

  function handlePrimaryShortcut(): void {
    const scope = getActiveScope()
    if (scope.kind === 'popover') {
      handleBack()
      return
    }
    if (scope.kind !== 'main' || state.capturingBind) return
    const more = el<HTMLButtonElement>('launch-more')
    if (more && !more.hidden && !more.disabled && isElementVisible(more)) {
      more.click()
      const menu = el('launch-menu')
      if (menu?.matches(':popover-open')) {
        const first = getCandidatesIn(menu, null, false)[0]
        if (first) focusElement(first)
      }
    }
  }

  function handleLaunchShortcut(): void {
    if (getActiveScope().kind !== 'main' || state.capturingBind) return
    const launch = el<HTMLButtonElement>('topbar-launch')
    if (!launch || launch.disabled || !isElementVisible(launch)) return
    // Never stop a running game or cancel shader preparation on a single Start/Options press.
    if (state.process?.active) {
      focusElement(launch)
      return
    }
    launch.click()
  }

  function dispatchAction(action: GamepadAction): void {
    switch (action) {
      case 'up':
      case 'down':
      case 'left':
      case 'right':
        moveDirection(action)
        break
      case 'confirm':
        activateFocused()
        break
      case 'back':
        handleBack()
        break
      case 'prevTab':
        cycleMainTab(-1)
        break
      case 'nextTab':
        cycleMainTab(1)
        break
      case 'prevSection':
        cycleSettingsSectionOrScroll(-1)
        break
      case 'nextSection':
        cycleSettingsSectionOrScroll(1)
        break
      case 'secondary':
        handleSecondaryAction()
        break
      case 'primary':
        handlePrimaryShortcut()
        break
      case 'launch':
        handleLaunchShortcut()
        break
    }
    // If an action dismissed/disabled the focused element, recover focus immediately.
    if (activeMode) {
      const scope = getActiveScope()
      const active = document.activeElement
      if (!(active instanceof HTMLElement) || !scope.root.contains(active) || !isElementVisible(active)) {
        const fallback = getInitialCandidate(scope)
        if (fallback) focusElement(fallback)
      }
    }
  }

  function resetAllTrackers(): void {
    for (const tracker of trackers.values()) tracker.reset()
  }

  function stopLoop(): void {
    if (rafId !== null) {
      window.cancelAnimationFrame(rafId)
      rafId = null
    }
    lastFrameTime = 0
    resetAllTrackers()
  }

  function hasConnectedGamepad(): boolean {
    for (const pad of navigator.getGamepads()) {
      if (pad && pad.connected) return true
    }
    return false
  }

  function startLoop(): void {
    if (rafId !== null || document.hidden || !document.hasFocus()) return
    if (!hasConnectedGamepad()) return
    lastFrameTime = 0
    rafId = window.requestAnimationFrame(tick)
  }

  function tick(now: number): void {
    rafId = null
    if (document.hidden || !document.hasFocus()) {
      resetAllTrackers()
      return
    }

    const dtSec = lastFrameTime > 0 ? Math.min(0.05, (now - lastFrameTime) / 1000) : 0
    lastFrameTime = now

    let connectedCount = 0

    if (!state.updateInstalling) {
      const pads = navigator.getGamepads()
      const seenIndices = new Set<number>()
      let scrollDelta = 0

      for (const pad of pads) {
        if (!pad || !pad.connected) continue
        connectedCount++
        seenIndices.add(pad.index)

        let tracker = trackers.get(pad.index)
        if (!tracker) {
          tracker = new RepeatTracker()
          trackers.set(pad.index, tracker)
        }

        const snapshot = readGamepadSnapshot(pad)
        if (snapshot.anyActive) {
          setInputMode(true, snapshot.family)
        }

        const fired = tracker.update(snapshot.actions, now)
        for (const action of fired) {
          dispatchAction(action)
        }

        if (snapshot.scrollY !== 0 && Math.abs(snapshot.scrollY) > Math.abs(scrollDelta)) {
          scrollDelta = snapshot.scrollY
        }
      }

      for (const index of trackers.keys()) {
        if (!seenIndices.has(index)) trackers.delete(index)
      }

      if (scrollDelta !== 0 && dtSec > 0) {
        const scope = getActiveScope()
        const scroller = getScrollContainer(scope, document.activeElement instanceof HTMLElement ? document.activeElement : null)
        if (scroller) {
          scroller.scrollTop += scrollDelta * SCROLL_SPEED_PX_PER_SEC * dtSec
        }
      }
    } else if (hasConnectedGamepad()) {
      connectedCount = 1
    }

    if (connectedCount === 0) {
      resetAllTrackers()
      setInputMode(false)
      return
    }

    syncGamepadChrome()
    rafId = window.requestAnimationFrame(tick)
  }

  const onGamepadConnected = (event: GamepadEvent): void => {
    activeFamily = detectGamepadFamily(event.gamepad.id)
    if (activeMode) {
      document.documentElement.dataset.gamepadFamily = activeFamily
      syncGamepadChrome(true)
    }
    startLoop()
  }

  const onGamepadDisconnected = (event: GamepadEvent): void => {
    trackers.delete(event.gamepad.index)
    const remaining = [...navigator.getGamepads()].find(pad => pad?.connected)
    if (!remaining) {
      stopLoop()
      setInputMode(false)
    } else {
      activeFamily = detectGamepadFamily(remaining.id)
      if (activeMode) {
        document.documentElement.dataset.gamepadFamily = activeFamily
        syncGamepadChrome(true)
      }
    }
  }

  const onPointerDown = (): void => {
    lastPointerX = null
    lastPointerY = null
    setInputMode(false)
  }

  const onPointerMove = (event: PointerEvent): void => {
    if (!activeMode) return
    if (lastPointerX === null || lastPointerY === null) {
      lastPointerX = event.clientX
      lastPointerY = event.clientY
      return
    }
    if (Math.hypot(event.clientX - lastPointerX, event.clientY - lastPointerY) >= MOUSE_EXIT_THRESHOLD_PX) {
      lastPointerX = null
      lastPointerY = null
      setInputMode(false)
    }
  }

  const onKeyDown = (): void => {
    setInputMode(false)
  }

  const onFocus = (): void => {
    startLoop()
  }

  const onBlur = (): void => {
    stopLoop()
  }

  const onVisibilityChange = (): void => {
    if (document.hidden) stopLoop()
    else startLoop()
  }

  window.addEventListener('gamepadconnected', onGamepadConnected)
  window.addEventListener('gamepaddisconnected', onGamepadDisconnected)
  window.addEventListener('pointerdown', onPointerDown, true)
  window.addEventListener('pointermove', onPointerMove, { capture: true, passive: true })
  window.addEventListener('keydown', onKeyDown, true)
  window.addEventListener('focus', onFocus)
  window.addEventListener('blur', onBlur)
  document.addEventListener('visibilitychange', onVisibilityChange)

  const probeTimer = window.setInterval(() => {
    if (rafId === null && !document.hidden && document.hasFocus() && hasConnectedGamepad()) {
      startLoop()
    }
  }, 1000)

  startLoop()

  return () => {
    window.clearInterval(probeTimer)
    stopLoop()
    setInputMode(false)
    window.removeEventListener('gamepadconnected', onGamepadConnected)
    window.removeEventListener('gamepaddisconnected', onGamepadDisconnected)
    window.removeEventListener('pointerdown', onPointerDown, true)
    window.removeEventListener('pointermove', onPointerMove, true)
    window.removeEventListener('keydown', onKeyDown, true)
    window.removeEventListener('focus', onFocus)
    window.removeEventListener('blur', onBlur)
    document.removeEventListener('visibilitychange', onVisibilityChange)
  }
}
