// Opt-in historical replay. Never take a database URL from the caller.
import { $ } from 'bun'
import { randomUUID } from 'node:crypto'
import { resolve } from 'node:path'
import { mkdir, mkdtemp, rm } from 'node:fs/promises'
import assert from 'node:assert/strict'
import facts from './facts.json'
import events from './events.json'

process.chdir(import.meta.dir + '/..')
await $`bun run build`
const fixtures = '../crates/emwin-parser/tests/fixtures'
const manifest = await Bun.file(fixtures + '/manifest.json').json()
const evidence = JSON.parse(
  new TextDecoder().decode(Bun.gunzipSync(await Bun.file('audit/sources.json.gz').bytes())),
)
const cases = []
const keys = new Set([...Object.keys(facts), ...Object.values(events).flatMap((e) => e.products)])
for (const key of keys) {
  const record = evidence[key] ?? manifest[key]
  const bytes = evidence[key]
    ? new TextEncoder().encode(record.text)
    : await Bun.file(fixtures + '/products/' + key).bytes()
  assert.equal(new Bun.CryptoHasher('sha256').update(bytes).digest('hex'), record.sha256, key)
  const timestamp = Date.parse(record.time ?? record.reference_time) / 1000
  assert.ok(Number.isSafeInteger(timestamp))
  cases.push({
    key,
    timestamp,
    filename: record.filename ?? (key.endsWith('.txt') ? key : key + '.txt'),
    text: new TextDecoder('utf-8', { fatal: true }).decode(bytes),
    sha256: record.sha256,
  })
}
// Replay source order, keeping ties in the original list order.
cases.sort((a, b) => a.timestamp - b.timestamp)
const project = 'viewer-' + randomUUID()
const compose = ['docker', 'compose', '-f', 'audit/compose.yaml', '-p', project]
await mkdir('../target', { recursive: true })
const dir = await mkdtemp('../target/viewer-')
try {
  const input = await Bun.file(dir + '/inputs.json').write(JSON.stringify(cases))
  assert.ok(input > 0)
  await $`${compose} up -d --wait --wait-timeout 90`
  const endpoint = (await $`${compose} port archive 5432`.quiet().text()).trim()
  assert.match(endpoint, /^127\.0\.0\.1:\d+$/)
  // Inside an OrbStack VM the Docker host's loopback is not the VM's loopback.
  const db = process.env.VIEWER_ORB === '1' ? project + '-archive-1.orb.local:5432' : endpoint
  await $`VIEWER_DB=${db} VIEWER_DIR=${resolve(dir)} cargo test --locked -p emwin-api --lib viewer_history -- --ignored --nocapture`
  // A renamed or filtered-out Rust test must not silently pass the audit.
  const summary = await Bun.file(dir + '/results.json').json()
  assert.equal(summary.raw.tested, cases.length)
} finally {
  try {
    await $`${compose} down --volumes`
  } finally {
    await rm(dir, { recursive: true })
  }
}
