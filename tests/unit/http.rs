use bugfield::net::http::parse_form;

#[test]
fn forms_decode() {
    let pairs = |v: &[(&str, &str)]| {
        v.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        parse_form("name=some+player&x=%41%7a&e="),
        pairs(&[("name", "some player"), ("x", "Az"), ("e", "")])
    );
    assert_eq!(parse_form("bad=%4"), pairs(&[("bad", "%4")]));
    assert_eq!(
        parse_form("u=%E3%81%82%"),
        pairs(&[("u", "あ%")]),
        "utf-8 and a trailing %"
    );
}
