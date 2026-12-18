use bugfield::net::request::{MAX_HEADERS, MAX_LINE, Malformed, Request, read};

const MAX_BODY: usize = 64;

async fn one(raw: &[u8]) -> Result<Option<Request>, Malformed> {
    let mut reader = raw;
    read(&mut reader, MAX_BODY).await
}

fn request(head: &str, body: &str) -> Vec<u8> {
    format!("{head}\r\n\r\n{body}").into_bytes()
}

#[tokio::test]
async fn a_request_reads_its_method_path_and_body() {
    let got = one(&request(
        "POST /dispatch/region_info?sign=abc&token=t HTTP/1.1\r\nHost: x\r\nContent-Length: 5",
        "a=1&b",
    ))
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        got,
        Request {
            method: "POST".into(),
            path: "/dispatch/region_info".into(),
            body: b"a=1&b".to_vec(),
        },
        "the query string is never kept"
    );
    let get = one(b"GET / HTTP/1.0\nHost: x\n\n").await.unwrap().unwrap();
    assert_eq!(
        (get.method.as_str(), get.body.len()),
        ("GET", 0),
        "bare LF ends"
    );
}

#[tokio::test]
async fn requests_follow_one_another_on_a_connection() {
    let raw = [
        request("GET /a HTTP/1.1\r\nContent-Length: 2", "xy"),
        request("GET /b HTTP/1.1", ""),
    ]
    .concat();
    let mut reader = raw.as_slice();
    let a = read(&mut reader, MAX_BODY).await.unwrap().unwrap();
    let b = read(&mut reader, MAX_BODY).await.unwrap().unwrap();
    assert_eq!((a.path.as_str(), a.body.as_slice()), ("/a", &b"xy"[..]));
    assert_eq!(b.path, "/b");
    assert_eq!(read(&mut reader, MAX_BODY).await, Ok(None), "then the end");
}

#[tokio::test]
async fn a_connection_ending_before_a_request_is_no_request() {
    assert_eq!(one(b"").await, Ok(None));
}

#[tokio::test]
async fn lines_end_within_the_limit() {
    // MAX_LINE bytes with the line end.
    let fits = format!("GET /{} HTTP/1.1", "a".repeat(MAX_LINE - 16));
    assert_eq!(fits.len() + 2, MAX_LINE);
    assert!(one(&request(&fits, "")).await.unwrap().is_some());
    let over = format!("GET /{} HTTP/1.1", "a".repeat(MAX_LINE - 15));
    assert_eq!(one(&request(&over, "")).await, Err(Malformed));
    // A header line, and a line that never ends.
    let header = format!("GET / HTTP/1.1\r\nX: {}", "a".repeat(MAX_LINE));
    assert_eq!(one(&request(&header, "")).await, Err(Malformed));
    assert_eq!(one(&b"a".repeat(MAX_LINE * 4)).await, Err(Malformed));
    assert_eq!(one(b"GET / HTTP/1.1").await, Err(Malformed), "unended");
}

#[tokio::test]
async fn header_lines_count_repeats_too() {
    let headers = |n: usize, same: bool| {
        let lines: Vec<String> = (0..n)
            .map(|i| {
                if same {
                    "X: y".to_owned()
                } else {
                    format!("X-{i}: y")
                }
            })
            .collect();
        request(&format!("GET / HTTP/1.1\r\n{}", lines.join("\r\n")), "")
    };
    for same in [false, true] {
        assert!(
            one(&headers(MAX_HEADERS, same)).await.unwrap().is_some(),
            "{same}"
        );
        assert_eq!(
            one(&headers(MAX_HEADERS + 1, same)).await,
            Err(Malformed),
            "{same}"
        );
    }
}

#[tokio::test]
async fn a_body_comes_by_one_content_length_within_the_limit() {
    let at = |n: usize| {
        request(
            &format!("POST / HTTP/1.1\r\nContent-Length: {n}"),
            &"b".repeat(n),
        )
    };
    assert_eq!(
        one(&at(MAX_BODY)).await.unwrap().unwrap().body.len(),
        MAX_BODY
    );
    assert_eq!(one(&at(MAX_BODY + 1)).await, Err(Malformed));
    for head in [
        "POST / HTTP/1.1\r\nContent-Length: 1\r\ncontent-length: 1",
        "POST / HTTP/1.1\r\nContent-Length: -1",
        "POST / HTTP/1.1\r\nContent-Length: x",
        "POST / HTTP/1.1\r\nTransfer-Encoding: chunked",
        "POST / HTTP/1.1\r\ntransfer-encoding: identity",
    ] {
        assert_eq!(one(&request(head, "b")).await, Err(Malformed), "{head}");
    }
    // A body shorter than it says.
    assert_eq!(
        one(&request("POST / HTTP/1.1\r\nContent-Length: 9", "short")).await,
        Err(Malformed)
    );
}

#[tokio::test]
async fn only_well_formed_request_lines_and_headers() {
    for raw in [
        &request("GET /", "")[..],
        &request("GET / HTTP/1.1 extra", ""),
        &request("GET / HTTP/2", ""),
        &request(" / HTTP/1.1", ""),
        &request("GET / HTTP/1.1\r\nno colon", ""),
        b"GET / HTTP/1.1\r\nX: \xff\xfe\r\n\r\n",
        b"GET / HTTP/1.1\r\n", // Headers never end
    ] {
        assert_eq!(
            one(raw).await,
            Err(Malformed),
            "{}",
            String::from_utf8_lossy(raw)
        );
    }
}
