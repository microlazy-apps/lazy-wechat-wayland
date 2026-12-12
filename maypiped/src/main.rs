//! maypiped：在容器里运行一个 Wayland 程序，经 WebSocket 交给 Mac 上的 maypipe 显示。
//!
//! - `/` 由懒猫登录保护，显示连接命令；
//! - `/connect` 不经懒猫登录（命令行程序没有浏览器的登录状态），自己校验令牌。

mod session;
mod token;

use std::{
    path::PathBuf,
    process::{ExitCode, Stdio},
    sync::{Arc, Mutex},
};

use axum::{
    extract::{State, WebSocketUpgrade},
    http::{header, HeaderMap, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::get,
    serve::ListenerExt,
    Router,
};

const USAGE: &str = "\
用法: maypiped [--install 程序] -- 程序 [参数...]

--install 在启动时运行一次，成功后才接受连接。

环境变量:
  MAYPIPED_LISTEN          监听地址，默认 0.0.0.0:8080
  MAYPIPED_DATA            存放令牌的目录，默认 /lzcapp/var
  LAZYCAT_APP_DEPLOY_UID   只允许这个懒猫用户查看连接命令
";

const PAGE: &str = include_str!("page.html");

#[derive(Clone, PartialEq)]
enum Install {
    Running,
    Done,
    Failed,
}

struct App {
    token: String,
    owner: Option<String>,
    command: Vec<String>,
    install: Mutex<Install>,
    sessions: session::Sessions,
}

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let (install, command) = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["--install", _, "--", _, ..] => (Some(args[1].clone()), args[3..].to_vec()),
        ["--", _, ..] => (None, args[1..].to_vec()),
        _ => {
            eprint!("{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    match serve(install, command).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("maypiped: {err}");
            ExitCode::FAILURE
        }
    }
}

async fn serve(install: Option<String>, command: Vec<String>) -> std::io::Result<()> {
    let data = PathBuf::from(std::env::var_os("MAYPIPED_DATA").unwrap_or_else(|| "/lzcapp/var".into()));
    let address = std::env::var("MAYPIPED_LISTEN").unwrap_or_else(|_| "0.0.0.0:8080".into());
    let app = Arc::new(App {
        token: token::load_or_create(&data.join("maypipe-token"))?,
        owner: std::env::var("LAZYCAT_APP_DEPLOY_UID").ok().filter(|uid| !uid.is_empty()),
        command,
        install: Mutex::new(if install.is_some() { Install::Running } else { Install::Done }),
        sessions: Default::default(),
    });
    if let Some(install) = install {
        tokio::spawn(run_install(app.clone(), install));
    }

    let router = Router::new()
        .route("/", get(page))
        .route("/connect", get(connect))
        .route("/healthz", get(|| async { "ok" }))
        .with_state(app.clone());
    let listener =
        tokio::net::TcpListener::bind(&address).await?.tap_io(|stream| drop(stream.set_nodelay(true)));
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        result = axum::serve(listener, router) => result,
        _ = terminate.recv() => {
            // 先让程序正常退出，它才来得及保存数据。
            app.sessions.stop().await;
            Ok(())
        }
    }
}

async fn run_install(app: Arc<App>, program: String) {
    let status = tokio::process::Command::new(&program).stdin(Stdio::null()).status().await;
    let state = match status {
        Ok(status) if status.success() => Install::Done,
        failed => {
            eprintln!("maypiped: 安装失败: {failed:?}");
            Install::Failed
        }
    };
    *app.install.lock().unwrap() = state;
}

async fn page(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    // 懒猫只给已登录的请求加这个头，没登录时会清掉外面传来的同名头。
    let user = headers.get("x-hc-user-id").and_then(|user| user.to_str().ok()).unwrap_or_default();
    if user.is_empty() || app.owner.as_deref().is_some_and(|owner| owner != user) {
        return (StatusCode::FORBIDDEN, "只有这个应用的主人可以查看").into_response();
    }
    let state = match *app.install.lock().unwrap() {
        Install::Running => "installing",
        Install::Done => "ready",
        Install::Failed => "failed",
    };
    let html = PAGE.replace("{{state}}", state).replace("{{token}}", &app.token);
    let headers = [(header::CACHE_CONTROL, "no-store"), (header::X_FRAME_OPTIONS, "DENY")];
    (headers, Html(html)).into_response()
}

async fn connect(State(app): State<Arc<App>>, headers: HeaderMap, upgrade: WebSocketUpgrade) -> Response {
    let text = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
    let given = text("authorization").and_then(|value| value.strip_prefix("Bearer ")).unwrap_or_default();
    if !token::matches(&app.token, given) {
        return (StatusCode::UNAUTHORIZED, "令牌不对，请在懒猫里重新打开应用复制连接命令").into_response();
    }
    match *app.install.lock().unwrap() {
        Install::Running => {
            return (StatusCode::SERVICE_UNAVAILABLE, "正在下载程序，请稍后再试").into_response()
        }
        Install::Failed => {
            return (StatusCode::SERVICE_UNAVAILABLE, "下载程序失败，请重启应用再试").into_response()
        }
        Install::Done => {}
    }
    let compress = text("maypipe-compress").unwrap_or("lz4").to_owned();
    if !compress.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'=' || b == b'-')
        || compress.starts_with('-')
    {
        return (StatusCode::BAD_REQUEST, "压缩方式不对").into_response();
    }
    upgrade.on_upgrade(move |socket| async move { app.sessions.run(socket, &app.command, &compress).await })
}
