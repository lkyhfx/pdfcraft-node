const { test } = require('node:test')
const assert = require('node:assert/strict')
const fs = require('node:fs/promises')
const path = require('node:path')
const os = require('node:os')
const api = require(process.env.PDFCRAFT_TEST_PACKAGE || '../npm')
const { pdf } = require('./fixture')
const code = expected => e => e.code === `ERR_PDFCRAFT_${expected}`
async function widths(bytes) { return (await api.getPdfInfo(bytes)).pages.map(p => p.width) }
test('information, ordered merge, selection, duplicates, deletion and replacement', async () => {
  const input = pdf(), info = await api.getPdfInfo(input)
  assert.equal((await api.getPdfInfo(await api.selectPdfPages(pdf({version:'2.0'}),[1]))).version,'2.0')
  assert.equal((await api.getPdfInfo(await api.mergePdfs([pdf({version:'1.4'}),pdf({version:'2.0'})]))).version,'2.0')
  assert.equal((await api.getPdfInfo(await api.replacePdfPages(pdf({version:'1.4'}),pdf({version:'2.0'}),[1]))).version,'2.0')
  assert.equal(info.pageCount, 3); assert.equal(info.version, '1.7')
  assert.equal(info.pages[0].orientation, 'portrait')
  assert.deepEqual(await widths(await api.mergePdfs([input,input])), [200,300,400,200,300,400])
  assert.deepEqual(await widths(await api.selectPdfPages(input,[3,1,3])), [400,200,400])
  assert.deepEqual(await widths(await api.removePdfPages(input,[2,2])), [200,400])
  assert.deepEqual(await widths(await api.replacePdfPages(input,input,[3,1])), [200,300,400,300])
  assert.deepEqual(await widths(await api.replacePdfPages(input,input,[1,2,3])), [200,300,400])
  await assert.rejects(api.selectPdfPages(input,[4]),code('PAGE_RANGE'))
  await assert.rejects(api.selectPdfPages(input,[0]),code('PAGE_RANGE'))
  await assert.rejects(api.selectPdfPages(input,[1.5]),code('PAGE_RANGE'))
  await assert.rejects(api.selectPdfPages(input,[]),code('PAGE_RANGE'))
  await assert.rejects(api.removePdfPages(input,[1,2,3]),code('PAGE_RANGE'))
  await assert.rejects(api.mergePdfs([input,input], { maxInputBytes: input.length }),code('INPUT_TOO_LARGE'))
  await assert.rejects(api.selectPdfPages(pdf({ rich:true }),[1]),code('UNSUPPORTED'))
})
test('split outputs are independent and maintain caller range order', async () => {
  const parts = await api.splitPdf(pdf(),[{start:3,end:3},{start:1,end:2}])
  assert.deepEqual(await widths(parts[0]),[400])
  assert.deepEqual(await widths(parts[1]),[200,300])
  assert.equal((await api.splitPdf(pdf(),[{start:1,end:1}])).length,1)
  await assert.rejects(api.splitPdf(pdf(),[{start:2,end:1}]),code('PAGE_RANGE'))
  await assert.rejects(api.splitPdf(pdf(),[{start:1,end:3}], {maxOutputBytes:1}),code('OUTPUT_TOO_LARGE'))
})
test('file APIs and native batch extraction with recursive limits and cleanup', async () => {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(),'pdfcraft-pages-'))
  try {
    const input = path.join(dir,'input.pdf'), output = path.join(dir,'output.pdf')
    await fs.writeFile(input,pdf())
    assert.equal((await api.getPdfInfoFile(input)).pageCount,3)
    await api.mergePdfFiles([input,input],output)
    assert.equal((await api.getPdfInfoFile(output)).pageCount,6)
    await api.extractPdfPagesFile(input,output,[3,1])
    assert.deepEqual(await widths(await fs.readFile(output)),[400,200])
    const batches = await api.extractPdfRangesFile(input,dir,[{start:1,end:3}],{maxRangePages:2})
    assert.deepEqual(batches.map(b=>[b.start,b.end]),[[1,2],[3,3]])
    for (const b of batches) assert.equal((await fs.stat(b.path)).size,b.bytes)
    const one = await api.splitPdf(pdf(),[{start:1,end:1}])
    const singleBytes = one[0].length
    const sized = await api.extractPdfRangesFile(input,dir,[{start:1,end:3}],{maxBatchBytes:singleBytes+10})
    assert.equal(sized.length,3)
    const before = (await fs.readdir(dir)).sort()
    await assert.rejects(api.extractPdfRangesFile(input,dir,[{start:1,end:3}],{maxBatchBytes:1}),code('OUTPUT_TOO_LARGE'))
    await assert.rejects(api.extractPdfRangesFile(input,dir,[{start:1,end:3}],{maxRangePages:1,maxOutputs:1}),code('OUTPUT_TOO_LARGE'))
    assert.deepEqual((await fs.readdir(dir)).sort(),before)
  } finally { await fs.rm(dir,{recursive:true,force:true}) }
})

test('page crop geometry applies rotation and UserUnit, forms survive duplication', async () => {
  const input=pdf({rotation:90,userUnit:2})
  const info=await api.getPdfInfo(input)
  assert.equal(info.pages[0].rotation,90)
  assert.equal(info.pages[0].width,800)
  assert.equal(info.pages[0].height,400)
  assert.equal(info.pages[0].orientation,'landscape')
  const form=pdf({rich:true,tagged:false})
  assert.deepEqual(await widths(await api.selectPdfPages(form,[1,1,3])),[200,200,400])
})

test('file remove, replace, split contracts, 500 MiB / 1000-output bounds, and cleanup', async () => {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), 'pdfcraft-file-ops-'))
  try {
    const input = path.join(dir, 'input.pdf')
    const replacement = path.join(dir, 'replacement.pdf')
    const output = path.join(dir, 'output.pdf')
    const outDir = path.join(dir, 'shards')
    await fs.mkdir(outDir)
    await fs.writeFile(input, pdf())
    await fs.writeFile(replacement, pdf())

    // Buffer APIs keep 256 MiB / 128-range caps unchanged.
    await assert.rejects(api.selectPdfPages(pdf(), [1], { maxOutputBytes: 256 * 1024 * 1024 + 1 }), code('INVALID_ARGUMENT'))
    const ranges129 = Array.from({ length: 129 }, () => ({ start: 1, end: 1 }))
    await assert.rejects(api.splitPdf(pdf(), ranges129), code('PAGE_RANGE'))

    // File APIs accept 500 MiB (up to 512 MiB) and reject > 512 MiB.
    await api.extractPdfPagesFile(input, output, [3, 1, 3], { maxOutputBytes: 500 * 1024 * 1024 })
    assert.deepEqual(await widths(await fs.readFile(output)), [400, 200, 400])
    await assert.rejects(api.extractPdfPagesFile(input, output, [1], { maxOutputBytes: 512 * 1024 * 1024 + 1 }), code('INVALID_ARGUMENT'))

    // File remove: normal and remove-all refusal.
    await api.removePdfPagesFile(input, output, [2, 2], { maxOutputBytes: 500 * 1024 * 1024 })
    assert.deepEqual(await widths(await fs.readFile(output)), [200, 400])
    await assert.rejects(api.removePdfPagesFile(input, output, [1, 2, 3]), code('PAGE_RANGE'))

    // File replace: discontinuous [3, 1] inserts all replacement pages at earliest position (1).
    await api.replacePdfPagesFile(input, replacement, output, [3, 1], { maxOutputBytes: 500 * 1024 * 1024 })
    assert.deepEqual(await widths(await fs.readFile(output)), [200, 300, 400, 300])

    // File split: exact ranges, last-page cut point (no empty shard), metadata verification.
    const shards = await api.splitPdfFile(input, outDir, [{ start: 1, end: 2 }, { start: 3, end: 3 }], { maxOutputBytes: 500 * 1024 * 1024 })
    assert.equal(shards.length, 2)
    assert.deepEqual(shards.map(s => [s.start, s.end, s.pageCount]), [[1, 2, 2], [3, 3, 1]])
    assert.deepEqual(await widths(await fs.readFile(shards[0].path)), [200, 300])
    assert.deepEqual(await widths(await fs.readFile(shards[1].path)), [400])
    for (const s of shards) assert.equal((await fs.stat(s.path)).size, s.bytes)

    // 1000-output ceiling supported; 1001 rejected; limit failures leave no temp/partial files.
    const singleBytes = shards[1].bytes
    const before = (await fs.readdir(outDir)).sort()
    await assert.rejects(api.splitPdfFile(input, outDir, [{ start: 1, end: 2 }, { start: 3, end: 3 }], { maxSingleOutputBytes: singleBytes - 1 }), code('OUTPUT_TOO_LARGE'))
    await assert.rejects(api.splitPdfFile(input, outDir, [{ start: 1, end: 2 }, { start: 3, end: 3 }], { maxOutputBytes: singleBytes + 10 }), code('OUTPUT_TOO_LARGE'))
    await assert.rejects(api.splitPdfFile(input, outDir, [{ start: 1, end: 1 }, { start: 2, end: 2 }], { maxOutputs: 1 }), code('PAGE_RANGE'))
    await assert.rejects(api.splitPdfFile(input, outDir, Array.from({ length: 1001 }, () => ({ start: 1, end: 1 }))), code('PAGE_RANGE'))
    assert.deepEqual((await fs.readdir(outDir)).sort(), before)

    const thousandDir = path.join(dir, 'thousand')
    await fs.mkdir(thousandDir)
    const thousand = await api.splitPdfFile(input, thousandDir, Array.from({ length: 1000 }, (_, i) => ({ start: (i % 3) + 1, end: (i % 3) + 1 })), { maxOutputBytes: 500 * 1024 * 1024 })
    assert.equal(thousand.length, 1000)
    assert.equal(thousand[999].pageCount, 1)
  } finally { await fs.rm(dir, { recursive: true, force: true }) }
})

test('compatibility guards: encrypted, signed, corrupted, needs-repair, tagged and XFA', async () => {
  await assert.rejects(api.selectPdfPages(pdf({ encrypted: true }), [1]), code('PASSWORD_REQUIRED'))
  await assert.rejects(api.selectPdfPages(pdf({ signed: true }), [1]), code('UNSUPPORTED'))
  await assert.rejects(api.selectPdfPages(Buffer.from('%PDF-1.7\ngarbage'), [1]), code('INVALID_PDF'))
  // Corrupt xref offset so parser requires repair.
  const repaired = Buffer.from(pdf().toString('latin1').replace('startxref\n', 'startxref\n99999999\n%'), 'latin1')
  await assert.rejects(api.selectPdfPages(repaired, [1]), code('INVALID_PDF'))
  // XFA form rejected.
  await assert.rejects(api.selectPdfPages(pdf({ rich: true, tagged: false, xfa: true }), [1]), code('UNSUPPORTED'))
})

test('file page ops refuse silent metadata loss on rich PDFs with zero published outputs', async () => {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), 'pdfcraft-rich-guard-'))
  try {
    const plain = path.join(dir, 'plain.pdf')
    const rich = path.join(dir, 'rich.pdf')
    const out = path.join(dir, 'out.pdf')
    const outDir = path.join(dir, 'shards')
    await fs.mkdir(outDir)
    await fs.writeFile(plain, pdf())
    await fs.writeFile(rich, pdf({ rich: true, tagged: false }))

    // First-source rich PDF is preserved by remove/merge/replace when later sources have no conflicting metadata.
    await api.removePdfPagesFile(rich, out, [2])
    assert.equal((await api.getPdfInfoFile(out)).pageCount, 2)
    await api.mergePdfFiles([rich, plain], out)
    assert.equal((await api.getPdfInfoFile(out)).pageCount, 6)
    await api.replacePdfPagesFile(rich, plain, out, [1])
    assert.equal((await api.getPdfInfoFile(out)).pageCount, 5)

    // Extraction-based file ops refuse EmbeddedFiles instead of silently discarding them.
    const untouched = path.join(dir, 'untouched.pdf')
    await assert.rejects(api.extractPdfPagesFile(rich, untouched, [1]), code('UNSUPPORTED'))
    await assert.rejects(api.splitPdfFile(rich, outDir, [{ start: 1, end: 2 }, { start: 3, end: 3 }]), code('UNSUPPORTED'))
    await assert.rejects(api.extractPdfRangesFile(rich, outDir, [{ start: 1, end: 3 }]), code('UNSUPPORTED'))

    // Later-source rich PDF in merge/replace is refused instead of silently dropping incoming bookmarks/attachments.
    await assert.rejects(api.mergePdfFiles([plain, rich], untouched), code('UNSUPPORTED'))
    await assert.rejects(api.replacePdfPagesFile(plain, rich, untouched, [1]), code('UNSUPPORTED'))

    // Confirm zero published outputs on rejection.
    await assert.rejects(fs.access(untouched))
    assert.deepEqual(await fs.readdir(outDir), [])
  } finally { await fs.rm(dir, { recursive: true, force: true }) }
})

test('PDF 2.0 Associated Files (/AF) and bookmark-only fixtures are guarded independently', async () => {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), 'pdfcraft-af-bm-'))
  try {
    const plain = path.join(dir, 'plain.pdf')
    const afBuf = pdf({ version: '2.0', associatedFile: true })
    const af = path.join(dir, 'af.pdf')
    const bm = path.join(dir, 'bm.pdf')
    const out = path.join(dir, 'out.pdf')
    const untouched = path.join(dir, 'untouched.pdf')
    const outDir = path.join(dir, 'shards')
    await fs.mkdir(outDir)
    await fs.writeFile(plain, pdf())
    await fs.writeFile(af, afBuf)
    await fs.writeFile(bm, pdf({ bookmarks: true }))

    // Buffer contract preserved for Associated Files.
    assert.deepEqual(await widths(await api.selectPdfPages(afBuf, [1])), [200])

    // Associated Files (/AF, no EmbeddedFiles name tree): preserved as first source, refused on extract and later-source import.
    await api.removePdfPagesFile(af, out, [2])
    assert.equal((await api.getPdfInfoFile(out)).pageCount, 2)
    await api.mergePdfFiles([af, plain], out)
    assert.equal((await api.getPdfInfoFile(out)).pageCount, 6)
    await assert.rejects(api.extractPdfPagesFile(af, untouched, [1]), code('UNSUPPORTED'))
    await assert.rejects(api.splitPdfFile(af, outDir, [{ start: 1, end: 2 }]), code('UNSUPPORTED'))
    await assert.rejects(api.extractPdfRangesFile(af, outDir, [{ start: 1, end: 3 }]), code('UNSUPPORTED'))
    await assert.rejects(api.mergePdfFiles([plain, af], untouched), code('UNSUPPORTED'))
    await assert.rejects(api.replacePdfPagesFile(plain, af, untouched, [1]), code('UNSUPPORTED'))

    // Bookmark-only (no attachments): extract/split allowed (bookmarks preserved), later-source merge/replace refused.
    await api.extractPdfPagesFile(bm, out, [1])
    assert.equal((await api.getPdfInfoFile(out)).pageCount, 1)
    await assert.rejects(api.mergePdfFiles([plain, bm], untouched), code('UNSUPPORTED'))
    await assert.rejects(api.replacePdfPagesFile(plain, bm, untouched, [1]), code('UNSUPPORTED'))

    await assert.rejects(fs.access(untouched))
    assert.deepEqual(await fs.readdir(outDir), [])
  } finally { await fs.rm(dir, { recursive: true, force: true }) }
})

test('aborting immediately after first multi-file rename rolls back all outputs and staging files', async () => {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), 'pdfcraft-abort-pub-'))
  const origRename = fs.rename
  try {
    const input = path.join(dir, 'input.pdf')
    const outDir = path.join(dir, 'shards')
    await fs.mkdir(outDir)
    await fs.writeFile(input, pdf())

    for (const runOp of [
      signal => api.splitPdfFile(input, outDir, [{ start: 1, end: 1 }, { start: 2, end: 3 }], { signal }),
      signal => api.extractPdfRangesFile(input, outDir, [{ start: 1, end: 3 }], { maxRangePages: 2, signal }),
    ]) {
      const ac = new AbortController()
      let renames = 0
      fs.rename = async (...args) => {
        const res = await origRename(...args)
        if (++renames === 1) ac.abort()
        return res
      }
      await assert.rejects(runOp(ac.signal), code('CANCELLED'))
      assert.equal(renames, 1)
      assert.deepEqual(await fs.readdir(outDir), [])
    }
  } finally {
    fs.rename = origRename
    await fs.rm(dir, { recursive: true, force: true })
  }
})

test('1 GiB pipeline bounds, low-memory batch bisection, oversize single page and foreign file preservation', async () => {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), 'pdfcraft-pipeline-'))
  try {
    const input = path.join(dir, 'input.pdf')
    const outDir = path.join(dir, 'out')
    await fs.mkdir(outDir)
    await fs.writeFile(input, pdf())
    await fs.writeFile(path.join(outDir, 'foreign.txt'), 'keep')

    const gib = 1024 * 1024 * 1024
    // Pipeline file APIs accept up to 1 GiB; > 1 GiB is rejected.
    assert.equal((await api.getPdfInfoFile(input, { maxInputBytes: gib })).pageCount, 3)
    await assert.rejects(api.getPdfInfoFile(input, { maxInputBytes: gib + 1 }), code('INVALID_ARGUMENT'))
    await assert.rejects(api.extractPdfRangesFile(input, outDir, [{ start: 1, end: 3 }], { maxInputBytes: gib + 1 }), code('INVALID_ARGUMENT'))
    await assert.rejects(api.extractPdfRangesFile(input, outDir, [{ start: 1, end: 3 }], { maxOutputBytes: gib + 1 }), code('INVALID_ARGUMENT'))

    // Buffer APIs keep 512 MiB input / 256 MiB output caps.
    await assert.rejects(api.getPdfInfo(pdf(), { maxInputBytes: 512 * 1024 * 1024 + 1 }), code('INVALID_ARGUMENT'))

    // Streaming batch extraction with bisection and exact page order/metadata.
    const single = await api.extractPdfRangesFile(input, outDir, [{ start: 1, end: 1 }], { maxInputBytes: gib, maxOutputBytes: gib })
    assert.equal(single.length, 1)
    const singleSize = single[0].bytes
    await fs.rm(single[0].path)

    const batches = await api.extractPdfRangesFile(input, outDir, [{ start: 1, end: 3 }], {
      maxInputBytes: gib,
      maxOutputBytes: gib,
      maxBatchBytes: singleSize + 512,
      maxRangePages: 128,
    })
    assert.deepEqual(batches.map(b => [b.start, b.end, b.pageCount]), [[1, 1, 1], [2, 2, 1], [3, 3, 1]])
    for (let i = 0; i < batches.length; i++) {
      const info = await api.getPdfInfoFile(batches[i].path)
      assert.equal(info.pageCount, 1)
      assert.equal(info.pages[0].width, 200 + i * 100)
      assert.equal((await fs.stat(batches[i].path)).size, batches[i].bytes)
      await fs.rm(batches[i].path)
    }

    // Oversize single page fails stably and leaves foreign files untouched.
    await assert.rejects(
      api.extractPdfRangesFile(input, outDir, [{ start: 1, end: 3 }], { maxBatchBytes: singleSize - 1 }),
      code('OUTPUT_TOO_LARGE'),
    )
    assert.deepEqual(await fs.readdir(outDir), ['foreign.txt'])
  } finally {
    await fs.rm(dir, { recursive: true, force: true })
  }
})

test('streaming extractPdfRangesFile pageContentOnly opt-in and fail-closed guards', async () => {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), 'pdfcraft-pco-'))
  const outDir = path.join(dir, 'out')
  await fs.mkdir(outDir)
  await fs.writeFile(path.join(outDir, 'foreign.txt'), 'keep')

  const makeSparseLargePdf = async (filePath, extraCatalog) => {
    const stream = (d, s) => `<< ${d} /Length ${Buffer.byteLength(s)} >>\nstream\n${s}\nendstream`
    const objs = [
      `<< /Type /Catalog /Pages 2 0 R ${extraCatalog} >>`,
      '<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 100 100] /Resources << /Font << /F0 5 0 R >> /XObject << /Im1 7 0 R >> >> >>',
      '<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>',
      stream('', 'BT /F0 60 Tf 20 20 Td (A) Tj ET % PCO-MARKER'),
      '<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /A 6 0 R >> /Encoding << /Type /Encoding /Differences [65 /A] >> /FirstChar 65 /LastChar 65 /Widths [1000] >>',
      stream('', '1000 0 d0 q 1000 0 0 1000 0 0 cm /Im1 Do Q'),
      stream('/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode', '00>'),
      stream('/Type /Metadata /Subtype /XML', '<?xpacket begin=""?><x:xmpmeta xmlns:x="adobe:ns:meta/"/><?xpacket end="w"?>'),
      '<< /Type /Outlines /Count 0 >>',
    ]
    let s = '%PDF-1.7\n'
    const off = [0]
    for (let i = 0; i < objs.length; i++) {
      off.push(Buffer.byteLength(s))
      s += `${i + 1} 0 obj\n${objs[i]}\nendobj\n`
    }
    const x = Buffer.byteLength(s)
    s += `xref\n0 ${off.length}\n0000000000 65535 f \n${off.slice(1).map(o => `${String(o).padStart(10, '0')} 00000 n \n`).join('')}trailer\n<< /Root 1 0 R /Size ${off.length} >>\nstartxref\n${x}\n%%EOF\n`
    const small = Buffer.from(s)
    const gap = 515 * 1024 * 1024
    const tail = Buffer.from(small.subarray(x).toString().replace(`startxref\n${x}\n`, `startxref\n${x + gap}\n`))
    const fh = await fs.open(filePath, 'w', 0o600)
    try {
      await fh.write(small.subarray(0, x), 0, x, 0)
      await fh.write(tail, 0, tail.length, x + gap)
    } finally {
      await fh.close()
    }
  }

  try {
    const metaPdf = path.join(dir, 'large-meta.pdf')
    await makeSparseLargePdf(metaPdf, '/Metadata 8 0 R /Outlines 9 0 R')
    const origSize = (await fs.stat(metaPdf)).size
    assert.ok(origSize > 512 * 1024 * 1024)

    await assert.rejects(
      api.extractPdfRangesFile(metaPdf, outDir, [{ start: 1, end: 1 }], { pageContentOnly: 'yes' }),
      code('INVALID_ARGUMENT'),
    )
    // Default strict mode rejects /Metadata and /Outlines and leaves foreign file untouched.
    await assert.rejects(
      api.extractPdfRangesFile(metaPdf, outDir, [{ start: 1, end: 1 }]),
      code('UNSUPPORTED'),
    )
    assert.deepEqual(await fs.readdir(outDir), ['foreign.txt'])

    // Opt-in pageContentOnly extracts readable page with marker and resources intact.
    const extracted = await api.extractPdfRangesFile(metaPdf, outDir, [{ start: 1, end: 1 }], { pageContentOnly: true })
    assert.equal(extracted.length, 1)
    assert.equal((await api.getPdfInfoFile(extracted[0].path)).pageCount, 1)
    const outBytes = await fs.readFile(extracted[0].path)
    assert.ok(outBytes.includes(Buffer.from('PCO-MARKER')))
    const png = await api.renderPdfPage(outBytes, 1, { dpi: 72 })
    assert.equal(png.subarray(0, 8).toString('hex'), '89504e470d0a1a0a')
    assert.equal((await fs.stat(metaPdf)).size, origSize)
    await fs.rm(extracted[0].path)
    assert.deepEqual(await fs.readdir(outDir), ['foreign.txt'])
    assert.equal(await fs.readFile(path.join(outDir, 'foreign.txt'), 'utf8'), 'keep')

    // Unsupported /OCProperties (missing /D) remains rejected even with pageContentOnly: true.
    const ocgPdf = path.join(dir, 'large-ocg.pdf')
    await makeSparseLargePdf(ocgPdf, '/OCProperties << /OCGs [] >>')
    await assert.rejects(
      api.extractPdfRangesFile(ocgPdf, outDir, [{ start: 1, end: 1 }], { pageContentOnly: true }),
      code('UNSUPPORTED'),
    )
    assert.deepEqual(await fs.readdir(outDir), ['foreign.txt'])
  } finally {
    await fs.rm(dir, { recursive: true, force: true })
  }
})

test('streaming extractPdfRangesFile preserves supported /OCProperties ON/OFF and rejects unsupported OCG configs', async () => {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), 'pdfcraft-ocg-'))
  const outDir = path.join(dir, 'out')
  await fs.mkdir(outDir)
  await fs.writeFile(path.join(outDir, 'foreign.txt'), 'keep')

  const makeOcg = async (filePath, ocProp, ocgDict, large) => {
    const c = '0 0 0 rg 10 10 10 10 re f\n/OC /LayerA BDC 30 30 50 50 re f EMC'
    const objs = [
      `<< /Type /Catalog /Pages 2 0 R /OCProperties ${ocProp} >>`,
      '<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 100 100] /Resources << /Properties << /LayerA 5 0 R >> >> >>',
      '<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>',
      `<< /Length ${Buffer.byteLength(c)} >>\nstream\n${c}\nendstream`,
      ocgDict,
    ]
    let s = '%PDF-1.7\n'
    const off = [0]
    for (let i = 0; i < objs.length; i++) {
      off.push(Buffer.byteLength(s))
      s += `${i + 1} 0 obj\n${objs[i]}\nendobj\n`
    }
    const x = Buffer.byteLength(s)
    const tail = offset => Buffer.from(`xref\n0 ${off.length}\n0000000000 65535 f \n${off.slice(1).map(o => `${String(o).padStart(10, '0')} 00000 n \n`).join('')}trailer\n<< /Root 1 0 R /Size ${off.length} >>\nstartxref\n${offset}\n%%EOF\n`)
    if (!large) {
      await fs.writeFile(filePath, Buffer.concat([Buffer.from(s), tail(x)]), { mode: 0o600 })
      return
    }
    const gap = 515 * 1024 * 1024
    const fh = await fs.open(filePath, 'w', 0o600)
    try {
      const prefix = Buffer.from(s)
      await fh.write(prefix, 0, prefix.length, 0)
      const suffix = tail(x + gap)
      await fh.write(suffix, 0, suffix.length, x + gap)
    } finally {
      await fh.close()
    }
  }

  const decodePngDarkRegions = (buf) => {
    const zlib = require('node:zlib')
    let pos = 8, w = 0, h = 0, ct = 0
    const idats = []
    while (pos < buf.length) {
      const len = buf.readUInt32BE(pos), type = buf.subarray(pos + 4, pos + 8).toString()
      const data = buf.subarray(pos + 8, pos + 8 + len)
      if (type === 'IHDR') { w = data.readUInt32BE(0); h = data.readUInt32BE(4); ct = data[9] }
      else if (type === 'IDAT') idats.push(data)
      pos += 12 + len
    }
    const bpp = ct === 6 ? 4 : ct === 2 ? 3 : 1
    const raw = zlib.inflateSync(Buffer.concat(idats))
    const stride = w * bpp, out = Buffer.alloc(h * stride)
    for (let y = 0; y < h; y++) {
      const f = raw[y * (stride + 1)]
      for (let i = 0; i < stride; i++) {
        const x = raw[y * (stride + 1) + 1 + i]
        const a = i >= bpp ? out[y * stride + i - bpp] : 0
        const b = y > 0 ? out[(y - 1) * stride + i] : 0
        const c = (y > 0 && i >= bpp) ? out[(y - 1) * stride + i - bpp] : 0
        let v = x
        if (f === 1) v = (x + a) & 255
        else if (f === 2) v = (x + b) & 255
        else if (f === 3) v = (x + ((a + b) >> 1)) & 255
        else if (f === 4) { const p = a + b - c, pa = Math.abs(p - a), pb = Math.abs(p - b), pc = Math.abs(p - c); v = (x + (pa <= pb && pa <= pc ? a : pb <= pc ? b : c)) & 255 }
        out[y * stride + i] = v
      }
    }
    let onDark = 0, offDark = 0
    for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) {
      if (out[(y * w + x) * bpp] < 100) {
        if (x >= 10 && x < 20 && y >= 80 && y < 90) onDark++
        if (x >= 30 && x < 80 && y >= 20 && y < 70) offDark++
      }
    }
    return { onDark, offDark }
  }

  try {
    for (const [label, large, opts] of [
      ['small-default', false, {}],
      ['small-pco', false, { pageContentOnly: true }],
      ['large-default', true, {}],
      ['large-pco', true, { pageContentOnly: true }],
    ]) {
      const okPdf = path.join(dir, `${label}-ocg-ok.pdf`)
      await makeOcg(
        okPdf,
        '<< /OCGs [5 0 R] /D << /BaseState /ON /OFF [5 0 R] /Order [5 0 R] >> >>',
        '<< /Type /OCG /Name (Optional Draft Layer) >>',
        large,
      )
      const extracted = await api.extractPdfRangesFile(okPdf, outDir, [{ start: 1, end: 1 }], opts)
      assert.equal(extracted.length, 1)
      assert.equal((await api.getPdfInfoFile(extracted[0].path)).pageCount, 1)
      const outBytes = await fs.readFile(extracted[0].path)
      assert.ok(outBytes.includes(Buffer.from('/OCProperties')))
      assert.ok(outBytes.includes(Buffer.from('/OFF')))
      const png = await api.renderPdfPage(outBytes, 1, { dpi: 72 })
      assert.deepEqual(decodePngDarkRegions(png), { onDark: 100, offDark: 0 })
      await fs.rm(extracted[0].path)
      assert.deepEqual(await fs.readdir(outDir), ['foreign.txt'])
    }

    for (const [label, ocProp, large] of [
      ['as-large', '<< /OCGs [5 0 R] /D << /BaseState /ON /AS [<< /Event /View >>] >> >>', true],
      ['base-off-large', '<< /OCGs [5 0 R] /D << /BaseState /OFF /ON [5 0 R] >> >>', true],
      ['base-unchanged-small', '<< /OCGs [5 0 R] /D << /BaseState /Unchanged /OFF [5 0 R] >> >>', false],
      ['unregistered-off-large', '<< /OCGs [] /D << /BaseState /ON /OFF [5 0 R] >> >>', true],
      ['conflict-on-off-small', '<< /OCGs [5 0 R] /D << /BaseState /ON /ON [5 0 R] /OFF [5 0 R] >> >>', false],
      ['stale-gen-off-large', '<< /OCGs [5 0 R] /D << /BaseState /ON /OFF [5 1 R] >> >>', true],
    ]) {
      const badPdf = path.join(dir, `ocg-bad-${label}.pdf`)
      await makeOcg(badPdf, ocProp, '<< /Type /OCG /Name (Optional Draft Layer) >>', large)
      await assert.rejects(
        api.extractPdfRangesFile(badPdf, outDir, [{ start: 1, end: 1 }], { pageContentOnly: true }),
        code('UNSUPPORTED'),
      )
      assert.deepEqual(await fs.readdir(outDir), ['foreign.txt'])
    }
  } finally {
    await fs.rm(dir, { recursive: true, force: true })
  }
})
