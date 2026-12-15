//! maypiped：在容器里运行一个 Wayland 程序，经 WebSocket 交给 Mac 上的 maypipe 显示。
//!
//! - `/` 和 `/settings` 由懒猫登录保护：网页让懒猫客户端在 Mac 上启动 maypipe，并把令牌交给它；
//! - `/web/` 同样由懒猫登录保护：不是 Mac 的设备直接在网页里显示程序；
//! - `/connect` 不经懒猫登录（Mac 上的程序没有浏览器的登录状态），自己校验令牌；
//! - `/connect/install/下载码` 是安装 Mac 端的脚本，`/connect/client/下载码` 供安装和更新时下载，
//!   下载码每次启动都换。

mod app_info;
mod files;
mod session;
mod settings;
mod token;
mod tray;

use std::{
    path::PathBuf,
    process::{ExitCode, Stdio},
    sync::{Arc, Mutex},
};

use axum::{
    body::Body,
    extract::{Path, State, WebSocketUpgrade},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    serve::ListenerExt,
    Router,
};

const USAGE: &str = "\
用法: maypiped [--install 程序] -- 程序 [参数...]

--install 在启动时运行一次，成功后才接受连接。

环境变量:
  MAYPIPED_LISTEN          监听地址，默认 0.0.0.0:8080
  MAYPIPED_DATA            存放令牌的目录，默认 /lzcapp/var
  MAYPIPED_APP_ID          程序的 app_id，用来查它的名称和图标
  MAYPIPED_CLIENT          Mac 端的安装包，去掉扩展名的文件名就是版本，旁边的 .sig 是签名
  LAZYCAT_APP_DEPLOY_UID   只允许这个懒猫用户打开首页
  LAZYCAT_APP_DOMAIN       这个应用的域名，安装脚本从这里下载 Mac 端
";

const PAGE: &str = include_str!("page.html");
const INSTALL_SCRIPT: &str = include_str!("install.sh");

#[derive(Clone, PartialEq)]
enum Install {
    Running,
    Done,
    Failed,
}

struct App {
    token: String,
    owner: Option<String>,
    program: session::Program,
    domain: String,
    client: Option<PathBuf>,
    download_code: String,
    install: Mutex<Install>,
    sessions: session::Sessions,
    settings: settings::Settings,
    web_ime: maypipe_web::ime::Ibus,
}

impl App {
    /// Mac 端的版本，也是它在 Mac 上的目录名。
    fn client_version(&self) -> &str {
        self.client.as_ref().and_then(|path| path.file_stem()?.to_str()).unwrap_or_default()
    }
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
        program: session::Program { command, app_id: std::env::var("MAYPIPED_APP_ID").ok() },
        domain: std::env::var("LAZYCAT_APP_DOMAIN").unwrap_or_default(),
        client: std::env::var_os("MAYPIPED_CLIENT").map(PathBuf::from),
        download_code: token::random()?,
        install: Mutex::new(if install.is_some() { Install::Running } else { Install::Done }),
        sessions: Default::default(),
        settings: settings::Settings::load(data.join("settings.json")),
        web_ime: session::start_web_ime()?,
    });
    if let Some(install) = install {
        tokio::spawn(run_install(app.clone(), install));
    }

    let router = Router::new()
        .route("/", get(page))
        .route("/shown", get(is_shown))
        .route("/settings", get(read_settings).put(change_settings))
        .route("/web/", get(web_page))
        .route("/web/connect", get(connect_web))
        .route("/web/ime", get(web_ime))
        .route("/web/log", post(web_log))
        .merge(maypipe_web::files("/web/"))
        .route("/connect", get(connect))
        .route("/connect/files", post(transfer_files))
        .route("/connect/install/{code}", get(install_script))
        .route("/connect/client/{code}", get(download_client))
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

/// 只放行这个应用的主人。懒猫只给已登录的请求加这个头，没登录时会清掉外面传来的同名头。
fn check_owner(app: &App, headers: &HeaderMap) -> Result<(), (StatusCode, &'static str)> {
    let user = headers.get("x-hc-user-id").and_then(|user| user.to_str().ok()).unwrap_or_default();
    if user.is_empty() || app.owner.as_deref().is_some_and(|owner| owner != user) {
        return Err((StatusCode::FORBIDDEN, "只有这个应用的主人可以打开"));
    }
    Ok(())
}

/// 微信的窗口是否已经出来，网页用来显示状态。
async fn is_shown(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if let Err(denied) = check_owner(&app, &headers) {
        return denied.into_response();
    }
    ([(header::CACHE_CONTROL, "no-store")], app.sessions.is_shown().to_string()).into_response()
}

async fn read_settings(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if let Err(denied) = check_owner(&app, &headers) {
        return denied.into_response();
    }
    let json = app.settings.current().unwrap_or_else(|| "null".into());
    ([(header::CONTENT_TYPE, "application/json"), (header::CACHE_CONTROL, "no-store")], json).into_response()
}

async fn change_settings(State(app): State<Arc<App>>, headers: HeaderMap, body: String) -> Response {
    if let Err(denied) = check_owner(&app, &headers) {
        return denied.into_response();
    }
    match app.settings.change(&body) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(err) => (StatusCode::BAD_REQUEST, err).into_response(),
    }
}

/// 交给 `curl | sh` 运行。下载码失效时也返回脚本，用户才能在终端里看到原因。
async fn install_script(State(app): State<Arc<App>>, Path(code): Path<String>) -> Response {
    let script = if token::matches(&app.download_code, &code) {
        INSTALL_SCRIPT
            .replace("{{host}}", &app.domain)
            .replace("{{client}}", app.client_version())
            .replace("{{code}}", &app.download_code)
    } else {
        "echo '这条命令已失效，请刷新应用页面，再复制一次。' >&2; exit 1\n".into()
    };
    ([(header::CONTENT_TYPE, "text/plain; charset=utf-8"), (header::CACHE_CONTROL, "no-store")], script)
        .into_response()
}

async fn download_client(State(app): State<Arc<App>>, Path(code): Path<String>) -> Response {
    if !token::matches(&app.download_code, &code) {
        return (StatusCode::UNAUTHORIZED, "下载地址已失效，请刷新页面").into_response();
    }
    match app.client.as_ref().and_then(|path| std::fs::read(path).ok()) {
        Some(data) => ([(header::CONTENT_TYPE, "application/gzip")], data).into_response(),
        None => (StatusCode::NOT_FOUND, "没有 Mac 端的安装包").into_response(),
    }
}

async fn page(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if let Err(denied) = check_owner(&app, &headers) {
        return denied.into_response();
    }
    let state = match *app.install.lock().unwrap() {
        Install::Running => "installing",
        Install::Done => "ready",
        Install::Failed => "failed",
    };
    let signature =
        app.client.as_ref().and_then(|path| std::fs::read_to_string(path.with_extension("sig")).ok());
    let html = PAGE
        .replace("{{state}}", state)
        .replace("{{token}}", &app.token)
        .replace("{{client}}", app.client_version())
        .replace("{{signature}}", signature.unwrap_or_default().trim())
        .replace("{{code}}", &app.download_code);
    let headers = [(header::CACHE_CONTROL, "no-store"), (header::X_FRAME_OPTIONS, "DENY")];
    (headers, Html(html)).into_response()
}

async fn web_page(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if let Err(denied) = check_owner(&app, &headers) {
        return denied.into_response();
    }
    let mut page = maypipe_web::index();
    page.headers_mut().insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    page
}

async fn connect_web(State(app): State<Arc<App>>, headers: HeaderMap, upgrade: WebSocketUpgrade) -> Response {
    if let Err(denied) = check_owner(&app, &headers).and_then(|()| check_origin(&app.domain, &headers)) {
        return denied.into_response();
    }
    if *app.install.lock().unwrap() != Install::Done {
        return (StatusCode::SERVICE_UNAVAILABLE, "程序还没有装好").into_response();
    }
    upgrade.on_upgrade(move |socket| async move { app.sessions.run_web(socket, &app.program).await })
}

async fn web_ime(State(app): State<Arc<App>>, headers: HeaderMap, upgrade: WebSocketUpgrade) -> Response {
    if let Err(denied) = check_owner(&app, &headers).and_then(|()| check_origin(&app.domain, &headers)) {
        return denied.into_response();
    }
    upgrade.on_upgrade(move |socket| async move {
        if let Err(err) = maypipe_web::ime::relay_ibus(socket, &app.web_ime).await {
            eprintln!("maypiped: 网页的输入法断开了: {err}");
        }
    })
}

/// 临时：手机上输入法的事件（不含打的字），查问题用。
async fn web_log(State(app): State<Arc<App>>, headers: HeaderMap, body: String) -> StatusCode {
    if check_owner(&app, &headers).is_err() {
        return StatusCode::FORBIDDEN;
    }
    for line in body.lines().take(200) {
        eprintln!("maypiped: 网页: {}", line.chars().take(200).collect::<String>());
    }
    StatusCode::NO_CONTENT
}

/// 浏览器允许别的网站连到这里，还会带上懒猫的登录状态，所以要看是哪个网页发起的。
/// 懒猫转发时会把 `Host` 换成内部的名称，所以用应用的域名来比；不在懒猫里运行时没有域名。
fn check_origin(domain: &str, headers: &HeaderMap) -> Result<(), (StatusCode, &'static str)> {
    let text = |name| headers.get(name).and_then(|value: &HeaderValue| value.to_str().ok());
    let origin = text("origin").and_then(|origin| origin.split_once("://")).map(|(_, host)| host);
    let ours = if domain.is_empty() { text("host") } else { Some(domain) };
    if origin.is_some() && origin == ours {
        Ok(())
    } else {
        Err((StatusCode::FORBIDDEN, "只能从这个应用的网页连接"))
    }
}

/// 命令行程序没有懒猫的登录状态，用令牌证明身份。
fn check_token(app: &App, headers: &HeaderMap) -> Result<(), (StatusCode, &'static str)> {
    let given = headers.get("authorization").and_then(|value| value.to_str().ok()?.strip_prefix("Bearer "));
    if token::matches(&app.token, given.unwrap_or_default()) {
        Ok(())
    } else {
        Err((StatusCode::UNAUTHORIZED, "令牌不对，请在懒猫里重新打开应用"))
    }
}

async fn transfer_files(State(app): State<Arc<App>>, headers: HeaderMap, body: Body) -> Response {
    if let Err(denied) = check_token(&app, &headers) {
        return denied.into_response();
    }
    let operation = headers.get("maypipe-files").and_then(|value| value.to_str().ok());
    files::handle(operation.unwrap_or_default(), body).await
}

async fn connect(State(app): State<Arc<App>>, headers: HeaderMap, upgrade: WebSocketUpgrade) -> Response {
    let text = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
    if let Err(denied) = check_token(&app, &headers) {
        return denied.into_response();
    }
    // 两端的转发协议不同就没法通信。要在取代正在用的连接之前拒绝。
    if text("maypipe-tunnel") != Some(tunnel::PROTOCOL) {
        return (
            StatusCode::UPGRADE_REQUIRED,
            "显示组件和微服上的应用版本不一致，请检查网络，再重新打开应用",
        )
            .into_response();
    }
    if let Some(id) = text("maypipe-session") {
        return match app.sessions.find(id) {
            Some(session) => upgrade.on_upgrade(move |socket| async move {
                let _ = session.send(socket).await; // 会话可能刚好结束，对方会再连一次，然后得到 410
            }),
            None => (StatusCode::GONE, "微服上的会话已经结束，请重新打开应用").into_response(),
        };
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
    let Ok(id) = token::random() else { return StatusCode::INTERNAL_SERVER_ERROR.into_response() };
    let session = HeaderValue::from_str(&id).expect("编号只含字母和数字");
    let mut response = upgrade.on_upgrade(move |socket| async move {
        app.sessions.run(socket, id, &app.program, &compress, app.settings.subscribe()).await
    });
    response.headers_mut().insert("maypipe-session", session);
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_our_own_page_may_connect() {
        let check = |domain: &str, origin: Option<&'static str>| {
            let mut headers = HeaderMap::new();
            headers.insert("host", HeaderValue::from_static("wechat:8080"));
            if let Some(origin) = origin {
                headers.insert("origin", HeaderValue::from_static(origin));
            }
            check_origin(domain, &headers).is_ok()
        };
        assert!(check("app.example", Some("https://app.example")));
        assert!(check("", Some("http://wechat:8080")));
        for other in [Some("https://evil.example"), Some("null"), None] {
            assert!(!check("app.example", other));
            assert!(!check("", other));
        }
    }
}
