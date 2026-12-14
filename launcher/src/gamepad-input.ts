export type GamepadFamily = 'xbox' | 'playstation'

export type Direction = 'up' | 'down' | 'left' | 'right'

export type GamepadAction =
  | Direction
  | 'confirm'
  | 'back'
  | 'secondary'
  | 'primary'
  | 'prevTab'
  | 'nextTab'
  | 'prevSection'
  | 'nextSection'
  | 'launch'

export interface GamepadButtonLike {
  readonly pressed: boolean
  readonly value?: number
}

export interface GamepadLike {
  readonly id: string
  readonly index: number
  readonly connected: boolean
  readonly mapping: string
  readonly buttons: readonly GamepadButtonLike[]
  readonly axes: readonly number[]
}

export interface GamepadSnapshot {
  family: GamepadFamily
  actions: Record<GamepadAction, boolean>
  scrollY: number
  anyActive: boolean
}

const BUTTON_THRESHOLD = 0.5
const STICK_THRESHOLD = 0.5
const TRIGGER_THRESHOLD = 0.45
const SCROLL_DEADZONE = 0.22

export const REPEAT_INITIAL_DELAY_MS = 380
export const REPEAT_INTERVAL_MS = 115

const REPEATABLE_ACTIONS = new Set<GamepadAction>([
  'up',
  'down',
  'left',
  'right',
  'prevTab',
  'nextTab',
  'prevSection',
  'nextSection',
])

const ALL_ACTIONS: readonly GamepadAction[] = [
  'up',
  'down',
  'left',
  'right',
  'confirm',
  'back',
  'secondary',
  'primary',
  'prevTab',
  'nextTab',
  'prevSection',
  'nextSection',
  'launch',
]

/**
 * Identify whether a connected gamepad belongs to the PlayStation or Xbox family.
 * Recognizes Sony VID (0x054C) and DualShock/DualSense/PS product strings across
 * Windows WebView2 (Chromium) and Linux WebKitGTK, falling back to Xbox for XInput
 * and generic standard controllers.
 */
export function detectGamepadFamily(id: string): GamepadFamily {
  const lower = id.toLowerCase()
  const isSonyVendor =
    /\b(?:vendor:\s*|vid[_:]?)0?54c\b/i.test(id) ||
    /\b054c[-:][0-9a-f]{4}\b/i.test(id)
  const isPlayStationName =
    /playstation|dualshock|dualsense|sixaxis|\bps[345]\b|sony interactive/i.test(lower)
  // On Windows/Linux/macOS, DS4 and DualSense often report simply as "Wireless Controller".
  const isSonyWireless =
    /\bwireless controller\b/i.test(lower) && !/\bxbox|microsoft|045e\b/i.test(lower)

  if (isSonyVendor || isPlayStationName || isSonyWireless) return 'playstation'
  return 'xbox'
}

function buttonPressed(buttons: readonly GamepadButtonLike[], index: number, threshold = BUTTON_THRESHOLD): boolean {
  const btn = buttons[index]
  if (!btn) return false
  return btn.pressed || (typeof btn.value === 'number' && btn.value >= threshold)
}

function axisValue(axes: readonly number[], index: number): number {
  const value = axes[index]
  return typeof value === 'number' && Number.isFinite(value) ? value : 0
}

/**
 * Decode a raw Windows HID POV hat axis (commonly axis 9 on unmapped DualShock 4 / DualSense).
 * Standard Chromium raw HID encoding maps 8 compass directions evenly across [-1, 1],
 * with centered / neutral reported as > 1.1 (typically ~3.2857).
 */
export function decodePovHat(value: number): { up: boolean; down: boolean; left: boolean; right: boolean } {
  if (!Number.isFinite(value) || value > 1.1 || value < -1.1) {
    return { up: false, down: false, left: false, right: false }
  }
  // 8 steps from -1 (Up) to +1 (Up-Left), step = 2/7 (~0.2857).
  const step = Math.round(((value + 1) / 2) * 7)
  return {
    up: step === 0 || step === 1 || step === 7,
    right: step === 1 || step === 2 || step === 3,
    down: step === 3 || step === 4 || step === 5,
    left: step === 5 || step === 6 || step === 7,
  }
}

function applyDeadzone(value: number, deadzone: number): number {
  const abs = Math.abs(value)
  if (abs <= deadzone) return 0
  const scaled = (abs - deadzone) / (1 - deadzone)
  return Math.sign(value) * Math.min(1, scaled)
}

export function readGamepadSnapshot(pad: GamepadLike): GamepadSnapshot {
  const family = detectGamepadFamily(pad.id)
  const { buttons, axes } = pad
  const standard = pad.mapping === 'standard'
  const rawPlayStation = !standard && family === 'playstation'

  let dpadUp = buttonPressed(buttons, 12)
  let dpadDown = buttonPressed(buttons, 13)
  let dpadLeft = buttonPressed(buttons, 14)
  let dpadRight = buttonPressed(buttons, 15)

  if (rawPlayStation) {
    if (axes.length >= 10) {
      const hat = decodePovHat(axisValue(axes, 9))
      dpadUp = hat.up
      dpadDown = hat.down
      dpadLeft = hat.left
      dpadRight = hat.right
    } else if (axes.length >= 8) {
      // Linux evdev unmapped DualShock 4 / DualSense often maps D-Pad to axes 6 & 7.
      const hatX = axisValue(axes, 6)
      const hatY = axisValue(axes, 7)
      dpadLeft ||= hatX <= -0.5
      dpadRight ||= hatX >= 0.5
      dpadUp ||= hatY <= -0.5
      dpadDown ||= hatY >= 0.5
    }
  }

  // Left stick directional input uses dominant-axis filtering so slight diagonal
  // drift does not fire two directions at once.
  const lx = axisValue(axes, 0)
  const ly = axisValue(axes, 1)
  let stickUp = false
  let stickDown = false
  let stickLeft = false
  let stickRight = false
  if (Math.hypot(lx, ly) >= STICK_THRESHOLD) {
    if (Math.abs(lx) >= Math.abs(ly)) {
      stickLeft = lx < 0
      stickRight = lx > 0
    } else {
      stickUp = ly < 0
      stickDown = ly > 0
    }
  }

  // Right stick vertical axis for smooth scrolling.
  const ryIndex = rawPlayStation
    ? axes.length >= 10 ? 5 : axes.length >= 8 ? 4 : 3
    : 3
  const scrollY = applyDeadzone(axisValue(axes, ryIndex), SCROLL_DEADZONE)

  const confirm = rawPlayStation ? buttonPressed(buttons, 1) : buttonPressed(buttons, 0)
  const back = rawPlayStation ? buttonPressed(buttons, 2) : buttonPressed(buttons, 1)
  const secondary = rawPlayStation ? buttonPressed(buttons, 0) : buttonPressed(buttons, 2)
  const primary = buttonPressed(buttons, 3)

  const prevTab = buttonPressed(buttons, 4)
  const nextTab = buttonPressed(buttons, 5)
  const prevSection = buttonPressed(buttons, 6, TRIGGER_THRESHOLD)
  const nextSection = buttonPressed(buttons, 7, TRIGGER_THRESHOLD)
  const launch = buttonPressed(buttons, 9)

  const actions: Record<GamepadAction, boolean> = {
    up: dpadUp || stickUp,
    down: dpadDown || stickDown,
    left: dpadLeft || stickLeft,
    right: dpadRight || stickRight,
    confirm,
    back,
    secondary,
    primary,
    prevTab,
    nextTab,
    prevSection,
    nextSection,
    launch,
  }

  const anyActive = scrollY !== 0 || ALL_ACTIONS.some(action => actions[action])
  return { family, actions, scrollY, anyActive }
}

interface ActionHoldState {
  held: boolean
  nextRepeatAt: number
}

/**
 * Converts continuous per-frame boolean action states into rising-edge and
 * ergonomically repeated discrete actions.
 */
export class RepeatTracker {
  private readonly states = new Map<GamepadAction, ActionHoldState>()

  update(actions: Record<GamepadAction, boolean>, nowMs: number): GamepadAction[] {
    const fired: GamepadAction[] = []
    for (const action of ALL_ACTIONS) {
      const pressed = actions[action]
      const current = this.states.get(action)
      if (!pressed) {
        if (current) current.held = false
        continue
      }
      if (!current || !current.held) {
        this.states.set(action, {
          held: true,
          nextRepeatAt: nowMs + REPEAT_INITIAL_DELAY_MS,
        })
        fired.push(action)
      } else if (REPEATABLE_ACTIONS.has(action) && nowMs >= current.nextRepeatAt) {
        current.nextRepeatAt = nowMs + REPEAT_INTERVAL_MS
        fired.push(action)
      }
    }
    return fired
  }

  reset(): void {
    this.states.clear()
  }
}
