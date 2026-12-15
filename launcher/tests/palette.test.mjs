import assert from 'node:assert/strict'
import test from 'node:test'
import {
  buildThemeForPreset, detectActivePreset, getPreset, hasCustomTokenOverrides,
  resolveEffectiveTokens,
} from '../src/palette.ts'

test('editing Ink keeps its base across a save and Reset Overrides restores every swatch', () => {
  const theme = buildThemeForPreset('ink')
  assert.equal(hasCustomTokenOverrides(theme), false)
  theme.colors.bg = '#010101'
  const saved = JSON.parse(JSON.stringify(theme))
  assert.equal(detectActivePreset(saved), 'ink')
  assert.equal(hasCustomTokenOverrides(saved), true)
  assert.equal(resolveEffectiveTokens(saved).bg, '#010101')
  const reset = buildThemeForPreset(detectActivePreset(saved))
  assert.deepEqual(resolveEffectiveTokens(reset), getPreset('ink').tokens)
  assert.equal(hasCustomTokenOverrides(reset), false)
})

test('legacy Ink requires an exact color match, including all tokens', () => {
  const theme = { preset: 'obsidian', colors: { ...getPreset('ink').tokens } }
  assert.equal(detectActivePreset(theme), 'ink')
  assert.equal(hasCustomTokenOverrides(theme), false)
  theme.colors.bg = '#010101'
  assert.equal(detectActivePreset(theme), 'obsidian')
  assert.equal(hasCustomTokenOverrides(theme), true)
})
