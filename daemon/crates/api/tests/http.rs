//! End-to-end API tests through the real router and middleware.

use axum::{
    Router,
    body::Body,
    http::{HeaderMap, Method, Request, StatusCode, header},
};
use codeport_auth::{secretbox::SecretBox, totp};
use codeport_daemon::{AppState, LimitConfig, app, bootstrap, config::Config};
use codeport_store::{NewUser, Role, Store, now};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use std::collections::HashMap;
use tower::ServiceExt;

const ORIGIN: &str = "http://localhost:3000";
const PW: &str = "correct horse battery 7";

struct Env {
    state: AppState,
    router: Router,
}

async fn env_with(vars: &[(&str, &str)], limits: LimitConfig) -> Env {
    let map: HashMap<String, String> = vars
        .iter()
        .map(|(k, v)| ((*k).into(), (*v).into()))
        .collect();
    let config = Config::from_lookup(|k| map.get(k).cloned()).unwrap();
    let store = Store::open_in_memory().await.unwrap();
    let state = AppState::new(store, config, SecretBox::from_key(&[1; 32]), limits);
    Env {
        router: app(state.clone()),
        state,
    }
}

async fn env() -> Env {
    env_with(
        &[],
        LimitConfig {
            auth_per_minute: 1000,
            api_per_minute: 10_000,
        },
    )
    .await
}

impl Env {
    fn client(&self) -> Client {
        Client {
            router: self.router.clone(),
            cookie: None,
            origin: Some(ORIGIN.into()),
        }
    }

    async fn user(&self, name: &str, admin: bool) -> i64 {
        let hash = codeport_auth::password::hash(PW);
        self.state
            .store
            .create_user(&NewUser {
                username: name,
                display_name: name,
                password_hash: &hash,
                is_admin: admin,
                must_change_password: false,
            })
            .await
            .unwrap()
            .id
    }

    /// A signed-in client for a new user.
    async fn signed_in(&self, name: &str, admin: bool) -> (Client, i64) {
        let id = self.user(name, admin).await;
        let mut c = self.client();
        let (s, b, _) = c.login(name, PW).await;
        assert_eq!(s, StatusCode::OK, "{b}");
        (c, id)
    }
}

struct Client {
    router: Router,
    cookie: Option<String>,
    origin: Option<String>,
}

impl Client {
    async fn call(
        &mut self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value, HeaderMap) {
        let mut req = Request::builder().method(method).uri(path);
        req = req.header("x-forwarded-host", "localhost:3000");
        if let Some(o) = &self.origin {
            req = req.header(header::ORIGIN, o);
        }
        if let Some(c) = &self.cookie {
            req = req.header(header::COOKIE, c);
        }
        let req = match body {
            Some(b) => req
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(b.to_string())),
            None => req.body(Body::empty()),
        }
        .unwrap();
        let res = self.router.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let headers = res.headers().clone();
        for sc in headers.get_all(header::SET_COOKIE) {
            let pair = sc.to_str().unwrap().split(';').next().unwrap().to_owned();
            self.cookie = if pair.ends_with('=') {
                None
            } else {
                Some(pair)
            };
        }
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        let json = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, json, headers)
    }
    async fn get(&mut self, path: &str) -> (StatusCode, Value) {
        let (s, b, _) = self.call(Method::GET, path, None).await;
        (s, b)
    }
    async fn post(&mut self, path: &str, body: Value) -> (StatusCode, Value) {
        let (s, b, _) = self.call(Method::POST, path, Some(body)).await;
        (s, b)
    }
    async fn send(&mut self, method: Method, path: &str, body: Value) -> (StatusCode, Value) {
        let (s, b, _) = self.call(method, path, Some(body)).await;
        (s, b)
    }
    async fn login(&mut self, u: &str, p: &str) -> (StatusCode, Value, HeaderMap) {
        self.call(
            Method::POST,
            "/api/auth/login",
            Some(json!({"username": u, "password": p})),
        )
        .await
    }
}

#[tokio::test]
async fn health_and_api_basics() {
    let e = env().await;
    let mut c = e.client();
    assert_eq!(c.get("/healthz").await.0, StatusCode::OK);
    let (s, _, h) = c.call(Method::GET, "/readyz", None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert!(
        h.get("x-frame-options").is_none(),
        "probes are outside /api"
    );

    let (s, b, h) = c.call(Method::GET, "/api/nope", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert_eq!(b["error"], "not_found");
    assert_eq!(h["x-content-type-options"], "nosniff");
    assert_eq!(h["cache-control"], "no-store");

    let (s, b) = c.get("/api/me").await;
    assert_eq!(
        (s, b["error"].as_str()),
        (StatusCode::UNAUTHORIZED, Some("unauthenticated"))
    );
    let (s, b) = c.get("/api/auth/config").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(b["access_mode"], "local");
}

#[tokio::test]
async fn bootstrap_login_and_forced_password_change() {
    let e = env().await;
    let bootstrap::Bootstrap::Generated { username, password } =
        bootstrap::bootstrap_admin(&e.state.store, &e.state.config)
            .await
            .unwrap()
    else {
        panic!()
    };
    let mut c = e.client();
    let (s, b, _) = c.login(&username, "wrong password here").await;
    assert_eq!(
        (s, b["error"].as_str()),
        (StatusCode::UNAUTHORIZED, Some("invalid_credentials"))
    );
    let (s, b, h) = c.login(&username.to_uppercase(), &password).await;
    assert_eq!((s, b["status"].as_str()), (StatusCode::OK, Some("ok")));
    let cookie = h[header::SET_COOKIE].to_str().unwrap();
    assert!(
        cookie.starts_with("codeport_session=")
            && cookie.contains("HttpOnly")
            && cookie.contains("SameSite=Lax")
    );
    assert!(!cookie.contains("Secure"), "local mode over http");

    let (s, me) = c.get("/api/me").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(me["must_change_password"], true);
    assert_eq!(me["is_admin"], true);
    let (s, b) = c.get("/api/admin/users").await;
    assert_eq!(
        (s, b["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("password_change_required"))
    );

    let (s, b) = c
        .post(
            "/api/me/password",
            json!({"current_password": password, "new_password": "short"}),
        )
        .await;
    assert_eq!(
        (s, b["error"].as_str()),
        (StatusCode::BAD_REQUEST, Some("password_too_short"))
    );
    let (s, _) = c
        .post(
            "/api/me/password",
            json!({"current_password": password, "new_password": "a brand new passphrase"}),
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, b) = c.get("/api/admin/users").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(b.as_array().unwrap().len(), 1);

    // Logout revokes the session server-side.
    let old_cookie = c.cookie.clone();
    assert_eq!(
        c.post("/api/auth/logout", json!({})).await.0,
        StatusCode::NO_CONTENT
    );
    assert!(c.cookie.is_none());
    c.cookie = old_cookie;
    assert_eq!(c.get("/api/me").await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn lockout_after_failures() {
    let e = env().await;
    e.user("bob", false).await;
    let mut c = e.client();
    for _ in 0..5 {
        assert_eq!(
            c.login("bob", "not the password!").await.0,
            StatusCode::UNAUTHORIZED
        );
    }
    let (s, b, h) = c.login("bob", PW).await;
    assert_eq!(
        (s, b["error"].as_str()),
        (StatusCode::TOO_MANY_REQUESTS, Some("account_locked"))
    );
    assert!(h.contains_key(header::RETRY_AFTER));
    // Unknown users look the same as wrong passwords.
    let (s, b, _) = c.login("nobody", PW).await;
    assert_eq!(
        (s, b["error"].as_str()),
        (StatusCode::UNAUTHORIZED, Some("invalid_credentials"))
    );
}

#[tokio::test]
async fn two_factor_setup_login_replay_and_recovery() {
    let e = env().await;
    let (mut c, _) = e.signed_in("carol", false).await;
    let (s, b) = c
        .post("/api/me/2fa/setup", json!({"password": "nope nope nope"}))
        .await;
    assert_eq!(
        (s, b["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("wrong_password"))
    );
    let (s, setup) = c.post("/api/me/2fa/setup", json!({"password": PW})).await;
    assert_eq!(s, StatusCode::OK);
    assert!(setup["qr_svg"].as_str().unwrap().contains("<svg"));
    assert!(
        setup["otpauth_uri"]
            .as_str()
            .unwrap()
            .starts_with("otpauth://totp/Codeport:carol")
    );
    let secret = totp::secret_from_base32(setup["secret"].as_str().unwrap()).unwrap();
    let t = u64::try_from(now()).unwrap();

    assert_eq!(
        c.post("/api/me/2fa/enable", json!({"code": "000000"}))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    let code_now = totp::code_at(&secret, t).unwrap();
    let (s, codes) = c
        .post("/api/me/2fa/enable", json!({"code": code_now}))
        .await;
    assert_eq!(s, StatusCode::OK);
    let codes: Vec<String> = serde_json::from_value(codes["recovery_codes"].clone()).unwrap();
    assert_eq!(codes.len(), 10);
    c.post("/api/auth/logout", json!({})).await;

    // Password alone gives a pending session that cannot use the API.
    let (s, b, h) = c.login("carol", PW).await;
    assert_eq!(
        (s, b["status"].as_str()),
        (StatusCode::OK, Some("mfa_required"))
    );
    assert!(
        h[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .contains("Max-Age=300")
    );
    assert_eq!(c.get("/api/me").await.0, StatusCode::UNAUTHORIZED);
    // The code used to enable 2FA cannot be replayed.
    let (s, b) = c.post("/api/auth/2fa", json!({"code": code_now})).await;
    assert_eq!(
        (s, b["error"].as_str()),
        (StatusCode::UNAUTHORIZED, Some("invalid_code"))
    );
    let pending = c.cookie.clone();
    let next = totp::code_at(&secret, t + 30).unwrap();
    assert_eq!(
        c.post("/api/auth/2fa", json!({"code": next})).await.0,
        StatusCode::OK
    );
    assert_ne!(c.cookie, pending, "new token after 2FA");
    let (s, me) = c.get("/api/me").await;
    assert_eq!(
        (s, me["totp_enabled"].as_bool()),
        (StatusCode::OK, Some(true))
    );
    assert_eq!(me["recovery_codes_left"], 10);

    // Recovery code works once (case and dashes don't matter).
    c.post("/api/auth/logout", json!({})).await;
    c.login("carol", PW).await;
    let rc = codes[0].to_uppercase().replace('-', " ");
    assert_eq!(
        c.post("/api/auth/2fa", json!({"recovery_code": rc}))
            .await
            .0,
        StatusCode::OK
    );
    c.post("/api/auth/logout", json!({})).await;
    c.login("carol", PW).await;
    assert_eq!(
        c.post("/api/auth/2fa", json!({"recovery_code": codes[0]}))
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );

    // An old pending cookie is no longer valid.
    c.cookie = pending;
    assert_eq!(
        c.post("/api/auth/2fa", json!({"code": "123456"})).await.0,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn public_mode_enforces_2fa_and_secure_cookies() {
    let e = env_with(
        &[
            ("ACCESS_MODE", "public"),
            ("PUBLIC_URL", "https://cp.example.com"),
        ],
        LimitConfig {
            auth_per_minute: 100,
            api_per_minute: 1000,
        },
    )
    .await;
    e.user("dave", false).await;
    let mut c = e.client();
    c.origin = Some("https://cp.example.com".into());
    let (s, _, h) = c.login("dave", PW).await;
    assert_eq!(s, StatusCode::OK);
    let cookie = h[header::SET_COOKIE].to_str().unwrap();
    assert!(cookie.starts_with("__Host-codeport_session=") && cookie.contains("; Secure"));
    let (s, me) = c.get("/api/me").await;
    assert_eq!(
        (s, me["two_factor_required"].as_bool()),
        (StatusCode::OK, Some(true))
    );
    let (s, b) = c.get("/api/workspaces").await;
    assert_eq!(
        (s, b["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("two_factor_setup_required"))
    );
    // Cannot turn 2FA off once required.
    let (_, setup) = c.post("/api/me/2fa/setup", json!({"password": PW})).await;
    let secret = totp::secret_from_base32(setup["secret"].as_str().unwrap()).unwrap();
    let t = u64::try_from(now()).unwrap();
    c.post(
        "/api/me/2fa/enable",
        json!({"code": totp::code_at(&secret, t).unwrap()}),
    )
    .await;
    assert_eq!(c.get("/api/workspaces").await.0, StatusCode::OK);
    let (s, b) = c
        .post(
            "/api/me/2fa/disable",
            json!({"password": PW, "code": totp::code_at(&secret, t + 30).unwrap()}),
        )
        .await;
    assert_eq!(
        (s, b["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("two_factor_required"))
    );
}

#[tokio::test]
async fn csrf_origin_and_rate_limits() {
    let e = env_with(
        &[],
        LimitConfig {
            auth_per_minute: 2,
            api_per_minute: 1000,
        },
    )
    .await;
    e.user("erin", false).await;
    let mut c = e.client();
    c.origin = Some("https://evil.example".into());
    let (s, b, _) = c.login("erin", PW).await;
    assert_eq!(
        (s, b["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("bad_origin"))
    );
    c.origin = Some(ORIGIN.into());
    assert_eq!(
        c.login("erin", "wrong wrong wrong").await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        c.login("erin", "wrong wrong wrong").await.0,
        StatusCode::UNAUTHORIZED
    );
    let (s, b, h) = c.login("erin", PW).await;
    assert_eq!(
        (s, b["error"].as_str()),
        (StatusCode::TOO_MANY_REQUESTS, Some("rate_limited"))
    );
    assert!(h.contains_key(header::RETRY_AFTER));
}

#[tokio::test]
async fn admin_user_management() {
    let e = env().await;
    let (mut admin, admin_id) = e.signed_in("root1", true).await;
    let (mut user, _) = e.signed_in("frank", false).await;
    assert_eq!(user.get("/api/admin/users").await.0, StatusCode::FORBIDDEN);

    let (s, b) = admin
        .post(
            "/api/admin/users",
            json!({"username": "Gina", "display_name": "Gina"}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED);
    let temp = b["temporary_password"].as_str().unwrap().to_owned();
    let gina = b["user"]["id"].as_i64().unwrap();
    assert_eq!(b["user"]["username"], "gina");
    assert_eq!(
        admin
            .post("/api/admin/users", json!({"username": "gina"}))
            .await
            .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        admin
            .post("/api/admin/users", json!({"username": "x y"}))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );

    let mut g = e.client();
    assert_eq!(g.login("gina", &temp).await.0, StatusCode::OK);
    assert_eq!(g.get("/api/me").await.1["must_change_password"], true);

    // Disabling signs her out and blocks sign-in.
    let (s, b) = admin
        .send(
            Method::PATCH,
            &format!("/api/admin/users/{gina}"),
            json!({"disabled": true}),
        )
        .await;
    assert_eq!((s, b["disabled"].as_bool()), (StatusCode::OK, Some(true)));
    assert_eq!(g.get("/api/me").await.0, StatusCode::UNAUTHORIZED);
    let (s, b, _) = g.login("gina", &temp).await;
    assert_eq!(
        (s, b["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("account_disabled"))
    );

    // Guards: no self-demotion; last admin stays.
    let (s, b) = admin
        .send(
            Method::PATCH,
            &format!("/api/admin/users/{admin_id}"),
            json!({"is_admin": false}),
        )
        .await;
    assert_eq!(
        (s, b["error"].as_str()),
        (StatusCode::BAD_REQUEST, Some("cannot_change_self"))
    );

    let (s, b) = admin
        .post(
            &format!("/api/admin/users/{gina}/reset-password"),
            json!({}),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_ne!(b["temporary_password"], temp);

    // Settings and audit.
    let (s, b) = admin
        .send(
            Method::PUT,
            "/api/admin/settings",
            json!({"require_2fa": true}),
        )
        .await;
    assert_eq!(
        (s, b["error"].as_str()),
        (StatusCode::CONFLICT, Some("enable_own_2fa_first"))
    );
    let (s, b) = admin
        .send(
            Method::PUT,
            "/api/admin/settings",
            json!({"require_2fa": false}),
        )
        .await;
    assert_eq!(
        (s, b["require_2fa"].as_bool()),
        (StatusCode::OK, Some(false))
    );
    e.state
        .store
        .set_setting(codeport_store::settings::REQUIRE_2FA, &true)
        .await
        .unwrap();
    assert_eq!(
        user.get("/api/workspaces").await.1["error"],
        "two_factor_setup_required"
    );
    e.state
        .store
        .set_setting(codeport_store::settings::REQUIRE_2FA, &false)
        .await
        .unwrap();

    let (s, page) = admin.get("/api/admin/audit?action=user&limit=2").await;
    assert_eq!(s, StatusCode::OK);
    let entries = page["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["username"], "root1");
    assert!(
        entries
            .iter()
            .all(|x| x["action"].as_str().unwrap().starts_with("user."))
    );
    let before = page["next_before"].as_i64().unwrap();
    let (_, older) = admin
        .get(&format!("/api/admin/audit?action=user&before={before}"))
        .await;
    assert!(!older["entries"].as_array().unwrap().is_empty());
    let (_, logins) = admin.get("/api/admin/audit?action=auth.login").await;
    assert!(
        logins["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["action"] == "auth.login.ok")
    );
    assert_eq!(user.get("/api/admin/audit").await.0, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn workspaces_and_rbac() {
    let e = env().await;
    let (mut admin, _) = e.signed_in("adm", true).await;
    let (mut owner, owner_id) = e.signed_in("olive", false).await;
    let (mut viewer, viewer_id) = e.signed_in("victor", false).await;
    let (mut outsider, _) = e.signed_in("oscar", false).await;

    assert_eq!(
        owner
            .post("/api/workspaces", json!({"name": "X", "slug": "x1"}))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    let (s, ws) = admin
        .post(
            "/api/workspaces",
            json!({"name": "Team A", "slug": "team-a", "owner": "olive"}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{ws}");
    assert_eq!(ws["default_permission_mode"], "acceptEdits");
    assert_eq!(
        admin
            .post("/api/workspaces", json!({"name": "Dup", "slug": "team-a"}))
            .await
            .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        admin
            .post("/api/workspaces", json!({"name": "Bad", "slug": "-a"}))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );

    let (s, _) = owner
        .post(
            "/api/workspaces/team-a/members",
            json!({"username": "victor", "role": "viewer"}),
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, list) = viewer.get("/api/workspaces").await;
    assert_eq!(
        (s, list[0]["role"].as_str()),
        (StatusCode::OK, Some("viewer"))
    );
    assert_eq!(
        viewer
            .get("/api/workspaces/team-a/members")
            .await
            .1
            .as_array()
            .unwrap()
            .len(),
        2
    );

    // Viewer cannot change settings or members; outsider cannot even see it.
    let (s, b) = viewer
        .send(
            Method::PATCH,
            "/api/workspaces/team-a",
            json!({"allow_bash": false}),
        )
        .await;
    assert_eq!(
        (s, b["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("insufficient_role"))
    );
    assert_eq!(
        viewer
            .post(
                "/api/workspaces/team-a/members",
                json!({"username": "oscar", "role": "owner"})
            )
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        outsider.get("/api/workspaces/team-a").await.0,
        StatusCode::NOT_FOUND
    );
    assert!(
        outsider
            .get("/api/workspaces")
            .await
            .1
            .as_array()
            .unwrap()
            .is_empty()
    );

    // Owner edits settings; validation applies.
    let (s, w) = owner
        .send(Method::PATCH, "/api/workspaces/team-a", json!({"default_model": "opus", "ask_rules": ["Bash(rm *)"], "max_concurrent": 3, "budget_usd_per_task": null}))
        .await;
    assert_eq!(s, StatusCode::OK, "{w}");
    assert_eq!(w["ask_rules"], json!(["Bash(rm *)"]));
    assert_eq!(w["default_model"], "opus");
    assert_eq!(
        owner
            .send(
                Method::PATCH,
                "/api/workspaces/team-a",
                json!({"default_permission_mode": "yolo"})
            )
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    let (_, w) = owner
        .send(
            Method::PATCH,
            "/api/workspaces/team-a",
            json!({"default_model": null}),
        )
        .await;
    assert!(w["default_model"].is_null());

    // Last owner cannot demote or remove themselves; an admin can.
    let path = format!("/api/workspaces/team-a/members/{owner_id}");
    assert_eq!(
        owner
            .send(Method::PUT, &path, json!({"role": "editor"}))
            .await
            .1["error"],
        "last_owner"
    );
    assert_eq!(
        owner.call(Method::DELETE, &path, None).await.0,
        StatusCode::CONFLICT
    );
    // Members may leave.
    assert_eq!(
        viewer
            .call(
                Method::DELETE,
                &format!("/api/workspaces/team-a/members/{viewer_id}"),
                None
            )
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        viewer.get("/api/workspaces/team-a").await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        admin
            .send(Method::PUT, &path, json!({"role": "editor"}))
            .await
            .0,
        StatusCode::NO_CONTENT
    );

    // Workspace 2FA requirement reaches its members.
    admin
        .send(Method::PUT, &path, json!({"role": "owner"}))
        .await;
    owner
        .send(
            Method::PATCH,
            "/api/workspaces/team-a",
            json!({"require_2fa": true}),
        )
        .await;
    assert_eq!(
        owner.get("/api/workspaces").await.1["error"],
        "two_factor_setup_required"
    );

    assert_eq!(
        admin
            .call(Method::DELETE, "/api/workspaces/team-a", None)
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        owner.get("/api/workspaces").await.0,
        StatusCode::OK,
        "requirement gone with the workspace"
    );
}

#[tokio::test]
async fn folders_projects_and_path_jail() {
    let e = env().await;
    let dir = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::create_dir_all(base.join("code/app/src")).unwrap();
    std::fs::create_dir_all(base.join("code/lib")).unwrap();
    std::fs::create_dir_all(base.join("private")).unwrap();
    let code = base.join("code");

    let (mut admin, _) = e.signed_in("adm", true).await;
    let (mut member, member_id) = e.signed_in("mia", false).await;
    let (s, b) = admin
        .post("/api/admin/roots", json!({"path": "/", "label": "all"}))
        .await;
    assert_eq!(
        (s, b["error"].as_str()),
        (StatusCode::BAD_REQUEST, Some("path_forbidden"))
    );
    assert_eq!(
        admin
            .post("/api/admin/roots", json!({"path": "relative"}))
            .await
            .1["error"],
        "path_not_absolute"
    );
    let (s, root) = admin
        .post(
            "/api/admin/roots",
            json!({"path": format!("{}/../code", base.join("private").display()), "label": "Code"}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{root}");
    assert_eq!(root["path"], code.to_str().unwrap(), "stored canonical");
    assert_eq!(root["exists"], true);
    let root_id = root["id"].as_i64().unwrap();
    assert_eq!(
        member.get("/api/admin/roots").await.0,
        StatusCode::FORBIDDEN
    );

    let (s, br) = admin
        .get(&format!("/api/admin/roots/{root_id}/browse"))
        .await;
    assert_eq!(s, StatusCode::OK);
    let names: Vec<&str> = br["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["app", "lib"]);
    assert_eq!(
        admin
            .get(&format!("/api/admin/roots/{root_id}/browse?path=app"))
            .await
            .1["rel"],
        "app"
    );
    let (s, b) = admin
        .get(&format!(
            "/api/admin/roots/{root_id}/browse?path=../private"
        ))
        .await;
    assert_eq!(
        (s, b["error"].as_str()),
        (StatusCode::BAD_REQUEST, Some("path_outside_allowed"))
    );

    let (s, b) = admin
        .post(
            "/api/admin/projects",
            json!({"path": base.join("private").to_str().unwrap()}),
        )
        .await;
    assert_eq!(
        (s, b["error"].as_str()),
        (StatusCode::BAD_REQUEST, Some("path_outside_allowed"))
    );
    let (s, p) = admin
        .post(
            "/api/admin/projects",
            json!({"path": code.join("app").to_str().unwrap()}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED);
    assert_eq!(p["name"], "app");
    let pid = p["id"].as_i64().unwrap();

    admin
        .post("/api/workspaces", json!({"name": "W", "slug": "ws"}))
        .await;
    admin
        .post(
            "/api/workspaces/ws/members",
            json!({"username": "mia", "role": "editor"}),
        )
        .await;
    assert!(
        member
            .get("/api/workspaces/ws/projects")
            .await
            .1
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        member
            .call(
                Method::PUT,
                &format!("/api/workspaces/ws/projects/{pid}"),
                None
            )
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        admin
            .call(
                Method::PUT,
                &format!("/api/workspaces/ws/projects/{pid}"),
                None
            )
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        member.get("/api/workspaces/ws/projects").await.1[0]["id"],
        pid
    );

    // authorize_path: inside the project (even via ..), not outside it.
    let mia = e.state.store.user_by_id(member_id).await.unwrap().unwrap();
    let ok = codeport_daemon::routes::folders::authorize_path(
        &e.state,
        &mia,
        code.join("app/src").to_str().unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(ok.map(|p| p.id), Some(pid));
    let sneaky = format!("{}/../lib", code.join("app").display());
    assert!(
        codeport_daemon::routes::folders::authorize_path(&e.state, &mia, &sneaky)
            .await
            .unwrap()
            .is_none()
    );

    // Disabling the root hides the project.
    admin
        .send(
            Method::PATCH,
            &format!("/api/admin/roots/{root_id}"),
            json!({"enabled": false}),
        )
        .await;
    assert!(
        member
            .get("/api/workspaces/ws/projects")
            .await
            .1
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn sessions_list_and_revoke() {
    let e = env().await;
    let (mut a, _) = e.signed_in("hal", false).await;
    let mut b = e.client();
    b.login("hal", PW).await;
    let (_, list) = a.get("/api/me/sessions").await;
    let list = list.as_array().unwrap().clone();
    assert_eq!(list.len(), 2);
    assert_eq!(list.iter().filter(|s| s["current"] == true).count(), 1);
    let (_, r) = a.post("/api/me/sessions/revoke-others", json!({})).await;
    assert_eq!(r["revoked"], 1);
    assert_eq!(b.get("/api/me").await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(a.get("/api/me").await.0, StatusCode::OK);
}

#[tokio::test]
async fn cloudflare_access_guard() {
    use codeport_auth::cf_access::CfAccess;
    let mut e = env().await;
    e.state.cf_access = Some(std::sync::Arc::new(CfAccess::with_static_keys(
        "https://t.cloudflareaccess.com",
        "aud",
        HashMap::new(),
    )));
    e.router = app(e.state.clone());
    let mut c = e.client();
    let (s, b) = c.get("/api/auth/config").await;
    assert_eq!(
        (s, b["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("cf_access_required"))
    );
    assert_eq!(
        c.get("/healthz").await.0,
        StatusCode::OK,
        "probes stay open"
    );
}

#[tokio::test]
async fn claude_sessions_list_detail_and_history() {
    const SID: &str = "11111111-1111-4111-8111-111111111111";
    const OUTSIDE: &str = "22222222-2222-4222-8222-222222222222";
    let claude = tempfile::tempdir().unwrap();
    let dir = claude.path().to_str().unwrap();
    let e = env_with(
        &[("CLAUDE_CONFIG_DIR", dir)],
        LimitConfig {
            auth_per_minute: 1000,
            api_per_minute: 10_000,
        },
    )
    .await;
    let store = &e.state.store;
    let root = store.create_root("/srv", "").await.unwrap();
    let app = store
        .create_project(root.id, "/srv/app", "app")
        .await
        .unwrap();
    let ws = store.create_workspace("Team", "team").await.unwrap();
    store.assign_project(ws.id, app.id).await.unwrap();

    // Two transcripts: one in the project, one outside every project.
    let slug = claude.path().join("projects/-srv-app");
    std::fs::create_dir_all(&slug).unwrap();
    let rec = |sid: &str, uuid: &str, parent: Value, cwd: &str, content: Value, role: &str| {
        json!({"type": role, "uuid": uuid, "parentUuid": parent, "sessionId": sid, "cwd": cwd,
               "timestamp": "2026-12-01T10:00:00Z",
               "message": {"role": role, "id": format!("m-{uuid}"), "content": content}})
        .to_string()
    };
    let mut lines = vec![rec(
        SID,
        "u0",
        Value::Null,
        "/srv/app/sub",
        json!("first prompt"),
        "user",
    )];
    for i in 1..=4 {
        lines.push(rec(
            SID,
            &format!("u{i}"),
            json!(format!("u{}", i - 1)),
            "/srv/app/sub",
            json!([{"type": "text", "text": format!("reply {i}")}]),
            "assistant",
        ));
    }
    std::fs::write(slug.join(format!("{SID}.jsonl")), lines.join("\n")).unwrap();
    std::fs::write(
        slug.join(format!("{OUTSIDE}.jsonl")),
        rec(
            OUTSIDE,
            "x",
            Value::Null,
            "/home/someone",
            json!("secret"),
            "user",
        ),
    )
    .unwrap();
    let stats = e.state.indexer.as_ref().unwrap().scan().await.unwrap();
    assert_eq!(stats.indexed, 2);

    let (mut viewer, viewer_id) = e.signed_in("vera", false).await;
    let (mut stranger, _) = e.signed_in("sam", false).await;
    let (mut admin, _) = e.signed_in("root", true).await;
    store
        .set_member(ws.id, viewer_id, Role::Viewer)
        .await
        .unwrap();

    let (s, b) = viewer.get("/api/workspaces/team/sessions").await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(b["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(b["sessions"][0]["session_id"], SID);
    assert_eq!(b["sessions"][0]["project_name"], "app");
    assert_eq!(b["sessions"][0]["title"], "first prompt");
    assert!(
        b["sessions"][0].get("jsonl_path").is_none(),
        "no server paths in the API"
    );
    assert_eq!(b["has_more"], false);

    let (s, b) = viewer.get(&format!("/api/sessions/{SID}")).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(
        (
            b["workspace"].as_str(),
            b["role"].as_str(),
            b["can_operate"].as_bool()
        ),
        (Some("team"), Some("viewer"), Some(false))
    );
    assert_eq!(b["message_count"], 5);

    let (s, b) = viewer
        .get(&format!("/api/sessions/{SID}/messages?limit=2"))
        .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(
        (b["total"].as_u64(), b["start"].as_u64()),
        (Some(5), Some(3))
    );
    assert_eq!(b["entries"][1]["blocks"][0]["text"], "reply 4");
    let (_, b) = viewer
        .get(&format!("/api/sessions/{SID}/messages?before=1"))
        .await;
    assert_eq!(b["entries"][0]["role"], "user");

    // Not a member, outside every project, or not a session id: all 404.
    for path in [
        format!("/api/sessions/{SID}"),
        format!("/api/sessions/{SID}/messages"),
    ] {
        assert_eq!(stranger.get(&path).await.0, StatusCode::NOT_FOUND, "{path}");
    }
    for path in [
        format!("/api/sessions/{OUTSIDE}"),
        "/api/sessions/..%2f..%2fetc".to_owned(),
    ] {
        assert_eq!(admin.get(&path).await.0, StatusCode::NOT_FOUND, "{path}");
    }
    let (s, _) = stranger.get("/api/workspaces/team/sessions").await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    // Admins see the workspace's sessions with owner rights.
    let (s, b) = admin.get(&format!("/api/sessions/{SID}")).await;
    assert_eq!(
        (s, b["can_operate"].as_bool()),
        (StatusCode::OK, Some(true))
    );
}

/// One parsed SSE frame: (event, id, data).
type Frame = (String, Option<String>, Value);

/// Read SSE frames from `path` until `stop` says so (or 10 s pass).
async fn sse(
    router: &Router,
    cookie: &str,
    path: &str,
    last_id: Option<&str>,
    stop: impl Fn(&[Frame]) -> bool,
) -> (StatusCode, Vec<Frame>) {
    let mut req = Request::builder()
        .uri(path)
        .header("x-forwarded-host", "localhost:3000")
        .header(header::COOKIE, cookie);
    if let Some(id) = last_id {
        req = req.header("last-event-id", id);
    }
    let res = router
        .clone()
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = res.status();
    let mut frames: Vec<Frame> = Vec::new();
    if status != StatusCode::OK {
        return (status, frames);
    }
    assert_eq!(res.headers()[header::CONTENT_TYPE], "text/event-stream");
    let mut body = res.into_body();
    let mut buf = String::new();
    let read = async {
        while let Some(frame) = body.frame().await {
            let Ok(data) = frame.unwrap().into_data() else {
                continue;
            };
            buf.push_str(std::str::from_utf8(&data).unwrap());
            while let Some(end) = buf.find("\n\n") {
                let block: String = buf.drain(..end + 2).collect();
                let (mut ev, mut id, mut data) = (String::new(), None, String::new());
                for line in block.lines() {
                    if let Some(v) = line.strip_prefix("event: ") {
                        ev = v.into();
                    } else if let Some(v) = line.strip_prefix("id: ") {
                        id = Some(v.to_owned());
                    } else if let Some(v) = line.strip_prefix("data: ") {
                        data.push_str(v);
                    }
                }
                if ev.is_empty() {
                    continue; // keep-alive or retry hint
                }
                frames.push((ev, id, serde_json::from_str(&data).unwrap_or(Value::Null)));
                if stop(&frames) {
                    return;
                }
            }
        }
    };
    let timed_out = tokio::time::timeout(std::time::Duration::from_secs(10), read)
        .await
        .is_err();
    assert!(!timed_out, "SSE frames in time; got {frames:#?}");
    (status, frames)
}

#[tokio::test]
async fn live_session_event_stream() {
    use codeport_claude::protocol::Launch;
    use codeport_daemon::live::{ManagerConfig, SessionManager, StartSpec};
    const SID: &str = "33333333-3333-4333-8333-333333333333";

    let claude = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let cwd = project.path().to_str().unwrap().to_owned();
    let mut e = env_with(
        &[("CLAUDE_CONFIG_DIR", claude.path().to_str().unwrap())],
        LimitConfig {
            auth_per_minute: 1000,
            api_per_minute: 10_000,
        },
    )
    .await;
    // Swap in the fake CLI.
    let script = claude.path().join("fake-claude.sh");
    std::fs::write(&script, include_str!("fake_claude.sh")).unwrap();
    e.state.live = std::sync::Arc::new(SessionManager::new(
        ManagerConfig {
            program: "/bin/sh".into(),
            args_prefix: vec![script.to_string_lossy().into_owned()],
            ..ManagerConfig::default()
        },
        e.state.indexer.clone(),
    ));
    e.router = app(e.state.clone());

    let store = &e.state.store;
    let root = store.create_root("/", "").await.unwrap();
    let p = store.create_project(root.id, &cwd, "proj").await.unwrap();
    let ws = store.create_workspace("Team", "team").await.unwrap();
    store.assign_project(ws.id, p.id).await.unwrap();
    let slug = claude.path().join("projects/x");
    std::fs::create_dir_all(&slug).unwrap();
    let rec = json!({"type": "user", "uuid": "u0", "parentUuid": null, "sessionId": SID, "cwd": cwd,
                     "timestamp": "2026-12-01T10:00:00Z", "message": {"role": "user", "content": "hi"}});
    std::fs::write(slug.join(format!("{SID}.jsonl")), rec.to_string()).unwrap();
    e.state.indexer.as_ref().unwrap().scan().await.unwrap();

    let (viewer, viewer_id) = e.signed_in("vera", false).await;
    let (stranger, _) = e.signed_in("sam", false).await;
    store
        .set_member(ws.id, viewer_id, Role::Viewer)
        .await
        .unwrap();
    let vc = viewer.cookie.clone().unwrap();
    let path = format!("/api/sessions/{SID}/events");

    // Not running: one offline state, then the stream ends.
    let (s, f) = sse(&e.router, &vc, &path, None, |_| false).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        (f.len(), f[0].0.as_str(), &f[0].2["alive"]),
        (1, "state", &json!(false))
    );

    let live = e
        .state
        .live
        .start(StartSpec {
            launch: Launch {
                session_id: SID.into(),
                resume: true,
                permission_mode: "acceptEdits".into(),
                ..Launch::default()
            },
            cwd: project.path().to_owned(),
            workspace_id: ws.id,
            user_id: viewer_id,
        })
        .unwrap();

    // Running: state snapshot first, then live events of a turn.
    let router = e.router.clone();
    let (vc2, path2) = (vc.clone(), path.clone());
    let watcher = tokio::spawn(async move {
        sse(&router, &vc2, &path2, None, |f| {
            f.iter()
                .any(|(ev, _, d)| ev == "live" && d["data"]["type"] == "result")
        })
        .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    live.send_prompt(viewer_id, "hello", None).unwrap();
    let (_, frames) = watcher.await.unwrap();
    assert_eq!(frames[0].0, "state");
    assert_eq!(frames[0].2["alive"], true);
    let gen_ = live.generation.clone();
    assert!(
        frames
            .iter()
            .all(|(_, id, _)| id.as_ref().is_none_or(|i| i.starts_with(&gen_)))
    );
    assert!(
        frames
            .iter()
            .any(|(ev, _, d)| ev == "live" && d["kind"] == "prompt" && d["text"] == "hello")
    );

    // Reconnect from the second-to-last event: exactly the last one again.
    let ids: Vec<&String> = frames
        .iter()
        .filter_map(|(ev, id, _)| (ev == "live").then_some(id.as_ref()).flatten())
        .collect();
    let before_last = ids[ids.len() - 2].clone();
    let last_seq = frames.last().unwrap().2["seq"].clone();
    let (_, again) = sse(&e.router, &vc, &path, Some(&before_last), |f| f.len() >= 2).await;
    assert_eq!(again[0].0, "state");
    assert_eq!(
        (again[1].0.as_str(), &again[1].2["seq"]),
        ("live", &last_seq)
    );
    // An id from another process means "reload": reset first.
    let (_, stale) = sse(&e.router, &vc, &path, Some("old:5"), |f| f.len() >= 2).await;
    assert_eq!(
        (stale[0].0.as_str(), stale[1].0.as_str()),
        ("reset", "state")
    );

    // Others can't listen.
    let (s, _) = sse(
        &e.router,
        stranger.cookie.as_ref().unwrap(),
        &path,
        None,
        |_| true,
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    live.stop();
}

/// An app whose SessionManager runs the fake CLI, with workspace `team`
/// owning one project folder.
struct LiveEnv {
    e: Env,
    claude: tempfile::TempDir,
    project: tempfile::TempDir,
    ws_id: i64,
    project_id: i64,
}

async fn live_env() -> LiveEnv {
    live_env_with(&[]).await
}

async fn live_env_with(vars: &[(&str, &str)]) -> LiveEnv {
    use codeport_daemon::live::{ManagerConfig, SessionManager};
    let claude = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let mut all = vec![("CLAUDE_CONFIG_DIR", claude.path().to_str().unwrap())];
    all.extend_from_slice(vars);
    let mut e = env_with(
        &all,
        LimitConfig {
            auth_per_minute: 1000,
            api_per_minute: 10_000,
        },
    )
    .await;
    let script = claude.path().join("fake-claude.sh");
    std::fs::write(&script, include_str!("fake_claude.sh")).unwrap();
    let store = e.state.store.clone();
    e.state.live = std::sync::Arc::new(
        SessionManager::new(
            ManagerConfig {
                program: "/bin/sh".into(),
                args_prefix: vec![script.to_string_lossy().into_owned()],
                ..ManagerConfig::default()
            },
            e.state.indexer.clone(),
        )
        .with_notice_hook(e.state.push.hook())
        .with_echo_hook(std::sync::Arc::new(move |id, uuid| {
            let store = store.clone();
            tokio::spawn(async move { store.link_prompt(id, &uuid).await.unwrap() });
        })),
    );
    e.router = app(e.state.clone());
    let s = &e.state.store;
    let canonical = std::fs::canonicalize(project.path()).unwrap();
    let root = s.create_root("/", "").await.unwrap();
    let p = s
        .create_project(root.id, canonical.to_str().unwrap(), "proj")
        .await
        .unwrap();
    let ws = s.create_workspace("Team", "team").await.unwrap();
    s.assign_project(ws.id, p.id).await.unwrap();
    LiveEnv {
        e,
        claude,
        project,
        ws_id: ws.id,
        project_id: p.id,
    }
}

/// The session state carried by a frame: the snapshot or a live state event.
fn frame_state(f: &Frame) -> Option<&Value> {
    match f.0.as_str() {
        "state" => Some(&f.2),
        "live" if f.2["kind"] == "state" => Some(&f.2["state"]),
        _ => None,
    }
}

/// Wait until the session's state (snapshot or later) matches `f`.
async fn until(router: &Router, cookie: &str, sid: &str, f: impl Fn(&Value) -> bool) {
    let path = format!("/api/sessions/{sid}/events");
    let hit = |fr: &Frame| frame_state(fr).is_some_and(&f);
    let (s, frames) = sse(router, cookie, &path, None, |fr| fr.iter().any(hit)).await;
    assert_eq!(s, StatusCode::OK);
    assert!(frames.iter().any(hit));
}

#[tokio::test]
async fn live_session_actions() {
    let l = live_env().await;
    let e = &l.e;
    let s = &e.state.store;
    let (mut owner, owner_id) = e.signed_in("olga", false).await;
    let (mut ed, ed_id) = e.signed_in("eddie", false).await;
    let (mut ed2, ed2_id) = e.signed_in("erin", false).await;
    let (mut viewer, viewer_id) = e.signed_in("vera", false).await;
    for (id, role) in [
        (owner_id, Role::Owner),
        (ed_id, Role::Editor),
        (ed2_id, Role::Editor),
        (viewer_id, Role::Viewer),
    ] {
        s.set_member(l.ws_id, id, role).await.unwrap();
    }
    let new = |extra: Value| {
        let mut b = json!({"workspace": "team", "project_id": l.project_id});
        b.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        b
    };

    // Viewers can't start sessions; nobody can bypass permissions but admins.
    assert_eq!(
        viewer.post("/api/sessions", new(json!({}))).await.0,
        StatusCode::FORBIDDEN
    );
    let (st, b) = ed
        .post(
            "/api/sessions",
            new(json!({"permission_mode": "bypassPermissions"})),
        )
        .await;
    assert_eq!(
        (st, b["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("admin_required"))
    );
    assert_eq!(
        ed.post("/api/sessions", new(json!({"model": "--evil"})))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        ed.post("/api/sessions", new(json!({"project_id": 999})))
            .await
            .0,
        StatusCode::NOT_FOUND
    );

    // Start with a first prompt.
    let (st, b) = ed
        .post("/api/sessions", new(json!({"prompt": "hello"})))
        .await;
    assert_eq!(st, StatusCode::CREATED, "{b}");
    let sid = b["session_id"].as_str().unwrap().to_owned();
    let ed_cookie = ed.cookie.clone().unwrap();
    until(&e.router, &ed_cookie, &sid, |st| st["busy"] == false).await;

    // Visible before any transcript exists; the viewer can read but not act.
    let (st, b) = viewer.get(&format!("/api/sessions/{sid}")).await;
    assert_eq!(
        (st, b["origin"].as_str(), b["can_operate"].as_bool()),
        (StatusCode::OK, Some("web"), Some(false))
    );
    let msg = format!("/api/sessions/{sid}/messages");
    assert_eq!(
        viewer.post(&msg, json!({"text": "hi"})).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        ed.post(&msg, json!({"text": "  "})).await.0,
        StatusCode::BAD_REQUEST
    );

    // Permission prompt: answered by another editor, audited.
    assert_eq!(
        ed.post(&msg, json!({"text": "ask-permission"})).await.0,
        StatusCode::ACCEPTED
    );
    until(&e.router, &ed_cookie, &sid, |st| {
        st["pending_permissions"][0]["request_id"] == "perm-1"
    })
    .await;
    let perm = format!("/api/sessions/{sid}/permissions/perm-1");
    assert_eq!(
        viewer.post(&perm, json!({"behavior": "allow"})).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        ed2.post(
            &format!("/api/sessions/{sid}/permissions/nope"),
            json!({"behavior": "allow"})
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        ed2.post(&perm, json!({"behavior": "deny", "message": "no"}))
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        ed2.post(&perm, json!({"behavior": "deny"})).await.0,
        StatusCode::NOT_FOUND,
        "answered once"
    );
    let (_, audit) = {
        let (mut admin, _) = e.signed_in("root", true).await;
        admin
            .get("/api/admin/audit?action=session.permission")
            .await
    };
    let entries = audit["entries"]
        .as_array()
        .or(audit.as_array())
        .unwrap()
        .clone();
    assert!(
        entries
            .iter()
            .any(|a| a["payload"]["tool"] == "Bash" && a["payload"]["allowed"] == false),
        "{audit}"
    );

    // Interrupt; stop needs owner rights unless you started it.
    assert_eq!(
        ed2.post(&format!("/api/sessions/{sid}/interrupt"), json!({}))
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    let stop = format!("/api/sessions/{sid}/stop");
    assert_eq!(ed2.post(&stop, json!({})).await.0, StatusCode::FORBIDDEN);
    assert_eq!(owner.post(&stop, json!({})).await.0, StatusCode::NO_CONTENT);
    // No transcript from the fake CLI, so once it exits the session is gone: poll.
    for _ in 0..250 {
        if e.state.live.get(&sid).is_none() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(e.state.live.get(&sid).is_none(), "stopped");

    // Without a transcript the session doesn't exist once its process is gone.
    assert_eq!(
        ed.post(&msg, json!({"text": "again"})).await.0,
        StatusCode::NOT_FOUND
    );

    // With one (the real CLI writes it), a prompt resumes the session.
    let slug = l.claude.path().join("projects/x");
    std::fs::create_dir_all(&slug).unwrap();
    let cwd = std::fs::canonicalize(l.project.path()).unwrap();
    let rec = json!({"type": "user", "uuid": "echo-1", "parentUuid": null, "sessionId": sid,
        "cwd": cwd, "timestamp": "2026-12-01T10:00:00Z", "message": {"role": "user", "content": "hello"}});
    std::fs::write(slug.join(format!("{sid}.jsonl")), rec.to_string()).unwrap();
    e.state.indexer.as_ref().unwrap().scan().await.unwrap();
    assert_eq!(
        ed2.post(&msg, json!({"text": "resumed"})).await.0,
        StatusCode::ACCEPTED
    );
    assert!(e.state.live.get(&sid).is_some());
    until(&e.router, &ed_cookie, &sid, |st| st["busy"] == false).await;

    // The first prompt is attributed to its sender in the history.
    let (_, h) = viewer.get(&msg).await;
    assert_eq!(h["sent_by"]["echo-1"], "eddie", "{h}");
    let (_, b) = viewer.get(&format!("/api/sessions/{sid}")).await;
    assert_eq!(b["started_by"], "eddie");

    // Workspace limits: budget cap and concurrency cap.
    let (mut admin, _) = e.signed_in("root2", true).await;
    let (st, b) = admin
        .send(
            Method::PATCH,
            "/api/workspaces/team",
            json!({"max_concurrent": 1, "budget_usd_per_task": 2.0}),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{b}");
    assert_eq!(
        ed.post("/api/sessions", new(json!({"max_budget_usd": 5.0})))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    let (st, b) = ed.post("/api/sessions", new(json!({}))).await;
    assert_eq!(
        (st, b["error"].as_str()),
        (StatusCode::CONFLICT, Some("workspace_busy")),
        "{b}"
    );
    e.state.live.stop_all();
}

/// Run git in `dir` for test setup.
fn git(dir: &std::path::Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[tokio::test]
async fn files_and_git_changes() {
    let l = live_env().await;
    let e = &l.e;
    let s = &e.state.store;
    let (mut ed, ed_id) = e.signed_in("eddie", false).await;
    let (mut viewer, viewer_id) = e.signed_in("vera", false).await;
    let (mut outsider, _) = e.signed_in("otto", false).await;
    s.set_member(l.ws_id, ed_id, Role::Editor).await.unwrap();
    s.set_member(l.ws_id, viewer_id, Role::Viewer)
        .await
        .unwrap();

    let dir = l.project.path();
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/main.rs"), "fn main() {}\n").unwrap();
    std::fs::write(dir.join(".env"), "TOKEN=secret\n").unwrap();
    std::fs::write(dir.join("logo.bin"), [0u8, 1, 2, 3]).unwrap();
    std::os::unix::fs::symlink("/etc/hostname", dir.join("escape")).unwrap();
    git(dir, &["init", "-q"]);
    git(dir, &["add", "src/main.rs"]);
    git(dir, &["commit", "-q", "-m", "init"]);
    std::fs::write(
        dir.join("src/main.rs"),
        "fn main() {\n    println!(\"hi\");\n}\n",
    )
    .unwrap();
    std::fs::write(dir.join("notes.txt"), "new\n").unwrap();

    let base = format!("/api/workspaces/team/projects/{}", l.project_id);
    // Listing: folders first, no .git.
    let (st, b) = viewer.get(&format!("{base}/tree")).await;
    assert_eq!(st, StatusCode::OK, "{b}");
    let names: Vec<&str> = b["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap())
        .collect();
    assert_eq!(names[0], "src");
    assert!(!names.contains(&".git") && names.contains(&".env"));
    let (st, b) = viewer.get(&format!("{base}/tree?path=src")).await;
    assert_eq!((st, b["path"].as_str()), (StatusCode::OK, Some("src")));

    // Files: text, binary, secrets, escapes.
    let (st, b) = viewer.get(&format!("{base}/file?path=src/main.rs")).await;
    assert_eq!(st, StatusCode::OK);
    assert!(b["content"].as_str().unwrap().contains("println"));
    let (_, b) = viewer.get(&format!("{base}/file?path=logo.bin")).await;
    assert_eq!(
        (b["binary"].as_bool(), b["content"].is_null()),
        (Some(true), true)
    );
    let (st, b) = viewer.get(&format!("{base}/file?path=.env")).await;
    assert_eq!(
        (st, b["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("sensitive_file"))
    );
    assert_eq!(
        ed.get(&format!("{base}/file?path=.env")).await.0,
        StatusCode::OK
    );
    for bad in ["../x", "escape", "/etc/passwd", "src/../../x"] {
        let (st, _) = viewer.get(&format!("{base}/file?path={bad}")).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{bad}");
    }
    assert_eq!(
        outsider.get(&format!("{base}/tree")).await.0,
        StatusCode::NOT_FOUND
    );

    // Git status and diffs.
    let (st, b) = viewer.get(&format!("{base}/git/status")).await;
    assert_eq!(st, StatusCode::OK, "{b}");
    assert_eq!(b["branch"].as_str(), Some("main"));
    let files = b["files"].as_array().unwrap();
    let find = |p: &str| {
        files
            .iter()
            .find(|f| f["path"] == p)
            .cloned()
            .unwrap_or(Value::Null)
    };
    let main = find("src/main.rs");
    assert_eq!(
        (main["status"].as_str(), main["additions"].as_i64()),
        (Some("modified"), Some(3))
    );
    assert_eq!(find("notes.txt")["status"].as_str(), Some("untracked"));
    assert_eq!(find(".env")["status"].as_str(), Some("untracked"));

    let (st, b) = viewer
        .get(&format!("{base}/git/diff?path=src/main.rs"))
        .await;
    assert_eq!(st, StatusCode::OK, "{b}");
    assert!(
        b["patch"]
            .as_str()
            .unwrap()
            .contains("+    println!(\"hi\");")
    );
    let (_, b) = viewer.get(&format!("{base}/git/diff?path=notes.txt")).await;
    assert!(b["patch"].as_str().unwrap().contains("+new"));
    assert_eq!(
        viewer.get(&format!("{base}/git/diff?path=.env")).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        viewer
            .get(&format!("{base}/git/diff?path=README.md"))
            .await
            .0,
        StatusCode::NOT_FOUND
    );

    // Not a repository.
    std::fs::remove_dir_all(dir.join(".git")).unwrap();
    let (st, b) = viewer.get(&format!("{base}/git/status")).await;
    assert_eq!(
        (st, b["error"].as_str()),
        (StatusCode::CONFLICT, Some("not_a_repo"))
    );
}

/// Poll a task until `f` holds (the runner works in the background).
async fn wait_task(c: &mut Client, id: i64, f: impl Fn(&Value) -> bool) -> Value {
    for _ in 0..100 {
        let (st, b) = c.get(&format!("/api/tasks/{id}")).await;
        assert_eq!(st, StatusCode::OK, "{b}");
        if f(&b) {
            return b;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("task {id} never matched");
}

#[tokio::test]
async fn background_tasks() {
    use codeport_daemon::tasks;
    let l = live_env().await;
    let e = &l.e;
    let s = &e.state.store;
    let (mut ed, ed_id) = e.signed_in("eddie", false).await;
    let (mut ed2, ed2_id) = e.signed_in("erin", false).await;
    let (mut viewer, viewer_id) = e.signed_in("vera", false).await;
    s.set_member(l.ws_id, ed_id, Role::Editor).await.unwrap();
    s.set_member(l.ws_id, ed2_id, Role::Editor).await.unwrap();
    s.set_member(l.ws_id, viewer_id, Role::Viewer)
        .await
        .unwrap();
    let dir = l.project.path();
    git(dir, &["init", "-q"]);
    std::fs::write(dir.join("a.txt"), "a\n").unwrap();
    git(dir, &["add", "."]);
    git(dir, &["commit", "-q", "-m", "init"]);

    let queue = |prompt: &str, worktree: bool| json!({"project_id": l.project_id, "prompt": prompt, "worktree": worktree});
    assert_eq!(
        viewer
            .post("/api/workspaces/team/tasks", queue("x", false))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    let (st, b) = ed
        .post(
            "/api/workspaces/team/tasks",
            json!({"project_id": l.project_id, "prompt": "x",
               "permission_mode": "bypassPermissions"}),
        )
        .await;
    assert_eq!(
        (st, b["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("admin_required"))
    );

    // A plain task runs to its result and frees its process.
    let (st, t) = ed
        .post(
            "/api/workspaces/team/tasks",
            queue("Write the docs\nin detail", false),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "{t}");
    assert_eq!(
        (t["status"].as_str(), t["title"].as_str()),
        (Some("queued"), Some("Write the docs"))
    );
    let id = t["id"].as_i64().unwrap();
    assert_eq!(tasks::tick(&e.state).await.unwrap(), 1);
    let t = wait_task(&mut ed, id, |t| t["status"] == "succeeded").await;
    assert_eq!(t["cost_usd"].as_f64(), Some(0.01));
    let sid = t["session_id"].as_str().unwrap().to_owned();
    for _ in 0..100 {
        if e.state.live.get(&sid).is_none() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(
        e.state.live.get(&sid).is_none(),
        "process stopped after the result"
    );
    let (_, f) = ed.get("/api/me/tasks/finished?since=0").await;
    assert_eq!(f["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(
        ed2.get("/api/me/tasks/finished?since=0").await.1["tasks"]
            .as_array()
            .unwrap()
            .len(),
        0
    );

    // The workspace cap holds the second task in the queue.
    let ws = s.workspace_by_id(l.ws_id).await.unwrap().unwrap();
    s.update_workspace(
        ws.id,
        &codeport_store::WorkspacePatch {
            max_concurrent: Some(Some(1)),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let id1 = ed
        .post("/api/workspaces/team/tasks", queue("hang", false))
        .await
        .1["id"]
        .as_i64()
        .unwrap();
    let id2 = ed
        .post("/api/workspaces/team/tasks", queue("ask-permission", false))
        .await
        .1["id"]
        .as_i64()
        .unwrap();
    assert_eq!(tasks::tick(&e.state).await.unwrap(), 1);
    wait_task(&mut ed, id1, |t| t["status"] == "running").await;
    assert_eq!(
        ed.get(&format!("/api/tasks/{id2}")).await.1["status"],
        "queued"
    );

    // Only the creator (or an owner) may cancel.
    assert_eq!(
        ed2.post(&format!("/api/tasks/{id1}/cancel"), json!({}))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        viewer
            .post(&format!("/api/tasks/{id1}/cancel"), json!({}))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    let (st, b) = ed
        .post(&format!("/api/tasks/{id1}/cancel"), json!({}))
        .await;
    assert_eq!(
        (st, b["status"].as_str()),
        (StatusCode::OK, Some("cancelled"))
    );
    assert_eq!(
        ed.post(&format!("/api/tasks/{id1}/cancel"), json!({}))
            .await
            .0,
        StatusCode::CONFLICT
    );

    // The freed slot goes to the next task, which then waits for a permission answer.
    let mut started = 0;
    for _ in 0..100 {
        started += tasks::tick(&e.state).await.unwrap();
        if started > 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(started, 1);
    let t2 = wait_task(&mut viewer, id2, |t| t["needs_input"] == true).await;
    assert_eq!(t2["can_manage"], false);
    let (_, list) = viewer
        .get("/api/workspaces/team/tasks?status=cancelled")
        .await;
    assert_eq!(list["tasks"].as_array().unwrap().len(), 1);
    ed.post(&format!("/api/tasks/{id2}/cancel"), json!({}))
        .await;
    s.update_workspace(
        ws.id,
        &codeport_store::WorkspacePatch {
            max_concurrent: Some(None),
            ..Default::default()
        },
    )
    .await
    .unwrap();

    // A worktree task gets its own branch inside the project, hidden from git status.
    let (_, t) = ed
        .post("/api/workspaces/team/tasks", queue("in a worktree", true))
        .await;
    let wid = t["id"].as_i64().unwrap();
    let mut started = 0;
    for _ in 0..100 {
        started += tasks::tick(&e.state).await.unwrap();
        if started > 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let t = wait_task(&mut ed, wid, |t| t["status"] == "succeeded").await;
    let wt = std::path::PathBuf::from(t["worktree"].as_str().unwrap());
    assert_eq!(
        wt,
        std::fs::canonicalize(dir)
            .unwrap()
            .join(format!(".codeport/worktrees/task-{wid}"))
    );
    assert_eq!(
        t["branch"].as_str(),
        Some(format!("codeport/task-{wid}").as_str())
    );
    assert!(wt.join("a.txt").exists());
    std::fs::write(wt.join("a.txt"), "changed\n").unwrap();
    let base = format!("/api/workspaces/team/projects/{}", l.project_id);
    let (st, b) = viewer.get(&format!("{base}/git/status?task={wid}")).await;
    assert_eq!(st, StatusCode::OK, "{b}");
    assert_eq!(b["files"][0]["path"], "a.txt");
    let (_, b) = viewer.get(&format!("{base}/git/status")).await;
    assert!(
        b["files"].as_array().unwrap().is_empty(),
        "worktrees are excluded: {b}"
    );
    assert_eq!(
        ed2.send(
            Method::DELETE,
            &format!("/api/tasks/{wid}/worktree"),
            json!({})
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let (st, b) = ed
        .send(
            Method::DELETE,
            &format!("/api/tasks/{wid}/worktree"),
            json!({}),
        )
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT, "{b}");
    assert!(!wt.exists());
    assert_eq!(
        viewer.get(&format!("{base}/git/status?task={wid}")).await.0,
        StatusCode::CONFLICT
    );

    // Without a repository a worktree task fails with a reason.
    std::fs::remove_dir_all(dir.join(".git")).unwrap();
    let (_, t) = ed
        .post("/api/workspaces/team/tasks", queue("again", true))
        .await;
    let fid = t["id"].as_i64().unwrap();
    tasks::tick(&e.state).await.unwrap();
    let t = wait_task(&mut ed, fid, |t| t["status"] == "failed").await;
    assert!(
        t["error"].as_str().unwrap().contains("git repository"),
        "{t}"
    );
}

/// Wait until a push with this tag was recorded; returns (subscription id, payload).
async fn pushed(rec: &codeport_daemon::push::Recorded, tag: &str) -> (i64, Value) {
    for _ in 0..100 {
        let hit = rec
            .lock()
            .unwrap()
            .iter()
            .find(|(_, p)| p.tag == tag)
            .map(|(id, p)| (*id, serde_json::to_value(p).unwrap()));
        if let Some(h) = hit {
            return h;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("no push with tag {tag}");
}

fn tags(rec: &codeport_daemon::push::Recorded) -> Vec<String> {
    rec.lock()
        .unwrap()
        .iter()
        .map(|(_, p)| p.tag.clone())
        .collect()
}

#[tokio::test]
async fn push_notifications() {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
    use codeport_daemon::{push, tasks};
    let l = live_env_with(&[
        ("CODEPORT_PUSH_REPLY_AFTER_SECS", "0"),
        ("CODEPORT_PUSH_PERMISSION_AFTER_SECS", "0"),
    ])
    .await;
    let e = &l.e;
    let s = &e.state.store;
    let (mut ed, ed_id) = e.signed_in("eddie", false).await;
    let (mut other, other_id) = e.signed_in("olga", false).await;
    s.set_member(l.ws_id, ed_id, Role::Editor).await.unwrap();
    s.set_member(l.ws_id, other_id, Role::Editor).await.unwrap();
    let keys = json!({"p256dh": B64.encode([4u8; 65]), "auth": B64.encode([7u8; 16])});
    let sub = |endpoint: &str| json!({"endpoint": endpoint, "keys": keys, "label": "Phone"});

    // Not started: nothing to subscribe to.
    let (st, b) = ed.get("/api/me/push").await;
    assert_eq!(
        (st, b["available"].as_bool()),
        (StatusCode::OK, Some(false))
    );
    let (st, b) = ed
        .post("/api/me/push/subscribe", sub("https://push.test/ed"))
        .await;
    assert_eq!(
        (st, b["error"].as_str()),
        (StatusCode::CONFLICT, Some("push_unavailable"))
    );

    let rec = push::start_recording(&e.state);
    let (_, b) = ed.get("/api/me/push").await;
    assert_eq!(b["available"], true);
    assert_eq!(
        B64.decode(b["public_key"].as_str().unwrap()).unwrap().len(),
        65
    );
    assert_eq!(
        b["prefs"],
        json!({"tasks": true, "permissions": true, "replies": true})
    );

    // Validation.
    let (st, b) = ed
        .post("/api/me/push/subscribe", sub("http://push.test/ed"))
        .await;
    assert_eq!(
        (st, b["error"].as_str()),
        (StatusCode::BAD_REQUEST, Some("push_service_not_allowed"))
    );
    let bad = json!({"endpoint": "https://push.test/ed", "keys": {"p256dh": "abc", "auth": "x"}});
    let (st, b) = ed.post("/api/me/push/subscribe", bad).await;
    assert_eq!(
        (st, b["error"].as_str()),
        (StatusCode::BAD_REQUEST, Some("invalid_subscription"))
    );

    let (st, b) = ed
        .post("/api/me/push/subscribe", sub("https://push.test/ed"))
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT, "{b}");
    let (st, b) = other
        .post("/api/me/push/subscribe", sub("https://push.test/olga"))
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT, "{b}");
    let (_, b) = ed.get("/api/me/push").await;
    let devices = b["devices"].as_array().unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(
        (
            devices[0]["label"].as_str(),
            devices[0]["current"].as_bool()
        ),
        (Some("Phone"), Some(true))
    );
    assert!(
        devices[0].get("endpoint").is_none(),
        "endpoints are not echoed"
    );
    let ed_sub = devices[0]["id"].as_i64().unwrap();

    // Test message reaches only the caller's devices.
    let (st, b) = ed.post("/api/me/push/test", json!({})).await;
    assert_eq!((st, b["sent"].as_i64()), (StatusCode::OK, Some(1)));
    assert_eq!(pushed(&rec, "test").await.0, ed_sub);

    // A long reply (threshold 0 here) finishing notifies whoever prompted.
    let (st, b) = ed
        .post(
            "/api/sessions",
            json!({"workspace": "team", "project_id": l.project_id, "prompt": "hello"}),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "{b}");
    let sid = b["session_id"].as_str().unwrap().to_owned();
    let (id, p) = pushed(&rec, &format!("reply-{sid}")).await;
    assert_eq!(
        (id, p["title"].as_str(), p["url"].as_str()),
        (
            ed_sub,
            Some("Claude finished"),
            Some(format!("/s/{sid}").as_str())
        )
    );
    assert!(
        p["body"].as_str().unwrap().starts_with("proj · after"),
        "{p}"
    );

    // A permission prompt nobody answered: tool and project only, no command.
    let (st, b) = ed
        .post(
            &format!("/api/sessions/{sid}/messages"),
            json!({"text": "ask-permission"}),
        )
        .await;
    assert!(st.is_success(), "{b}");
    let (_, p) = pushed(&rec, &format!("perm-{sid}")).await;
    assert_eq!(p["body"], "Allow Bash? · proj");
    assert!(!p.to_string().contains("rm x"));

    // Tasks: one notice for the task, none for its (quiet) turn.
    let (st, t) = ed
        .post(
            "/api/workspaces/team/tasks",
            json!({"project_id": l.project_id, "prompt": "Write the docs"}),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "{t}");
    let task_id = t["id"].as_i64().unwrap();
    tasks::tick(&e.state).await.unwrap();
    let t = wait_task(&mut ed, task_id, |t| t["status"] == "succeeded").await;
    let (_, p) = pushed(&rec, &format!("task-{task_id}")).await;
    assert_eq!(p["title"], "Task finished");
    assert_eq!(p["body"], format!("#{task_id} Write the docs · proj"));
    let task_sid = t["session_id"].as_str().unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(!tags(&rec).contains(&format!("reply-{task_sid}")));
    assert!(
        rec.lock().unwrap().iter().all(|(id, _)| *id == ed_sub),
        "olga heard nothing"
    );

    // Preferences turn kinds off.
    let (st, b) = ed
        .send(
            Method::PUT,
            "/api/me/push/prefs",
            json!({"tasks": false, "permissions": true, "replies": true}),
        )
        .await;
    assert_eq!((st, b["tasks"].as_bool()), (StatusCode::OK, Some(false)));
    let (_, t) = ed
        .post(
            "/api/workspaces/team/tasks",
            json!({"project_id": l.project_id, "prompt": "Again"}),
        )
        .await;
    let quiet_id = t["id"].as_i64().unwrap();
    tasks::tick(&e.state).await.unwrap();
    wait_task(&mut ed, quiet_id, |t| t["status"] == "succeeded").await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(!tags(&rec).contains(&format!("task-{quiet_id}")));

    // Removing a device; signing out drops that browser's subscription.
    assert_eq!(
        other
            .send(
                Method::DELETE,
                &format!("/api/me/push/devices/{ed_sub}"),
                json!({})
            )
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    let (st, _) = other.post("/api/auth/logout", json!({})).await;
    assert!(st.is_success());
    assert!(
        s.user_push_subscriptions(other_id)
            .await
            .unwrap()
            .is_empty()
    );
    let (st, _) = ed
        .post(
            "/api/me/push/unsubscribe",
            json!({"endpoint": "https://push.test/ed"}),
        )
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    assert!(s.user_push_subscriptions(ed_id).await.unwrap().is_empty());
}

/// A raw call with extra headers and no cookie (webhook callers).
async fn hook_call(
    router: &Router,
    method: Method,
    path: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(path)
        .header("x-forwarded-host", "localhost:3000")
        // A browser on another site could never send this; webhooks don't care.
        .header(header::ORIGIN, "https://evil.example");
    if let Some(t) = token {
        req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
    }
    let req = match body {
        Some(b) => req
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(b.to_string())),
        None => req.body(Body::empty()),
    }
    .unwrap();
    let res = router.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn schedules_run_as_their_creator() {
    use codeport_daemon::{automation, tasks};
    let l = live_env().await;
    let e = &l.e;
    let s = &e.state.store;
    let (mut ed, ed_id) = e.signed_in("eddie", false).await;
    let (mut ed2, ed2_id) = e.signed_in("erin", false).await;
    let (mut owner, owner_id) = e.signed_in("olga", false).await;
    let (mut viewer, viewer_id) = e.signed_in("vera", false).await;
    for (id, role) in [
        (ed_id, Role::Editor),
        (ed2_id, Role::Editor),
        (owner_id, Role::Owner),
        (viewer_id, Role::Viewer),
    ] {
        s.set_member(l.ws_id, id, role).await.unwrap();
    }
    let body = |cron: &str| json!({"name": "Nightly check", "project_id": l.project_id, "prompt": "check things", "cron": cron, "timezone": "Europe/Berlin"});

    assert_eq!(
        viewer
            .post("/api/workspaces/team/schedules", body("0 9 * * *"))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    let (st, b) = ed
        .post("/api/workspaces/team/schedules", body("* * * * *"))
        .await;
    assert_eq!(
        (st, b["error"].as_str()),
        (StatusCode::BAD_REQUEST, Some("invalid_schedule"))
    );
    let mut bypass = body("0 9 * * *");
    bypass["permission_mode"] = json!("bypassPermissions");
    assert_eq!(
        ed.post("/api/workspaces/team/schedules", bypass).await.0,
        StatusCode::FORBIDDEN
    );
    let (st, b) = ed
        .get("/api/schedules/preview?cron=0%209%20*%20*%201-5&timezone=UTC")
        .await;
    assert_eq!(st, StatusCode::OK, "{b}");
    assert_eq!(b["next_runs"].as_array().unwrap().len(), 5);

    let (st, sch) = ed
        .post("/api/workspaces/team/schedules", body("0 9 * * *"))
        .await;
    assert_eq!(st, StatusCode::CREATED, "{sch}");
    let id = sch["id"].as_i64().unwrap();
    assert!(sch["enabled"].as_bool().unwrap() && sch["next_run_at"].as_i64().unwrap() > now());
    assert!(
        sch["description"].as_str().unwrap().contains("09:00"),
        "{sch}"
    );
    let (_, list) = viewer.get("/api/workspaces/team/schedules").await;
    assert_eq!(
        (list[0]["id"].as_i64(), list[0]["can_manage"].as_bool()),
        (Some(id), Some(false))
    );

    // Only the creator or an owner may change it.
    assert_eq!(
        ed2.send(
            Method::PUT,
            &format!("/api/schedules/{id}"),
            body("0 10 * * *")
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let (st, b) = owner
        .send(
            Method::PUT,
            &format!("/api/schedules/{id}"),
            body("30 9 * * *"),
        )
        .await;
    assert_eq!(
        (st, b["cron"].as_str(), b["created_by"].as_i64()),
        (StatusCode::OK, Some("30 9 * * *"), Some(ed_id))
    );

    // Run now; a second run waits until the first has finished.
    let (st, r) = ed
        .post(&format!("/api/schedules/{id}/run"), json!({}))
        .await;
    assert_eq!(st, StatusCode::CREATED, "{r}");
    let first = r["task_id"].as_i64().unwrap();
    let (st, r) = ed
        .post(&format!("/api/schedules/{id}/run"), json!({}))
        .await;
    assert_eq!(
        (st, r["error"].as_str()),
        (StatusCode::CONFLICT, Some("schedule_not_run"))
    );
    let t = wait_task(&mut ed, first, |t| t["status"] == "queued").await;
    assert_eq!(
        (t["schedule_name"].as_str(), t["created_by"].as_i64()),
        (Some("Nightly check"), Some(ed_id))
    );
    tasks::tick(&e.state).await.unwrap();
    wait_task(&mut ed, first, |t| t["status"] == "succeeded").await;

    // The scheduler queues due runs and moves the timetable on.
    let past = now() - 10;
    s.schedule_ran(id, past, None, None, Some(past))
        .await
        .unwrap();
    assert_eq!(automation::tick(&e.state, now()).await.unwrap(), 1);
    let sch = s.schedule(id).await.unwrap().unwrap();
    assert!(
        sch.next_run_at.unwrap() > now()
            && sch.last_task_id != Some(first)
            && sch.last_error.is_none()
    );
    tasks::tick(&e.state).await.unwrap();
    wait_task(&mut ed, sch.last_task_id.unwrap(), |t| {
        t["status"] == "succeeded"
    })
    .await;

    // A creator who left the workspace: the schedule stops queueing and says why.
    s.remove_member(l.ws_id, ed_id).await.unwrap();
    s.schedule_ran(id, past, None, None, Some(past))
        .await
        .unwrap();
    assert_eq!(automation::tick(&e.state, now()).await.unwrap(), 0);
    let sch = s.schedule(id).await.unwrap().unwrap();
    assert!(
        sch.last_error
            .as_deref()
            .unwrap()
            .contains("no longer an editor"),
        "{:?}",
        sch.last_error
    );

    // Deleting keeps the tasks it made.
    assert_eq!(
        owner
            .send(Method::DELETE, &format!("/api/schedules/{id}"), json!({}))
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(s.task(first).await.unwrap().unwrap().schedule_id, None);
}

#[tokio::test]
async fn webhooks_queue_tasks_and_call_back() {
    use codeport_daemon::tasks;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let l = live_env().await;
    let e = &l.e;
    let s = &e.state.store;
    let (mut ed, ed_id) = e.signed_in("eddie", false).await;
    s.set_member(l.ws_id, ed_id, Role::Editor).await.unwrap();

    let (st, h) = ed
        .post("/api/workspaces/team/webhooks", json!({"name": "CI", "project_id": l.project_id, "prompt": "Review {{input}} carefully", "max_queued": 1}))
        .await;
    assert_eq!(st, StatusCode::CREATED, "{h}");
    let id = h["id"].as_i64().unwrap();
    let token = h["token"].as_str().unwrap().to_owned();
    assert!(token.starts_with("cpwh_"));
    assert_eq!(h["path"], format!("/api/hooks/{id}"));
    let (_, list) = ed.get("/api/workspaces/team/webhooks").await;
    assert!(
        list[0].get("token").is_none() && list[0].get("secret_hash").is_none(),
        "{list}"
    );

    let path = format!("/api/hooks/{id}");
    assert_eq!(
        hook_call(&e.router, Method::POST, &path, None, None)
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        hook_call(&e.router, Method::POST, &path, Some("cpwh_wrong"), None)
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        hook_call(
            &e.router,
            Method::POST,
            "/api/hooks/999",
            Some(&token),
            None
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
    let (st, b) = hook_call(
        &e.router,
        Method::POST,
        &path,
        Some(&token),
        Some(json!({"callback_url": "ftp://x"})),
    )
    .await;
    assert_eq!(
        (st, b["error"].as_str()),
        (StatusCode::BAD_REQUEST, Some("invalid_callback_url"))
    );

    // A local listener stands in for n8n's resume URL.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cb = format!("http://{}/resume", listener.local_addr().unwrap());
    let got = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let n = sock.read(&mut chunk).await.unwrap();
            buf.extend_from_slice(&chunk[..n]);
            let text = String::from_utf8_lossy(&buf).to_string();
            if let Some((head, body)) = text.split_once("\r\n\r\n") {
                let len: usize = head
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .map(|v| v.trim().parse().unwrap())
                    })
                    .unwrap_or(0);
                if body.len() >= len {
                    sock.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n")
                        .await
                        .unwrap();
                    return (
                        head.to_owned(),
                        serde_json::from_str::<Value>(body).unwrap(),
                    );
                }
            }
        }
    });

    let (st, r) = hook_call(
        &e.router,
        Method::POST,
        &path,
        Some(&token),
        Some(json!({"input": "PR #7", "title": "PR 7", "callback_url": cb})),
    )
    .await;
    assert_eq!(st, StatusCode::ACCEPTED, "{r}");
    let task_id = r["task_id"].as_i64().unwrap();
    assert_eq!(r["status_url"], format!("/api/hooks/{id}/tasks/{task_id}"));
    let t = s.task(task_id).await.unwrap().unwrap();
    assert_eq!(
        (
            t.prompt.as_str(),
            t.title.as_str(),
            t.created_by,
            t.webhook_id
        ),
        ("Review PR #7 carefully", "PR 7", Some(ed_id), Some(id))
    );

    // One run at a time for this hook.
    let (st, b) = hook_call(
        &e.router,
        Method::POST,
        &path,
        Some(&token),
        Some(json!({"input": "again"})),
    )
    .await;
    assert_eq!(
        (st, b["error"].as_str()),
        (StatusCode::TOO_MANY_REQUESTS, Some("too_many_runs"))
    );

    tasks::tick(&e.state).await.unwrap();
    let (head, body) = tokio::time::timeout(std::time::Duration::from_secs(10), got)
        .await
        .unwrap()
        .unwrap();
    assert!(
        head.to_ascii_lowercase()
            .contains(&format!("x-codeport-task: {task_id}")),
        "{head}"
    );
    assert_eq!(
        (body["id"].as_i64(), body["status"].as_str()),
        (Some(task_id), Some("succeeded"))
    );

    let (st, b) = hook_call(
        &e.router,
        Method::GET,
        &format!("{path}/tasks/{task_id}"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(
        (st, b["status"].as_str()),
        (StatusCode::OK, Some("succeeded"))
    );
    assert_eq!(
        hook_call(
            &e.router,
            Method::GET,
            &format!("{path}/tasks/{task_id}"),
            Some("cpwh_wrong"),
            None
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );

    // Rotating replaces the token; turning it off refuses calls.
    let (st, r) = ed
        .post(&format!("/api/webhooks/{id}/rotate"), json!({}))
        .await;
    assert_eq!(st, StatusCode::OK);
    let new_token = r["token"].as_str().unwrap().to_owned();
    assert_eq!(
        hook_call(&e.router, Method::POST, &path, Some(&token), None)
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    let (st, _) = ed
        .send(Method::PUT, &format!("/api/webhooks/{id}"), json!({"name": "CI", "project_id": l.project_id, "prompt": "Review {{input}}", "enabled": false}))
        .await;
    assert_eq!(st, StatusCode::OK);
    let (st, b) = hook_call(&e.router, Method::POST, &path, Some(&new_token), None).await;
    assert_eq!(
        (st, b["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("webhook_disabled"))
    );
}

/// Output of a terminal's SSE frames, decoded.
fn term_text(frames: &[Frame]) -> String {
    use base64::Engine;
    frames
        .iter()
        .filter(|f| f.0 == "out")
        .map(|f| {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(f.2["d"].as_str().unwrap())
                .unwrap();
            String::from_utf8_lossy(&bytes).into_owned()
        })
        .collect()
}

#[tokio::test]
async fn web_terminals() {
    let bin = tempfile::tempdir().unwrap();
    let fake_claude = bin.path().join("claude");
    std::fs::write(
        &fake_claude,
        "#!/bin/sh\necho \"claude-args: $*\"\nsleep 30\n",
    )
    .unwrap();
    std::fs::set_permissions(
        &fake_claude,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    let claude_bin = fake_claude.to_str().unwrap().to_owned();
    let l = live_env_with(&[
        ("CODEPORT_TERMINAL_SHELL", "/bin/sh"),
        ("CODEPORT_CLAUDE_BIN", &claude_bin),
    ])
    .await;
    let e = &l.e;
    let s = &e.state.store;
    let (mut admin, _) = e.signed_in("ada", true).await;
    let (mut ed, ed_id) = e.signed_in("eddie", false).await;
    s.set_member(l.ws_id, ed_id, Role::Editor).await.unwrap();
    let base = format!("/api/workspaces/team/projects/{}/terminals", l.project_id);

    // Default policy: admins only.
    let (st, b) = ed.get(&base).await;
    assert_eq!(
        (st, b["allowed"].as_bool()),
        (StatusCode::OK, Some(false)),
        "{b}"
    );
    let (st, b) = ed.post(&base, json!({})).await;
    assert_eq!(
        (st, b["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("terminal_admins_only"))
    );
    assert_eq!(
        admin.post(&base, json!({"rows": 0})).await.0,
        StatusCode::BAD_REQUEST
    );

    // A shell in the project folder: input in, output out.
    let (st, t) = admin.post(&base, json!({"cols": 80, "rows": 24})).await;
    assert_eq!(st, StatusCode::CREATED, "{t}");
    let id = t["id"].as_str().unwrap().to_owned();
    assert_eq!(
        (t["kind"].as_str(), t["alive"].as_bool()),
        (Some("shell"), Some(true))
    );
    let input = format!("/api/terminals/{id}/input");
    assert_eq!(
        admin
            .post(&input, json!({"data": "echo \"hi-$((40+2))\"; pwd\n"}))
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    let cookie = admin.cookie.clone().unwrap();
    let events = format!("/api/terminals/{id}/events");
    let (st, frames) = sse(&e.router, &cookie, &events, None, |f| {
        term_text(f).contains("hi-42")
            && term_text(f).contains(l.project.path().file_name().unwrap().to_str().unwrap())
    })
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        frames[0].0, "reset",
        "a fresh attach clears the screen first"
    );
    let last = frames.iter().rev().find_map(|f| f.1.clone()).unwrap();

    // Reconnecting from the last offset replays nothing old.
    assert_eq!(
        admin.post(&input, json!({"data": "echo second\n"})).await.0,
        StatusCode::NO_CONTENT
    );
    let (_, again) = sse(&e.router, &cookie, &events, Some(&last), |f| {
        term_text(f).contains("second\r\n")
    })
    .await;
    assert!(again.iter().all(|f| f.0 != "reset"));
    assert!(
        !term_text(&again).contains("hi-42"),
        "{}",
        term_text(&again)
    );
    assert_eq!(
        admin
            .post(
                &format!("/api/terminals/{id}/resize"),
                json!({"cols": 120, "rows": 40})
            )
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    // Input can carry the typing screen's size; the shell sees it.
    assert_eq!(
        admin
            .post(
                &input,
                json!({"data": "stty size\n", "cols": 77, "rows": 33})
            )
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    let (_, sized) = sse(&e.router, &cookie, &events, Some(&last), |f| {
        term_text(f).contains("33 77")
    })
    .await;
    assert!(term_text(&sized).contains("33 77"));
    assert_eq!(
        admin
            .post(&input, json!({"data": "x", "cols": 0, "rows": 33}))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );

    // Owner-only, even for other admins.
    let (mut admin2, _) = e.signed_in("adam", true).await;
    assert_eq!(admin2.get(&events).await.0, StatusCode::NOT_FOUND);
    assert_eq!(
        admin2.post(&input, json!({"data": "x"})).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        admin2
            .send(Method::DELETE, &format!("/api/terminals/{id}"), json!({}))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    let (_, mine) = admin.get("/api/terminals").await;
    assert_eq!(mine.as_array().unwrap().len(), 1);
    let (_, theirs) = admin2.get("/api/terminals").await;
    assert_eq!(theirs.as_array().unwrap().len(), 0);

    // Exit: the stream reports it and input is refused.
    admin.post(&input, json!({"data": "exit 3\n"})).await;
    let (_, done) = sse(&e.router, &cookie, &events, Some(&last), |f| {
        f.iter().any(|f| f.0 == "exit")
    })
    .await;
    assert_eq!(done.last().unwrap().2["code"], 3);
    assert_eq!(
        admin.post(&input, json!({"data": "x"})).await.0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        admin
            .send(Method::DELETE, &format!("/api/terminals/{id}"), json!({}))
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(admin.get(&events).await.0, StatusCode::NOT_FOUND);

    // An interactive Claude gets the workspace's permission mode and rules.
    let (st, c) = admin.post(&base, json!({"kind": "claude"})).await;
    assert_eq!(st, StatusCode::CREATED, "{c}");
    let cid = c["id"].as_str().unwrap();
    let (_, out) = sse(
        &e.router,
        &cookie,
        &format!("/api/terminals/{cid}/events"),
        None,
        |f| term_text(f).contains("claude-args"),
    )
    .await;
    let text = term_text(&out);
    assert!(text.contains("--permission-mode acceptEdits"), "{text}");
    assert!(text.contains("--settings"), "{text}");

    // Resuming: refused while Codeport runs the session ...
    let (st, b) = admin
        .post(
            "/api/sessions",
            json!({"workspace": "team", "project_id": l.project_id, "prompt": "hello"}),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "{b}");
    let sid = b["session_id"].as_str().unwrap().to_owned();
    until(&e.router, &cookie, &sid, |st| st["busy"] == false).await;
    let (st, b) = admin
        .post(&base, json!({"kind": "claude", "session_id": sid}))
        .await;
    assert_eq!(
        (st, b["error"].as_str()),
        (StatusCode::CONFLICT, Some("session_live"))
    );
    assert_eq!(
        admin
            .post(&base, json!({"kind": "shell", "session_id": sid}))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    // ... and Codeport won't start it while a terminal holds it.
    assert_eq!(
        admin
            .post(&format!("/api/sessions/{sid}/stop"), json!({}))
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    for _ in 0..250 {
        if e.state.live.get(&sid).is_none() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let slug = l.claude.path().join("projects/x");
    std::fs::create_dir_all(&slug).unwrap();
    let cwd = std::fs::canonicalize(l.project.path()).unwrap();
    let rec = json!({"type": "user", "uuid": "u-1", "parentUuid": null, "sessionId": sid,
        "cwd": cwd, "timestamp": "2026-12-01T10:00:00Z", "message": {"role": "user", "content": "hello"}});
    std::fs::write(slug.join(format!("{sid}.jsonl")), rec.to_string()).unwrap();
    e.state.indexer.as_ref().unwrap().scan().await.unwrap();
    let (st, r) = admin
        .post(&base, json!({"kind": "claude", "session_id": sid}))
        .await;
    assert_eq!(st, StatusCode::CREATED, "{r}");
    assert_eq!(r["resume"].as_str(), Some(sid.as_str()));
    let rid = r["id"].as_str().unwrap().to_owned();
    let (_, out) = sse(
        &e.router,
        &cookie,
        &format!("/api/terminals/{rid}/events"),
        None,
        |f| term_text(f).contains("claude-args"),
    )
    .await;
    assert!(
        term_text(&out).contains(&format!("--resume {sid}")),
        "{}",
        term_text(&out)
    );
    let (st, b) = admin
        .post(&base, json!({"kind": "claude", "session_id": sid}))
        .await;
    assert_eq!(
        (st, b["error"].as_str()),
        (StatusCode::CONFLICT, Some("session_in_terminal"))
    );
    let (st, b) = admin
        .post(
            &format!("/api/sessions/{sid}/messages"),
            json!({"text": "again"}),
        )
        .await;
    assert_eq!(
        (st, b["error"].as_str()),
        (StatusCode::CONFLICT, Some("session_in_terminal")),
        "{b}"
    );
    // Closing the terminal frees the session again.
    admin
        .send(Method::DELETE, &format!("/api/terminals/{rid}"), json!({}))
        .await;
    assert!(!e.state.terminals.holds_session(&sid));

    // Audit trail.
    let actions: Vec<String> = s
        .list_audit(&codeport_store::AuditQuery {
            before_id: None,
            user_id: None,
            action: Some("terminal"),
            limit: 50,
        })
        .await
        .unwrap()
        .into_iter()
        .map(|a| a.action)
        .collect();
    assert!(actions.iter().any(|a| a == "terminal.open"));
    assert!(actions.iter().any(|a| a == "terminal.close"));
    e.state.terminals.stop_all();
}

#[tokio::test]
async fn web_terminal_policies() {
    use codeport_daemon::routes::terminal::still_allowed;
    let l = live_env_with(&[
        ("CODEPORT_TERMINAL", "editors"),
        ("CODEPORT_TERMINAL_SHELL", "/bin/sh"),
    ])
    .await;
    let e = &l.e;
    let s = &e.state.store;
    let (mut ed, ed_id) = e.signed_in("eddie", false).await;
    let (mut viewer, viewer_id) = e.signed_in("vera", false).await;
    s.set_member(l.ws_id, ed_id, Role::Editor).await.unwrap();
    s.set_member(l.ws_id, viewer_id, Role::Viewer)
        .await
        .unwrap();
    let base = format!("/api/workspaces/team/projects/{}/terminals", l.project_id);

    assert_eq!(viewer.post(&base, json!({})).await.0, StatusCode::FORBIDDEN);
    let (st, t) = ed.post(&base, json!({})).await;
    assert_eq!(st, StatusCode::CREATED, "{t}");
    let term = e.state.terminals.get(t["id"].as_str().unwrap()).unwrap();
    assert!(still_allowed(&e.state, &term).await.unwrap());

    // Losing the editor role ends access (the sweep then closes it).
    s.set_member(l.ws_id, ed_id, Role::Viewer).await.unwrap();
    assert!(!still_allowed(&e.state, &term).await.unwrap());
    s.set_member(l.ws_id, ed_id, Role::Editor).await.unwrap();
    assert!(still_allowed(&e.state, &term).await.unwrap());
    s.unassign_project(l.ws_id, l.project_id).await.unwrap();
    assert!(!still_allowed(&e.state, &term).await.unwrap());
    e.state.terminals.stop_all();

    // Turned off: nobody, admins included.
    let off = live_env_with(&[("CODEPORT_TERMINAL", "off")]).await;
    let (mut admin, _) = off.e.signed_in("ada", true).await;
    let (st, b) = admin
        .post(
            &format!("/api/workspaces/team/projects/{}/terminals", off.project_id),
            json!({}),
        )
        .await;
    assert_eq!(
        (st, b["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("terminal_disabled"))
    );
}
