import { Channel, invoke } from '@tauri-apps/api/core'

export type PadButton = 'cross' | 'circle' | 'square' | 'triangle' | 'left' | 'right' | 'up' | 'down'
// Scope hand-held navigation to the foreground test dialog. A fresh
// native reader requires a neutral report before it emits its first press.
export function attachPadInput(
  active: () => boolean, press: (key: PadButton) => void, indicate: (on: boolean) => void,
) {
  let session: number | undefined
  let watch: number | undefined
  let online = false
  let dead = false
  let retryAt = 0

  function stop() {
    const previous = watch
    watch = undefined
    online = false
    indicate(false)
    if (previous !== undefined) void invoke('stop_pad_buttons', { watch: previous }).catch(() => {})
  }
  function available() {
    return !dead && active() && !document.hidden && document.hasFocus() && !!session
  }
  function update() {
    if (dead) return
    if (!available()) {
      if (watch !== undefined) stop()
      return
    }
    if (watch !== undefined || performance.now() < retryAt) return
    const id = crypto.getRandomValues(new Uint32Array(1))[0]
    watch = id
    const events = new Channel<PadButton | 'ready'>(key => {
      if (id !== watch || !available()) {
        // Cover stop racing the async command's first reservation.
        if (key === 'ready') void invoke('stop_pad_buttons', { watch: id }).catch(() => {})
        return
      }
      if (key === 'ready') {
        online = true
        indicate(true)
      } else if (online) {
        press(key)
      }
    })
    void invoke('watch_pad_buttons', { watch: id, session, events }).catch(() => {
      if (watch === id) retryAt = performance.now() + 2400
    }).finally(() => {
      if (watch !== id) return
      watch = undefined
      online = false
      indicate(false)
    })
  }

  const timer = window.setInterval(update, 500)
  window.addEventListener('blur', stop)
  window.addEventListener('focus', update)
  document.addEventListener('visibilitychange', update)
  function dispose() {
    if (dead) return
    dead = true
    window.clearInterval(timer)
    window.removeEventListener('blur', stop)
    window.removeEventListener('focus', update)
    document.removeEventListener('visibilitychange', update)
    stop()
  }
  function sync(next?: number) {
    if (next !== session) {
      stop()
      retryAt = 0
      session = next
    }
    update()
  }
  return { sync, dispose }
}
