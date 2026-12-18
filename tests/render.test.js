const { test } = require('node:test')
const assert = require('node:assert/strict')
const fs = require('node:fs/promises')
const path = require('node:path')
const os = require('node:os')
const { inflateSync } = require('node:zlib')
const api = require(process.env.PDFCRAFT_TEST_PACKAGE || '../npm')
const { pdf } = require('./fixture')
const code = expected => e => e.code === `ERR_PDFCRAFT_${expected}`
function png(b,w,h) {
  assert.equal(b.subarray(0,8).toString('hex'),'89504e470d0a1a0a')
  assert.equal(b.readUInt32BE(16),w); assert.equal(b.readUInt32BE(20),h)
  return b
}
function raw(b) {
  const chunks=[]
  for (let i=8;i<b.length;) { const len=b.readUInt32BE(i); if(b.toString('ascii',i+4,i+8)==='IDAT') chunks.push(b.subarray(i+8,i+8+len)); i+=12+len }
  return inflateSync(Buffer.concat(chunks))
}
test('PDF rendering outputs real PNG pixels and applies bounds', async () => {
  const b = png(await api.renderPdfPage(pdf(),1,{dpi:72}),200,400)
  assert.ok(raw(b).some(v=>v!==255 && v!==0),'contains rendered ink')
  png(await api.renderPdfPage(pdf({rotation:90,userUnit:2}),1,{dpi:72}),800,400)
  await assert.rejects(api.renderPdfPage(pdf({font:'NoSuchFont'}),1),code('RENDER'))
  await assert.rejects(api.renderPdfPage(pdf(),4),code('PAGE_RANGE'))
  await assert.rejects(api.renderPdfPage(pdf(),1,{maxPixels:10}),code('RENDER'))
  await assert.rejects(api.renderPdfPage(pdf(),1,{dpi:0}),code('INVALID_ARGUMENT'))
  await assert.rejects(api.renderPdfPage(pdf(),1,{maxOutputBytes:10}),code('OUTPUT_TOO_LARGE'))
  const dir=await fs.mkdtemp(path.join(os.tmpdir(),'pdfcraft-render-'))
  try {
    const input=path.join(dir,'in.pdf'), output=path.join(dir,'out.png')
    await fs.writeFile(input,pdf()); await api.renderPdfPageFile(input,2,output,{dpi:72})
    png(await fs.readFile(output),300,400)
  } finally { await fs.rm(dir,{recursive:true,force:true}) }
})
test('SVG local rasterization, transparency, dimensions and hostile XML/resources', async () => {
  const svg='<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><rect width="10" height="10" fill="red" fill-opacity="0.5"/></svg>'
  const b=png(await api.renderSvgToPng(svg),20,10)
  const data=raw(b)
  // PNG's first scanline uses its first byte as the filter type; first red is straight alpha.
  assert.equal(data[1],255); assert.ok(data[4]>=127 && data[4]<=128)
  png(await api.renderSvgToPng(svg,{width:40}),40,20)
  await assert.rejects(api.renderSvgToPng(svg,{maxPixels:1}),code('RENDER'))
  for (const content of [
    '<!DOCTYPE svg [<!ENTITY x SYSTEM "file:///etc/passwd">]><svg>&x;</svg>',
    '<?xml-stylesheet href="file:///etc/passwd"?><svg/>',
    '<svg><script>alert(1)</script></svg>',
    '<svg onload="alert(1)"/>',
    '<svg><image href="file:///etc/passwd"/></svg>',
    '<svg><image href="https://example.com/a.png"/></svg>',
    '<svg><style>@import "https://example.com/a.css";</style></svg>',
    '<svg><rect fill="url(https://example.com/x)"/></svg>',
    '<svg><foreignObject/></svg>',
  ]) await assert.rejects(api.renderSvgToPng(content),code('UNSUPPORTED'))
  await assert.rejects(api.renderSvgToPng('<svg>'),code('UNSUPPORTED'))
})

test('embedded Chinese font PDF can be compressed and rendered', async () => {
  const input=await fs.readFile(path.join(__dirname,'fixtures/chinese.pdf'))
  const compressed=await api.compressPdf(input,{mode:'lossless'})
  const info=await api.getPdfInfo(compressed)
  assert.equal(info.pageCount,1)
  const b72=await api.renderPdfPage(compressed,1,{dpi:72})
  assert.ok(b72.length>3000)
  const b150=png(
    await api.renderPdfPage(compressed,1,{dpi:150}),
    Math.ceil(info.pages[0].width*150/72),
    Math.ceil(info.pages[0].height*150/72),
  )
  assert.ok(raw(b150).some(v=>v!==255 && v!==0),'150 DPI Chinese render contains ink')
})

function syntheticPdf(pagesSpec, extraObjs = []) {
  const objects = ['<< /Type /Catalog /Pages 2 0 R >>', '']
  const kids = []
  for (const p of pagesSpec) {
    const pageId = objects.length + 1
    const contentId = pageId + 1
    kids.push(`${pageId} 0 R`)
    const crop = p.crop ? `/CropBox [${p.crop.join(' ')}]` : ''
    const rot = p.rotate ? `/Rotate ${p.rotate}` : ''
    const uu = p.userUnit ? `/UserUnit ${p.userUnit}` : ''
    const fontDict = p.fontDict || '<< /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>'
    const content = p.content || 'BT /F1 18 Tf 20 50 Td (Hello OCR 12345) Tj ET'
    objects.push(`<< /Type /Page /Parent 2 0 R /MediaBox [${(p.media || [0,0,200,300]).join(' ')}] ${crop} ${rot} ${uu} /Resources << /Font ${fontDict} >> /Contents ${contentId} 0 R >>`)
    objects.push(`<< /Length ${Buffer.byteLength(content)} >>\nstream\n${content}\nendstream`)
  }
  for (const o of extraObjs) objects.push(o)
  objects[1] = `<< /Type /Pages /Kids [${kids.join(' ')}] /Count ${kids.length} >>`
  let text = '%PDF-1.7\n', offsets = [0]
  objects.forEach((o, i) => { offsets.push(Buffer.byteLength(text, 'latin1')); text += `${i + 1} 0 obj\n${o}\nendobj\n` })
  const xref = Buffer.byteLength(text, 'latin1')
  text += `xref\n0 ${objects.length + 1}\n0000000000 65535 f \n` + offsets.slice(1).map(o => `${String(o).padStart(10, '0')} 00000 n \n`).join('')
  text += `trailer\n<< /Size ${objects.length + 1} /Root 1 0 R >>\nstartxref\n${xref}\n%%EOF\n`
  return Buffer.from(text, 'latin1')
}

test('synthetic corpus covers Standard-14, CropBox, rotation, UserUnit and PDF alpha', async () => {
  for (const font of ['Helvetica', 'Times-Roman', 'Courier', 'Symbol']) {
    const doc = syntheticPdf([{ fontDict: `<< /F1 << /Type /Font /Subtype /Type1 /BaseFont /${font} >> >>` }])
    const b = png(await api.renderPdfPage(doc, 1, { dpi: 72 }), 200, 300)
    assert.ok(raw(b).some(v => v !== 255 && v !== 0), `${font} renders ink`)
  }
  for (const [rotate, w, h] of [[0, 200, 300], [90, 300, 200], [180, 200, 300], [270, 300, 200]]) {
    const doc = syntheticPdf([{ media: [0, 0, 400, 600], crop: [50, 100, 250, 400], rotate }])
    const info = await api.getPdfInfo(doc)
    assert.equal(info.pages[0].width, w)
    assert.equal(info.pages[0].height, h)
    assert.equal(info.pages[0].rotation, rotate)
    png(await api.renderPdfPage(doc, 1, { dpi: 72 }), w, h)
  }
  const combined = syntheticPdf([{ media: [0, 0, 400, 600], crop: [50, 100, 250, 400], rotate: 90, userUnit: 2 }])
  png(await api.renderPdfPage(combined, 1, { dpi: 150 }), Math.ceil(600 * 150 / 72), Math.ceil(400 * 150 / 72))

  const blank = syntheticPdf([{ media: [0, 0, 20, 20], content: '' }])
  const opaque = raw(png(await api.renderPdfPage(blank, 1, { dpi: 72, transparent: false }), 20, 20))
  const transparent = raw(png(await api.renderPdfPage(blank, 1, { dpi: 72, transparent: true }), 20, 20))
  assert.equal(opaque[4], 255, 'opaque PDF background alpha is 255')
  assert.equal(transparent[4], 0, 'transparent PDF background alpha is 0')
})

test('unembedded CJK and nonstandard fonts fail with stable RENDER code', async () => {
  const cases = [
    syntheticPdf(
      [{ fontDict: '<< /F1 5 0 R >>', content: 'BT /F1 18 Tf 20 50 Td <4E2D6587> Tj ET' }],
      [
        '<< /Type /Font /Subtype /Type0 /BaseFont /STSong-Light /Encoding /UniGB-UTF16-H /DescendantFonts [6 0 R] >>',
        '<< /Type /Font /Subtype /CIDFontType0 /BaseFont /STSong-Light /CIDSystemInfo << /Registry (Adobe) /Ordering (GB1) /Supplement 4 >> /FontDescriptor 7 0 R >>',
        '<< /Type /FontDescriptor /FontName /STSong-Light /Flags 4 /FontBBox [0 -200 1000 900] >>',
      ],
    ),
    syntheticPdf(
      [{ fontDict: '<< /F1 5 0 R >>', content: 'BT /F1 18 Tf 20 50 Td <4E2D6587> Tj ET' }],
      [
        '<< /Type /Font /Subtype /Type0 /BaseFont /STSong-Light /Encoding /UniGB-UTF16-H /DescendantFonts [6 0 R] >>',
        '<< /Subtype /CIDFontType0 /BaseFont /STSong-Light /CIDSystemInfo << /Registry (Adobe) /Ordering (GB1) /Supplement 4 >> /FontDescriptor 7 0 R >>',
        '<< /Type /FontDescriptor /FontName /STSong-Light /Flags 4 /FontBBox [0 -200 1000 900] >>',
      ],
    ),
    syntheticPdf(
      [{ fontDict: '<< /F1 5 0 R >>', content: 'BT /F1 18 Tf 20 50 Td <4E2D6587> Tj ET' }],
      ['<< /Type /Font /Subtype /Type0 /BaseFont /STSong-Light /Encoding /UniGB-UTF16-H /DescendantFonts [] >>'],
    ),
    syntheticPdf([{ fontDict: '<< /F1 << /Subtype /TrueType /BaseFont /CustomUnembedded >> >>' }]),
    syntheticPdf(
      [{ fontDict: '<< /F1 5 0 R >>' }],
      [
        '<< /Type /Font /Subtype /TrueType /BaseFont /FakeEmbedded /FontDescriptor 6 0 R >>',
        '<< /Type /FontDescriptor /FontName /FakeEmbedded /FontFile2 999 0 R >>',
      ],
    ),
    syntheticPdf(
      [{ fontDict: '<< /F1 5 0 R >>' }],
      [
        '<< /Type /Font /Subtype /TrueType /BaseFont /EmptyStreamFont /FontDescriptor 6 0 R >>',
        '<< /Type /FontDescriptor /FontName /EmptyStreamFont /FontFile2 7 0 R >>',
        '<< /Length 0 >>\nstream\n\nendstream',
      ],
    ),
    syntheticPdf(
      [{ fontDict: '<< /F1 5 0 R >>' }],
      [
        '<< /Type /Font /Subtype /TrueType /BaseFont /NullFontFile /FontDescriptor 6 0 R >>',
        '<< /Type /FontDescriptor /FontName /NullFontFile /FontFile2 null >>',
      ],
    ),
  ]
  for (const doc of cases) {
    await assert.rejects(api.renderPdfPage(doc, 1, { dpi: 72 }), code('RENDER'))
  }
})

test('OCR 150 DPI ordered rendering and cancellation leave no partial files', async () => {
  const doc = syntheticPdf([
    { media: [0, 0, 595, 842], content: 'BT /F1 24 Tf 50 750 Td (Page One) Tj ET' },
    { media: [0, 0, 595, 842], content: 'BT /F1 24 Tf 50 750 Td (Page Two) Tj ET' },
    { media: [0, 0, 595, 842], content: 'BT /F1 24 Tf 50 750 Td (Page Three) Tj ET' },
  ])
  const outputs = []
  for (let page = 1; page <= 3; page++) {
    outputs.push(png(await api.renderPdfPage(doc, page, { dpi: 150 }), 1240, 1755))
  }
  assert.notEqual(outputs[0].compare(outputs[1]), 0)
  assert.notEqual(outputs[1].compare(outputs[2]), 0)

  const dir = await fs.mkdtemp(path.join(os.tmpdir(), 'pdfcraft-render-cancel-'))
  try {
    const input = path.join(dir, 'in.pdf'), out = path.join(dir, 'out.png')
    await fs.writeFile(input, doc)
    const pre = new AbortController(); pre.abort()
    await assert.rejects(api.renderPdfPageFile(input, 1, out, { dpi: 150, signal: pre.signal }), code('CANCELLED'))
    const live = new AbortController()
    const pending = api.renderPdfPageFile(input, 1, out, { dpi: 150, signal: live.signal })
    setTimeout(() => live.abort(), 5)
    await assert.rejects(pending, code('CANCELLED'))
    assert.deepEqual(await fs.readdir(dir), ['in.pdf'])
  } finally { await fs.rm(dir, { recursive: true, force: true }) }
})

test('DOCX SVG 4096 side, 16M pixel cap, opt-in proportional fit, alpha and xlink security', async () => {
  const limits = { maxWidth: 4096, maxHeight: 4096, maxPixels: 16_000_000 }
  const ok = '<svg xmlns="http://www.w3.org/2000/svg" width="4000" height="4000"><rect width="10" height="10" fill="blue" fill-opacity="0.5"/></svg>'
  png(await api.renderSvgToPng(ok, limits), 4000, 4000)
  await assert.rejects(api.renderSvgToPng('<svg xmlns="http://www.w3.org/2000/svg" width="4096" height="4096"/>', limits), code('RENDER'))
  await assert.rejects(api.renderSvgToPng('<svg xmlns="http://www.w3.org/2000/svg" width="4097" height="10"/>', limits), code('RENDER'))
  const fittedSquare = png(
    await api.renderSvgToPng('<svg xmlns="http://www.w3.org/2000/svg" width="4096" height="4096"><rect width="4096" height="4096" fill="red" fill-opacity="0.5"/></svg>', { ...limits, fit: true }),
    4000,
    4000,
  )
  assert.ok(raw(fittedSquare)[4] >= 127 && raw(fittedSquare)[4] <= 128, 'fitted SVG preserves straight alpha')
  png(await api.renderSvgToPng('<svg xmlns="http://www.w3.org/2000/svg" width="8000" height="4000"/>', { ...limits, fit: true }), 4096, 2048)
  png(await api.renderSvgToPng('<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"/>', { ...limits, fit: true }), 20, 10)
  await assert.rejects(api.renderSvgToPng('<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"/>', { fit: 'yes' }), code('INVALID_ARGUMENT'))
  await assert.rejects(api.renderSvgToPng('<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"><image xlink:href="file:///etc/passwd"/></svg>', limits), code('UNSUPPORTED'))
})
