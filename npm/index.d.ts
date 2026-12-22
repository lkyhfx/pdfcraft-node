/// <reference types="node" />
export type CompressionMode = 'lossless' | 'balanced' | 'strong';
export interface OperationOptions {
  /** Hard cap: 512 MiB, aggregate for merge. */
  maxInputBytes?: number;
  /** Hard cap: 256 MiB, aggregate for split. */
  maxOutputBytes?: number;
  /** Terminates the isolated native worker; default 120000, maximum 300000. */
  timeoutMs?: number;
  signal?: AbortSignal;
}
export interface CompressOptions extends OperationOptions {
  mode?: CompressionMode;
  /** Downgrading newer PDFs is refused. */
  compatibility?: 'retain' | '1.4' | '1.5' | '1.6' | '1.7' | '2.0';
}
export function compressPdf(input: Buffer | Uint8Array, options?: CompressOptions): Promise<Buffer>;
export function compressPdfFile(inputPath: string, outputPath: string, options?: CompressOptions): Promise<void>;

export interface PdfPageInfo {
  /** Visible dimensions in points after crop, rotation and UserUnit. */
  width: number;
  height: number;
  rotation: number;
  orientation: 'portrait' | 'landscape';
}
export interface PdfInfo { pageCount: number; version: string; pages: PdfPageInfo[] }
/** Inclusive, 1-based range. */
export interface PageRange { start: number; end: number }
export interface RenderOptions extends OperationOptions {
  /** Default 144. */
  dpi?: number;
  maxWidth?: number;
  maxHeight?: number;
  maxPixels?: number;
  transparent?: boolean;
}
export interface SvgRenderOptions extends OperationOptions {
  width?: number;
  height?: number;
  maxWidth?: number;
  maxHeight?: number;
  maxPixels?: number;
  /** When true, proportionally downscales over-limit SVGs to fit maxWidth/maxHeight/maxPixels instead of rejecting. Default false. */
  fit?: boolean;
}
export interface FileOperationOptions extends OperationOptions {
  /** Default 256 MiB; hard cap 512 MiB (aggregate for multi-file outputs). */
  maxOutputBytes?: number;
}
export interface SplitFileOptions extends FileOperationOptions {
  /** Single-file output cap; defaults to maxOutputBytes, must not exceed maxOutputBytes. */
  maxSingleOutputBytes?: number;
  /** Default and maximum 1000. */
  maxOutputs?: number;
}
export interface PipelineInfoOptions extends OperationOptions {
  /** Default and hard cap: 1 GiB (low-memory file reader). */
  maxInputBytes?: number;
}
export interface BatchExtractOptions extends FileOperationOptions {
  /** Default and hard cap: 1 GiB (low-memory file reader). */
  maxInputBytes?: number;
  /** Default 256 MiB; hard cap 1 GiB (aggregate across extracted batches). */
  maxOutputBytes?: number;
  maxBatchBytes?: number;
  /** Default and maximum 128. */
  maxRangePages?: number;
  /** Default 128, maximum 1000. */
  maxOutputs?: number;
  /** OCR only. Streaming may omit metadata and outlines and retain selected widgets with existing normal appearances. Default false rejects streaming AcroForm. */
  pageContentOnly?: boolean;
}
export interface ExtractedPdfFile { path: string; start: number; end: number; pageCount: number; bytes: number }
export function getPdfInfo(input: Buffer | Uint8Array, options?: OperationOptions): Promise<PdfInfo>;
export function getPdfInfoFile(path: string, options?: PipelineInfoOptions): Promise<PdfInfo>;
export function mergePdfs(inputs: (Buffer | Uint8Array)[], options?: OperationOptions): Promise<Buffer>;
export function mergePdfFiles(paths: string[], outputPath: string, options?: FileOperationOptions): Promise<void>;
/** Preserves supplied order and duplicates. */
export function selectPdfPages(input: Buffer | Uint8Array, pages: number[], options?: OperationOptions): Promise<Buffer>;
export function removePdfPages(input: Buffer | Uint8Array, pages: number[], options?: OperationOptions): Promise<Buffer>;
/** Deletes selected originals; inserts every replacement page at the earliest selected position. */
export function replacePdfPages(input: Buffer | Uint8Array, replacement: Buffer | Uint8Array, pages: number[], options?: OperationOptions): Promise<Buffer>;
export function splitPdf(input: Buffer | Uint8Array, ranges: PageRange[], options?: OperationOptions): Promise<Buffer[]>;
export function extractPdfPagesFile(inputPath: string, outputPath: string, pages: number[], options?: FileOperationOptions): Promise<void>;
export function removePdfPagesFile(inputPath: string, outputPath: string, pages: number[], options?: FileOperationOptions): Promise<void>;
export function replacePdfPagesFile(inputPath: string, replacementPath: string, outputPath: string, pages: number[], options?: FileOperationOptions): Promise<void>;
/** One source parse; writes each caller range to a bounded file in caller order. */
export function splitPdfFile(inputPath: string, outputDirectory: string, ranges: PageRange[], options?: SplitFileOptions): Promise<ExtractedPdfFile[]>;
/** One source parse; writes each range sequentially. Oversized batches bisect recursively. */
export function extractPdfRangesFile(inputPath: string, outputDirectory: string, ranges: PageRange[], options?: BatchExtractOptions): Promise<ExtractedPdfFile[]>;
export function renderPdfPage(input: Buffer | Uint8Array, page: number, options?: RenderOptions): Promise<Buffer>;
export function renderPdfPageFile(inputPath: string, page: number, outputPath: string, options?: RenderOptions): Promise<void>;
export function renderSvgToPng(input: string | Buffer | Uint8Array, options?: SvgRenderOptions): Promise<Buffer>;
