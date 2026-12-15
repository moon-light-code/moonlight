import { clearGameIcon, setGameIcon } from '../../api/launcherShell'
import { flashSaved, setNotice } from '../../feedback'
import { t } from '../../i18n'
import { tx } from '../../render'
import { state } from '../../state'
import { esc } from '../../ui'
import { views } from '../../views'
import { open } from '@tauri-apps/plugin-dialog'

let changing = false

export function renderGameIconRow(): string {
  const icon = state.boot.gameIcon
  return `<div class="setting-row" data-row-key="gameIcon">
      <div class="setting-info">
        <span class="setting-label">${tx('Game icon')}</span>
        <p class="setting-desc">${tx('Show your own image on the game window, its taskbar button and Alt+Tab from the next start.')}</p>
      </div>
      <div class="setting-control-cell">
        ${icon ? `<img class="game-icon" src="${esc(icon)}" alt="">` : ''}
        <button type="button" class="btn sm" id="game-icon-choose" data-game-icon="choose">${tx('Choose image')}</button>
      </div>
    </div>`
}

async function change(update: () => Promise<string | null>): Promise<void> {
  if (changing || state.updateInstalling) return
  changing = true
  try {
    state.boot.gameIcon = await update()
    setNotice()
    flashSaved(t('Saved'))
  } catch (error) {
    setNotice(error, true)
  } finally {
    changing = false
    views.refreshSettingsViewPreservingFocus()
  }
}

export async function chooseGameIcon(): Promise<void> {
  if (changing) return
  const path = await open({
    title: t('Choose image'),
    multiple: false,
    filters: [{ name: t('Images'), extensions: ['png', 'jpg', 'jpeg', 'webp', 'bmp', 'ico'] }],
  })
  if (typeof path === 'string') await change(() => setGameIcon(path))
}

export function resetGameIcon(): Promise<void> {
  return change(async () => {
    await clearGameIcon()
    return null
  })
}
