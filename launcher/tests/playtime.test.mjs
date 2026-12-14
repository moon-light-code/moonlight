import assert from 'node:assert/strict'
import test from 'node:test'
import { Playtime } from '../src/playtime.ts'

function storage(t, value = null) {
  const mock = { getItem: () => value, setItem: (_, next) => { value = next } }
  Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: mock })
  t.after(() => { delete globalThis.localStorage })
  return mock
}

const play = { kind: 'play', active: true }
const stopped = { kind: 'play', active: false }

test('only active Play time accumulates across sessions and restarts', t => {
  storage(t)
  const clock = new Playtime()
  for (const kind of ['shaders', 'profile']) {
    clock.status({ kind, active: true }, 0)
    clock.status({ kind, active: false }, 1000)
  }
  clock.status(play, 2000)
  clock.status(play, 3000)
  assert.equal(clock.total(4500), 2500)
  clock.status(stopped, 5000)
  clock.status(stopped, 8000)
  assert.equal(clock.total(9000), 3000)
  const next = new Playtime()
  next.status(play, 0)
  next.status(stopped, 1200)
  assert.equal(new Playtime().total(), 4200)
})

test('checkpoints survive interruption without counting the same interval twice', t => {
  storage(t, '1000')
  const clock = new Playtime()
  clock.status(play, 0)
  clock.checkpoint(60000)
  assert.equal(new Playtime().total(), 61000)
  clock.status(stopped, 65000)
  assert.equal(new Playtime().total(), 66000)
})

test('invalid data and unavailable storage do not break tracking', t => {
  const store = storage(t, 'NaN')
  assert.equal(new Playtime().total(), 0)
  store.getItem = store.setItem = () => { throw Error('storage disabled') }
  const clock = new Playtime()
  clock.status(play, 5)
  clock.status(stopped, 1005)
  assert.equal(clock.total(), 1000)
})
