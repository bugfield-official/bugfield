//! Reading one HTTP/1.1 request, for the plain dispatch and the account service alike. Lines
//! are at most [`MAX_LINE`] bytes with their line end, there are at most [`MAX_HEADERS`] header
//! lines (repeats count), and a body comes only by one Content-Length of at most the caller's
//! limit, never by Transfer-Encoding. Anything else is [`Malformed`]: the caller answers 400 or
//! closes.

use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt};

pub const MAX_LINE: usize = 4096;
pub const MAX_HEADERS: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    /// The target without its query string (query strings carry tokens: never kept).
    pub path: String,
    pub body: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Malformed;

/// The next request on `reader`; `None` when the connection ends before one starts.
pub async fn read<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max_body: usize,
) -> Result<Option<Request>, Malformed> {
    let Some(start) = read_line(reader).await? else {
        return Ok(None);
    };
    let mut parts = start.split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(Malformed);
    };
    if method.is_empty() || !version.starts_with("HTTP/1.") {
        return Err(Malformed);
    }
    let path = target.split('?').next().unwrap_or_default().to_owned();
    let mut length = None;
    for _ in 0..=MAX_HEADERS {
        let line = read_line(reader).await?.ok_or(Malformed)?;
        if line.is_empty() {
            let length = length.unwrap_or(0);
            if length > max_body {
                return Err(Malformed);
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).await.map_err(|_| Malformed)?;
            return Ok(Some(Request {
                method: method.to_owned(),
                path,
                body,
            }));
        }
        let (name, value) = line.split_once(':').ok_or(Malformed)?;
        let name = name.trim();
        if name.eq_ignore_ascii_case("transfer-encoding") {
            return Err(Malformed);
        }
        if name.eq_ignore_ascii_case("content-length") {
            let value: usize = value.trim().parse().map_err(|_| Malformed)?;
            if length.replace(value).is_some() {
                return Err(Malformed);
            }
        }
    }
    Err(Malformed) // More header lines than MAX_HEADERS
}

/// A line without its CRLF, refused past [`MAX_LINE`] bytes, unended, or not UTF-8; `None` at
/// the end of the connection before any byte.
async fn read_line<R: AsyncBufRead + Unpin>(reader: &mut R) -> Result<Option<String>, Malformed> {
    let mut line = Vec::new();
    let mut limited = reader.take(MAX_LINE as u64 + 1);
    let n = limited
        .read_until(b'\n', &mut line)
        .await
        .map_err(|_| Malformed)?;
    if n == 0 {
        return Ok(None);
    }
    if line.len() > MAX_LINE || !line.ends_with(b"\n") {
        return Err(Malformed);
    }
    line.pop();
    if line.ends_with(b"\r") {
        line.pop();
    }
    String::from_utf8(line).map(Some).map_err(|_| Malformed)
}
