use std::sync::Arc;

use research::{ResearchClient, ResearchError, TransportFuture, TransportResponse, WebTransport};

/// In-memory [`WebTransport`] fixture returning deterministic DuckDuckGo HTML,
/// Instant Answer JSON, Wikipedia JSON, and article HTML responses.
struct MockWebTransport;

impl MockWebTransport {
    fn ok(url: &str, content_type: &str, body: impl Into<Vec<u8>>) -> TransportResponse {
        TransportResponse {
            status: 200,
            final_url: url.to_string(),
            content_type: content_type.to_string(),
            body: body.into(),
        }
    }
}

impl WebTransport for MockWebTransport {
    fn get<'a>(
        &'a self,
        url: &'a str,
        _accept: Option<&'a str>,
        _max_bytes: Option<usize>,
    ) -> TransportFuture<'a, Result<TransportResponse, ResearchError>> {
        let url = url.to_string();
        Box::pin(async move {
            if url.starts_with("https://html.duckduckgo.com/html/") {
                if url.contains("challenge") {
                    return Ok(Self::ok(
                        &url,
                        "text/html",
                        r#"<html><body><div class="anomaly-modal">Unfortunately, bots use DuckDuckGo too.</div></body></html>"#,
                    ));
                }
                return Ok(Self::ok(
                    &url,
                    "text/html",
                    r#"<html><body>
                    <div class="result">
                      <a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Farticle">Rust &amp; Cargo Guide</a>
                      <a class="result__snippet">Learn <b>Rust</b> memory safety and Cargo workflows.</a>
                    </div>
                    </body></html>"#,
                ));
            }

            if url.starts_with("https://api.duckduckgo.com/") {
                let payload = if url.contains("wiki-only") {
                    serde_json::json!({
                        "Heading": "",
                        "AbstractText": "",
                        "AbstractURL": "",
                        "Results": [],
                        "RelatedTopics": []
                    })
                } else {
                    serde_json::json!({
                        "Heading": "Rust (programming language)",
                        "AbstractText": "Rust is a systems programming language focused on safety.",
                        "AbstractSource": "Wikipedia",
                        "AbstractURL": "https://en.wikipedia.org/wiki/Rust",
                        "Results": [],
                        "RelatedTopics": []
                    })
                };
                return Ok(Self::ok(
                    &url,
                    "application/json",
                    serde_json::to_vec(&payload).unwrap(),
                ));
            }

            if url.starts_with("https://en.wikipedia.org/w/api.php") {
                let payload = serde_json::json!({
                    "query": {
                        "search": [
                            {
                                "title": "Rust Language",
                                "snippet": "<span class=\"searchmatch\">Rust</span> is fast and memory-safe."
                            }
                        ]
                    }
                });
                return Ok(Self::ok(
                    &url,
                    "application/json",
                    serde_json::to_vec(&payload).unwrap(),
                ));
            }

            if url == "https://example.com/article" {
                return Ok(Self::ok(
                    &url,
                    "text/html; charset=utf-8",
                    r#"<!doctype html>
                    <html>
                      <head>
                        <title>Rust &amp; Safety</title>
                        <style>body { color: red; }</style>
                        <script>console.log("hidden");</script>
                      </head>
                      <body>
                        <nav>Skip nav</nav>
                        <main>
                          <h1>Rust Overview</h1>
                          <p>Rust prevents data races at compile time.</p>
                          <p>Cargo manages builds &amp; dependencies.</p>
                        </main>
                        <footer>Copyright 2026</footer>
                      </body>
                    </html>"#,
                ));
            }

            if url == "https://example.com/redirect-private" {
                return Ok(TransportResponse {
                    status: 200,
                    final_url: "http://127.0.0.1:8080/internal".to_string(),
                    content_type: "text/html".to_string(),
                    body: b"<p>secret</p>".to_vec(),
                });
            }

            Err(ResearchError::Network(format!("unexpected URL `{url}`")))
        })
    }
}

#[tokio::test]
async fn search_parses_duckduckgo_html_and_unwraps_uddg_redirect() {
    let client = ResearchClient::with_transport(Arc::new(MockWebTransport));

    let results = client.search("rust guide", 5).await.unwrap();
    assert!(!results.is_empty());
    assert_eq!(results[0].title, "Rust & Cargo Guide");
    assert_eq!(results[0].url, "https://example.com/article");
    assert!(results[0].snippet.contains("Learn Rust memory safety"));
}

#[tokio::test]
async fn search_falls_back_to_instant_answer_and_wikipedia_on_ddg_challenge() {
    let client = ResearchClient::with_transport(Arc::new(MockWebTransport));

    let results = client.search("challenge rust", 3).await.unwrap();
    assert!(
        results
            .iter()
            .any(|r| r.title == "Rust (programming language)")
    );
    assert!(results.iter().any(|r| r.title == "Rust Language"));

    let wiki_only = client.search("challenge wiki-only", 3).await.unwrap();
    assert_eq!(wiki_only.len(), 1);
    assert_eq!(wiki_only[0].title, "Rust Language");
    assert_eq!(
        wiki_only[0].url,
        "https://en.wikipedia.org/wiki/Rust_Language"
    );
}

#[tokio::test]
async fn fetch_page_extracts_clean_text_and_blocks_private_hosts_unconditionally() {
    let client = ResearchClient::with_transport(Arc::new(MockWebTransport));

    // Must block localhost, loopback IPs, private redirects, and non-HTTP schemes unconditionally.
    let loopback = client.fetch_page("http://127.0.0.1:8080/article").await;
    assert!(matches!(loopback, Err(ResearchError::BlockedUrl(_))));
    let localhost = client.fetch_page("http://localhost/secret").await;
    assert!(matches!(localhost, Err(ResearchError::BlockedUrl(_))));
    let file_err = client.fetch_page("file:///etc/passwd").await;
    assert!(matches!(file_err, Err(ResearchError::BlockedUrl(_))));
    let redirect_err = client
        .fetch_page("https://example.com/redirect-private")
        .await;
    assert!(matches!(redirect_err, Err(ResearchError::BlockedUrl(_))));

    // Public HTTPS article extracts clean text without scripts, nav, or footer.
    let page = client
        .fetch_page("https://example.com/article")
        .await
        .unwrap();
    assert_eq!(page.title, "Rust & Safety");
    assert!(
        page.text
            .contains("Rust prevents data races at compile time.")
    );
    assert!(page.text.contains("Cargo manages builds & dependencies."));
    assert!(!page.text.contains("console.log"));
    assert!(!page.text.contains("Skip nav"));
    assert!(!page.text.contains("Copyright 2026"));
}
