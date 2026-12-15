/** Health of the Windows playback endpoint. No controller identifiers leave the backend. */
export interface PadAudio {
  session?: number
  edge: boolean
  state: 'active' | 'disabled' | 'missing' | 'bluetooth' | 'unknown'
  primary: boolean
  channels: number | null
  rate: number | null
  muted: boolean | null
  volume: number | null
}

type Translate = (message: string, ...args: (string | number)[]) => string

export function padAudioRows(
  pads: PadAudio[] | null, enabled: boolean, play: boolean, tx: Translate,
  missingFor: (pad: PadAudio) => number = () => 0,
): string {
  if (!pads?.length) {
    if (play) return ''
    return pads ? tx('No DualSense detected.') : tx('Could not check controller audio.')
  }
  return pads.map(pad => {
    const { channels, rate, volume, muted, state } = pad
    const messages: string[] = []
    const primary = state === 'active' && pad.primary
    if (primary) {
      messages.push(tx('Windows sends audio to the controller. Choose your speakers or headphones and keep the controller enabled.'))
    }
    // USB audio may arrive several seconds after the input device.
    if (!enabled) {
      if (!play) messages.push(tx('USB haptics are off.'))
    } else if (state === 'disabled') {
      messages.push(tx('Enable the controller playback device in Windows.'))
    } else if (state === 'active') {
      if (muted || volume === 0) messages.push(tx('Unmute the controller and raise its volume above zero.'))
      if ((channels !== null && channels !== 4) || (rate !== null && rate !== 48000)) {
        messages.push(tx('USB haptics need four channels at 48 kHz.'))
      }
      if (!play && (channels === null || rate === null || volume === null || muted === null)) {
        messages.push(tx('Could not check controller audio.'))
      }
    } else if (!play || (state === 'missing' && missingFor(pad) >= 15_000)) {
      if (state === 'bluetooth') messages.push(tx('Connect by USB for detailed vibration effects.'))
      if (state === 'missing') messages.push(tx('Waiting for controller audio. Check the USB data cable.'))
      if (state === 'unknown') messages.push(tx('Could not check controller audio.'))
    }
    if (play && !messages.length) return ''
    const model = pad.edge ? 'DualSense Edge' : 'DualSense'
    const connection = state === 'bluetooth' ? 'Bluetooth' : 'USB'
    // Play only needs the warning. Changing volume shouldn't reopen a dismissed routing notice.
    const details = !play && state === 'active' && channels !== null && rate !== null && volume !== null
      ? tx('{0} ch · {1} kHz · {2}%', channels, rate / 1000, volume) : ''
    const status = messages.length ? messages.join(' ') : tx('USB audio ready')
    return `<div class="pad-audio-row"><strong><bdi>${model} · ${connection}</bdi></strong>
      ${details ? `<span class="pad-audio-details">${details}</span>` : ''}
      <div class="${messages.length ? '' : 'pad-audio-ready'}">${status}</div></div>`
  }).join('')
}
