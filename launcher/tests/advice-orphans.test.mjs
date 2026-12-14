// Catalog entries are translations of messages the backend and the frontend
// actually emit. An entry for a sentence no source produces is dead weight, and
// it can outlive the behaviour it described: fr.ts carried a device-removal
// advice line promising a 2 GB shader heap long after the launcher stopped
// setting one (nvprofile.rs sets the driver flag 0x4000_0000, no size), because
// the English sentence moved into the backend and the stale translation stayed.
//
// The rule: no catalog may translate the NVIDIA profile advice. That advice is
// owned by pcsetup.rs, where it names the default 512 MB and claims no size for
// the profile itself (launcher/src-tauri/src/pcsetup.rs).
import { test } from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync, readdirSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const locales = join(dirname(fileURLToPath(import.meta.url)), '..', 'src', 'locales')
const files = readdirSync(locales).filter((name) => name.endsWith('.ts'))

// A key is a quoted string followed by a colon at the start of an entry.
const KEYS = /^\s*"((?:[^"\\]|\\.)*)":/gm

test('no catalog translates the NVIDIA profile advice', () => {
  // The scan must have read the catalogs: an empty or unread directory would
  // otherwise pass this test while checking nothing.
  assert.ok(files.length >= 10, `read ${files.length} catalogs, expected the full set`)
  let keys = 0
  const offenders = []
  for (const file of files) {
    const text = readFileSync(join(locales, file), 'utf8')
    for (const match of text.matchAll(KEYS)) {
      keys++
      if (/Apply NVIDIA Profile/.test(match[1])) offenders.push(file + ': ' + match[1])
    }
  }
  assert.ok(keys > 500, `read ${keys} catalog keys, expected the full catalogs`)
  assert.deepEqual(
    offenders,
    [],
    'these catalog entries translate advice no source emits; delete them:\n' + offenders.join('\n'),
  )
})
