const { test } = require('node:test')
const assert = require('node:assert/strict')
const fs = require('node:fs/promises')
const path = require('node:path')
const os = require('node:os')
const { execFileSync } = require('node:child_process')
const api = require(process.env.PDFCRAFT_TEST_PACKAGE || '../npm')

async function fixture(file, variant = '', length = 513 * 1024 ** 2) {
  const appearance = color => {
    const body = color + ' rg 0 0 80 30 re f 0 g BT /Helv 16 Tf 6 9 Td (Alice) Tj ET'
    return `<< /Type /XObject /Subtype /Form /BBox [0 0 80 30] /Resources 11 0 R /Length ${body.length} >>\nstream\n${body}\nendstream`
  }
  const objects = [
    '<< /Type /Catalog /Pages 2 0 R /AcroForm 5 0 R >>',
    '<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 100 100] /Resources << >> >>',
    '<< /Type /Page /Parent 2 0 R /Annots [7 0 R] >>',
    '<< /Type /Page /Parent 2 0 R /Annots [8 0 R] >>',
    `<< /Fields [6 0 R] /DR 11 0 R /DA (/Helv 16 Tf 0 g) ${variant === 'dynamic' ? '/NeedAppearances true' : ''} >>`,
    '<< /FT /Tx /T (name) /V (Alice) /Kids [7 0 R 8 0 R] >>',
    `<< /Type /Annot /Subtype /Widget /Parent 6 0 R /P 3 0 R /F 4 /Rect [10 20 90 50] ${variant === 'missing' ? '' : '/AP << /N 9 0 R >>'} >>`,
    '<< /Type /Annot /Subtype /Widget /Parent 6 0 R /P 4 0 R /F 4 /Rect [10 50 90 80] /AP << /N 10 0 R >> >>',
    appearance('1 0 0'), appearance('0 1 0'),
    '<< /Font << /Helv 12 0 R >> >>',
    '<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>',
  ]
  // A real unreferenced stream occupies the sparse hole, with an exact /Length.
  let head = '%PDF-1.7\n'
  const rows = []
  for (const obj of [...objects, `<< /Length ${length} >>\nstream\n`]) {
    rows.push(String(head.length).padStart(10, '0') + ' 00000 n \n')
    head += `${rows.length} 0 obj\n${obj}` + (rows.length <= objects.length ? '\nendobj\n' : '')
  }
  const end = '\nendstream\nendobj\n'
  const offset = head.length + length
  const handle = await fs.open(file, 'wx')
  try {
    await handle.write(head)
    await handle.write(end + `xref\n0 14\n0000000000 65535 f \n${rows.join('')}trailer\n<< /Root 1 0 R /Size 14 >>\nstartxref\n${offset + end.length}\n%%EOF\n`, offset)
  } finally { await handle.close() }
}

// Use an independent renderer so missing annotations cannot pass as two blank pages.
function pixels(file, page) {
  return execFileSync('pdftoppm', ['-r', '72', '-f', String(page), '-l', String(page), '-singlefile', file])
}

test('streaming OCR retains inherited text widgets only on selected pages', async t => {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), 'pdfcraft-form-'))
  t.after(() => fs.rm(dir, { recursive: true, force: true }))
  const input = path.join(dir, 'source.pdf')
  const compact = path.join(dir, 'reference.pdf')
  await fixture(compact, '', 1)
  const original = await fs.readFile(compact)
  await fixture(input)
  assert.ok((await fs.stat(input)).size > 512 * 1024 ** 2)
  assert.equal((await api.getPdfInfoFile(input)).pageCount, 2)
  const extract = (file, start, opts = { pageContentOnly: true }) =>
    api.extractPdfRangesFile(file, dir, [{ start, end: start }], opts)
  await assert.rejects(extract(input, 1, {}), { code: 'ERR_PDFCRAFT_UNSUPPORTED', message: /AcroForm/ })
  for (const page of [1, 2]) {
    const [out] = await extract(input, page)
    assert.deepEqual([out.start, out.end, out.pageCount], [page, page, 1])
    assert.equal((await api.getPdfInfoFile(out.path)).pageCount, 1)
    const data = await fs.readFile(out.path, 'latin1')
    assert.equal(data.match(/\/Widget/g)?.length, 1)
    assert.match(data, /\/V\s*\(Alice\)/)
    assert.doesNotMatch(data, page === 1 ? /0 1 0 rg/ : /1 0 0 rg/)
    assert.deepEqual(await api.renderPdfPage(await fs.readFile(out.path), 1, { dpi: 72 }),
      await api.renderPdfPage(original, page, { dpi: 72 }))
    // Offline package smoke containers deliberately have no external PDF tools.
    if (process.env.PDFCRAFT_TEST_PACKAGE) continue
    const reference = pixels(input, page)
    assert.ok(reference.includes(Buffer.from(page === 1 ? [255, 0, 0] : [0, 255, 0])))
    assert.deepEqual(pixels(out.path, 1), reference)
  }
  for (const variant of ['missing', 'dynamic']) {
    const bad = path.join(dir, variant + '.pdf')
    await fixture(bad, variant)
    await assert.rejects(extract(bad, 1), { code: 'ERR_PDFCRAFT_UNSUPPORTED' })
    if (variant === 'missing') assert.equal((await extract(bad, 2))[0].pageCount, 1)
  }
  const [both] = await api.extractPdfRangesFile(input, dir, [{ start: 1, end: 2 }], { pageContentOnly: true })
  assert.equal((await fs.readFile(both.path, 'latin1')).match(/\/Widget/g)?.length, 2)
  await assert.rejects(extract(input, 1, { pageContentOnly: true, maxBatchBytes: 128 }), { code: 'ERR_PDFCRAFT_OUTPUT_TOO_LARGE' })
  const controller = new AbortController()
  const pending = extract(input, 1, { pageContentOnly: true, signal: controller.signal })
  controller.abort()
  await assert.rejects(pending, { code: 'ERR_PDFCRAFT_CANCELLED' })
})
