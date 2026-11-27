//! Integration tests for the HTMX example endpoints.

use crate::tests::{AnonymousUser, RequestHelper, TestApp};

async fn post_count(anon: &AnonymousUser, path: &str, count: i32) -> String {
    let mut request = anon.request_builder(http::Method::POST, path);
    request.headers_mut().insert(
        http::header::CONTENT_TYPE,
        http::HeaderValue::from_static("application/x-www-form-urlencoded"),
    );
    *request.body_mut() = axum::body::Body::from(format!("count={count}"));

    let response = anon.run::<()>(request).await;
    response.assert_status(http::StatusCode::OK);
    response.into_string().await
}

#[tokio::test]
async fn counter_increment_saturates_at_i32_max() {
    let app = TestApp::new().await;
    let anon = AnonymousUser::new(app);

    let body = post_count(&anon, "/examples/counter/increment", i32::MAX).await;
    assert!(body.contains("value=\"2147483647\""), "body: {body}");
}

#[tokio::test]
async fn counter_decrement_saturates_at_i32_min() {
    let app = TestApp::new().await;
    let anon = AnonymousUser::new(app);

    let body = post_count(&anon, "/examples/counter/decrement", i32::MIN).await;
    assert!(body.contains("value=\"-2147483648\""), "body: {body}");
}
