//! OAuth authentication integration tests
//!
//! Adapted from crates.io's authentication tests to verify that the OAuth
//! sign-in flow works correctly. Tests exercise whichever providers were
//! compiled in at generation time (`oauth_*` template options) via the first
//! configured provider — every provider shares the same generic handlers.

use crate::config::OAuthProviderConfig;
use crate::oauth::{OAuthProfile, OAuthProviderSpec};
use crate::tests::log_capture::LogCapture;
use crate::tests::{AnonymousUser, CookieUser, RequestHelper, TestApp};
use crate::Env;
use http::StatusCode;

/// Returns the first configured OAuth provider, if any were compiled in.
/// Tests using this helper return early on renders with no providers.
fn test_provider(app: &TestApp) -> Option<&OAuthProviderConfig> {
    app.config.oauth_providers.first()
}

fn authorize_uri(slug: &str) -> String {
    format!("/api/v1/auth/{slug}/authorize")
}

fn callback_uri(slug: &str, query: &str) -> String {
    format!("/api/v1/auth/{slug}/callback{query}")
}

fn parse_fake_profile(body: &serde_json::Value) -> Option<OAuthProfile> {
    Some(OAuthProfile {
        provider_user_id: body.get("id")?.as_str()?.to_owned(),
        login: body.get("login")?.as_str()?.to_owned(),
        name: body
            .get("name")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        email: body
            .get("email")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        avatar_url: body
            .get("avatar_url")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
    })
}

/// Start a loopback OAuth provider and return its test-only static spec.
/// Production provider specs are static; leaking one tiny spec in the test
/// process is the smallest injection point and avoids redesigning that config.
async fn start_fake_oauth_provider() -> &'static OAuthProviderSpec {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("failed to bind fake OAuth provider");
    let addr = listener.local_addr().unwrap();
    let base_url = format!("http://{addr}");

    let provider = axum::Router::new()
        .route(
            "/token",
            axum::routing::post(|| async {
                axum::Json(serde_json::json!({
                    "access_token": "fake-access-token",
                    "token_type": "Bearer",
                    "expires_in": 3600
                }))
            }),
        )
        .route(
            "/userinfo",
            axum::routing::get(|| async {
                axum::Json(serde_json::json!({
                    "id": "fake-provider-user-1",
                    "login": "fake_oauth_user",
                    "name": "Fake OAuth User",
                    "email": "fake@example.com",
                    "avatar_url": "https://example.com/avatar.png"
                }))
            }),
        );
    tokio::spawn(async move {
        axum::serve(listener, provider).await.unwrap();
    });

    let leak = |value: String| -> &'static str { Box::leak(value.into_boxed_str()) };
    Box::leak(Box::new(OAuthProviderSpec {
        slug: "fake",
        display_name: "Fake OAuth",
        authorize_url: leak(format!("{base_url}/authorize")),
        token_url: leak(format!("{base_url}/token")),
        userinfo_url: leak(format!("{base_url}/userinfo")),
        scopes: &[],
        client_id_env: "FAKE_CLIENT_ID",
        client_secret_env: "FAKE_CLIENT_SECRET",
        redirect_uri_env: "FAKE_REDIRECT_URI",
        parse_profile: parse_fake_profile,
    }))
}

fn session_data_from_set_cookie(
    app: &TestApp,
    set_cookie: &str,
) -> std::collections::HashMap<String, String> {
    use cookie::{Cookie, CookieJar};

    let cookie_str = urlencoding::decode(set_cookie).unwrap().into_owned();
    let cookie = Cookie::parse(cookie_str).unwrap();
    let mut jar = CookieJar::new();
    jar.add_original(Cookie::new(
        cookie.name().to_string(),
        cookie.value().to_string(),
    ));
    let verified = jar
        .private(&app.state.session_key)
        .get(crate::middleware::session::COOKIE_NAME)
        .expect("response should contain a valid private session cookie");
    crate::middleware::session::decode(verified)
}

#[tokio::test]
async fn oauth_authorize_drops_overlong_redirect_but_keeps_handshake() {
    let app = TestApp::new().await;
    let Some(slug) = test_provider(&app).map(|p| p.spec.slug) else {
        return;
    };
    let anon = AnonymousUser::new(app);
    let too_long_redirect = format!("/{}", "a".repeat(1024));

    let response = anon
        .get::<()>(&format!(
            "{}?redirect_to={}",
            authorize_uri(slug),
            too_long_redirect
        ))
        .await;
    response.assert_status(StatusCode::SEE_OTHER);

    let set_cookie = response
        .headers()
        .get("set-cookie")
        .and_then(|h| h.to_str().ok())
        .expect("No Set-Cookie header from authorize");
    assert!(
        set_cookie.len() < 4096,
        "session cookie exceeds the usual browser budget: {} bytes",
        set_cookie.len()
    );
    let session = session_data_from_set_cookie(anon.app(), set_cookie);
    assert!(session.contains_key("oauth_state"));
    assert!(session.contains_key("oauth_pkce_verifier"));
    assert!(!session.contains_key("redirect_to"));
}

#[tokio::test]
async fn new_oauth_attempt_clears_stale_redirect() {
    let app = TestApp::new().await;
    let Some(slug) = test_provider(&app).map(|p| p.spec.slug) else {
        return;
    };
    let anon = AnonymousUser::new(app);

    let first = anon
        .get::<()>(&format!("{}?redirect_to=/dashboard", authorize_uri(slug)))
        .await;
    first.assert_status(StatusCode::SEE_OTHER);
    let first_cookie = first
        .headers()
        .get("set-cookie")
        .and_then(|h| h.to_str().ok())
        .expect("No Set-Cookie header from first authorize");
    let first_session = session_data_from_set_cookie(anon.app(), first_cookie);
    assert_eq!(
        first_session.get("redirect_to").map(String::as_str),
        Some("/dashboard")
    );
    anon.update_session_cookie(first_cookie.to_string());

    let second = anon.get::<()>(&authorize_uri(slug)).await;
    second.assert_status(StatusCode::SEE_OTHER);
    let second_cookie = second
        .headers()
        .get("set-cookie")
        .and_then(|h| h.to_str().ok())
        .expect("No Set-Cookie header from second authorize");
    let second_session = session_data_from_set_cookie(anon.app(), second_cookie);
    assert!(second_session.contains_key("oauth_state"));
    assert!(!second_session.contains_key("redirect_to"));
}

#[tokio::test]
async fn failed_oauth_callback_does_not_log_query_values() {
    let app = TestApp::new().await;
    let Some(slug) = test_provider(&app).map(|p| p.spec.slug) else {
        return;
    };
    let capture = LogCapture {
        buffer: Default::default(),
    };
    let buffer = capture.buffer.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(capture)
        .with_ansi(false)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let anon = AnonymousUser::new(app);
    let response = anon
        .get::<serde_json::Value>(&callback_uri(
            slug,
            "?code=secret_code_probe&state=secret_state_probe",
        ))
        .await;
    response.assert_status(StatusCode::BAD_REQUEST);

    let logs = String::from_utf8(buffer.lock().unwrap().clone()).unwrap();
    assert!(
        logs.contains("Client error response"),
        "log capture saw no error-handler output: {logs}"
    );
    assert!(!logs.contains("secret_code_probe"), "logs: {logs}");
    assert!(!logs.contains("secret_state_probe"), "logs: {logs}");
}

#[tokio::test]
async fn oauth_head_requests_return_405_without_handshake_side_effects() {
    let app = TestApp::new().await;
    let anon = AnonymousUser::new(app);

    for path in [
        "/api/v1/auth/test/authorize",
        "/api/v1/auth/test/callback?code=test_code&state=test_state",
    ] {
        let response = anon.head::<()>(path).await;
        response.assert_status(StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(
            response
                .headers()
                .get("allow")
                .and_then(|h| h.to_str().ok()),
            Some("GET")
        );
        assert!(
            response.headers().get("set-cookie").is_none(),
            "HEAD {path} must not mutate the session"
        );
    }
}

#[tokio::test]
async fn oauth_authorize_redirects_to_provider() {
    let app = TestApp::new().await;
    let Some(provider) = test_provider(&app).map(|p| (p.spec.slug, p.spec.authorize_url)) else {
        return;
    };
    let (slug, authorize_url) = provider;
    let anon = AnonymousUser::new(app);

    let response = anon
        .get::<()>(&format!("{}?redirect_to=/dashboard", authorize_uri(slug)))
        .await;

    response.assert_status(StatusCode::SEE_OTHER);

    let location = response
        .headers()
        .get("location")
        .unwrap()
        .to_str()
        .unwrap();
    assert!(location.starts_with(authorize_url));
    assert!(location.contains(&format!("client_id=test_{slug}_client_id")));
}

#[tokio::test]
async fn oauth_authorize_without_redirect_to_uses_default() {
    let app = TestApp::new().await;
    let Some(provider) = test_provider(&app).map(|p| (p.spec.slug, p.spec.authorize_url)) else {
        return;
    };
    let (slug, authorize_url) = provider;
    let anon = AnonymousUser::new(app);

    let response = anon.get::<()>(&authorize_uri(slug)).await;

    response.assert_status(StatusCode::SEE_OTHER);

    let location = response
        .headers()
        .get("location")
        .unwrap()
        .to_str()
        .unwrap();
    assert!(location.starts_with(authorize_url));
}

#[tokio::test]
async fn oauth_authorize_unknown_provider_returns_error() {
    let app = TestApp::new().await;
    let anon = AnonymousUser::new(app);

    let response = anon.get::<()>("/api/v1/auth/nosuch/authorize").await;

    response.assert_status(StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn oauth_callback_unknown_provider_returns_error() {
    let app = TestApp::new().await;
    let anon = AnonymousUser::new(app);

    let response = anon
        .get::<()>("/api/v1/auth/nosuch/callback?code=test&state=test")
        .await;

    response.assert_status(StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn oauth_callback_without_state_returns_error() {
    let app = TestApp::new().await;
    let Some(slug) = test_provider(&app).map(|p| p.spec.slug) else {
        return;
    };
    let anon = AnonymousUser::new(app);

    let response = anon.get::<()>(&callback_uri(slug, "?code=test_code")).await;

    response.assert_status(StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn oauth_callback_without_code_returns_error() {
    let app = TestApp::new().await;
    let Some(slug) = test_provider(&app).map(|p| p.spec.slug) else {
        return;
    };
    let anon = AnonymousUser::new(app);

    let response = anon
        .get::<serde_json::Value>(&callback_uri(slug, "?state=test_state"))
        .await;

    response.assert_status(StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn oauth_callback_with_error_param_returns_controlled_response() {
    let app = TestApp::new().await;
    let Some(provider) = test_provider(&app).map(|p| (p.spec.slug, p.spec.display_name)) else {
        return;
    };
    let (slug, display_name) = provider;
    let anon = AnonymousUser::new(app);

    // Providers redirect here without code/state when the user declines
    // authorization: ?error=access_denied&error_description=...
    let response = anon
        .get::<serde_json::Value>(&callback_uri(
            slug,
            "?error=access_denied&error_description=denied",
        ))
        .await;

    response.assert_status(StatusCode::BAD_REQUEST);

    let body = response.into_string().await;
    assert!(
        body.contains(&format!("{display_name} authorization was declined")),
        "Expected friendly 'declined' message but got: {body}"
    );
}

#[tokio::test]
async fn oauth_callback_with_invalid_state_returns_error() {
    let app = TestApp::new().await;
    let Some(slug) = test_provider(&app).map(|p| p.spec.slug) else {
        return;
    };
    let anon = AnonymousUser::new(app);

    // Call authorize to set up a session with a valid OAuth state
    let auth_response = anon.get::<()>(&authorize_uri(slug)).await;
    auth_response.assert_status(StatusCode::SEE_OTHER);

    // Store the session cookie
    let set_cookie = auth_response
        .headers()
        .get("set-cookie")
        .and_then(|h| h.to_str().ok())
        .expect("No Set-Cookie header from authorize");
    anon.update_session_cookie(set_cookie.to_string());

    // Call callback with a state that doesn't match the one stored in session
    let response = anon
        .get::<()>(&callback_uri(slug, "?code=test_code&state=wrong_state"))
        .await;

    response.assert_status(StatusCode::BAD_REQUEST);

    let body = response.into_string().await;
    assert!(
        body.contains("Invalid OAuth state"),
        "Expected 'Invalid OAuth state' but got: {}",
        body
    );
}

/// A state issued while starting a flow on one provider must not complete a
/// callback on another provider — the session records which provider the
/// state belongs to.
#[tokio::test]
async fn oauth_callback_rejects_provider_mismatch() {
    let app = TestApp::new().await;
    let mut providers = app.config.oauth_providers.iter();
    let (Some(first), Some(second)) = (providers.next(), providers.next()) else {
        // Needs two compiled-in providers; nothing to test otherwise.
        return;
    };
    let (first_slug, second_slug) = (first.spec.slug, second.spec.slug);
    let anon = AnonymousUser::new(app);

    let auth_response = anon.get::<()>(&authorize_uri(first_slug)).await;
    auth_response.assert_status(StatusCode::SEE_OTHER);

    let set_cookie = auth_response
        .headers()
        .get("set-cookie")
        .and_then(|h| h.to_str().ok())
        .expect("No Set-Cookie header from authorize");
    anon.update_session_cookie(set_cookie.to_string());

    // Replay the first provider's flow against the second provider's
    // callback endpoint.
    let response = anon
        .get::<()>(&callback_uri(second_slug, "?code=test_code&state=whatever"))
        .await;

    response.assert_status(StatusCode::BAD_REQUEST);

    let body = response.into_string().await;
    assert!(
        body.contains("provider mismatch"),
        "Expected 'provider mismatch' but got: {}",
        body
    );
}

#[tokio::test]
async fn oauth_successful_roundtrip_authenticates_session() {
    let spec = start_fake_oauth_provider().await;
    let mut config = TestApp::test_config();
    let redirect_uri = format!(
        "{}/api/v1/auth/{}/callback",
        config.public_base_url, spec.slug
    );
    config.oauth_providers = vec![OAuthProviderConfig {
        spec,
        client_id: "fake-client-id".to_string(),
        client_secret: secrecy::SecretString::from("fake-client-secret"),
        redirect_uri,
    }];
    let app = TestApp::with_config(config).await;
    let anon = AnonymousUser::new(app);

    let authorize_response = anon.get::<()>(&authorize_uri(spec.slug)).await;
    authorize_response.assert_status(StatusCode::SEE_OTHER);
    let location = authorize_response
        .headers()
        .get("location")
        .and_then(|h| h.to_str().ok())
        .expect("authorize should redirect to the fake provider");
    let provider_url = url::Url::parse(location).expect("invalid authorize redirect");
    let state = provider_url
        .query_pairs()
        .find(|(key, _)| key == "state")
        .map(|(_, value)| value.into_owned())
        .expect("authorize redirect should carry OAuth state");
    let authorize_cookie = authorize_response
        .headers()
        .get("set-cookie")
        .and_then(|h| h.to_str().ok())
        .expect("authorize should set the OAuth session cookie");
    anon.update_session_cookie(authorize_cookie.to_string());

    let callback_query = format!("?code=fake-code&state={}", urlencoding::encode(&state));
    let callback_response = anon
        .get::<()>(&callback_uri(spec.slug, &callback_query))
        .await;
    callback_response.assert_status(StatusCode::SEE_OTHER);
    let callback_cookie = callback_response
        .headers()
        .get("set-cookie")
        .and_then(|h| h.to_str().ok())
        .expect("callback should update the authenticated session cookie");
    anon.update_session_cookie(callback_cookie.to_string());

    let (provider, provider_user_id, login): (String, String, String) = sqlx::query_as(
        "SELECT provider, provider_user_id, login FROM users WHERE provider = 'fake'",
    )
    .fetch_one(anon.app().db().pool())
    .await
    .expect("callback should create the fake OAuth user");
    assert_eq!(provider, "fake");
    assert_eq!(provider_user_id, "fake-provider-user-1");
    assert_eq!(login, "fake_oauth_user");

    let response = anon.get::<serde_json::Value>("/api/v1/tokens").await;
    response.assert_status(StatusCode::OK);
}

#[tokio::test]
async fn login_page_lists_configured_providers() {
    let app = TestApp::new().await;
    let anon = AnonymousUser::new(app);

    let response = anon.get::<()>("/login").await;
    response.assert_status(StatusCode::OK);

    let body = response.into_string().await;
    // Every compiled-in provider has credentials in test config, so each one
    // renders a sign-in link.
    for spec in crate::oauth::provider_specs() {
        assert!(
            body.contains(&format!("/api/v1/auth/{}/authorize", spec.slug)),
            "Expected sign-in link for {} in login page",
            spec.slug
        );
    }
}

#[tokio::test]
async fn logout_clears_session() {
    let app = TestApp::new().await;
    let db = app.db().pool();
    let user = app
        .user_builder("logout_user")
        .build(db)
        .await
        .expect("Failed to create user");

    let session_key = app.state.session_key.clone();
    let cookie_user = CookieUser::new(app, user.id, session_key);
    let csrf_token = cookie_user.init_csrf().await;

    let headers = cookie_user.headers_with_csrf(&csrf_token);

    let response = cookie_user
        .post_with_headers::<serde_json::Value>("/api/v1/auth/logout", &[] as &[u8], headers)
        .await;

    response.assert_status(StatusCode::OK);

    let set_cookie = response.headers().get("set-cookie");
    assert!(set_cookie.is_some());

    let json = response.into_json::<serde_json::Value>().await;
    insta::assert_json_snapshot!(json, @r###"
    {
      "success": true
    }
    "###);
}

#[tokio::test]
async fn session_middleware_adds_session_extension() {
    let app = TestApp::new().await;
    let anon = AnonymousUser::new(app);

    let response = anon.get::<()>("/health").await;

    response.assert_status(StatusCode::OK);
}

#[tokio::test]
async fn protected_route_requires_session() {
    let app = TestApp::new().await;
    let anon = AnonymousUser::new(app);

    // Try to access a protected route without session
    let response = anon
        .post::<serde_json::Value>("/api/v1/tokens", &[] as &[u8])
        .await;

    // Should return 401 or 403 since no session exists
    response.assert_status(StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn session_persists_across_requests() {
    let app = TestApp::new().await;
    let Some(slug) = test_provider(&app).map(|p| p.spec.slug) else {
        return;
    };
    let anon = AnonymousUser::new(app);

    // First request to authorize
    let auth_response = anon.get::<()>(&authorize_uri(slug)).await;
    auth_response.assert_status(StatusCode::SEE_OTHER);

    // Extract and store the session cookie
    let set_cookie = auth_response
        .headers()
        .get("set-cookie")
        .and_then(|h| h.to_str().ok())
        .expect("No Set-Cookie header");
    anon.update_session_cookie(set_cookie.to_string());

    // Second request should have the session cookie
    let response = anon
        .get::<()>(&callback_uri(slug, "?code=test&state=test"))
        .await;
    // Should get BAD_REQUEST because state doesn't match, but session should be present
    response.assert_status(StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn oauth_callback_rejects_malformed_code() {
    let app = TestApp::new().await;
    let Some(slug) = test_provider(&app).map(|p| p.spec.slug) else {
        return;
    };
    let anon = AnonymousUser::new(app);

    // Call authorize first to set up session
    let _ = anon.get::<()>(&authorize_uri(slug)).await;

    // Call callback with malformed code
    let response = anon
        .get::<()>(&callback_uri(slug, "?code=&state=test"))
        .await;

    response.assert_status(StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn forged_unsigned_session_cookie_is_rejected() {
    let app = TestApp::new().await;
    let anon = AnonymousUser::new(app);

    // Build session data map with a forged user_id
    let mut map = std::collections::HashMap::new();
    map.insert("user_id".to_string(), "1".to_string());

    // Encode the session data
    let encoded = crate::middleware::session::encode(&map);

    // Create an UNSIGNED cookie (no signature)
    let cookie = cookie::Cookie::build((crate::middleware::session::COOKIE_NAME, encoded))
        .path("/")
        .http_only(true)
        .same_site(cookie::SameSite::Lax)
        .max_age(cookie::time::Duration::days(90))
        .build();

    // Update the anonymous user with the forged unsigned cookie
    anon.update_session_cookie(cookie.to_string());

    // Try to access a protected route with the forged cookie
    let response = anon
        .post::<serde_json::Value>("/api/v1/tokens", &[] as &[u8])
        .await;

    // Should return 401 because the unsigned cookie is rejected
    response.assert_status(StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn session_cookie_has_required_security_flags_in_production() {
    let mut config = TestApp::test_config();
    config.base.env = Env::Production;
    // Production config sets this from SESSION_COOKIE_SECURE/default-true;
    // replicate it here since the test builds the config directly.
    config.session_cookie_secure = true;
    let app = TestApp::with_config(config).await;
    let Some(slug) = test_provider(&app).map(|p| p.spec.slug) else {
        return;
    };
    let anon = AnonymousUser::new(app);

    let response = anon.get::<()>(&authorize_uri(slug)).await;
    response.assert_status(StatusCode::SEE_OTHER);

    let set_cookie = response
        .headers()
        .get("set-cookie")
        .and_then(|h| h.to_str().ok())
        .expect("No Set-Cookie header");
    assert!(
        set_cookie.contains("HttpOnly"),
        "Expected HttpOnly: {set_cookie}"
    );
    assert!(
        set_cookie.contains("Secure"),
        "Expected Secure: {set_cookie}"
    );
    assert!(
        set_cookie.contains("SameSite=Lax"),
        "Expected SameSite=Lax: {set_cookie}"
    );
    assert!(
        set_cookie.contains("Max-Age=7776000"),
        "Expected Max-Age=7776000: {set_cookie}"
    );
}

#[tokio::test]
async fn session_cookie_omits_secure_in_development() {
    let mut config = TestApp::test_config();
    config.base.env = Env::Development;
    let app = TestApp::with_config(config).await;
    let Some(slug) = test_provider(&app).map(|p| p.spec.slug) else {
        return;
    };
    let anon = AnonymousUser::new(app);

    let response = anon.get::<()>(&authorize_uri(slug)).await;
    response.assert_status(StatusCode::SEE_OTHER);

    let set_cookie = response
        .headers()
        .get("set-cookie")
        .and_then(|h| h.to_str().ok())
        .expect("No Set-Cookie header");
    assert!(
        set_cookie.contains("HttpOnly"),
        "Expected HttpOnly: {set_cookie}"
    );
    assert!(
        !set_cookie.contains("Secure"),
        "Should not contain Secure in development: {set_cookie}"
    );
    assert!(
        set_cookie.contains("SameSite=Lax"),
        "Expected SameSite=Lax: {set_cookie}"
    );
    assert!(
        set_cookie.contains("Max-Age=7776000"),
        "Expected Max-Age=7776000: {set_cookie}"
    );
}
