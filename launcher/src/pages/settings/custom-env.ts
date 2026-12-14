// Custom environment variables passed to vodka.exe on Play and Prepare Shaders
// (`config.launch.customEnv`, applied last by the launcher's process builder).
import { icons } from '../../controls'
import { setNotice } from '../../feedback'
import { t } from '../../i18n'
import { saveConfig } from '../../persistence'
import { el, tx } from '../../render'
import { state } from '../../state'
import type { Values } from '../../types'
import { esc } from '../../ui'
import { views } from '../../views'

const presets: { key: string; value: string; label: string }[] = [
  { key: 'LARP_D3D12_DRED', value: '1', label: 'DRED Breadcrumbs' },
  { key: 'LARP_D3D12_DRED', value: 'hw', label: 'DRED Page Faults' },
  { key: 'LARP_D3D12_DEBUG', value: '1', label: 'D3D12 Debug' },
  { key: 'LARP_AMD_FAST_FP', value: '0', label: 'Disable Fast-FP' },
  { key: 'LARP_KILLS_GO_ON', value: '0', label: 'Disable Kills-Go-On' },
]

// Kept in step with `config::custom_env_error` in the launcher's backend, which
// checks again before anything reaches the game.
const reserved = new Set([
  'PATH', 'PATHEXT', 'SYSTEMROOT', 'SYSTEMDRIVE', 'WINDIR', 'COMSPEC', 'COMPUTERNAME',
  'APPDATA', 'LOCALAPPDATA', 'PROGRAMDATA', 'PROGRAMFILES', 'PROGRAMW6432', 'USERPROFILE',
  'TEMP', 'TMP', '__COMPAT_LAYER', '_NT_SYMBOL_PATH', '_NT_ALT_SYMBOL_PATH',
  'LARP_GAME_DIR', 'LARP_DATA_DIR', 'LARP_CACHE_DIR', 'LARP_SHADER_REPLACE', 'LARP_MFG_UNLOCKER',
  'LARP_DLSS_PATH', 'LARP_FSR_PATH', 'LARP_XESS_PATH', 'LARP_STREAMLINE_DIR', 'LARP_MNK_BINDINGS',
])

function current(): Values {
  return state.config.launch.customEnv ?? {}
}

// Every row names `customEnv`, so search, the Changed filter and Reset section treat
// the group as one setting.
function renderCustomEnv(): string {
  const env = current()
  const entries = Object.entries(env).sort(([a], [b]) => a.localeCompare(b))
  const buttons = presets.map(p => {
    const active = env[p.key] === p.value
    return `<button type="button" class="btn sm ${active ? 'primary' : 'ghost'}" aria-pressed="${active}"
      data-env-preset-key="${esc(p.key)}" data-env-preset-val="${esc(p.value)}"
      title="${esc(p.key)}=${esc(p.value)}">${tx(p.label)}</button>`
  }).join('')
  const rows = entries.map(([key, value]) => `<div class="setting-row" data-row-key="customEnv">
      <div class="setting-info">
        <div class="setting-label-row"><span class="setting-label" style="font-family:var(--font-mono,monospace)">${esc(key)}</span></div>
      </div>
      <div class="setting-control-cell" style="display:flex;gap:8px;align-items:center">
        <input type="text" class="input" style="width:160px;font-family:var(--font-mono,monospace)" data-env-val="${esc(key)}"
          value="${esc(value)}" spellcheck="false" autocomplete="off" aria-label="${esc(key)}">
        <button type="button" class="btn sm ghost" data-env-remove="${esc(key)}"
          title="${esc(t('Remove {0}', key))}" aria-label="${esc(t('Remove {0}', key))}">${icons.close}</button>
      </div>
    </div>`).join('')
  return `<div class="flat-rows">
    <div class="setting-row" data-row-key="customEnv">
      <div class="setting-info">
        <div class="setting-label-row"><span class="setting-label">${tx('Quick Diagnostic Presets')}</span></div>
        <p class="setting-desc">${tx('Click to toggle common debugging and workaround flags passed to vodka.exe on launch.')}</p>
      </div>
      <div class="setting-control-cell" style="display:flex;gap:6px;flex-wrap:wrap;justify-content:flex-end">${buttons}</div>
    </div>
    ${rows}
    <div class="setting-row" data-row-key="customEnv">
      <div class="setting-info">
        <div class="setting-label-row"><span class="setting-label">${tx('Add Variable')}</span></div>
        <p class="setting-desc">${tx('Overrides launcher defaults when set (e.g. LARP_D3D12_DRED = 1).')}</p>
      </div>
      <div class="setting-control-cell" style="display:flex;gap:8px;align-items:center;flex-wrap:wrap;justify-content:flex-end">
        <input type="text" class="input" id="custom-env-key" style="width:190px;font-family:var(--font-mono,monospace)"
          placeholder="LARP_D3D12_DRED" spellcheck="false" autocomplete="off" aria-label="${tx('Variable name')}">
        <input type="text" class="input" id="custom-env-val" style="width:110px;font-family:var(--font-mono,monospace)"
          placeholder="1" spellcheck="false" autocomplete="off" aria-label="${tx('Variable value')}">
        <button type="button" class="btn sm primary" data-action="add-custom-env">${tx('+ Add')}</button>
      </div>
    </div>
  </div>`
}

// Saves `next`, or puts back what was there if the write fails.
function save(next: Values, label: string): void {
  const previous = current()
  state.config.launch.customEnv = next
  views.drawSettingsTabContent()
  void saveConfig(label).catch(() => {
    state.config.launch.customEnv = previous
    views.drawSettingsTabContent()
  })
}

function add(): void {
  const keyEl = el<HTMLInputElement>('custom-env-key')
  const valEl = el<HTMLInputElement>('custom-env-val')
  const key = (keyEl?.value ?? '').trim().toUpperCase()
  const value = (valEl?.value ?? '').trim()
  if (!/^[A-Z0-9_]{1,128}$/.test(key)) {
    setNotice(t('Invalid variable name (use letters, digits, underscores).'), true)
    keyEl?.focus()
    return
  }
  if (reserved.has(key) || key.startsWith('VK_')) {
    setNotice(t('Cannot override managed or system environment variable: {0}', key), true)
    keyEl?.focus()
    return
  }
  if (/[\0\r\n]/.test(value)) {
    setNotice(t('Invalid environment variable value for {0}', key), true)
    valEl?.focus()
    return
  }
  const next: Values = {}
  for (const [existing, v] of Object.entries(current())) {
    if (existing.toUpperCase() !== key) next[existing] = v
  }
  next[key] = value
  save(next, `${key}=${value}`)
}

// True when `button` is one of this group's: it has been handled.
function handleCustomEnvClick(button: HTMLButtonElement): boolean {
  const { envPresetKey, envPresetVal, envRemove } = button.dataset
  if (envPresetKey) {
    const key = envPresetKey.toUpperCase()
    const value = envPresetVal ?? '1'
    const next = { ...current() }
    if (next[key] === value) {
      delete next[key]
      save(next, t('Removed {0}', key))
    } else {
      next[key] = value
      save(next, `${key}=${value}`)
    }
  } else if (envRemove) {
    const next = { ...current() }
    delete next[envRemove]
    save(next, t('Removed {0}', envRemove))
  } else if (button.dataset.action === 'add-custom-env') {
    add()
  } else {
    return false
  }
  return true
}

// True when `target` is a variable's value field: it has been handled.
function handleCustomEnvChange(target: HTMLInputElement | HTMLSelectElement): boolean {
  const key = target.dataset.envVal
  if (!key) return false
  if (/[\0\r\n]/.test(target.value)) {
    setNotice(t('Invalid environment variable value for {0}', key), true)
    target.value = current()[key] ?? ''
    return true
  }
  const previous = current()
  state.config.launch.customEnv = { ...previous, [key]: target.value }
  void saveConfig(`${key}=${target.value}`).catch(() => {
    state.config.launch.customEnv = previous
    views.drawSettingsTabContent()
  })
  return true
}

export { handleCustomEnvChange, handleCustomEnvClick, renderCustomEnv }
