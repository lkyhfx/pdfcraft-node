const assert = require('node:assert/strict')
const { execFileSync, spawnSync } = require('node:child_process')
const { copyFileSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } = require('node:fs')
const { tmpdir } = require('node:os')
const { join } = require('node:path')
const { test } = require('node:test')

test('Rust file gate accepts 500 physical lines and rejects 501 in a new test file', () => {
  const root = mkdtempSync(join(tmpdir(), 'pdfcraft-rust-lines-'))
  try {
    mkdirSync(join(root, 'scripts'))
    const checker = join(root, 'scripts/check-rust-file-lines.mjs')
    copyFileSync(join(__dirname, '../scripts/check-rust-file-lines.mjs'), checker)
    const fixture = join(root, 'test with spaces.rs')
    execFileSync('git', ['init', '-q', root])
    writeFileSync(fixture, '// comment\r\n'.repeat(500))
    assert.equal(spawnSync(process.execPath, [checker]).status, 0)
    writeFileSync(fixture, '// comment\n'.repeat(500) + '// no trailing newline')
    const result = spawnSync(process.execPath, [checker], { encoding: 'utf8' })
    assert.equal(result.status, 1)
    assert.match(result.stderr, /test with spaces\.rs: 501 physical lines \(max 500\)/)
  } finally {
    rmSync(root, { recursive: true, force: true })
  }
})
