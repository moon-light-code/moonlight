import assert from 'node:assert/strict'
import test from 'node:test'
import { runInNewContext } from 'node:vm'
import { setImmediate as tick } from 'node:timers/promises'
import ts from 'typescript'
import { launcherScript, modules } from './launcher-source.mjs'
import { blocker, Guide, wiredPad, zones } from '../src/pad-test/guide.ts'
import { launchFields, padLevelChoices } from '../src/controls.ts'

const edge = { edge: true, state: 'active', muted: false, primary: false, channels: 4, rate: 48000, volume: 80, session: 14 }

test('the menu is passive, only the open test dialog owns controller input', () => {
  const panel = modules.find(file => file.fileName === 'pages/pad-audio.ts').getText()
  const dialog = modules.find(file => file.fileName === 'pad-test/dialog.ts').getText()
  assert.match(panel, /data-action="open-pad-guide"/)
  assert.doesNotMatch(panel, /pt-key|watch_pad_buttons|attachPadInput|\.click\(\)/)
  assert.match(dialog, /attachPadInput\(/)
  assert.match(dialog, /dialog\.open && dialog\.isConnected/)
  assert.match(dialog, /input\.dispose\(\)/)
})

test('the USB speaker and grips use the same five calibrated levels as settings', () => {
  for (const key of ['dsHapticLevel', 'dsSpeakerLevel']) {
    const choices = launchFields.find(field => field.key === key).choices
    assert.equal(choices, padLevelChoices)
    assert.deepEqual(choices.map(([value]) => value), ['gentle', 'original', 'boost', 'strong', 'max'])
  }
  assert.equal(wiredPad([edge, { ...edge, session: 15 }]), undefined)
  assert.equal(blocker([edge], 'l2', true), 'busy')
  assert.equal(blocker([{ ...edge, state: 'bluetooth' }], 'left', false), 'usb')
  assert.equal(blocker([{ ...edge, state: 'disabled' }], 'l2', false), '')
  assert.equal(blocker([{ ...edge, muted: true }], 'right', false), 'muted')
  assert.equal(blocker([{ ...edge, primary: true }], 'speaker', false), 'routing')
  assert.equal(blocker([{ ...edge, channels: 2 }], 'left', false), 'format')
})

test('the five checks need separate human verdicts and never carry over to another pad', () => {
  const g = new Guide()
  g.connect(14)
  for (const [i, zone] of zones.entries()) {
    assert.equal(g.current, zone)
    assert(g.begin(i))
    assert(!g.begin(63))
    g.record('ok')
    assert.equal(g.total, i)
    assert(g.finish(i, true))
    assert.equal(g.total, i)
    assert.equal(g.mode, 'confirm')
    g.record(zone === 'right' ? 'issue' : 'ok')
  }
  assert.equal(g.mode, 'summary')
  assert.deepEqual(g.issues, ['right'])
  g.select('right')
  g.begin(99)
  assert.equal(g.stop(), 99)
  assert(!g.update(99, { phase: 'signal', travel: 0 }))
  g.finish(99, true)
  g.record('ok')
  assert.equal(g.total, 4)
  g.begin(100)
  assert.equal(g.connect(15), 100)
  assert.equal(g.total, 0)
  assert(!g.finish(100, true))
  assert.equal(g.current, 'l2')
})

test('closing or unfocusing the sheet invalidates delayed IPC input', async () => {
  const file = modules.find(file => file.fileName === 'pad-test/input.ts')
  const source = file.statements.filter(s => !ts.isImportDeclaration(s))
    .map(s => s.getText().replace(/^export /, '')).join('\n')
  const doc = Object.assign(new EventTarget(), { hidden: false, hasFocus: () => true })
  let timer, id = 0, open = false
  const win = Object.assign(new EventTarget(), {
    setInterval(fn) { timer = fn; return 12 },
    clearInterval(v) { assert.equal(v, 12); timer = null },
  })
  const channels = [], stopped = [], keys = [], ready = []
  const context = {
    window: win, document: doc, performance: { now: () => 1000 },
    crypto: { getRandomValues: () => [++id] },
    Channel: class { constructor(receive) { this.receive = receive } },
    invoke(name, data) {
      if (name === 'watch_pad_buttons') {
        channels.push(data.events)
        return new Promise(() => {})
      }
      assert.equal(name, 'stop_pad_buttons')
      stopped.push(data.watch)
      return Promise.resolve()
    },
  }
  const attach = runInNewContext(launcherScript(source + '\nattachPadInput'), context)
  const input = attach(() => open, key => keys.push(key), on => ready.push(on))
  input.sync(14)
  assert.equal(channels.length, 0)
  open = true
  timer()
  channels[0].receive('cross')
  assert.deepEqual(keys, [])
  channels[0].receive('ready')
  channels[0].receive('cross')
  assert.deepEqual(keys, ['cross'])
  win.dispatchEvent(new Event('blur'))
  channels[0].receive('cross')
  assert.equal(ready.at(-1), false)
  win.dispatchEvent(new Event('focus'))
  channels[1].receive('ready')
  channels[1].receive('right')
  open = false
  channels[1].receive('cross')
  input.dispose()
  channels[1].receive('cross')
  win.dispatchEvent(new Event('focus'))
  await tick()
  assert.deepEqual(keys, ['cross', 'right'])
  assert.deepEqual(stopped, [1, 2])
  assert.equal(channels.length, 2)
  assert.equal(timer, null)
})
