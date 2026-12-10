//! Repository behavior that security depends on.

use codeport_store::{AuditQuery, NewAudit, NewSession, NewUser, Role, Store, StoreError, now};

async fn store() -> Store {
    Store::open_in_memory().await.unwrap()
}

async fn user(s: &Store, name: &str, admin: bool) -> i64 {
    s.create_user(&NewUser {
        username: name,
        display_name: name,
        password_hash: "h",
        is_admin: admin,
        must_change_password: false,
    })
    .await
    .unwrap()
    .id
}

#[tokio::test]
async fn duplicate_username_is_conflict() {
    let s = store().await;
    user(&s, "alice", true).await;
    let dup = s
        .create_user(&NewUser {
            username: "ALICE",
            display_name: "",
            password_hash: "h",
            is_admin: false,
            must_change_password: false,
        })
        .await;
    assert!(matches!(dup, Err(StoreError::Conflict(_))));
    assert_eq!(s.count_active_admins().await.unwrap(), 1);
}

#[tokio::test]
async fn lockout_backs_off_and_resets() {
    let s = store().await;
    let id = user(&s, "bob", false).await;
    for _ in 0..4 {
        assert_eq!(s.record_login_failure(id, 5, 60, 3600).await.unwrap(), None);
    }
    let first = s
        .record_login_failure(id, 5, 60, 3600)
        .await
        .unwrap()
        .unwrap();
    assert!((first - now() - 60).abs() <= 1);
    let second = s
        .record_login_failure(id, 5, 60, 3600)
        .await
        .unwrap()
        .unwrap();
    assert!((second - now() - 120).abs() <= 1);
    for _ in 0..30 {
        s.record_login_failure(id, 5, 60, 3600).await.unwrap();
    }
    let u = s.user_by_id(id).await.unwrap().unwrap();
    assert!(u.is_locked(now()));
    assert!(u.locked_until.unwrap() - now() <= 3600);
    s.record_login_success(id).await.unwrap();
    let u = s.user_by_id(id).await.unwrap().unwrap();
    assert_eq!(u.failed_logins, 0);
    assert!(!u.is_locked(now()));
}

#[tokio::test]
async fn totp_steps_and_recovery_codes_are_single_use() {
    let s = store().await;
    let id = user(&s, "carol", false).await;
    s.set_totp_pending(id, b"enc").await.unwrap();
    s.enable_totp(id, 100, &[b"a".to_vec(), b"b".to_vec()])
        .await
        .unwrap();
    assert!(!s.advance_totp_step(id, 100).await.unwrap(), "replay");
    assert!(!s.advance_totp_step(id, 99).await.unwrap(), "older");
    assert!(s.advance_totp_step(id, 101).await.unwrap());

    assert!(s.use_recovery_code(id, b"a").await.unwrap());
    assert!(!s.use_recovery_code(id, b"a").await.unwrap());
    assert!(!s.use_recovery_code(id, b"zzz").await.unwrap());
    assert_eq!(s.unused_recovery_codes(id).await.unwrap(), 1);

    s.disable_totp(id).await.unwrap();
    let u = s.user_by_id(id).await.unwrap().unwrap();
    assert!(!u.totp_enabled && u.totp_secret_enc.is_none());
    assert_eq!(s.unused_recovery_codes(id).await.unwrap(), 0);
}

#[tokio::test]
async fn sessions_revoke_and_liveness() {
    let s = store().await;
    let id = user(&s, "dave", false).await;
    let mk = |h: &'static [u8]| NewSession {
        user_id: id,
        token_hash: h,
        mfa_pending: false,
        ip: Some("10.0.0.1"),
        user_agent: Some("test"),
        expires_at: now() + 3600,
    };
    let a = s.create_session(&mk(b"a")).await.unwrap();
    s.create_session(&mk(b"b")).await.unwrap();
    assert!(a.is_live(now(), 600));
    assert!(!a.is_live(now() + 601, 600), "idle timeout");
    assert!(!a.is_live(now() + 3601, 1_000_000), "absolute lifetime");
    assert_eq!(s.list_user_sessions(id, 600).await.unwrap().len(), 2);

    // Log out other devices: keeps the caller's session.
    assert_eq!(s.revoke_user_sessions(id, Some(a.id)).await.unwrap(), 1);
    let b = s.session_by_token_hash(b"b").await.unwrap().unwrap();
    assert!(!b.is_live(now(), 600));
    let other = user(&s, "eve", false).await;
    assert!(
        !s.revoke_user_session(other, a.id).await.unwrap(),
        "not theirs"
    );
    assert!(s.revoke_user_session(id, a.id).await.unwrap());
}

#[tokio::test]
async fn workspaces_members_and_project_access() {
    let s = store().await;
    let alice = user(&s, "alice", false).await;
    let bob = user(&s, "bob", false).await;
    let ws = s.create_workspace("Team", "team").await.unwrap();
    assert!(matches!(
        s.create_workspace("Again", "TEAM").await,
        Err(StoreError::Conflict(_))
    ));
    s.set_member(ws.id, alice, Role::Owner).await.unwrap();
    s.set_member(ws.id, bob, Role::Viewer).await.unwrap();
    s.set_member(ws.id, bob, Role::Editor).await.unwrap();
    assert_eq!(s.member_role(ws.id, bob).await.unwrap(), Some(Role::Editor));
    assert_eq!(s.count_owners(ws.id).await.unwrap(), 1);
    let mine = s.list_user_workspaces(bob).await.unwrap();
    assert_eq!(mine.len(), 1);
    assert_eq!(mine[0].1, Role::Editor);
    assert_eq!(mine[0].0.slug, "team");

    let root = s.create_root("/srv/code", "code").await.unwrap();
    let p = s
        .create_project(root.id, "/srv/code/app", "app")
        .await
        .unwrap();
    assert!(s.user_projects(bob).await.unwrap().is_empty());
    s.assign_project(ws.id, p.id).await.unwrap();
    s.assign_project(ws.id, p.id).await.unwrap(); // idempotent
    assert_eq!(s.user_projects(bob).await.unwrap().len(), 1);

    // Disabling the root hides its projects everywhere.
    s.update_root(root.id, None, Some(false)).await.unwrap();
    assert!(s.user_projects(bob).await.unwrap().is_empty());
    assert!(s.workspace_projects(ws.id).await.unwrap().is_empty());
    s.update_root(root.id, None, Some(true)).await.unwrap();

    assert!(s.remove_member(ws.id, bob).await.unwrap());
    assert!(s.user_projects(bob).await.unwrap().is_empty());

    assert!(!s.workspace_requires_2fa(alice).await.unwrap());
    s.update_workspace(
        ws.id,
        &codeport_store::WorkspacePatch {
            require_2fa: Some(true),
            default_model: Some(Some("opus".into())),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert!(s.workspace_requires_2fa(alice).await.unwrap());
    let ws = s.workspace_by_slug("team").await.unwrap().unwrap();
    assert_eq!(ws.default_model.as_deref(), Some("opus"));

    // Deleting the root removes its projects and assignments.
    assert!(s.delete_root(root.id).await.unwrap());
    assert!(s.project_by_id(p.id).await.unwrap().is_none());
}

#[tokio::test]
async fn settings_roundtrip() {
    let s = store().await;
    assert_eq!(s.setting::<bool>("x").await.unwrap(), None);
    s.set_setting("x", &true).await.unwrap();
    s.set_setting("x", &false).await.unwrap();
    assert_eq!(s.setting::<bool>("x").await.unwrap(), Some(false));
}

#[tokio::test]
async fn audit_filters_and_pages() {
    let s = store().await;
    let id = user(&s, "frank", true).await;
    for action in ["auth.login.ok", "auth.login.fail", "user.create", "authz.x"] {
        s.audit(&NewAudit {
            user_id: Some(id),
            action,
            ..Default::default()
        })
        .await
        .unwrap();
    }
    let q = |action, before_id, limit| AuditQuery {
        action,
        before_id,
        limit,
        user_id: None,
    };
    let auth = s.list_audit(&q(Some("auth"), None, 50)).await.unwrap();
    assert_eq!(auth.len(), 2, "prefix is dotted: authz.x excluded");
    assert_eq!(auth[0].username.as_deref(), Some("frank"));
    let page1 = s.list_audit(&q(None, None, 2)).await.unwrap();
    assert_eq!(page1[0].action, "authz.x");
    let page2 = s.list_audit(&q(None, Some(page1[1].id), 2)).await.unwrap();
    assert_eq!(page2.len(), 2);
    assert_eq!(page2[1].action, "auth.login.ok");
}

fn indexed(id: &str, cwd: &str, last: i64) -> codeport_store::IndexedSession {
    codeport_store::IndexedSession {
        session_id: id.into(),
        jsonl_path: format!("/c/projects/x/{id}.jsonl"),
        cwd: Some(cwd.into()),
        title: Some(format!("title {id}")),
        last_activity: Some(last),
        message_count: 2,
        file_size: 10,
        file_mtime_ms: 1000,
        ..Default::default()
    }
}

#[tokio::test]
async fn session_index_maps_cwd_to_workspace_projects() {
    let s = store().await;
    let root = s.create_root("/srv", "").await.unwrap();
    let app = s.create_project(root.id, "/srv/app", "app").await.unwrap();
    let lib = s
        .create_project(root.id, "/srv/app/lib", "lib")
        .await
        .unwrap();
    let other = s
        .create_project(root.id, "/srv/other", "other")
        .await
        .unwrap();
    let ws = s.create_workspace("Team", "team").await.unwrap();
    for p in [&app, &lib] {
        s.assign_project(ws.id, p.id).await.unwrap();
    }

    s.upsert_indexed_session(&indexed("s1", "/srv/app", 10))
        .await
        .unwrap();
    s.upsert_indexed_session(&indexed("s2", "/srv/app/lib/src", 30))
        .await
        .unwrap();
    s.upsert_indexed_session(&indexed("s3", "/srv/application", 20))
        .await
        .unwrap(); // not a prefix match
    s.upsert_indexed_session(&indexed("s4", "/srv/other", 40))
        .await
        .unwrap();

    let all = s.workspace_sessions(ws.id, None, 50, 0).await.unwrap();
    let ids: Vec<_> = all
        .iter()
        .map(|w| (w.session.session_id.as_str(), w.project_id))
        .collect();
    // s2 is in nested projects: the innermost (lib) wins.
    assert_eq!(ids, [("s2", lib.id), ("s1", app.id)]);
    let only_app = s
        .workspace_sessions(ws.id, Some(app.id), 50, 0)
        .await
        .unwrap();
    assert_eq!(only_app.len(), 2, "app also contains lib's folder");
    assert_eq!(
        s.workspace_sessions(ws.id, None, 1, 1).await.unwrap()[0]
            .session
            .session_id,
        "s1"
    );

    assert_eq!(
        s.workspaces_for_cwd("/srv/app/lib/src").await.unwrap(),
        [(ws.id, lib.id), (ws.id, app.id)]
    );
    assert!(s.workspaces_for_cwd("/srv/other").await.unwrap().is_empty());
    let _ = other;

    // Origins are Codeport's own and survive re-indexing.
    let u = user(&s, "alice", false).await;
    assert_eq!(s.claude_session("s1").await.unwrap().unwrap().origin, "cli");
    s.set_session_origin("s1", "web", Some(u), Some(ws.id))
        .await
        .unwrap();
    assert!(s.set_session_origin("s1", "cli", None, None).await.is_err());
    let mut again = indexed("s1", "/srv/app", 50);
    again.title = Some("renamed".into());
    s.upsert_indexed_session(&again).await.unwrap();
    let got = s.claude_session("s1").await.unwrap().unwrap();
    assert_eq!(
        (
            got.origin.as_str(),
            got.started_by.as_deref(),
            got.title.as_deref()
        ),
        ("web", Some("alice"), Some("renamed"))
    );

    // Prompts link to the uuid the CLI echoed, once each.
    let p1 = s.record_prompt("s1", u).await.unwrap();
    let p2 = s.record_prompt("s1", u).await.unwrap();
    s.record_prompt("s1", u).await.unwrap(); // never echoed
    s.link_prompt(p1, "m1").await.unwrap();
    s.link_prompt(p1, "m9").await.unwrap(); // already linked: ignored
    s.link_prompt(p2, "m1").await.unwrap(); // uuid taken: ignored
    s.link_prompt(p2, "m2").await.unwrap();
    let mut senders = s.prompt_senders("s1").await.unwrap();
    senders.sort();
    assert_eq!(
        senders,
        [("m1".into(), "alice".into()), ("m2".into(), "alice".into())]
    );

    // A disabled root hides its sessions.
    s.update_root(root.id, None, Some(false)).await.unwrap();
    assert!(
        s.workspace_sessions(ws.id, None, 50, 0)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(s.workspaces_for_cwd("/srv/app").await.unwrap().is_empty());
    s.update_root(root.id, None, Some(true)).await.unwrap();

    assert_eq!(s.indexed_file_stamps().await.unwrap().len(), 4);
    s.delete_indexed_path("/c/projects/x/s1.jsonl")
        .await
        .unwrap();
    assert!(s.claude_session("s1").await.unwrap().is_none());
}
