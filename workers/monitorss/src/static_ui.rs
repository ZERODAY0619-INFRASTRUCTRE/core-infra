use crate::*;
use std::{collections::BTreeMap, sync::LazyLock};
use wasm_bindgen::{JsCast, prelude::wasm_bindgen};
use worker::{
    ResponseBody,
    js_sys::{Array, Object, Reflect, Uint8Array},
    wasm_bindgen_futures::JsFuture,
    web_sys,
};

const PACK: &[u8] = include_bytes!("../assets/stock-ui.bin");
static INDEX: LazyLock<BTreeMap<String, (usize, usize, usize)>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../assets/index.json"))
        .expect("Invalid bundled MonitoRSS frontend index")
});
const HISTORY: &str = include_str!("../templates/history.js");
const CSP: &str = "default-src 'self'; script-src 'self' 'sha256-+24Ia8Qf3WiqUQJjRH6EsFqw1VumVHH4NmcsIrtemhM=' 'sha256-N+XtbrPT1xDW+jGWUPlxBKdJ+SrqWZ6K7pdSsad6tiY=' 'sha256-E9Jy3GpRATXbtUXjRHebPhBgl5kDw1lk2UsI0L+XbRs='; style-src 'self' 'unsafe-inline'; img-src 'self' data: https:; font-src 'self' data:; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'; object-src 'none'; form-action 'self' https://discord.com";

// These are native Workers platform APIs. The runtime owns the handlers for each streamed response.
#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_name=HTMLRewriter)]
    type HtmlRewriter;
    #[wasm_bindgen(constructor,js_class=HTMLRewriter,catch)]
    fn new() -> std::result::Result<HtmlRewriter, JsValue>;
    #[wasm_bindgen(method, catch)]
    fn on(
        this: &HtmlRewriter,
        selector: &str,
        handler: JsValue,
    ) -> std::result::Result<HtmlRewriter, JsValue>;
    #[wasm_bindgen(method, catch)]
    fn transform(
        this: &HtmlRewriter,
        response: web_sys::Response,
    ) -> std::result::Result<web_sys::Response, JsValue>;
    type Element;
    #[wasm_bindgen(method,catch,js_name=setAttribute)]
    fn set_attribute(this: &Element, name: &str, value: &str) -> std::result::Result<(), JsValue>;
    #[wasm_bindgen(method, catch)]
    fn prepend(
        this: &Element,
        content: &str,
        settings: &Object,
    ) -> std::result::Result<(), JsValue>;
    #[wasm_bindgen(js_name=DecompressionStream)]
    type Decompressor;
    #[wasm_bindgen(constructor,js_class=DecompressionStream,catch)]
    fn open(format: &str) -> std::result::Result<Decompressor, JsValue>;
}
#[wasm_bindgen]
pub struct DocumentHandler {
    head: bool,
}
#[wasm_bindgen]
impl DocumentHandler {
    pub fn element(&self, raw: JsValue) -> std::result::Result<(), JsValue> {
        let element: Element = raw.unchecked_into();
        if !self.head {
            return element.set_attribute("data-cfasync", "false");
        }
        let settings = Object::new();
        Reflect::set(&settings, &"html".into(), &true.into())?;
        element.prepend(
            &format!("<script data-cfasync=\"false\">{HISTORY}</script>"),
            &settings,
        )
    }
}

pub(super) fn document(response: Response) -> Result<Response> {
    let h = response.headers();
    h.set("Content-Security-Policy", CSP)?;
    h.set("X-Frame-Options", "DENY")?;
    h.set("Referrer-Policy", "same-origin")?;
    h.delete("ETag")?;
    let native = HtmlRewriter::new()?
        .on("head", DocumentHandler { head: true }.into())?
        .on("script", DocumentHandler { head: false }.into())?;
    Ok(native.transform(response.into())?.into())
}

fn inflate(bytes: &[u8]) -> Result<web_sys::ReadableStream> {
    let parts = Array::of1(&Uint8Array::from(bytes));
    let stream = web_sys::Blob::new_with_u8_array_sequence(&parts)?.stream();
    Ok(stream.pipe_through(Decompressor::open("gzip")?.unchecked_ref()))
}

fn range(s: &str) -> Option<(usize, usize, usize)> {
    let (ends, total) = s.strip_prefix("bytes ")?.split_once('/')?;
    let (begin, end) = ends.split_once('-')?;
    if ![begin, end, total]
        .iter()
        .all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    Some((begin.parse().ok()?, end.parse().ok()?, total.parse().ok()?))
}

pub(super) async fn asset(path: &str, mut status: u16, h: Headers, head: bool) -> Result<Response> {
    let Some(&(offset, size, original)) = INDEX.get(path) else {
        let empty = Headers::new();
        empty.set("Cache-Control", "private, no-store")?;
        return response(404, empty);
    };
    if status == 304 {
        return response(status, h);
    }
    let packed = &PACK[offset..offset + size];
    if status == 206 {
        if let Some((start, end, total)) = range(&get(&h, "Content-Range")?) {
            if total != original || start > end || end >= total {
                return response(502, Headers::new());
            }
            h.set("Content-Length", &(end - start + 1).to_string())?;
            if head {
                return response(status, h);
            }
            let native = web_sys::Response::new_with_opt_readable_stream(Some(&inflate(packed)?))?;
            let buffer = JsFuture::from(native.array_buffer()?).await?;
            let bytes = Uint8Array::new(&buffer);
            if bytes.length() as usize != original {
                return fail(502);
            }
            return Ok(Response::from_bytes(
                bytes.subarray(start as u32, end as u32 + 1).to_vec(),
            )?
            .with_status(status)
            .with_headers(h));
        }
        status = 200;
        h.delete("Content-Range")?;
    }
    h.set("Content-Length", &original.to_string())?;
    if head {
        return response(status, h);
    }
    Ok(Response::from_body(ResponseBody::Stream(inflate(packed)?))?
        .with_headers(h)
        .with_status(status))
}
