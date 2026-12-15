use std::{
    net::{Ipv4Addr, SocketAddr},
    os::fd::{FromRawFd, RawFd},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use anyhow::Context;
use broadcom_proxy::{
    app::{App, Endpoints},
    config::{Config, ensure_secret, expand_home, read_secret},
    connect, manage,
    oauth::{self, Provider, Status},
    sampler,
};

/// How long requests in flight get to finish after SIGTERM.
const DRAIN: Duration = Duration::from_mins(10);

const USAGE: &str = "\
usage: broadcom-proxy [config.json]        run the pool
       broadcom-proxy login [config.json]  add a Claude account
       broadcom-proxy connect <url>        point Claude Code on this machine at the pool at <url>,
                                           with the key in BROADCOM_KEY or asked for
       broadcom-proxy codex [account]      list the ChatGPT logins, or sign Codex in to one
                                           (an email or file name) through the running pool

The config defaults to ~/.config/broadcom-proxy/config.json; without one, every default applies.";

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return Ok(());
    }
    if args.first().is_some_and(|a| a == "connect") {
        let url = args.get(1).with_context(|| USAGE.to_string())?;
        return connect(url.trim_end_matches('/')).await;
    }
    if args.first().is_some_and(|a| a == "codex") {
        return codex(args.get(1).map(String::as_str)).await;
    }
    let login = args.first().is_some_and(|a| a == "login");
    if login {
        args.remove(0);
    }
    let path = args.first().map_or_else(
        || PathBuf::from("~/.config/broadcom-proxy/config.json"),
        PathBuf::from,
    );
    let path = broadcom_proxy::config::expand_home(&path);
    let (config, revision) = Config::load(&path)?;
    for (file, what) in [
        (&config.client_keys_file, "client key"),
        (&config.management_key_file, "management key"),
    ] {
        if ensure_secret(file)? {
            println!("wrote a new {what} to {}", file.display());
        }
    }
    if login {
        return add_account(Arc::new(App::new(
            path,
            config,
            revision,
            Endpoints::default(),
        )?))
        .await;
    }
    let listener = listener(&config)?;
    let app = Arc::new(App::new(path, config, revision, Endpoints::default())?);
    {
        let state = app.state();
        println!(
            "broadcom-proxy on {}: {} plan accounts, {} API keys, account owner: {}",
            listener.local_addr()?,
            state.accounts.len(),
            state.keys.len(),
            app.config.account_owner
        );
    }

    tokio::spawn(every(
        app.clone(),
        Duration::from_mins(1),
        |app| async move { sampler::sample(&app).await },
    ));
    if app.config.account_owner {
        tokio::spawn(every(
            app.clone(),
            Duration::from_mins(15),
            |app| async move { oauth::refresh_due(&app).await },
        ));
    }
    tokio::spawn(manage::run_live(app.clone()));
    tokio::spawn({
        let live = app.live.clone();
        async move { live.run_stale().await }
    });

    let stopping = Arc::new(tokio::sync::Notify::new());
    let server =
        axum::serve(listener, broadcom_proxy::router(app.clone())).with_graceful_shutdown({
            let stopping = stopping.clone();
            async move {
                shutdown().await;
                app.live.close();
                stopping.notify_one();
            }
        });
    tokio::select! {
        served = server => served?,
        () = async { stopping.notified().await; tokio::time::sleep(DRAIN).await } => {
            eprintln!("stopping with requests still running after {} minutes", DRAIN.as_secs() / 60);
        }
    }
    Ok(())
}

/// Signs a Claude account in from the terminal and saves its login with the others.
async fn add_account(app: Arc<App>) -> anyhow::Result<()> {
    let started = oauth::start(&app, Provider::Claude, None).await?;
    println!(
        "Open this link, sign in to the Claude account to add, and paste the code it shows:\n\n{}\n",
        started.url
    );
    let mut code = String::new();
    std::io::stdin().read_line(&mut code)?;
    let code = code.trim().split('#').next().unwrap_or_default();
    if let Status::Error { error } = oauth::finish_claude(&app, &started.state, code).await {
        anyhow::bail!(error);
    }
    println!(
        "Saved in {}. A running proxy picks it up within a minute.",
        app.config.credentials_dir.display()
    );
    Ok(())
}

/// Checks the pool takes the key, writes it into Claude Code's settings, then has Claude Code
/// answer once through it.
async fn connect(url: &str) -> anyhow::Result<()> {
    let key = match std::env::var("BROADCOM_KEY") {
        Ok(key) => key,
        Err(_) => rpassword::prompt_password(format!("Client key for {url}: "))
            .context("no BROADCOM_KEY set and no terminal to ask for it")?,
    };
    let key = key.trim();
    connect::check(url, key).await?;
    let settings = connect::settings_path();
    connect::write(&settings, url, key)?;
    println!("Claude Code now uses {url} ({}).", settings.display());

    let reply = tokio::process::Command::new("claude")
        .args(["-p", "--model", "haiku", "Reply with the word ok."])
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(Duration::from_mins(2), reply).await {
        Ok(Ok(out)) if out.status.success() => {
            println!(
                "It answered through the pool: {}",
                String::from_utf8_lossy(&out.stdout).trim()
            );
            Ok(())
        }
        Ok(Ok(out)) => anyhow::bail!(
            "Claude Code got no answer through {url}: {}{}",
            String::from_utf8_lossy(&out.stdout).trim(),
            String::from_utf8_lossy(&out.stderr).trim()
        ),
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => {
            println!("Claude Code isn't installed here yet; it will use the pool once it is.");
            Ok(())
        }
        Ok(Err(e)) => Err(e).context("running claude"),
        Err(_) => anyhow::bail!("Claude Code got no answer through {url} in 2 minutes"),
    }
}

/// Asks the running pool to sign Codex in to `account`, then lists the ChatGPT logins with
/// the one Codex is on marked.
async fn codex(account: Option<&str>) -> anyhow::Result<()> {
    let (config, _) = Config::load(&expand_home(Path::new(
        "~/.config/broadcom-proxy/config.json",
    )))?;
    let key = read_secret(&config.management_key_file)?;
    let ip = config.listen.ip();
    let at = SocketAddr::new(
        if ip.is_unspecified() {
            Ipv4Addr::LOCALHOST.into()
        } else {
            ip
        },
        config.listen.port(),
    );
    let base = format!("http://{at}/v8/management");
    let http = reqwest::Client::new();
    let reach = |e| anyhow::Error::new(e).context(format!("reaching the pool at {at}"));
    if let Some(account) = account {
        let response = http
            .post(format!("{base}/codex/use"))
            .bearer_auth(&key)
            .json(&serde_json::json!({"account": account}))
            .send()
            .await
            .map_err(reach)?;
        let ok = response.status().is_success();
        let body: serde_json::Value = response.json().await.unwrap_or_default();
        if !ok {
            anyhow::bail!("{}", body["error"].as_str().unwrap_or("the pool refused"));
        }
        println!(
            "Codex now signs in as {}. New Codex sessions use it; restart running ones.\n",
            body["email"].as_str().unwrap_or(account)
        );
    }
    let list: serde_json::Value = http
        .get(format!("{base}/credentials"))
        .bearer_auth(&key)
        .send()
        .await
        .map_err(reach)?
        .json()
        .await?;
    let logins: Vec<&serde_json::Value> = list["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| f["provider"] == "codex")
        .collect();
    if logins.is_empty() {
        println!("No ChatGPT login yet: add one on the dashboard's Accounts page.");
    }
    for f in logins {
        let mark = if f["codex_active"] == true { "*" } else { " " };
        let off = if f["disabled"] == true {
            "  (disabled)"
        } else {
            ""
        };
        println!(
            "{mark} {}  {}{off}",
            f["email"].as_str().unwrap_or(""),
            f["name"].as_str().unwrap_or("")
        );
    }
    Ok(())
}

/// The socket systemd passed in, which holds the port across restarts, or a fresh one.
#[allow(unsafe_code)]
fn listener(config: &Config) -> anyhow::Result<tokio::net::TcpListener> {
    const FIRST_PASSED_FD: RawFd = 3;
    let passed = std::env::var("LISTEN_PID")
        .ok()
        .and_then(|p| p.parse::<u32>().ok())
        == Some(std::process::id());
    let socket = if passed {
        // SAFETY: systemd hands this process the listening socket as fd 3 and nothing else owns it.
        unsafe { std::net::TcpListener::from_raw_fd(FIRST_PASSED_FD) }
    } else {
        std::net::TcpListener::bind(config.listen)
            .with_context(|| format!("binding {}", config.listen))?
    };
    socket.set_nonblocking(true)?;
    Ok(tokio::net::TcpListener::from_std(socket)?)
}

/// Runs `job` now and then every `period`.
async fn every<F, Fut>(app: Arc<App>, period: Duration, job: F)
where
    F: Fn(Arc<App>) -> Fut,
    Fut: Future<Output = ()>,
{
    let mut tick = tokio::time::interval(period);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        job(app.clone()).await;
    }
}

/// SIGTERM or Ctrl-C.
async fn shutdown() {
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("SIGTERM handler");
    tokio::select! {
        _ = term.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
    }
}
