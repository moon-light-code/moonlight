import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { setImmediate as tick } from 'node:timers/promises'
import { Script } from 'node:vm'
import ts from 'typescript'

const main = ts.createSourceFile('main.ts', readFileSync(new URL('../src/main.ts', import.meta.url), 'utf8'), ts.ScriptTarget.Latest)
const names = ['applyBindings', 'persistBindings', 'refreshBindings', 'reportSaveFailure', 'setNotice', 'runAction', 'updateSyncPill']
const handlers = main.statements.filter(node => ts.isFunctionDeclaration(node) && names.includes(node.name?.text))
assert.equal(handlers.length, names.length)
const script = new Script(ts.transpileModule(handlers.map(node => node.getText(main)).join('\n'), {
  compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.None },
}).outputText, { filename: 'main.ts:bindings-save' })

const payload = bindings => ({ bindings, path: 'bindings.ini', exists: true })

function fixture() {
  const requests = []
  const state = {
    requests, config: { paths: { bindings: 'bindings.ini' } }, tab: 'Settings', settingsTab: 'keybinds',
    bindingsQueue: Promise.resolve(), bindingsRevision: 0, bindingsSaveTimer: undefined, savingCount: 0,
    structuredClone, window: { clearTimeout }, t: String, tx: String, backendText: String, saveFlashText: '',
    pill: { classList: { add() {}, remove() {}, toggle() {} } },
    el: id => id === 'settings-sync-pill' ? state.pill : undefined,
    drawSettingsTabContent() { state.updateSyncPill() },
    renderNotice() {}, flashSaved(label) { state.flash = label },
    invoke(command, args) {
      const request = Promise.withResolvers()
      requests.push({ command, args, ...request })
      return request.promise
    },
  }
  script.runInNewContext(state)
  state.applyBindings(payload({ keys: { A: ['Enter'] }, enabled: true }))
  return state
}

test('queued edits follow the last successful disk snapshot without reverting a newer edit', async () => {
  const s = fixture()
  s.bindingsState.keys.A.push('Shift')
  const first = s.persistBindings('first')
  s.bindingsState.keys.A.push('Space')
  const second = s.persistBindings('second')
  await tick()
  assert.equal(s.requests.length, 1)
  const [a] = s.requests
  assert.equal(a.command, 'save_bindings')
  assert.deepEqual(a.args.expected.keys.A, ['Enter'])
  assert.deepEqual(a.args.bindings.keys.A, ['Enter', 'Shift'])
  const confirmed = { ...a.args.bindings, enabled: false }
  a.resolve(payload(confirmed))
  await first
  await tick()
  const b = s.requests[1]
  assert.deepEqual(b.args.expected, confirmed)
  assert.deepEqual(b.args.bindings.keys.A, ['Enter', 'Shift', 'Space'])
  assert.deepEqual(s.bindingsState.keys.A, b.args.bindings.keys.A)
  assert.equal(s.flash, undefined)
  b.resolve(payload({ ...b.args.bindings, enabled: false }))
  await second
  assert.equal(s.flash, 'second')
  assert.equal(s.savingCount, 0)
  assert.equal(s.bindingsState.enabled, false)
})

test('failed edits never advance the baseline and Reload restores the live controls', async () => {
  const s = fixture()
  s.bindingsState.keys.A = ['Space']
  const first = s.persistBindings()
  s.bindingsState.keys.A = ['Tab']
  const second = s.persistBindings()
  await tick()
  s.requests[0].reject('changed on disk')
  await first
  await tick()
  assert.deepEqual(s.requests[1].args.expected.keys.A, ['Enter'])
  s.requests[1].reject('changed on disk')
  await second
  assert.equal(s.notice.error, true)
  assert.equal(s.notice.text, 'changed on disk')
  assert.equal(s.flash, undefined)
  assert.match(s.pill.innerHTML, /Error/)
  assert.equal(s.pill.title, 'changed on disk')
  const reload = s.runAction(s.notice.actions[0].action)
  await tick()
  assert.equal(s.requests[2].command, 'load_bindings')
  const live = { keys: { A: ['F'] }, enabled: true }
  s.requests[2].resolve(payload(live))
  await reload
  assert.deepEqual(s.bindingsState, live)
  assert.equal(s.bindingsError, undefined)
  assert.equal(s.notice.error, false)
  assert.doesNotMatch(s.pill.innerHTML, /Error/)
  s.bindingsState.invertY = true
  const retry = s.persistBindings()
  await tick()
  const save = s.requests[3]
  assert.deepEqual(save.args.expected, { keys: { A: ['F'] }, enabled: true })
  assert.deepEqual(save.args.bindings, { ...live, invertY: true })
  save.resolve(payload(save.args.bindings))
  await retry
  assert.equal(s.flash, 'Saved')
})
