//! Handing one ChatGPT login to Codex: the proxy writes it into Codex's `auth.json` and
//! rewrites that file each time it refreshes the login. Codex rereads the file before it
//! refreshes a token itself and keeps a newer one it finds there, and the proxy refreshes
//! hours before Codex would, so the proxy stays the login's one refresher.

use std::path::{Path, PathBuf};

use axum::http::StatusCode;
use serde_json::{Map, Value, json};

use crate::{accounts::Login, app::App, files, oauth};

/// The ChatGPT account Codex is signed in to, from its `auth.json`.
pub fn active_account(path: &Path) -> Option<String> {
    read(path)?
        .pointer("/tokens/account_id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(String::from)
}

fn read(path: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// Writes `login` into Codex's `auth.json`, in the shape `codex login` writes.
pub fn write(path: &Path, login: &Login) -> std::io::Result<()> {
    let file = json!({
        "auth_mode": "chatgpt",
        "OPENAI_API_KEY": null,
        "tokens": {
            "id_token": login.get("id_token"),
            "access_token": login.get("access_token"),
            "refresh_token": login.get("refresh_token"),
            "account_id": login.get("account_id"),
        },
        "last_refresh": files::utc(files::now_ms()),
    });
    // WHY: renames over a symlink instead of writing through it: codex-auth links auth.json to
    // its saved copy of one account, which must not end up holding another account's tokens.
    files::write_json(path, &file)
}

/// After the proxy writes new tokens onto `login`: if Codex runs on it, Codex gets them too.
pub fn sync(app: &App, login: &Login) {
    let account = login.get("account_id");
    if login.kind() != "codex" || account.is_empty() {
        return;
    }
    let path = app.config.codex_auth_file();
    if active_account(&path).as_deref() != Some(account) {
        return;
    }
    if let Err(err) = write(&path, login) {
        eprintln!("write {}: {err}", path.display());
    }
}

/// Tokens Codex refreshed on its own, newer than `login`'s, as fields to write onto it. Codex
/// refreshes only after a refused request that rereading the file didn't fix, and that
/// refresh spent the login's refresh token, so the proxy has to carry on from Codex's.
pub fn newer(app: &App, login: &Login) -> Option<Map<String, Value>> {
    let account = login.get("account_id");
    if login.kind() != "codex" || account.is_empty() {
        return None;
    }
    let file = read(&app.config.codex_auth_file())?;
    let tokens = file.get("tokens")?;
    let text = |key: &str| tokens.get(key).and_then(Value::as_str).unwrap_or("");
    if text("account_id") != account
        || text("refresh_token").is_empty()
        || text("refresh_token") == login.get("refresh_token")
    {
        return None;
    }
    let expires = oauth::jwt_claims(text("access_token"))
        .get("exp")
        .and_then(Value::as_i64)?
        * 1000;
    if expires <= login.expires_at().unwrap_or(0) {
        return None;
    }
    let mut fields = Map::new();
    for key in ["access_token", "refresh_token", "id_token"] {
        if !text(key).is_empty() {
            fields.insert(key.into(), text(key).into());
        }
    }
    fields.insert("expired".into(), files::local(expires).into());
    Some(fields)
}

/// Signs Codex in to the ChatGPT login `account` names, by file name or email: refreshed
/// first if it's due, then written under the refresh lock, so no refresh lands in between.
/// Whatever Codex was signed in to that the proxy doesn't hold is kept beside `auth.json`.
pub async fn switch(app: &App, account: &str) -> Result<Login, (StatusCode, String)> {
    let path = find(app, account)?;
    oauth::refresh_if(app, &path, oauth::due)
        .await
        .map_err(|err| {
            (
                StatusCode::BAD_GATEWAY,
                format!("Couldn't refresh it: {err}"),
            )
        })?;
    let _one = app.refreshing.lock().await;
    let (login, known) = {
        let state = app.state();
        let login = state.others.iter().find(|l| l.path == path).cloned();
        let known: Vec<String> = state
            .others
            .iter()
            .map(|l| l.get("account_id").to_string())
            .collect();
        (login, known)
    };
    let login = login.ok_or((StatusCode::NOT_FOUND, "The login was removed.".into()))?;
    let auth = app.config.codex_auth_file();
    let failed = |err: std::io::Error| (StatusCode::INTERNAL_SERVER_ERROR, err.to_string());
    if let Ok(bytes) = std::fs::read(&auth) {
        match active_account(&auth) {
            Some(id) if known.contains(&id) => {}
            id => {
                files::write_atomic(&backup_path(&auth, id.as_deref()), &bytes).map_err(failed)?;
            }
        }
    }
    write(&auth, &login).map_err(failed)?;
    app.changed.notify_one();
    Ok(login)
}

fn find(app: &App, account: &str) -> Result<PathBuf, (StatusCode, String)> {
    let state = app.state();
    let named = |l: &&Login| l.name() == account || l.get("email").eq_ignore_ascii_case(account);
    let found: Vec<&Login> = state
        .others
        .iter()
        .filter(|l| l.kind() == "codex")
        .filter(named)
        .collect();
    match found.as_slice() {
        [login] if login.disabled() => Err((
            StatusCode::CONFLICT,
            format!("{account} is disabled; enable it first."),
        )),
        [login] => Ok(login.path.clone()),
        [] if state.accounts.iter().map(|a| &a.login).any(|l| named(&l)) => Err((
            StatusCode::CONFLICT,
            format!("{account} is a Claude login; Codex takes a ChatGPT one."),
        )),
        [] => Err((
            StatusCode::NOT_FOUND,
            format!("No ChatGPT login named {account}."),
        )),
        _ => Err((
            StatusCode::CONFLICT,
            format!("{account} has several ChatGPT logins; name its file instead."),
        )),
    }
}

/// `auth.json.before-broadcom-<account>` beside `auth`, one per account so none overwrites another's.
fn backup_path(auth: &Path, account: Option<&str>) -> PathBuf {
    let name = auth
        .file_name()
        .map_or_default(|n| n.to_string_lossy().into_owned());
    auth.with_file_name(match account {
        Some(id) => format!("{name}.before-broadcom-{id}"),
        None => format!("{name}.before-broadcom"),
    })
}
