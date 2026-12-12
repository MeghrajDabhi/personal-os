use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::mpsc;

use personalos_agent::{complete, ChatRequest, ProviderConfig, ProviderKind, SecretString};

/// Minimal HTTP/1.1 server that captures one request and answers with a fixed
/// JSON body. This lets the wire format be tested without any network access or
/// real API key.
fn mock_server(body: &'static str, status: &'static str) -> (String, mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = mpsc::channel();

    std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 2048];
            let mut header_end = None;
            while header_end.is_none() {
                match stream.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        buf.extend_from_slice(&chunk[..n]);
                        if let Some(pos) = find(&buf, b"\r\n\r\n") {
                            header_end = Some(pos + 4);
                        }
                    }
                }
            }
            let content_length = header_end
                .map(|_| {
                    let head = String::from_utf8_lossy(&buf[..header_end.unwrap()]).to_lowercase();
                    head.lines()
                        .find_map(|line| line.strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse::<usize>().ok())
                        .unwrap_or(0)
                })
                .unwrap_or(0);
            let expected = header_end.unwrap_or(buf.len()) + content_length;
            while buf.len() < expected {
                match stream.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => buf.extend_from_slice(&chunk[..n]),
                }
            }
            let _ = tx.send(String::from_utf8_lossy(&buf).to_string());

            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
        }
    });

    (format!("http://127.0.0.1:{port}/v1"), rx)
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn provider(kind: ProviderKind, endpoint: String) -> ProviderConfig {
    ProviderConfig {
        id: "test".into(),
        name: "Test".into(),
        kind,
        endpoint,
        model: "demo-model".into(),
    }
}

#[test]
fn openai_compatible_request_and_response() {
    let (endpoint, captured) = mock_server(
        r#"{"choices":[{"message":{"content":"hello from provider"}}]}"#,
        "200 OK",
    );
    let key = SecretString::new("sk-secret-value-123");
    let text = complete(
        &provider(ProviderKind::OpenAiCompatible, endpoint),
        &key,
        &ChatRequest::new("be brief", "hello"),
    )
    .unwrap();
    assert_eq!(text, "hello from provider");

    let request = captured.recv().unwrap();
    assert!(request.contains("POST /v1/chat/completions"));
    assert!(request.contains("Authorization: Bearer sk-secret-value-123"));
    assert!(request.contains("\"model\":\"demo-model\""));
    assert!(request.contains("\"role\":\"system\""));
}

#[test]
fn anthropic_request_uses_x_api_key_and_top_level_system() {
    let (endpoint, captured) = mock_server(
        r#"{"content":[{"type":"text","text":"hi there"}]}"#,
        "200 OK",
    );
    let key = SecretString::new("sk-ant-999");
    let text = complete(
        &provider(ProviderKind::Anthropic, endpoint),
        &key,
        &ChatRequest::new("be brief", "hello"),
    )
    .unwrap();
    assert_eq!(text, "hi there");

    let request = captured.recv().unwrap();
    assert!(request.contains("POST /v1/messages"));
    assert!(request.contains("x-api-key: sk-ant-999"));
    assert!(request.contains("anthropic-version"));
    assert!(request.contains("\"system\":\"be brief\""));
}

#[test]
fn provider_errors_do_not_leak_the_api_key() {
    let (endpoint, _captured) = mock_server(
        r#"{"error":"invalid key sk-secret-value-123"}"#,
        "401 Unauthorized",
    );
    let key = SecretString::new("sk-secret-value-123");
    let error = complete(
        &provider(ProviderKind::OpenAiCompatible, endpoint),
        &key,
        &ChatRequest::new("s", "u"),
    )
    .unwrap_err();
    let text = format!("{error}");
    assert!(!text.contains("sk-secret-value-123"), "{text}");
    assert!(text.contains("401"), "{text}");
}

#[test]
fn unreachable_endpoint_fails_cleanly() {
    let key = SecretString::new("k");
    let cfg = provider(
        ProviderKind::OpenAiCompatible,
        "http://127.0.0.1:9/v1".to_string(),
    );
    let error = complete(&cfg, &key, &ChatRequest::new("s", "u")).unwrap_err();
    assert!(format!("{error}").contains("network error"), "{error}");
}
