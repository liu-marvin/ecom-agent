//! P4 · 手写 `multipart/form-data` 编码器。
//!
//! # 为什么不用 `reqwest::multipart`
//!
//! `images/edits` 是 OpenAI 少数**不吃 JSON** 的端点，必须发 multipart。而
//! `server/Cargo.toml` 里的 reqwest 只启用了 `json / rustls-tls / cookies /
//! gzip / deflate`——**没有 `multipart`**。打开该 feature 会连带引入
//! `mime_guess` 等新 crate，违反 P4「不引入任何新依赖」的铁律。
//!
//! multipart/form-data 的线格式（RFC 7578）本身极其简单：分隔符 + 头部 + 裸字节。
//! 因此这里手写一个约 60 行的编码器，产出 `Vec<u8>` 后交给
//! [`reqwest::RequestBuilder::body`]（`body` 不需要任何 feature）。
//!
//! # 安全
//!
//! 字段名与文件名会剥掉 `"` / `\r` / `\n`，避免通过文件名注入额外的 part 头
//! （`filename="a\r\nX-Evil: 1"` 这类）。

use crate::ai::capability::new_trace_id;

/// CRLF——RFC 7578 要求的行分隔符（不是 `\n`）。
const CRLF: &[u8] = b"\r\n";

/// 一个 `multipart/form-data` 请求体构造器。
///
/// # 用法
///
/// ```ignore
/// let mut form = MultipartForm::new();
/// form.text("model", "gpt-image-1");
/// form.file("image", "src.png", "image/png", &bytes);
/// let (content_type, body) = (form.content_type(), form.finish());
/// ```
pub struct MultipartForm {
    boundary: String,
    /// 已写入的 part 累积区（**不含**收尾分隔符，收尾在 [`Self::finish`] 里补）。
    body: Vec<u8>,
    /// part 计数，供日志与 [`Self::is_empty`] 使用。
    parts: usize,
}

impl Default for MultipartForm {
    fn default() -> Self {
        Self::new()
    }
}

impl MultipartForm {
    /// 以随机 boundary 构造（复用 `new_trace_id`，不引入 uuid）。
    pub fn new() -> Self {
        Self::with_boundary(format!("----AiToolFormBoundary{}", new_trace_id()))
    }

    /// 以指定 boundary 构造。**仅供单测**使用，以便断言字节级输出。
    pub fn with_boundary(boundary: impl Into<String>) -> Self {
        Self {
            boundary: boundary.into(),
            body: Vec::with_capacity(1024),
            parts: 0,
        }
    }

    /// 当前 boundary。
    pub fn boundary(&self) -> &str {
        &self.boundary
    }

    /// 对应的 `Content-Type` 头值。
    pub fn content_type(&self) -> String {
        format!("multipart/form-data; boundary={}", self.boundary)
    }

    /// 已写入的 part 数量。
    pub fn len(&self) -> usize {
        self.parts
    }

    /// 是否一个 part 都没有。
    pub fn is_empty(&self) -> bool {
        self.parts == 0
    }

    /// 追加一个文本字段。
    pub fn text(&mut self, name: &str, value: &str) -> &mut Self {
        self.write_head(&format!(
            "Content-Disposition: form-data; name=\"{}\"",
            sanitize(name)
        ));
        self.body.extend_from_slice(value.as_bytes());
        self.body.extend_from_slice(CRLF);
        self.parts += 1;
        self
    }

    /// 追加一个文件字段（裸字节，不做任何编码）。
    pub fn file(
        &mut self,
        name: &str,
        filename: &str,
        content_type: &str,
        bytes: &[u8],
    ) -> &mut Self {
        self.write_head(&format!(
            "Content-Disposition: form-data; name=\"{}\"; filename=\"{}\"\r\nContent-Type: {}",
            sanitize(name),
            sanitize(filename),
            sanitize(content_type)
        ));
        self.body.extend_from_slice(bytes);
        self.body.extend_from_slice(CRLF);
        self.parts += 1;
        self
    }

    /// 产出完整请求体（追加收尾分隔符）。
    ///
    /// 刻意**不消费 `self`**：`guarded_json_call` 的闭包可能被调用多次（重试），
    /// 每次都需要一份全新的 body。图像通道虽是零重试，但不能把这个假设编进接口。
    pub fn finish(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.body.len() + self.boundary.len() + 8);
        out.extend_from_slice(&self.body);
        out.extend_from_slice(b"--");
        out.extend_from_slice(self.boundary.as_bytes());
        out.extend_from_slice(b"--");
        out.extend_from_slice(CRLF);
        out
    }

    /// 写入「分隔符 + part 头 + 空行」。
    fn write_head(&mut self, disposition: &str) {
        self.body.extend_from_slice(b"--");
        self.body.extend_from_slice(self.boundary.as_bytes());
        self.body.extend_from_slice(CRLF);
        self.body.extend_from_slice(disposition.as_bytes());
        self.body.extend_from_slice(CRLF);
        self.body.extend_from_slice(CRLF);
    }
}

/// 剥掉会破坏 part 头结构的字符。
fn sanitize(s: &str) -> String {
    s.chars()
        .filter(|c| *c != '"' && *c != '\r' && *c != '\n')
        .collect()
}

/// 由文件名后缀猜 MIME（替代 `mime_guess`，只覆盖图床实际会出现的几种）。
///
/// 未知后缀回落 `image/png`——OpenAI 的 `images/edits` 只接受 PNG，
/// 把未知类型标成 PNG 比标成 `application/octet-stream` 更可能被接受。
pub fn guess_image_mime(filename: &str) -> &'static str {
    let ext = std::path::Path::new(filename)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        _ => "image/png",
    }
}

#[cfg(test)]
#[path = "tests_multipart.rs"]
mod tests_multipart;
