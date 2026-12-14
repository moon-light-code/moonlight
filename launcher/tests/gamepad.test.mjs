import assert from 'node:assert/strict'
import test from 'node:test'
import { runInNewContext } from 'node:vm'
import ts from 'typescript'
import {
  REPEAT_INITIAL_DELAY_MS,
  REPEAT_INTERVAL_MS,
  RepeatTracker,
  decodePovHat,
  detectGamepadFamily,
  readGamepadSnapshot,
} from '../src/gamepad-input.ts'
import { launcherScript, statements } from './launcher-source.mjs'

function makeButtons(count, pressed = {}, values = {}) {
  return Array.from({ length: count }, (_, idx) => ({
    pressed: Boolean(pressed[idx]),
    value: values[idx] ?? (pressed[idx] ? 1 : 0),
  }))
}

function makePad(overrides = {}) {
  return {
    id: 'Xbox Wireless Controller (STANDARD GAMEPAD Vendor: 045e Product: 0b12)',
    index: 0,
    connected: true,
    mapping: 'standard',
    buttons: makeButtons(17),
    axes: [0, 0, 0, 0],
    ...overrides,
  }
}

test('detects Xbox and PlayStation controller families across Windows and Linux IDs', () => {
  for (const id of [
    'Wireless Controller (STANDARD GAMEPAD Vendor: 054c Product: 0ce6)',
    'DualSense Wireless Controller (STANDARD GAMEPAD Vendor: 054c Product: 0ce6)',
    'DualSense Edge Wireless Controller (Vendor: 054c Product: 0df2)',
    'Sony Interactive Entertainment Wireless Controller (054c-09cc)',
    'PLAYSTATION(R)3 Controller',
    'DualShock 4 Wireless Controller',
    'PS5 Controller',
    'Wireless Controller',
  ]) {
    assert.equal(detectGamepadFamily(id), 'playstation', id)
  }

  for (const id of [
    'Xbox 360 Controller (XInput STANDARD GAMEPAD)',
    'Xbox Wireless Controller (STANDARD GAMEPAD Vendor: 045e Product: 0b12)',
    'Microsoft X-Box Series X pad',
    'Generic Standard Gamepad',
  ]) {
    assert.equal(detectGamepadFamily(id), 'xbox', id)
  }
})

test('reads standard-mapped Xbox and PlayStation controllers with deadzones and dominant stick axis', () => {
  const xbox = readGamepadSnapshot(makePad({
    buttons: makeButtons(17, { 0: true, 5: true, 9: true }, { 7: 0.8 }),
    axes: [0.85, 0.25, 0, -0.7],
  }))
  assert.equal(xbox.family, 'xbox')
  assert.equal(xbox.actions.confirm, true)
  assert.equal(xbox.actions.back, false)
  assert.equal(xbox.actions.nextTab, true)
  assert.equal(xbox.actions.nextSection, true)
  assert.equal(xbox.actions.launch, true)
  assert.equal(xbox.actions.right, true)
  assert.equal(xbox.actions.down, false)
  assert.ok(xbox.scrollY < -0.5)
  assert.equal(xbox.anyActive, true)

  // Standard-mapped DualSense uses W3C indices (0 = Cross, 1 = Circle, 12..15 = D-Pad).
  const psStandard = readGamepadSnapshot(makePad({
    id: 'DualSense Wireless Controller (STANDARD GAMEPAD Vendor: 054c Product: 0ce6)',
    buttons: makeButtons(17, { 0: true, 12: true }),
    axes: [0.1, -0.1, 0, 0.1],
  }))
  assert.equal(psStandard.family, 'playstation')
  assert.equal(psStandard.actions.confirm, true)
  assert.equal(psStandard.actions.up, true)
  assert.equal(psStandard.scrollY, 0)

  // Idle pad inside deadzones reports no activity.
  const idle = readGamepadSnapshot(makePad({ axes: [0.15, -0.2, 0.1, 0.15] }))
  assert.equal(idle.anyActive, false)
})

test('supports unmapped raw PlayStation HID controllers on Windows (POV hat) and Linux (evdev axes)', () => {
  // Windows raw HID DualSense / DS4: Cross=1, Circle=2, Square=0, POV hat on axis 9, RS-Y on axis 5.
  const rawWin = readGamepadSnapshot(makePad({
    id: 'Wireless Controller (Vendor: 054c Product: 0ce6)',
    mapping: '',
    buttons: makeButtons(14, { 1: true, 4: true }),
    axes: [0, 0, 0, 0, 0, 0.8, 0, 0, 0, -1],
  }))
  assert.equal(rawWin.family, 'playstation')
  assert.equal(rawWin.actions.confirm, true)
  assert.equal(rawWin.actions.back, false)
  assert.equal(rawWin.actions.prevTab, true)
  assert.equal(rawWin.actions.up, true)
  assert.equal(rawWin.actions.down, false)
  assert.ok(rawWin.scrollY > 0.5)

  // Neutral Windows POV hat (> 1.1) produces no D-Pad press.
  assert.deepEqual(decodePovHat(3.2857), { up: false, down: false, left: false, right: false })
  assert.deepEqual(decodePovHat(-1), { up: true, down: false, left: false, right: false })
  assert.deepEqual(decodePovHat(-3 / 7), { up: false, down: false, left: false, right: true })
  assert.deepEqual(decodePovHat(1 / 7), { up: false, down: true, left: false, right: false })
  assert.deepEqual(decodePovHat(5 / 7), { up: false, down: false, left: true, right: false })

  // Linux evdev unmapped PlayStation pad: D-Pad on axes 6/7, RS-Y on axis 4, Circle=2.
  const rawLinux = readGamepadSnapshot(makePad({
    id: 'Sony Interactive Entertainment Wireless Controller',
    mapping: '',
    buttons: makeButtons(14, { 2: true }),
    axes: [0, 0, 0, 0, -0.9, 0, -1, 1],
  }))
  assert.equal(rawLinux.family, 'playstation')
  assert.equal(rawLinux.actions.back, true)
  assert.equal(rawLinux.actions.confirm, false)
  assert.equal(rawLinux.actions.left, true)
  assert.equal(rawLinux.actions.down, true)
  assert.ok(rawLinux.scrollY < -0.5)
})

test('RepeatTracker fires rising edges immediately, repeats navigation only, and resets cleanly', () => {
  const tracker = new RepeatTracker()
  const empty = {
    up: false, down: false, left: false, right: false,
    confirm: false, back: false, secondary: false, primary: false,
    prevTab: false, nextTab: false, prevSection: false, nextSection: false, launch: false,
  }

  assert.deepEqual(tracker.update({ ...empty, down: true, confirm: true }, 1000), ['down', 'confirm'])
  assert.deepEqual(tracker.update({ ...empty, down: true, confirm: true }, 1000 + REPEAT_INITIAL_DELAY_MS - 1), [])
  // Only repeatable directional action fires after initial hold delay; confirm never repeats.
  assert.deepEqual(tracker.update({ ...empty, down: true, confirm: true }, 1000 + REPEAT_INITIAL_DELAY_MS), ['down'])
  assert.deepEqual(tracker.update({ ...empty, down: true, confirm: true }, 1000 + REPEAT_INITIAL_DELAY_MS + REPEAT_INTERVAL_MS), ['down'])

  // Resetting on window blur clears held state without firing until pressed again.
  tracker.reset()
  assert.deepEqual(tracker.update(empty, 2000), [])
  assert.deepEqual(tracker.update({ ...empty, confirm: true }, 2016), ['confirm'])
})

test('findSpatialCandidate prefers aligned candidates and falls back by weighted distance', () => {
  const fnNode = statements.find(node => ts.isFunctionDeclaration(node) && node.name?.text === 'findSpatialCandidate')
  const constants = statements.filter(node =>
    ts.isVariableStatement(node) &&
    node.declarationList.declarations.some(d => ['EDGE_TOLERANCE', 'FALLBACK_PERP_WEIGHT'].includes(d.name.getText())))
  const source = [...constants, fnNode].map(n => n.getText().replace(/^export /, '')).join('\n') + '\nfindSpatialCandidate'
  const findSpatialCandidate = runInNewContext(launcherScript(source), {})

  const rect = (left, top, width, height) => ({ left, top, right: left + width, bottom: top + height, width, height })
  const current = rect(100, 100, 120, 40)

  const candidates = [
    { item: 'aligned-below', rect: rect(110, 190, 100, 40) },
    { item: 'closer-unaligned', rect: rect(300, 150, 100, 40) },
    { item: 'right-neighbor', rect: rect(260, 105, 90, 36) },
    { item: 'hidden-zero', rect: rect(110, 145, 0, 0) },
  ]

  // Aligned element below beats a slightly vertically closer element far off to the right.
  assert.equal(findSpatialCandidate(current, candidates, 'down'), 'aligned-below')
  assert.equal(findSpatialCandidate(current, candidates, 'right'), 'right-neighbor')
  assert.equal(findSpatialCandidate(current, candidates, 'up'), null)

  // When no candidate overlaps perpendicularly, weighted fallback picks the closest offset.
  const offsetOnly = [
    { item: 'near-offset', rect: rect(240, 200, 80, 36) },
    { item: 'far-offset', rect: rect(520, 155, 80, 36) },
  ]
  assert.equal(findSpatialCandidate(current, offsetOnly, 'down'), 'near-offset')
})

test('stepRadioIndex steps without wrapping at edges in LTR and RTL so focus exits to sibling controls', () => {
  const fnNode = statements.find(node => ts.isFunctionDeclaration(node) && node.name?.text === 'stepRadioIndex')
  const stepRadioIndex = runInNewContext(launcherScript(fnNode.getText().replace(/^export /, '') + '\nstepRadioIndex'), {})

  assert.equal(stepRadioIndex(0, 4, 'left', false), null)
  assert.equal(stepRadioIndex(0, 4, 'right', false), 1)
  assert.equal(stepRadioIndex(3, 4, 'right', false), null)
  assert.equal(stepRadioIndex(3, 4, 'left', false), 2)

  // RTL mirrors horizontal stepping and exits at the opposite logical edges.
  assert.equal(stepRadioIndex(0, 4, 'right', true), null)
  assert.equal(stepRadioIndex(0, 4, 'left', true), 1)
  assert.equal(stepRadioIndex(3, 4, 'left', true), null)
  assert.equal(stepRadioIndex(3, 4, 'right', true), 2)
})
