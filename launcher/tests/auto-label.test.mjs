import assert from 'node:assert/strict'
import test from 'node:test'
import { createContext, Script } from 'node:vm'
import { launcherScript, statements } from './launcher-source.mjs'
import ts from 'typescript'

// Evaluate the real helpers without booting Tauri (same pattern as setting-save.test.mjs).
const names = ['titleValue', 'segmentedAuto', 'defaultSettingLabel']
const parts = statements.filter(node => ts.isFunctionDeclaration(node) && names.includes(node.name?.text))
assert.equal(parts.length, names.length)
const script = new Script(launcherScript(parts.map(node => node.getText()).join('\n')))

test('the save confirmation says what the control shows behind Auto', () => {
  const app = {
    titleValues: { 'series-s': { motion_blur: 'on', lighting_quality: 'medium' } },
    config: { launch: { console: 'series-s' } },
    definitions: new Map([['upscaler_mode', { defaultDetail: 'performance' }], ['lighting_quality', { defaultDetail: null }]]),
    segmentedTitleControls: { motion_blur: [], frame_rate: [], upscaler_mode: [] },
    isBinarySwitchDef: () => false,
    autoEquivalent: () => null, percentageKeys: new Set(), hardware: undefined, vendor: () => 'unknown',
    formatChoiceLabel: value => value.charAt(0).toUpperCase() + value.slice(1),
    formatSliderReadout: () => ({ text: 'Auto (2.40)' }),
    t: (text, ...args) => text.replace('{0}', args[0]),
  }
  script.runInContext(createContext(app))
  for (const [key, label] of [
    ['motion_blur', 'Auto (On)'], ['lighting_quality', 'Auto (Medium)'], ['upscaler_mode', 'Auto (Performance)'],
    ['gamma', 'Auto (2.40)'], ['frame_rate', 'Auto'],
  ]) assert.equal(app.defaultSettingLabel(key), label, key)
})
