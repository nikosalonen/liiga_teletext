//! HTTP client creation and configuration utilities

use reqwest::Client;
use std::time::Duration;

/// Creates a properly configured HTTP client with connection pooling and timeout handling.
/// This follows the coding guidelines for HTTP client usage with proper timeout handling,
/// connection pooling, and HTTP/2 multiplexing when available.
///
/// # Returns
/// * `Result<Client, reqwest::Error>` - A configured reqwest HTTP client or error
///
/// # Features
/// * Configurable timeout for requests (default: 30 seconds, configurable via config/env)
/// * Connection pooling with centralized pool size configuration
/// * HTTP/2 multiplexing when available
/// * Gzip responses, asked for and decoded by reqwest (the `gzip` crate feature)
/// * Automatic retry logic for transient failures (implemented in fetch function)
pub fn create_http_client_with_timeout(timeout_seconds: u64) -> Result<Client, reqwest::Error> {
    Client::builder()
        .connect_timeout(Duration::from_secs(
            crate::constants::DEFAULT_HTTP_CONNECT_TIMEOUT_SECONDS,
        ))
        .timeout(Duration::from_secs(timeout_seconds))
        .pool_max_idle_per_host(crate::constants::HTTP_POOL_MAX_IDLE_PER_HOST)
        .build()
}

/// Creates an HTTP client for testing with default timeout
#[cfg(test)]
pub fn create_test_http_client() -> Client {
    create_http_client_with_timeout(crate::constants::DEFAULT_HTTP_TIMEOUT_SECONDS)
        .expect("Failed to create test HTTP client")
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::header_regex;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// `{"games":[]}` compressed with gzip.
    const GZIPPED_BODY: &[u8] = &[
        0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xff, 0xab, 0x56, 0x4a, 0x4f, 0xcc,
        0x4d, 0x2d, 0x56, 0xb2, 0x8a, 0x8e, 0xad, 0x05, 0x00, 0x42, 0x7d, 0xd7, 0xf2, 0x0c, 0x00,
        0x00, 0x00,
    ];

    #[tokio::test]
    async fn asks_for_gzip_and_decodes_the_response() {
        let server = MockServer::start().await;
        Mock::given(header_regex("accept-encoding", "gzip"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-encoding", "gzip")
                    .set_body_raw(GZIPPED_BODY, "application/json"),
            )
            .mount(&server)
            .await;

        let response = create_test_http_client()
            .get(server.uri())
            .send()
            .await
            .unwrap();

        assert_eq!(response.status(), 200, "the request did not ask for gzip");
        assert_eq!(response.text().await.unwrap(), r#"{"games":[]}"#);
    }
}
