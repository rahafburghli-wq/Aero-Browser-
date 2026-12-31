use url::Url;

/// Turn the address-bar text into a navigable URL.
/// Plain words become a DuckDuckGo search; hostnames use HTTPS by default.
pub fn resolve_address(input: &str) -> Result<Url, url::ParseError> {
    let value = input.trim();

    if value.is_empty() {
        return Url::parse("https://duckduckgo.com/");
    }

    if value.contains("://") {
        return Url::parse(value);
    }

    if value.contains(' ') || !value.contains('.') {
        let query = url::form_urlencoded::byte_serialize(value.as_bytes()).collect::<String>();
        return Url::parse(&format!("https://duckduckgo.com/?q={query}"));
    }

    Url::parse(&format!("https://{value}"))
}

#[cfg(test)]
mod tests {
    use super::resolve_address;

    #[test]
    fn bare_host_uses_https() {
        assert_eq!(
            resolve_address("example.com").unwrap().as_str(),
            "https://example.com/"
        );
    }

    #[test]
    fn words_become_a_search() {
        let url = resolve_address("rust browser").unwrap();
        assert_eq!(url.host_str(), Some("duckduckgo.com"));
        assert!(url.query().unwrap().contains("rust"));
    }

    #[test]
    fn explicit_scheme_is_preserved() {
        assert_eq!(
            resolve_address("https://example.com/path").unwrap().path(),
            "/path"
        );
    }
}
