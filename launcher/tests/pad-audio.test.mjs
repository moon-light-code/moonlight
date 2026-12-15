import assert from 'node:assert/strict'
import test from 'node:test'
import { readFileSync } from 'node:fs'
import { setImmediate as tick } from 'node:timers/promises'
import { Script } from 'node:vm'
import ts from 'typescript'
import { launcherScript, modules } from './launcher-source.mjs'
import { padAudioRows } from '../src/padAudio.ts'
import { zones } from '../src/pad-test/guide.ts'

const tx = (key, ...args) => key.replace(/\{(\d+)\}/g, (_, i) => args[i])
const ready = { edge: false, state: 'active', volume: 75, muted: false, primary: false, channels: 4, rate: 48000 }
const controls = (change, enabled = true) => padAudioRows([{ ...ready, ...change }], enabled, false, tx)
const play = (change, enabled = true, age = 0) => padAudioRows([{ ...ready, ...change }], enabled, true, tx, () => age)

test('healthy USB and communications-only defaults stay quiet on Play', () => {
  assert.equal(play({}), '')
  assert.match(controls({ edge: true }), /DualSense Edge · USB/)
  assert.match(controls({}), /4 ch · 48 kHz · 75%/)
  assert.match(controls({}), /USB audio ready/)
  assert.equal(padAudioRows([], true, true, tx), '')
  assert.equal(padAudioRows(null, true, true, tx), '')
  assert.match(padAudioRows(null, true, false, tx), /Could not check/)
  assert.match(padAudioRows([], true, false, tx), /No DualSense/)
})

test('routing and volume are distinct and can be wrong together', () => {
  const both = play({ primary: true, muted: true })
  assert.match(both, /speakers or headphones/)
  assert.match(both, /Unmute/)
  assert.match(play({ volume: 0 }), /Unmute/)
  assert.doesNotMatch(controls({ muted: null }), /audio ready/)
  assert.equal(play({ muted: true }, false), '')
  assert.match(play({ primary: true }, false), /keep the controller enabled/)
})

test('allow USB enumeration time and separate Bluetooth from missing outputs', () => {
  assert.equal(play({ state: 'missing' }, true, 14999), '')
  assert.match(play({ state: 'missing' }, true, 15000), /USB data cable/)
  assert.equal(play({ state: 'bluetooth' }, true, 60000), '')
  assert.match(controls({ state: 'bluetooth' }), /Connect by USB/)
  assert.match(play({ state: 'disabled' }), /Enable the controller/)
  assert.match(play({ channels: 2 }), /four channels/)
  assert.match(play({ rate: 44100 }), /48 kHz/)
  assert.match(controls({}, false), /haptics are off/)
})

test('identify the affected controller when a second device is healthy', () => {
  const html = padAudioRows([ready, { ...ready, edge: true, muted: true }], true, true, tx)
  assert.match(html, /DualSense Edge/)
  assert.doesNotMatch(html, /DualSense · USB|audio ready/)
})

// Run the launcher panel against a clock and read-only IPC double. No hardware is required.
const panel = modules.find(file => file.fileName === 'pages/pad-audio.ts')
const script = new Script(launcherScript(panel.statements
  .filter(node => !ts.isImportDeclaration(node))
  .map(node => node.getText().replace(/^export /, '')).join('\n')))

const drawing = modules.find(file => file.fileName === 'pad-test/model.ts')
const body = drawing.statements
  .filter(node => !ts.isImportDeclaration(node))
  .map(node => node.getText().replace(/^export /, '')).join('\n')
const { thumbnail, model } = new Script(launcherScript(body + '\n;({thumbnail, model})'))
  .runInNewContext({
    face: readFileSync(new URL('../src/pad-test/controller.svg', import.meta.url), 'utf8'),
    zones, esc: text => text,
  })

test('both diagrams use inline SVG with independent IDs under the packaged image policy', () => {
  assert.match(drawing.getText(), /controller\.svg\?raw/)
  const guide = model(Object.fromEntries(zones.map(zone => [zone, zone])))
  for (const markup of [guide, thumbnail]) {
    assert.match(markup, /<svg\b/)
    assert.match(markup, /<path\b/)
    assert.doesNotMatch(markup, /<image\b|data:image|href="(?!#)/)
    const ids = new Set([...markup.matchAll(/\bid="([^"]+)"/g)].map(match => match[1]))
    for (const [, ref] of markup.matchAll(/(?:href="|url\()#([\w-]+)/g)) assert.ok(ids.has(ref), ref)
  }
  const ids = [...(guide + thumbnail).matchAll(/\bid="([^"]+)"/g)].map(match => match[1])
  assert.equal(ids.length, new Set(ids).size)
  for (const zone of zones) assert.ok(guide.includes('data-part="' + zone + '"'))
})

function fixture() {
  const app = {
    tab: 'Play', boot: { platform: { padAudio: true } }, config: { launch: { dsHaptics: true } },
    icons: { refresh: '' }, thumbnail, padAudioRows, tx, reads: 0, draws: 0, now: 20_000,
    Date: { now: () => app.now },
    document: { createElement: () => ({ dataset: {}, setAttribute() {} }) },
    parent: { prepend(node) { app.host = node } },
    el(id) { return id === 'pad-audio' ? app.host : null },
    replaceContent(host, html) { app.draws++; host.innerHTML = html },
    invoke(command) {
      assert.equal(command, 'dualsense_audio')
      app.reads++
      return app.response
    },
  }
  script.runInNewContext(app)
  return app
}

test('no checks on unsupported hosts, in hidden views or during another scan', async () => {
  const app = fixture()
  app.boot.platform.padAudio = false
  app.mountPadAudio(app.parent)
  assert.equal(app.host, undefined)
  app.boot.platform.padAudio = true
  app.document.hidden = true
  app.mountPadAudio(app.parent)
  assert.equal(app.reads, 0)
  app.document.hidden = false
  app.response = [ready]
  await Promise.all([app.refreshPadAudio(true), app.refreshPadAudio(true)])
  await app.refreshPadAudio()
  assert.equal(app.reads, 1)
  assert.equal(app.host.hidden, true)
  app.host = null
  await app.refreshPadAudio(true)
  assert.equal(app.reads, 1)
})

test('switching from DualSense to Edge starts a fresh USB enumeration window', async () => {
  const app = fixture()
  app.response = [{ ...ready, state: 'missing' }]
  app.mountPadAudio(app.parent)
  await tick()
  app.now += 15_000
  await app.refreshPadAudio()
  assert.equal(app.host.hidden, false)
  app.response = [{ ...ready, state: 'missing', edge: true }]
  await app.refreshPadAudio(true)
  assert.equal(app.host.hidden, true)
  app.now += 15_000
  await app.refreshPadAudio()
  assert.equal(app.host.hidden, false)
  assert.match(app.host.innerHTML, /DualSense Edge/)
})

test('Play dismissal lasts until the warning changes or clears', async () => {
  const app = fixture()
  app.response = [{ ...ready, primary: true }]
  app.mountPadAudio(app.parent)
  await tick()
  assert.match(app.host.innerHTML, /sound-settings/)
  app.dismissPadAudio()
  app.response[0].volume = 60
  await app.refreshPadAudio(true)
  assert.equal(app.host.hidden, true)
  app.response[0].muted = true
  await app.refreshPadAudio(true)
  assert.equal(app.host.hidden, false)
  app.dismissPadAudio()
  app.response = []
  await app.refreshPadAudio(true)
  app.response = [{ ...ready, primary: true, muted: true }]
  await app.refreshPadAudio(true)
  assert.equal(app.host.hidden, false)
})

test('Controller shows the result, can retry, and leaves unchanged content focused', async () => {
  const app = fixture()
  app.tab = 'Settings'
  app.response = Promise.reject(new Error('unavailable'))
  app.mountPadAudio(app.parent)
  await tick()
  assert.match(app.host.innerHTML, /Could not check/)
  assert.match(app.host.innerHTML, /recheck-pad-audio/)
  assert.ok(app.host.innerHTML.includes(thumbnail))
  app.response = [ready]
  await app.refreshPadAudio(true)
  assert.match(app.host.innerHTML, /USB audio ready/)
  const draws = app.draws
  app.now += 5_000
  await app.refreshPadAudio()
  assert.equal(app.draws, draws)
})
