# Verification — 2026-10-30

Node 24.20.0, Rust 1.97.0; PDFCraft v0.15.0 at
75360d1d7db06fed974f48c914d4c04132757187. Scope is this independent npm package.

Stage 1 was independently built and installed from tarballs, then committed as
`aaf6223` before page/rendering work began. Both GNU architectures compiled;
six compression integration cases passed on x64.

Final checks: **14 installed-tarball integration tests and 6 Rust tests passed**;
`cargo clippy -- -D warnings`, shell syntax and whitespace checks passed. The same
14 integration tests passed using registry-downloaded modules in
`node:24-bookworm-slim` with network disabled during testing and no cargo, gs or
mutool installed. Image: pdfcraft-node-test:0.1.0.
Main package contains JS/types/docs/notices; the two platform packages contain native
binaries/notices. ESM named exports were smoke-checked.

Stage 2 covers native compression, info, ordered merge/selection (including duplicates),
remove, replacement of arbitrary/all pages, split, file operations, batch bisection,
rotation/UserUnit, PNG rendering, SVG security and Chinese embedded fonts.
Native preservation tests cover bookmarks, form/catalog references, attachments,
metadata, tags/layers, unchanged decoded image samples, duplicate resources with
custom trailer references, real AES encryption refusal,
inline signatures, catalog version references and original-output fallback.

## Real-document controls

Seven existing local PDFs from the reference wordcraft-doc fixture corpus were read
without redistributing them. A generated Chinese embedded-font PDF is included in
our fixtures. All three compression modes and first-page renders completed on all
eight files; every PDFCraft compression output had exactly the original pdftotext
result. Two actual signed PDFs from upstream sign tests were refused. Ordinary
structural compression reduced the real corpus by roughly 9–14%; these small PDFs
have no large scan images, so the three modes produce the same sizes.

Balanced-mode comparison (bytes, milliseconds, sampled PDFCraft process-tree RSS):

| File | Input | PDFCraft | ms | RSS MiB | GS control | ms |
|---|---:|---:|---:|---:|---:|---:|
| 47304.pdf | 8315 | 7548 | 70 | 103.3 | 7424 | 48 |
| SampleDoc.pdf | 21911 | 19549 | 80 | 103.5 | 19260 | 58 |
| empty.pdf | 2172 | 1969 | 87 | 103.2 | 2261 | 54 |
| rich-structures.pdf | 56108 | 48037 | 86 | 103.6 | 44675 | 75 |
| simple-table.pdf | 14804 | 13066 | 80 | 103.4 | 12992 | 47 |
| test.pdf | 36796 | 31436 | 80 | 103.6 | 30394 | 53 |
| testWORD.pdf | 59624 | 51347 | 80 | 103.6 | 50891 | 69 |

Raw measurements: tests/results/reference-benchmark.json and chinese-benchmark.json.
GS uses /prepress, /ebook, /screen reference presets; these are controls, not matched
implementations of the package's modes. Timing includes Node/worker startup and file
I/O. RSS samples sum parent and descendants every 5 ms, not allocator-exact peaks.
MuPDF first-page PNGs were also generated at 72 DPI for the same files. A text-heavy
page and the Chinese PDF were visually spot-checked; no visible missing text or
layout shift was found. Pixel equivalence and whole-corpus visual acceptance are
not claimed. Reference tools are development controls only.

## Large-file and cancellation checks

A deterministic 105655212-byte, 264-page source was extracted into 128/128/8-page
files by one native task in 457 ms; sampled process-tree peak RSS 374513664 bytes
(357.2 MiB). No source Buffer was loaded in JS. Native serialization still holds
one candidate and its verification copy at a time; parsing is memory-based.
A second run read a **320168444-byte, 800-page** source and extracted pages 1–264:
3100 ms, sampled process-tree peak RSS 588206080 bytes (561.0 MiB). That run overlapped
other build/test activity, so its timing is not directly comparable to the smaller run.
Full 800-page extraction was not attempted because raw aggregate outputs would exceed
the configured 256 MiB ceiling. See tests/results/batch-memory-320mb.json.
See tests/results/batch-memory.json. The measured input is synthetic, not a scan.

Aborting and timing out this 105 MB task after 100 ms both rejected after about
120 ms with CANCELLED/TIMEOUT, after worker exit. No staged/partial files remained.
Ordinary integration tests also exercise pre-abort, live cancellation, timeout,
concurrent calls, immediate input ownership, output caps, failed atomic writes,
same-path replacement and cleanup after batch failures.

## Platform and packaging

Linux x64 runs the entire integration suite. Linux arm64 GNU cross compilation and
QEMU/Node 24.10.0 smoke calls cover compression, info, repeated selection, PDF PNG and
SVG PNG. QEMU validation is not physical ARM hardware performance validation.
The x64 addon links only libc, libm and libgcc_s; current x64 glibc minimum is 2.35.

Packaging includes a cargo-about dependency license report plus explicit font,
CMap and ICC notices. Main and both platform tarballs are generated in npm-dist.
Installed-tarball tests use offline npm with install scripts disabled.

## Known limits / not accepted as tested

- No full real scan/seal/JBIG2/CCITT/CMYK/complex-transparency corpus acceptance.
- No comprehensive malformed-PDF fuzzer campaign or exact allocation accounting.
- No physical ARM64 host test. RSS watchdog sampling can overshoot; RLIMIT_DATA
  bounds data allocations, not the process's entire virtual address space.
- Rendering checks cannot prove fidelity for every PDF feature. Nonstandard missing
  fonts and upstream truncation/colour fallback fail explicitly.
- Tagged/article-thread page edits, XFA rewrites, signed rewrites, encrypted PDFs,
  repaired files and version downgrades are refused. Compression retains tags.
- Page import does not merge every source's document-level metadata/bookmarks or
  attachments; see README. It does not add synthetic top-level bookmarks.
- ZIP creation, storage/upload manifests, application recovery and integration code
  are outside this generic package. Registry delivery is verified separately after publication.

## Registry release 0.1.0

Published all three public npm packages, platform packages before the main package:

- @lkyhfx/pdfcraft-node
- @lkyhfx/pdfcraft-node-linux-x64-gnu
- @lkyhfx/pdfcraft-node-linux-arm64-gnu

Fresh-cache installation from https://registry.npmjs.org automatically selected the
x64 optional dependency; all 14 integration tests passed. A second fresh-cache
installation with npm's Linux/arm64/glibc target override fetched the ARM64 optional
dependency, whose native compression/info/duplicate-page/PDF-render/SVG-render calls
passed under QEMU and ARM64 Node 24.10.0. The actual downloaded x64 modules were then
mounted into a clean, network-disabled Node 24 container; all 14 tests passed again.
Installation used --ignore-scripts and required no Rust or PDF tooling.

Registry download URLs and SHA-512 integrities are recorded in
`tests/results/registry-0.1.0.json` and match local release tarballs. Initial npm
publication was accepted before download propagation completed; verification above
was performed only after the registry served the packages successfully.

The publish script uses explicit `./npm-dist/` paths: without `./`, npm interpreted
the tarball path as GitHub shorthand. The corrected path passed dry-run and actual
publication. Both upstream-sync success and dirty-worktree refusal were exercised.

## OCR render and DOCX SVG compatibility (#4)

- **Font-check gap fixed**: `native/src/render.rs` (`check_fonts`) previously skipped
  `Type0` fonts, only inspected dictionaries with `/Type /Font`, and only checked
  `/FontFile*` key presence. It now validates `Type0` `/DescendantFonts`, checks
  simple/CID font subtypes even when `/Type /Font` is omitted, and resolves `/FontFile*`
  to verify a non-empty decodable stream (rejecting dangling refs, `null`, and empty
  streams with `ERR_PDFCRAFT_RENDER`).
- **Synthetic corpus**: Verified embedded Chinese (`tests/fixtures/chinese.pdf` at 72 and
  150 DPI), unembedded/broken CJK and nonstandard fonts (all refused with
  `ERR_PDFCRAFT_RENDER`), Standard-14 fonts (`Helvetica`, `Times-Roman`, `Courier`,
  `Symbol`), `CropBox`, rotations (`0`/`90`/`180`/`270`), `UserUnit`, combined
  `CropBox`+rotation+`UserUnit`, and opaque vs transparent PDF rendering.
- **Backend OCR 150 DPI & 100-page repeated-parse measurement**: Sequential
  `renderPdfPageFile` on a synthetic 100-page A4 PDF (35,024 bytes) at 150 DPI
  (`1240x1755` px per page, 6,375,187 total PNG bytes) completed in **12,423 ms**
  (**124.2 ms/page**) across isolated workers. Within budget; no bounded batch render API
  was added. Pre-aborted and live-aborted `AbortSignal` calls reject with
  `ERR_PDFCRAFT_CANCELLED` and leave no output or `.pdfcraft-*.tmp` files.
- **DOCX SVG compatibility**: Preserved default hard-rejection behavior and added opt-in
  `fit: true` proportional downscaling in `renderSvgToPng` for over-limit SVGs matching
  DOCX parser behavior (`4096x4096` fits to `4000x4000` with straight alpha; `8000x4000`
  fits to `4096x2048`; `20x10` is not upscaled; default `fit: false` still rejects
  `4096x4096` and `4097x10` with `ERR_PDFCRAFT_RENDER`). Hostile XML / `xlink:href` /
  external resources remain refused (`ERR_PDFCRAFT_UNSUPPORTED`).
- **Unavailable external checks (blocker for full parity claim)**: Neither MuPDF
  (`mutool`, `mupdf`, Python `fitz`/`pymupdf`) nor an OCR engine (`tesseract`,
  `pytesseract`, `rapidocr_onnxruntime`, `paddleocr`, `easyocr`) is installed in this
  environment. External MuPDF differential renders and OCR-engine text extraction were
  therefore NOT executed and parity is NOT claimed. Remaining functional difference vs
  MuPDF: unembedded nonstandard/CJK fonts fail explicitly (`ERR_PDFCRAFT_RENDER`)
  instead of substituting a fallback font.

## Release acceptance and large-file ingestion parity (#2)

- **Large-file `/Metadata` & `/Outlines` compatibility fix**: Added minimal explicit
  opt-in `pageContentOnly?: boolean` (default `false`) to `extractPdfRangesFile`
  (`npm/index.js`, `npm/index.d.ts`, `native/src/lib.rs`, `native/src/stream_extract.rs`,
  `native/src/stream_pdf.rs`, `native/src/stream_xref.rs`). Default behavior remains
  strict (`ERR_PDFCRAFT_UNSUPPORTED` on document-level `/Metadata` and `/Outlines`).
  When `pageContentOnly: true`, streaming range extraction permits omitting only proven
  non-visual `/Metadata` and `/Outlines`, while keeping fail-closed rejection for
  `/AcroForm`, `/OCProperties`, `/OutputIntents`, `/OpenAction`, `/AA`, `/Perms`,
  `/StructTreeRoot`, `/Threads`, `/AF`, `/Names`, `/Dests`, and `/Collection`.
- **MuPDF WASM vs PDFCraft Node parity receipt (`tests/results/pr2-mupdf-parity.json`)**:
  - **540,017,903-byte synthetic PDF** (Catalog XMP `/Metadata`, Type3 font, inherited
    `/Im1` XObject): `getPdfInfoFile` count=1; default `extractPdfRangesFile` rejected
    with `ERR_PDFCRAFT_UNSUPPORTED`, 0 outputs, `foreign.txt` preserved; opt-in
    `pageContentOnly: true` extracted a 1,031-byte 1-page PDF in **49 ms** whose MuPDF
    WASM render matched the source exactly (`100x100`, `3600/3600` dark pixels).
  - **Embedded Chinese 150 DPI OCR render**: `tests/fixtures/chinese.pdf` rendered to
    `1241x1754` PNG natively, matching MuPDF WASM (`1241x1754`).
  - **Page operations**: `selectPdfPages` (`3/3`), `removePdfPages` (`2/2`), and
    `mergePdfs` (`5/5`) matched MuPDF WASM page counts.
  - **Cancellation & preservation**: pre-aborted `AbortSignal` rejected with
    `ERR_PDFCRAFT_CANCELLED`, leaving `foreign.txt` and the 540 MB source intact.
  - **DOCX SVG note**: Pinned MuPDF WASM does not directly open synthetic SVG, so SVG
    rasterization (`fit: true` / `false`) is verified natively without claiming MuPDF
    WASM equivalence.
- **Execution matrix & CI handoff**:
  - **Local x64 (executed)**: `rust:fmt`, `rust:lines`, `rust:clippy`, `test:rust`,
    x64 native build, and all **26/26** Node integration tests passed on Node 24.22.3
    (glibc-matched NixOS runtime).
  - **Local ARM64 (not executed locally)**: 0 native ARM64, 0 ARM64 QEMU, 0 ARM64
    cross-compile locally (`aarch64-linux-gnu-gcc`, `qemu-aarch64`, and `cargo-about`
    are not installed in this local NixOS shell).
  - **Dual-arch native CI (`.github/workflows/release-candidate.yml`, pending)**: Staged
    all three npm packages (`@lkyhfx/pdfcraft-node`, `@lkyhfx/pdfcraft-node-linux-x64-gnu`,
    `@lkyhfx/pdfcraft-node-linux-arm64-gnu`) and exact `optionalDependencies` at `0.2.0`.
    The workflow builds both Linux GNU x64 (`ubuntu-24.04`) and native Linux GNU arm64
    (`ubuntu-24.04-arm`) in pinned `rust:1.99.0-bookworm` (glibc `<= 2.36`), bundles
    licenses via `cargo-about 0.9.0`, packs all 3 `0.2.0` tarballs with `SHA256SUMS` and
    `SOURCE_SHA`, and runs `scripts/test-package.sh` offline (`--network none`) in pinned
    `node:24.22.3-bookworm-slim` (no `cargo`, `gs`, `mutool`, or `git`) on both native
    x64 and native arm64. `scripts/test-package.sh` runs all runtime integration suites
    (`tests/compression.test.js`, `tests/pages.test.js`, `tests/render.test.js`) and
    excludes dev-only `tests/rust-file-lines.test.js` (source governance test requiring
    `git`, which remains enforced in full `npm run check`). Native CI status is
    **pending** until the GitHub Actions jobs actually pass on the PR head.
- **Rollback / fallback**: No npm publication or AI Platform deployment is performed by
  this PR. Existing AI Platform consumers retain pinned MuPDF WASM and registry
  `@lkyhfx/pdfcraft-node@0.1.0` until Dot verifies the CI artifacts, publishes the
  candidate, and migrates AI Platform separately.

## OCG layer fidelity in range extraction (Refs #2)

- **ISO 32000-1 Table 101 validation & preservation (both `<= 512 MiB` and `> 512 MiB`)**:
  `native/src/stream_pdf.rs`, `native/src/stream_xref.rs`, `native/src/stream_extract.rs`,
  and `native/src/pages.rs` validate, preserve, and remap Catalog `/OCProperties` and
  referenced `/OCG` objects for the conforming narrow subset: `/OCGs` (`/Type /OCG` +
  optional `/Name`), `/D` with `/BaseState /ON` (if present, per ISO 32000-1 Table 101),
  `/ON`, `/OFF`, `/Order`, `/Name`, `/Creator`, `/ListMode /AllPages`, and empty
  `/Configs`. Nonstandard `/BaseState /OFF` or `/Unchanged` and unsupported OCG features
  (`/AS`, `/Usage`, `/Intent`, `/RBGroups`, `/Locked`, non-empty `/Configs`, missing `/D`)
  fail closed with `ERR_PDFCRAFT_UNSUPPORTED` and zero outputs on both small and large
  files. Small files without `/OCProperties` retain unchanged organizer behavior.
- **Rendered pixel-region parity receipt (`tests/results/pr2-ocg-parity.json`)**:
  - Verified with MuPDF WASM on conforming ON/OFF fixture below (`693 B`) and above
    (`540,017,339 B`) 512 MiB (10x10 visible square in ON region + 50x50 `/OC /LayerA`
    default-OFF square in OFF region):
    - Original source: `onRegionDark: 100`, `offRegionDark: 0` (`hasCatalogOCProperties: true`).
    - Legacy MuPDF extraction: `onRegionDark: 100`, `offRegionDark: 2500` (`hasCatalogOCProperties: false`).
    - PDFCraft small (`693 B`) extraction: `onRegionDark: 100`, `offRegionDark: 0` (`hasCatalogOCProperties: true`).
    - PDFCraft large (`540,017,339 B`) extraction: `onRegionDark: 100`, `offRegionDark: 0` (`hasCatalogOCProperties: true`).
    - `foreign.txt` and source files intact. No MinerU parity is claimed here.
- **Verification**: `npm run check` passed on local x64 (12/12 Rust tests, 27/27 Node
  integration tests, `rust:fmt`, `rust:lines`, `rust:clippy`). External dual-arch native
  CI verification on the PR head is **pending** until the GitHub Actions jobs pass.
