import assert from 'node:assert/strict'
import test from 'node:test'
import { stderrLevel } from '../src/logLevel.ts'

const at = '2026-12-13T07:07:00.341040Z '
const levels = lines => {
  let last = 'ERR'
  return lines.map(line => (last = stderrLevel(line, last)))
}

test('a tracing line on stderr shows its own level', () => {
  assert.deepEqual(levels([
    at + ' INFO vodka: vodka build build="VODKA-BUILD-ID:1;"',
    at + ' WARN larp_gpu::host: ray tracing: refused',
    at + 'ERROR larp_gpu::host: the device was removed',
    at + 'DEBUG larp_gpu::host: counters',
    at + 'TRACE larp_gpu::host: call',
  ]), ['INFO', 'WARN', 'ERR', 'DEBUG', 'TRACE'])
})

test('an indented line keeps the level of the report it continues', () => {
  assert.deepEqual(levels([
    at + ' INFO larp_gpu::host: report:', '  12.0 ms before, thread 4: present',
    at + ' WARN larp_gpu::host: report:', '  one', '  two',
  ]), ['INFO', 'INFO', 'WARN', 'WARN', 'WARN'])
})

test('crash output without a level stays an error after an INFO line', () => {
  assert.deepEqual(levels([
    at + ' INFO vodka: running',
    'larp: unhandled exception 0xc0000005 at module+0x10', '  #0  module+0x10',
    "thread 'main' panicked at src/main.rs:1:1:", 'INFO is only a word here', '',
  ]), ['INFO', 'ERR', 'ERR', 'ERR', 'ERR', 'ERR'])
})
