import assert from 'node:assert/strict'
import test from 'node:test'
import { runInNewContext } from 'node:vm'
import ts from 'typescript'
import { launcherScript, statements } from './launcher-source.mjs'

const render = statements.find(node => ts.isFunctionDeclaration(node) && node.name?.text === 'renderResolutionSelectHtml')
assert.ok(render, 'resolution rendering remains discoverable after launcher refactors')
const script = launcherScript(render.getText())

function fixture(choices) {
  const app = {
    definitions: new Map(choices ? [['resolution', { choices }]] : []),
    config: { launch: { resolution: '5120x2160' } },
    defaultResolutionLabel: () => 'Default', formatChoiceLabel: value => value,
    t: value => value, tx: value => value, esc: value => value,
    icons: { chevron: '' },
  }
  runInNewContext(script, app)
  return app.renderResolutionSelectHtml('quick-resolution')
}

test('resolution fallback keeps native 5120x2160 selectable and selected before definitions load', () => {
  assert.match(fixture(), /<option value="5120x2160" selected>5120x2160<\/option>/)
})

test('loaded resolution definitions remain authoritative over the fallback', () => {
  const html = fixture(['1920x1080'])
  assert.match(html, /<option value="1920x1080">/)
  assert.doesNotMatch(html, /<option value="5120x2160"/)
})