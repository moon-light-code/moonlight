import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { createContext, Script } from 'node:vm'
import test from 'node:test'
import ts from 'typescript'

const src = ts.createSourceFile('main.ts', readFileSync(new URL('../src/main.ts', import.meta.url), 'utf8'), ts.ScriptTarget.Latest)
const names = ['applyQualityPreset', 'applySettingEdits', 'applySmoothCity', 'saveProfile', 'loadProfile']
const variables = ['qualityPresets', 'PROFILE_KEYS', 'profileStorageKey']
const parts = src.statements.filter(n =>
  (ts.isFunctionDeclaration(n) && names.includes(n.name?.text)) ||
  (ts.isVariableStatement(n) && variables.includes(n.declarationList.declarations[0].name.getText(src))))
const code = ts.transpileModule(parts.map(n => n.getText(src)).join('\n'), { compilerOptions: { target: ts.ScriptTarget.ES2022 } }).outputText

test('presets, smooth city and profiles apply and restore settings', () => {
  const store = new Map()
  const app = {
    values: {}, pendingSettingWrites: {}, config: { launch: { resolution: 'auto', console: 'series-x' } },
    localStorage: { setItem: (k, v) => store.set(k, v), getItem: k => store.get(k) ?? null },
    t: s => s, isNvidiaGpu: () => true, saveConfig: () => Promise.resolve(),
    flushSettingWrites() {}, refreshSettingsViewPreservingFocus() {}, notices: [],
    setNotice(m) { app.notices.push(m) },
  }
  createContext(app)
  new Script(code + ';globalThis.read = () => values').runInContext(app)
  app.applyQualityPreset('low-vram')
  assert.equal(app.config.launch.resolution, '1280x720')
  assert.equal(app.config.launch.console, 'series-s')
  assert.equal(app.values.frame_generation, 'off')
  app.saveProfile('1')
  app.applyQualityPreset('high')
  app.applySmoothCity()
  assert.equal(app.values.crowd_density, '50%')
  app.loadProfile('1')
  assert.equal(app.config.launch.resolution, '1280x720')
  assert.equal(app.values.upscaler_mode, 'performance')
  assert.equal(app.values.crowd_density, undefined)
  app.loadProfile('2')
  assert.equal(app.notices.at(-1), 'Profile {0} is empty.')
})
