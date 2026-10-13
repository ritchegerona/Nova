use nova::app::App;
use nova::web_server::WebServer;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

fn main() -> io::Result<()> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(run())
}

async fn run() -> io::Result<()> {
    install_panic_hook();
    log_event(&format!(
        "start v{} (pid {})",
        env!("CARGO_PKG_VERSION"),
        std::process::id()
    ));

    // `nova --worktree <branch>`: create/reuse a managed git worktree and
    // open the agent inside it, so parallel agents never share a checkout.
    let mut args = std::env::args().skip(1);
    let mut worktree_branch: Option<String> = None;
    let mut cfg = nova::config::Config::load();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--worktree" => match args.next() {
                Some(b) if !b.starts_with('-') => worktree_branch = Some(b),
                Some(other) => {
                    eprintln!("nova: --worktree needs a branch name (got {other})");
                    return Ok(());
                }
                None => {
                    eprintln!("nova: --worktree needs a branch name");
                    return Ok(());
                }
            },
            "web" => {
                return run_web(cfg).await;
            }
            #[cfg(feature = "desktop")]
            "desktop" => {
                return run_desktop(cfg).await;
            }
            "update" => {
                return nova::update::run();
            }
            "run" => {
                let mut run_args = nova::run_mode::RunArgs {
                    prompt: None,
                    continue_: false,
                    format: nova::run_mode::RunFormat::Text,
                    file: None,
                    model: None,
                    session: None,
                    auto: false,
                };
                let mut prompt_parts: Vec<String> = Vec::new();
                while let Some(arg) = args.next() {
                    match arg.as_str() {
                        "--continue" => run_args.continue_ = true,
                        "--format" => match args.next() {
                            Some(f) => match nova::run_mode::RunFormat::parse(&f) {
                                Some(fmt) => run_args.format = fmt,
                                None => {
                                    eprintln!("nova run: --format needs text|json (got {f})");
                                    return Ok(());
                                }
                            },
                            None => {
                                eprintln!("nova run: --format needs a value");
                                return Ok(());
                            }
                        },
                        "--file" => match args.next() {
                            Some(p) => run_args.file = Some(PathBuf::from(p)),
                            None => {
                                eprintln!("nova run: --file needs a path");
                                return Ok(());
                            }
                        },
                        "--model" => match args.next() {
                            Some(m) => run_args.model = Some(m),
                            None => {
                                eprintln!("nova run: --model needs an id");
                                return Ok(());
                            }
                        },
                        "--session" => match args.next() {
                            Some(s) => run_args.session = Some(s),
                            None => {
                                eprintln!("nova run: --session needs an id");
                                return Ok(());
                            }
                        },
                        "--auto" => run_args.auto = true,
                        other if !other.starts_with('-') => prompt_parts.push(other.to_string()),
                        other => {
                            eprintln!("nova run: unknown flag `{other}`");
                            return Ok(());
                        }
                    }
                }
                if !prompt_parts.is_empty() {
                    run_args.prompt = Some(prompt_parts.join(" "));
                }
                return nova::run_mode::run_mode(run_args).await;
            }
            "--version" | "-V" => {
                println!("nova {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--help" | "-h" => {
                println!(
                    "nova {} - AI assistant (web dashboard + desktop app)",
                    env!("CARGO_PKG_VERSION")
                );
                println!("usage: nova [--worktree <branch>] [web | desktop | update | run [<prompt>] [--continue] [--format text|json] [--file <path>] [--model <id>] [--session <id>] [--auto]]]\n  (no command: open the web dashboard in the browser)");
                return Ok(());
            }
            other => {
                eprintln!("nova: unknown argument `{other}` (try --help)");
                return Ok(());
            }
        }
    }

    if let Some(branch) = &worktree_branch {
        match nova::worktree::ensure(&cfg.workspace, branch) {
            Ok(path) => {
                eprintln!("nova: worktree ready at {}", path.display());
                // Open the agent in the worktree: workspace = worktree path.
                cfg.workspace = path;
            }
            Err(e) => {
                eprintln!("nova: {e}");
                return Ok(());
            }
        }
    }

    // Bare `nova`: the web dashboard in the default browser. If a dashboard
    // already answers on the configured address, just open it.
    let url = format!("http://{}", cfg.web.socket_addr());
    if std::net::TcpStream::connect(cfg.web.socket_addr()).is_ok() {
        eprintln!("nova: dashboard already running at {url}");
        open_in_browser(&url);
        return Ok(());
    }
    let probe = cfg.web.socket_addr();
    tokio::spawn(async move {
        for _ in 0..100 {
            if std::net::TcpStream::connect(&probe).is_ok() {
                open_in_browser(&url);
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    });
    run_web(cfg).await
}

/// Opens the dashboard in the default browser. Best-effort; honours
/// `NOVA_LAUNCH_NO_OPEN=1` like the launcher script.
fn open_in_browser(url: &str) {
    if std::env::var("NOVA_LAUNCH_NO_OPEN").is_ok_and(|v| v == "1") {
        return;
    }
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(opener)
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

/// Appends one line to the crash log. Best-effort: called from the panic
/// hook (which must never panic itself) and once at startup as a start
/// marker, so a log always reads start -> ... -> panic for a crash, and a
/// death with a start but no panic line means a clean-exit path or a kill.
fn log_event(message: &str) {
    use std::io::Write;
    let log = dirs::data_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join("nova")
        .join("crash.log");
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)
    {
        let stamp = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
        let _ = writeln!(file, "[{stamp}] {message}");
    }
}

/// The release profile uses `panic = "abort"`, so the crash report has to be
/// written here, before the process is gone.
fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // Crash forensics: persist everything worth knowing before abort
        // takes the process. Best-effort — never panic inside this hook.
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown".to_string());
        let message = if let Some(m) = info.payload().downcast_ref::<&str>() {
            (*m).to_string()
        } else if let Some(m) = info.payload().downcast_ref::<String>() {
            m.clone()
        } else {
            "unknown panic payload".to_string()
        };
        let thread = std::thread::current()
            .name()
            .unwrap_or("<unnamed>")
            .to_string();
        let backtrace = std::backtrace::Backtrace::force_capture().to_string();
        log_event(&format!(
            "PANIC thread={thread} at {location}\n{message}\nbacktrace:\n{backtrace}"
        ));
        eprintln!(
            "nova crashed: {message} ({location})\nfull report: ~/.local/share/nova/crash.log"
        );

        previous(info);
    }));
}

async fn run_web(cfg: nova::config::Config) -> io::Result<()> {
    let handle = tokio::runtime::Handle::current();
    let app = match App::new(cfg.clone(), handle) {
        Ok(app) => Arc::new(Mutex::new(app)),
        Err(e) => {
            eprintln!("nova web: {e}");
            return Err(io::Error::other(e.to_string()));
        }
    };

    // Bind and assets come from `[web]` (defaults < file < `NOVA_WEB_*` env).
    // A non-loopback bind without `allow_lan` collapses back to loopback and
    // stamps a notice so the user sees why, rather than silently failing.
    let web = cfg.web.clone();
    if web.bind_notes_refusal() {
        eprintln!(
            "nova web: refusing LAN bind ({}): set [web] allow_lan = true and a token",
            web.bind
        );
    }
    let addr: std::net::SocketAddr = web
        .socket_addr()
        .parse()
        .map_err(|e| io::Error::other(format!("invalid [web] bind: {e}")))?;

    // Asset root: `[web] asset_root` / `NOVA_WEB_ASSET_ROOT`, else the built
    // frontend in `web/dist`, else the packaged `assets/gui` beside the
    // workspace. Resolving from the config dir (not the shell's cwd) means
    // `nova web` works from any directory.
    let assets = resolve_web_assets(&cfg);
    if !assets.join("index.html").exists() {
        eprintln!(
            "nova web: no frontend at {} — build it (see web/README.md) or set [web] asset_root",
            assets.display()
        );
    }

    let server = WebServer::with_config(addr, assets, web);
    server
        .run(app)
        .await
        .map_err(|e| io::Error::other(e.to_string()))
}

/// `nova desktop`: the dashboard in a native window (the desktop app).
///
/// The same server as `nova web`, on a free loopback port of its own (a
/// running `nova web` on 8787 is left alone), shown in the system WebView.
/// Closing the window ends the process, server included.
#[cfg(feature = "desktop")]
async fn run_desktop(mut cfg: nova::config::Config) -> io::Result<()> {
    use tao::event::{Event, WindowEvent};
    use tao::event_loop::{ControlFlow, EventLoop};
    use tao::window::WindowBuilder;
    use wry::WebViewBuilder;

    // Started from Finder or an app menu the cwd is `/`: work in ~/Documents/NOVA.
    // or in the folder that was open last.
    let mut notice = None;
    if std::env::current_dir().map_or(true, |d| d == std::path::Path::new("/")) {
        let last = nova::web_server::last_workspace();
        if let Some(Err(gone)) = &last {
            notice = Some(format!(
                "Could not open your last folder ({gone}), so NOVA opened its own."
            ));
        }
        let default = || Some(dirs::document_dir().or_else(dirs::home_dir)?.join("NOVA"));
        if let Some(ws) = last.and_then(Result::ok).or_else(default) {
            let _ = std::fs::create_dir_all(&ws);
            if std::env::set_current_dir(&ws).is_ok() {
                // The config captured the cwd when it loaded: point it here too.
                cfg.workspace = ws;
            }
        }
    }
    adopt_installed_voice(&mut cfg);

    // shortcut: the port is picked, released, then bound by the server; another
    // process could take it in between. Upgrade by letting WebServer take a listener.
    // The same port every time when it is free: the page's saved theme, pins and
    // projects belong to its address. A second window gets a port of its own.
    let port = std::net::TcpListener::bind("127.0.0.1:8799")
        .or_else(|_| std::net::TcpListener::bind("127.0.0.1:0"))?
        .local_addr()?
        .port();
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let mut web = cfg.web.clone();
    web.bind = "127.0.0.1".into();
    web.port = port;
    let assets = resolve_web_assets(&cfg);
    let handle = tokio::runtime::Handle::current();
    let mut app = App::new(cfg, handle).map_err(|e| io::Error::other(e.to_string()))?;
    app.startup_notice = notice;
    let server = WebServer::with_config(addr, assets, web);
    tokio::spawn(async move {
        if let Err(e) = server.run(Arc::new(Mutex::new(app))).await {
            log_event(&format!("desktop: server stopped: {e}"));
            std::process::exit(1);
        }
    });
    for _ in 0..100 {
        if std::net::TcpStream::connect(addr).is_ok() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }

    let event_loop = EventLoop::new();
    #[cfg(target_os = "macos")]
    let _menu = desktop_menu();
    let window = WindowBuilder::new()
        .with_title("NOVA – AI Assistant")
        .with_inner_size(tao::dpi::LogicalSize::new(1600.0, 1000.0))
        .with_min_inner_size(tao::dpi::LogicalSize::new(1100.0, 700.0))
        .build(&event_loop)
        .map_err(|e| io::Error::other(e.to_string()))?;

    let origin = format!("http://{addr}");
    let own = origin.clone();
    let builder = WebViewBuilder::new()
        .with_url(format!("{origin}/"))
        // Links that leave the dashboard open in the default browser, not in the app.
        .with_navigation_handler(move |url| {
            let inside =
                url.starts_with(&own) || url.starts_with("about:") || url.starts_with("blob:");
            if !inside {
                open_externally(&url);
            }
            inside
        })
        .with_new_window_req_handler(|url, _| {
            open_externally(&url);
            wry::NewWindowResponse::Deny
        })
        // The WebView has no download bar: exports go to ~/Downloads, then shown.
        .with_download_started_handler(|url, path| {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .filter(|n| !n.is_empty())
                .or_else(|| url.rsplit('/').next().map(str::to_string))
                .unwrap_or_else(|| "nova-download".into());
            *path = free_download_path(&name);
            true
        })
        .with_download_completed_handler(|_, path, ok| {
            if let (true, Some(p)) = (ok, path) {
                reveal_download(&p);
            }
        });
    // macOS floats a Siri / Writing Tools bubble over text fields; turn it off.
    #[cfg(target_os = "macos")]
    let builder = {
        use objc2::{msg_send, rc::Retained, ClassType};
        use objc2_web_kit::WKWebViewConfiguration;
        use wry::WebViewBuilderExtMacos;
        // SAFETY: main thread; a plain `new`, and the setter is only called
        // when this macOS has it. -1 is `NSWritingToolsBehaviorNone`.
        let config: Retained<WKWebViewConfiguration> = unsafe {
            let config: Retained<WKWebViewConfiguration> =
                msg_send![WKWebViewConfiguration::class(), new];
            let has: bool =
                msg_send![&*config, respondsToSelector: objc2::sel!(setWritingToolsBehavior:)];
            if has {
                let _: () = msg_send![&*config, setWritingToolsBehavior: -1isize];
            }
            config
        };
        builder.with_webview_configuration(config)
    };
    #[cfg(not(target_os = "linux"))]
    let webview = builder.build(&window);
    #[cfg(target_os = "linux")]
    let webview = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        builder.build_gtk(window.default_vbox().expect("gtk vbox"))
    };
    let _webview = webview.map_err(|e| io::Error::other(e.to_string()))?;

    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        if let Event::WindowEvent {
            event: WindowEvent::CloseRequested,
            ..
        } = event
        {
            *flow = ControlFlow::Exit;
        }
    })
}

/// The macOS menu bar: WKWebView only gets Cmd+C/V/X/A/Z through an Edit menu.
#[cfg(all(feature = "desktop", target_os = "macos"))]
fn desktop_menu() -> muda::Menu {
    use muda::{Menu, PredefinedMenuItem as P, Submenu};
    let app = Submenu::with_items(
        "NOVA",
        true,
        &[
            &P::about(None, None),
            &P::separator(),
            &P::hide(None),
            &P::separator(),
            &P::quit(None),
        ],
    )
    .expect("menu");
    let edit = Submenu::with_items(
        "Edit",
        true,
        &[
            &P::undo(None),
            &P::redo(None),
            &P::separator(),
            &P::cut(None),
            &P::copy(None),
            &P::paste(None),
            &P::select_all(None),
        ],
    )
    .expect("menu");
    let win = Submenu::with_items(
        "Window",
        true,
        &[
            &P::minimize(None),
            &P::fullscreen(None),
            &P::close_window(None),
        ],
    )
    .expect("menu");
    let menu = Menu::with_items(&[&app, &edit, &win]).expect("menu");
    menu.init_for_nsapp();
    menu
}

/// The voice tools the installer sets up (scripts/install-deps.sh), adopted
/// into an unset `[voice]` config so voice works right after installing.
/// A value the user already chose is never replaced.
#[cfg(feature = "desktop")]
fn adopt_installed_voice(cfg: &mut nova::config::Config) {
    let Some(base) = dirs::home_dir().map(|h| h.join(".local/share/nova")) else {
        return;
    };
    let path = |rel: &str| {
        Some(base.join(rel))
            .filter(|p| p.exists())
            .map(|p| p.display().to_string())
    };
    let v = &mut cfg.voice;
    let mut changed = false;
    let mut set = |slot: &mut Option<String>, value: Option<String>| {
        // A path that is gone counts as unset: old settings can point into a
        // folder from before a rename.
        let gone = slot
            .as_deref()
            .is_none_or(|p| p.starts_with('/') && !std::path::Path::new(p).exists());
        if gone && value.is_some() {
            *slot = value;
            changed = true;
        }
    };
    let model = path("models/ggml-small.bin");
    let local_stt = model.is_some() && v.stt_model_file.is_none();
    set(&mut v.stt_model_file, model);
    // Whisper detects English or Tagalog per recording.
    set(&mut v.stt_language, local_stt.then(|| "auto".to_string()));
    set(&mut v.piper_program, path("piper/nova-piper"));
    set(
        &mut v.piper_voice,
        path("piper/voices/en_US-joe-medium.onnx"),
    );
    if local_stt {
        v.stt = nova::config::SttBackend::Local;
    }
    if changed {
        cfg.save();
    }
}

/// `~/Downloads/<name>`, or `<stem> (2).<ext>` and so on when taken.
#[cfg(feature = "desktop")]
fn free_download_path(name: &str) -> PathBuf {
    let dir = dirs::download_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(std::env::temp_dir);
    // Only the final component: a crafted name must not leave the folder.
    let name = std::path::Path::new(name)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "nova-download".into());
    let first = dir.join(&name);
    if !first.exists() {
        return first;
    }
    let p = std::path::Path::new(&name);
    let stem = p
        .file_stem()
        .map_or(name.clone(), |s| s.to_string_lossy().into_owned());
    let ext = p
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    (2..)
        .map(|n| dir.join(format!("{stem} ({n}){ext}")))
        .find(|c| !c.exists())
        .expect("a free name")
}

/// Opens an http(s)/mailto link in the default app; anything else is ignored.
#[cfg(feature = "desktop")]
fn open_externally(url: &str) {
    if !(url.starts_with("https://") || url.starts_with("http://") || url.starts_with("mailto:")) {
        return;
    }
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(opener).arg(url).spawn();
}

/// Shows a finished download in Finder (macOS) or its folder (Linux).
#[cfg(feature = "desktop")]
fn reveal_download(path: &std::path::Path) {
    let _ = if cfg!(target_os = "macos") {
        std::process::Command::new("open")
            .arg("-R")
            .arg(path)
            .spawn()
    } else {
        let dir = path.parent().unwrap_or(path);
        std::process::Command::new("xdg-open").arg(dir).spawn()
    };
}

/// Resolves the static asset directory without depending on `current_dir()`.
///
/// Order: `[web] asset_root` / `NOVA_WEB_ASSET_ROOT`, then the built frontend
/// `web/dist` beside the config dir's parent workspace, then
/// `assets/gui` beside the workspace. Keeps the shipped vanilla dashboard
/// working when no React build exists yet.
fn resolve_web_assets(cfg: &nova::config::Config) -> PathBuf {
    if let Some(root) = &cfg.web.asset_root {
        if !root.as_os_str().is_empty() {
            return root.clone();
        }
    }
    // The built React app wins over the legacy `assets/gui` page wherever both
    // exist: the cwd (a repo checkout), then beside the binary, where
    // `target/release/nova` sits two levels under the repo root.
    let cwd = std::env::current_dir().unwrap_or_default();
    let mut candidates = vec![cwd.join("web/dist")];
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(PathBuf::from))
    {
        candidates.extend([
            // The packaged desktop app: NOVA.app/Contents/Resources/web, or
            // <prefix>/share/nova/web beside <prefix>/bin/nova on Linux.
            dir.join("../Resources/web"),
            dir.join("../share/nova/web"),
            dir.join("web/dist"),
            dir.join("../web/dist"),
            dir.join("../../web/dist"),
        ]);
    }
    candidates.push(cwd.join("assets/gui"));
    candidates
        .into_iter()
        .find(|c| c.join("index.html").exists())
        .unwrap_or_else(|| cwd.join("assets/gui"))
}
