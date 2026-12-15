import { icons } from '../../controls'
import { presetOverrides, upscalingPresetLabel } from '../../graphics-presets'
import { t } from '../../i18n'
import { getFieldDimState, isBusyProcess, isNvidiaGpu, settingValue, tx } from '../../render'
import { state } from '../../state'
import { esc } from '../../ui'
import { setNotice } from '../../feedback'
import { invoke } from '@tauri-apps/api/core'

function renderUpscalingPreset(): string {
  if (state.hardwarePending) return ''
  const nvidia = isNvidiaGpu()
  const excluded = presetOverrides().length > 0
  return `<div class="upscaling-preset">
    <span class="setting-desc">${esc(upscalingPresetLabel(nvidia))}
      ${excluded ? `<button type="button" class="link-btn" data-jump-settings="game" data-show-overrides>${tx('Launch overrides')}</button>` : ''}</span>
    <button type="button" class="btn sm" data-action="apply-best-preset">
      ${nvidia ? tx('Apply RTX preset') : excluded ? tx('Apply FSR preset') : tx('Apply FSR 2× Setup')}
    </button>
  </div>`
}

function renderDlssRuntimeCallouts(): string {
  if (!state.runtimesChecked) return ''
  const dlssAvailable = !getFieldDimState('dlssInt8').disabled
  const fg = settingValue('frame_generation')
  const fgActive = fg !== 'default' && fg !== 'off'
  const wantsXess = settingValue('upscaler') === 'xess' || (fgActive && settingValue('frame_generator') === 'xess')
  const features = [
    { enabled: wantsXess, id: 'xess', label: 'Intel XeSS 3.0.2' },
    { enabled: dlssAvailable && settingValue('ray_reconstruction') === 'on', id: 'dlss-rr', label: t('DLSS Ray Reconstruction') },
    { enabled: dlssAvailable && state.config.launch.dlssInt8 !== 'off', id: 'dlss-int8', label: t('DLSS INT8 Accelerator') },
  ]
  const unavailable = !state.config.paths.larpExe
  const disabled = unavailable || state.runtimeBusy || isBusyProcess() || state.updateInstalling
  return features
    .filter(({ enabled, id }) => enabled && state.packages.some(pkg => pkg.id === id && pkg.status === 'Missing'))
    .map(({ id, label }) => `
      <div class="callout" role="note">
        <div class="callout-body">
          <span class="callout-icon">${icons.info}</span>
          <p class="callout-text">${tx('Install {0} to use this option.', label)}</p>
        </div>
        <div class="callout-actions">
          <button type="button" class="btn sm primary" data-runtime="${esc(id)}" data-unavailable="${unavailable}"${disabled ? ' disabled' : ''}>
            ${icons.download}<span>${tx('Install {0}', label)}</span>
          </button>
        </div>
      </div>`)
    .join('')
}

// DLSS 5 Swapper's add-on is not part of VODKA: each player brings their own, installed beside
// vodka.exe. The launcher only reports it and turns it on or off.
function renderDlss5(): string {
  if (!state.runtimesChecked || !state.config.paths.larpExe) return ''
  const installed = !!state.dlss5?.installed
  const enabled = !!state.dlss5?.enabled
  const disabled = state.dlss5Busy || isBusyProcess() || state.updateInstalling
  return `
    <div class="adv-section">
      <h3 class="adv-section-title">${esc(t('DLSS 5 (neural rendering)'))}</h3>
      <div class="callout" role="note">
        <div class="callout-body">
          <span class="callout-icon">${icons.info}</span>
          <p class="callout-text">${tx('VODKA does not include DLSS 5. Install your own DLSS 5 redistributable with DLSS 5 Swapper, pointed at the folder with vodka.exe, then turn it on here.')}</p>
        </div>
        ${installed ? `
        <div class="callout-actions">
          <button type="button" class="btn sm${enabled ? '' : ' primary'}" data-action="dlss5-toggle" data-enable="${!enabled}"${disabled ? ' disabled' : ''}>
            <span>${enabled ? tx('Turn DLSS 5 off') : tx('Turn DLSS 5 on')}</span>
          </button>
        </div>` : ''}
      </div>
    </div>`
}

/** The DLSS 5 row's state; redrawn only where that row shows. */
async function refreshDlss5(redraw: () => void): Promise<void> {
  const larpExe = state.config.paths.larpExe
  if (!larpExe) return
  const next = await invoke<{ installed: boolean; enabled: boolean }>('dlss5_status', { larpExe }).catch(() => null)
  if (larpExe !== state.config.paths.larpExe) return
  state.dlss5 = next
  if (state.tab === 'Settings' && state.settingsTab === 'upscaling') redraw()
}

async function toggleDlss5(enable: boolean, redraw: () => void): Promise<void> {
  if (state.dlss5Busy || !state.config.paths.larpExe || !state.dlss5?.installed) return
  state.dlss5Busy = true
  redraw()
  try {
    state.dlss5 = await invoke<{ installed: boolean; enabled: boolean }>('set_dlss5', {
      larpExe: state.config.paths.larpExe,
      enabled: enable,
    })
  } catch (error) {
    setNotice(error, true)
  } finally {
    state.dlss5Busy = false
    redraw()
  }
}

// One preset implementation serves Play and Settings.
export { applyBestPreset } from '../../graphics-presets'
export { refreshDlss5, renderDlss5, renderDlssRuntimeCallouts, renderUpscalingPreset, toggleDlss5 }
