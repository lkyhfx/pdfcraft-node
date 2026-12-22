mod compression;
mod document;
mod pages;
mod render;
mod stream_extract;
mod stream_form;
mod stream_pdf;
mod stream_xref;
use napi::{Env, Error, Result, Task, bindgen_prelude::AsyncTask};
use napi_derive::napi;
use serde::Deserialize;
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::atomic::{AtomicBool, Ordering},
};

pub(crate) fn err(code: &str, message: impl std::fmt::Display) -> Error {
    Error::from_reason(format!("ERR_PDFCRAFT_{code}: {message}"))
}
pub(crate) fn invalid(e: impl std::fmt::Display) -> Error {
    err("INVALID_PDF", e)
}
pub(crate) fn io(e: std::io::Error) -> Error {
    err("IO", e)
}
pub(crate) const MAX_INPUT: usize = 512 * 1024 * 1024;
pub(crate) const MAX_PIPELINE_INPUT: usize = 1024 * 1024 * 1024;
pub(crate) const MAX_OUTPUT: usize = 256 * 1024 * 1024;
pub(crate) const MAX_FILE_OUTPUT: usize = 512 * 1024 * 1024;
pub(crate) const MAX_PIPELINE_OUTPUT: usize = 1024 * 1024 * 1024;
pub(crate) const MAX_FILE_OUTPUTS: usize = 1000;
pub(crate) const MAX_PAGES: usize = 10_000;
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Request {
    pub op: String,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    pub max_input_bytes: usize,
    pub max_output_bytes: usize,
    pub mode: Option<String>,
    pub compatibility: Option<String>,
    #[serde(default)]
    pub pages: Vec<u32>,
    #[serde(default)]
    pub ranges: Vec<PageRange>,
    pub dpi: Option<f64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub max_pixels: Option<u64>,
    pub max_width: Option<u32>,
    pub max_height: Option<u32>,
    pub max_batch_bytes: Option<usize>,
    pub max_single_output_bytes: Option<usize>,
    pub max_range_pages: Option<u32>,
    #[serde(default)]
    pub strict_metadata: bool,
    #[serde(default)]
    pub page_content_only: bool,
    pub transparent: Option<bool>,
    pub fit: Option<bool>,
}
#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub(crate) struct PageRange {
    pub start: u32,
    pub end: u32,
}
static BUSY: AtomicBool = AtomicBool::new(false);
pub struct Job(String);
impl Task for Job {
    type Output = String;
    type JsValue = String;
    fn compute(&mut self) -> Result<String> {
        if BUSY.swap(true, Ordering::AcqRel) {
            return Err(err("BUSY", "one task per isolated worker"));
        }
        struct Permit;
        impl Drop for Permit {
            fn drop(&mut self) {
                BUSY.store(false, Ordering::Release);
            }
        }
        let _permit = Permit;
        catch_unwind(AssertUnwindSafe(|| {
            let r: Request =
                serde_json::from_str(&self.0).map_err(|e| err("INVALID_ARGUMENT", e))?;
            let max_in = if matches!(r.op.as_str(), "info" | "batches") {
                MAX_PIPELINE_INPUT
            } else {
                MAX_INPUT
            };
            let max_out = if r.op == "batches" {
                MAX_PIPELINE_OUTPUT
            } else {
                MAX_FILE_OUTPUT
            };
            if r.max_input_bytes == 0
                || r.max_input_bytes > max_in
                || r.max_output_bytes == 0
                || r.max_output_bytes > max_out
                || r.inputs.len() > 128
                || r.outputs.len() > MAX_FILE_OUTPUTS
            {
                return Err(err(
                    "INVALID_ARGUMENT",
                    "resource limits exceed native bounds",
                ));
            }
            // The addon is private to disposable workers; allocation failure cannot abort its caller.
            let limit = libc::rlimit {
                rlim_cur: 1536 * 1024 * 1024,
                rlim_max: 1536 * 1024 * 1024,
            };
            if unsafe { libc::setrlimit(libc::RLIMIT_DATA, &limit) } != 0 {
                return Err(io(std::io::Error::last_os_error()));
            }
            match r.op.as_str() {
                "compress" => compression::run(&r),
                "info" | "merge" | "select" | "remove" | "replace" | "split" | "batches" => {
                    pages::run(&r)
                }
                "render" | "svg" => render::run(&r),
                _ => Err(err("UNSUPPORTED", "unknown operation")),
            }
        }))
        .unwrap_or_else(|_| Err(err("PANIC", "native operation panicked")))
    }
    fn resolve(&mut self, _: Env, output: String) -> Result<String> {
        Ok(output)
    }
}
#[napi]
pub fn execute(request: String) -> Result<AsyncTask<Job>> {
    if request.len() > 1024 * 1024 {
        return Err(err("INPUT_TOO_LARGE", "request too large"));
    }
    Ok(AsyncTask::new(Job(request)))
}

#[cfg(test)]
mod stream_tests;
#[cfg(test)]
mod tests;
