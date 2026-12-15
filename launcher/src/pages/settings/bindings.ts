import type { Bindings, ControlScheme } from '../../types'

// Bootstrap supplies singleKeyActions but no default bindings. Contract tests
// compare both the actions and every default with bindings.rs.
export const bindingDefaults: Omit<Bindings, 'enabled' | 'keys'> = {
  sensitivity: 0.135, nativeAim: true, aimSensitivity: 0.0015, invertY: false,
  menuMouse: true, prompts: 'auto', keyboardDriving: true, vehicleAutoCenter: 'auto',
  onFootShortcut: 'Ctrl+F5', cursorShortcut: 'Ctrl+F6',
  nativeActions: true, autoPadLayout: true, wheelWeaponSwitch: true, sprintMode: 'tap',
}

export const defaultKeys: Bindings['keys'] = {
  MoveUp: ['W'], MoveDown: ['S'], MoveLeft: ['A'], MoveRight: ['D'], Sprint: [],
  RT: ['Mouse1'], LT: ['Mouse2'], A: ['Shift', 'Enter'], B: ['R', 'Backspace'],
  X: ['Space', 'X'], Y: ['F'], LB: ['Tab'], RB: ['Q', 'Mouse5'], LS: ['Ctrl'], RS: ['C', 'Mouse3'],
  Menu: ['Esc'], View: ['V'], DpadUp: ['Up'], DpadDown: ['Down'], DpadLeft: ['Left'], DpadRight: ['E', 'Right'],
  Headlights: ['H'], QuickThrow: ['B'], SwitchShoulder: ['X'], Dive: ['Ctrl'], VehicleAim: ['Mouse2'],
  Walk: ['G'], Horn: ['E'], Radio: ['Q'], Handbrake: ['Space'], AircraftYawLeft: ['Q', 'A'], AircraftYawRight: ['E', 'D'],
  FlightThrottleUp: ['W'], FlightThrottleDown: ['S'], FlightRollLeft: ['Num4'], FlightRollRight: ['Num6'], FlightFire: ['Space'],
  AircraftPitchForward: ['Num8'], AircraftPitchBack: ['Num5'], AircraftGear: ['G'], Focus: ['CapsLock', 'Mouse4'],
  RightStickMouse: ['Alt'], LookUp: ['I'], LookDown: ['K'], LookLeft: ['J'], LookRight: ['L'],
}

const standardKeys = {
  ...defaultKeys, Sprint: ['Shift'], A: ['Space', 'X', 'Enter'], B: ['Ctrl', 'Backspace'], X: ['R'], LS: [],
}
const standardDefaults = { ...bindingDefaults, autoPadLayout: false, sprintMode: 'hold' as const }

export function bindingChanged(b: Bindings, key: string, scheme: ControlScheme = 'classic'): boolean {
  const keys: Bindings['keys'] = scheme === 'standard' ? standardKeys : defaultKeys
  const defaults = scheme === 'standard' ? standardDefaults : bindingDefaults
  if (Object.hasOwn(keys, key)) {
    const current = b.keys[key] ?? []
    return current.length !== keys[key].length || current.some((k, i) => k !== keys[key][i])
  }
  const prop = key as keyof typeof defaults
  return b[prop] !== defaults[prop]
}

export function resetBinding(b: Bindings, key: string, scheme: ControlScheme = 'classic'): boolean {
  if ((key === 'onFootShortcut' || key === 'cursorShortcut') &&
      !shortcutAvailable(b, key, bindingDefaults[key])) return false
  const keys: Bindings['keys'] = scheme === 'standard' ? standardKeys : defaultKeys
  const defaults = scheme === 'standard' ? standardDefaults : bindingDefaults
  if (Object.hasOwn(keys, key)) b.keys[key] = [...keys[key]]
  else if (Object.hasOwn(defaults, key)) Object.assign(b, { [key]: defaults[key as keyof typeof defaults] })
  return true
}

// The launcher groups by control type. Runtime dispatch in gameinput/mnk.rs
// instead depends on the seat, aiming, swimming, menus and stick overrides.
const onFoot = ['foot', 'aim']
const movement = [...onFoot, 'swim', 'vehicle', 'boat']
const driving = ['vehicle', 'boat']
const gameplay = [...onFoot, ...driving]
const navigation = [...gameplay, 'menu']
export const actionContexts: Record<string, string[]> = {
  MoveUp: movement, MoveDown: movement, MoveLeft: movement, MoveRight: movement,
  Sprint: onFoot, RT: movement, LT: onFoot, A: [...onFoot, 'menu'], B: navigation,
  X: ['foot', 'boat'], Y: movement, LB: gameplay, RB: gameplay, LS: onFoot, RS: gameplay,
  Menu: [...movement, 'menu'], View: movement, DpadUp: navigation, DpadDown: navigation,
  DpadLeft: navigation, DpadRight: navigation,
  Headlights: driving, QuickThrow: onFoot, SwitchShoulder: ['aim'], Dive: ['swim'], VehicleAim: driving,
  Walk: onFoot, Radio: driving, FlightThrottleUp: ['aircraft'], FlightThrottleDown: ['aircraft'],
  FlightRollLeft: ['aircraft'], FlightRollRight: ['aircraft'], FlightFire: ['aircraft'],
  Horn: driving, Handbrake: ['vehicle'], AircraftYawLeft: ['aircraft'], AircraftYawRight: ['aircraft'],
  AircraftPitchForward: ['aircraft'], AircraftPitchBack: ['aircraft'], AircraftGear: ['aircraft'],
  Focus: gameplay, RightStickMouse: ['stick'], LookUp: ['stick'], LookDown: ['stick'], LookLeft: ['stick'], LookRight: ['stick'],
}

// The backend canonicalizes spelling but preserves hexadecimal virtual keys.
// A generic modifier overlaps either side. Left and right remain independent.
const virtualKeys: Record<string, number> = {
  Mouse1: 1, Mouse2: 2, Mouse3: 4, Mouse4: 5, Mouse5: 6, Backspace: 8, Tab: 9, Enter: 13,
  Shift: 16, Ctrl: 17, Alt: 18, CapsLock: 20, Esc: 27, Space: 32, PageUp: 33, PageDown: 34,
  End: 35, Home: 36, Left: 37, Up: 38, Right: 39, Down: 40, Insert: 45, Delete: 46,
  LShift: 160, RShift: 161, LCtrl: 162, RCtrl: 163, LAlt: 164, RAlt: 165,
}

function codes(token: string): (number | string)[] {
  if (/^F\d+$/.test(token)) return [111 + Number(token.slice(1))]
  if (/^Num\d$/.test(token)) return [96 + Number(token.slice(3))]
  if (token.length === 1) return [token.toUpperCase().charCodeAt(0)]
  const vk = /^0x/i.test(token) ? Number(token) : virtualKeys[token]
  if (vk >= 16 && vk <= 18) return [160 + (vk - 16) * 2, 161 + (vk - 16) * 2]
  return [vk ?? token]
}

export function shortcutAvailable(b: Bindings, key: 'onFootShortcut' | 'cursorShortcut', value: string): boolean {
  if (value === 'Off') return true
  const other = key === 'onFootShortcut' ? b.cursorShortcut : b.onFootShortcut
  if (value === other || !/^(?:Ctrl\+)?(?:Shift\+)?F(?:[1-6]|11|12)$/.test(value)) return false
  // Gameplay polls the base key independently of modifiers, including hex VK aliases.
  const [vk] = codes(value.slice(value.lastIndexOf('+') + 1))
  return !Object.values(b.keys).some(list => list.some(token => codes(token).includes(vk)))
}

export type BindingConflict = { index: number; others: string[] }

export function bindingConflicts(keys: Bindings['keys'], single: string[]): Map<string, BindingConflict[]> {
  const result = new Map<string, BindingConflict[]>()
  const slots = Object.entries(keys).flatMap(([action, list]) =>
    (single.includes(action) ? list.slice(0, 1) : list).map((token, index) => ({
      action, index, keys: codes(token), contexts: actionContexts[action] ?? [],
    })))
  // The runtime consumes these seat-specific bindings before routing the same
  // physical key to its on-foot action. Keep warnings for genuine collisions.
  const overrides = (a: string, b: string) =>
    (a === 'Horn' && b === 'DpadRight') || (a === 'Radio' && b === 'RB')
  for (const slot of slots) {
    const others = slots.filter(other => other.action !== slot.action &&
      !overrides(slot.action, other.action) && !overrides(other.action, slot.action) &&
      slot.keys.some(code => other.keys.includes(code)) &&
      slot.contexts.some(ctx => other.contexts.includes(ctx)))
    if (!others.length) continue
    const conflicts = result.get(slot.action) ?? []
    conflicts.push({ index: slot.index, others: [...new Set(others.map(o => o.action))] })
    result.set(slot.action, conflicts)
  }
  return result
}
