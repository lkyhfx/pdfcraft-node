import { execFileSync } from 'node:child_process'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

const root = fileURLToPath(new URL('../', import.meta.url))
const files = execFileSync('git', ['ls-files', '-z', '--cached', '--others', '--exclude-standard', '--', '*.rs'], {
  cwd: root,
  encoding: 'utf8',
}).split('\0').filter(Boolean)

for (const file of new Set(files)) {
  const source = readFileSync(new URL('../' + file.split('/').map(encodeURIComponent).join('/'), import.meta.url), 'utf8')
  const lines = source === '' ? 0 : source.replace(/\r?\n$/, '').split('\n').length
  if (lines <= 500) continue
  console.error(`${file}: ${lines} physical lines (max 500)`)
  process.exitCode = 1
}
