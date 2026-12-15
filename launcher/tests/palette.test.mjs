import assert from 'node:assert/strict'
import test from 'node:test'
import { contrastInkForHex } from '../src/palette.ts'

test('accent text favors the higher contrast on saturated colors', () => {
  assert.equal(contrastInkForHex('#ff0000'), '#000000')
  assert.equal(contrastInkForHex('#FF00FF'), '#000000')
  assert.equal(contrastInkForHex('#0000ff'), '#ffffff')
})

test('accent text switches between neighboring grays at the contrast crossover', () => {
  assert.equal(contrastInkForHex('#757575'), '#ffffff')
  assert.equal(contrastInkForHex('#767676'), '#000000')
  assert.equal(contrastInkForHex('#000000'), '#ffffff')
  assert.equal(contrastInkForHex('#ffffff'), '#000000')
})
