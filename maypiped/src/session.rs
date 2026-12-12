//! 一次连接：启动程序、转发画面，断开后结束程序。

use std::{
    io,
    process::{ExitStatus, Stdio},
    sync::Mutex,
    time::{Duration, Instant},
};

use axum::extract::ws::{CloseFrame, Message, WebSocket};
use futures_channel::mpsc;
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use tokio::{
    net::UnixListener,
    process::{Child, Command},
    sync::{oneshot, watch},
    time::{interval, timeout},
};
use tunnel::Local;

use crate::app_info;

const WAYPIPE: &str = "/tmp/maypiped-waypipe";
const IBUS: &str = "/tmp/maypiped-ibus";
const IBUS_ADDRESS_FILE: &str = "/tmp/maypiped-ibus-address";
const PING: Duration = Duration::from_secs(20);
/// 这么久收不到任何消息（包括 ping 的回应），就当对方已经断开。
const LOST: Duration = Duration::from_secs(60);
const EXIT_GRACE: Duration = Duration::from_secs(8);

/// 正常关闭；其他关闭码表示出了问题，原因写在消息里。
const CLOSE_NORMAL: u16 = 1000;
const CLOSE_FAILED: u16 = 4000;

/// 同一份数据不能同时跑两个程序，所以新连接会取代旧连接。
#[derive(Default)]
pub struct Sessions {
    /// 丢掉它，当前的连接就会结束。
    current: Mutex<Option<oneshot::Sender<()>>>,
    running: tokio::sync::Mutex<()>,
}

pub struct Program {
    pub command: Vec<String>,
    pub app_id: Option<String>,
}

type Appearance = watch::Receiver<Option<String>>;

#[derive(Debug)]
enum End {
    Exited(io::Result<ExitStatus>),
    Replaced,
    Disconnected,
}

impl Sessions {
    pub async fn run(&self, socket: WebSocket, program: &Program, compress: &str, appearance: Appearance) {
        let (keep, replaced) = oneshot::channel();
        *self.current.lock().unwrap() = Some(keep);
        let _running = self.running.lock().await;
        if let Err(err) = run(socket, program, compress, appearance, replaced).await {
            eprintln!("maypiped: 连接失败: {err}");
        }
    }

    pub async fn stop(&self) {
        self.current.lock().unwrap().take();
        let _ = self.running.lock().await;
    }
}

async fn run(
    mut socket: WebSocket,
    program: &Program,
    compress: &str,
    mut appearance: Appearance,
    mut replaced: oneshot::Receiver<()>,
) -> io::Result<()> {
    // 排队期间又来了更新的连接。
    if !matches!(replaced.try_recv(), Err(oneshot::error::TryRecvError::Empty)) {
        return Ok(());
    }
    if greet(&mut socket, program, &mut appearance).await.is_err() {
        return Ok(()); // 对方已经断开
    }
    // 顺序与 maypipe 里的 `forward` 一致。
    let listeners = vec![listen(WAYPIPE)?, listen(IBUS)?];
    let ibus = format!("unix:path={IBUS}");
    // Qt 只认地址文件，并检查其中的进程是否还在。
    let address = format!("IBUS_ADDRESS={ibus}\nIBUS_DAEMON_PID={}\n", std::process::id());
    std::fs::write(IBUS_ADDRESS_FILE, address)?;
    let mut child = Command::new("waypipe")
        .args(["-c", compress, "-s", WAYPIPE, "server", "--"])
        .args(&program.command)
        // 优先用 Wayland 协议输入；微信自带的 Qt 较老，只能用 IBus，由 Mac 上的 maypipe 应答。
        .env("GTK_IM_MODULE", "wayland:ibus")
        .env("QT_IM_MODULES", "wayland;ibus")
        .env("QT_IM_MODULE", "ibus")
        .env("IBUS_ADDRESS", ibus)
        .env("IBUS_ADDRESS_FILE", IBUS_ADDRESS_FILE)
        .stdin(Stdio::null())
        .process_group(0)
        .spawn()?;

    let started = Instant::now();
    let (mut sink, stream) = socket.split();
    let (to_peer, mut queue) = mpsc::channel(1);
    let incoming = Box::pin(futures_util::stream::unfold(stream, |mut stream| async {
        loop {
            return match timeout(LOST, stream.next()).await {
                Ok(Some(Ok(Message::Binary(data)))) => Some((Ok(data), stream)),
                Ok(Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Text(_)))) => continue,
                _ => None,
            };
        }
    }));
    let send = async {
        let mut ping = interval(PING);
        loop {
            let message = tokio::select! {
                data = queue.next() => match data {
                    Some(data) => Message::Binary(data),
                    None => return,
                },
                Ok(()) = appearance.changed() => match appearance_notice(&mut appearance) {
                    Some(notice) => notice,
                    None => continue,
                },
                _ = ping.tick() => Message::Ping(Default::default()),
            };
            if !matches!(timeout(LOST, sink.send(message)).await, Ok(Ok(()))) {
                return;
            }
        }
    };

    let end = tokio::select! {
        status = child.wait() => End::Exited(status),
        _ = &mut replaced => End::Replaced,
        _ = tunnel::run(incoming, to_peer, Local::Accept(listeners)) => End::Disconnected,
        _ = send => End::Disconnected,
    };
    eprintln!("maypiped: 会话结束: {end:?}，持续 {} 秒", started.elapsed().as_secs());
    let (code, reason) = match end {
        End::Exited(Ok(status)) if status.success() => (CLOSE_NORMAL, "程序已退出".to_owned()),
        End::Exited(Ok(status)) => (CLOSE_FAILED, format!("程序异常退出: {status}")),
        End::Exited(Err(err)) => (CLOSE_FAILED, format!("程序异常退出: {err}")),
        End::Replaced => (CLOSE_FAILED, "已在别处打开".to_owned()),
        End::Disconnected => (CLOSE_NORMAL, String::new()),
    };
    let close = Message::Close(Some(CloseFrame { code, reason: reason.into() }));
    let _ = timeout(Duration::from_secs(2), sink.send(close)).await;
    stop(&mut child).await;
    Ok(())
}

/// 启动程序前先告诉 maypipe 它的名称、图标和窗口外观，窗口一出现就是对的。格式见 maypipe 的 `Notice`。
async fn greet(
    socket: &mut WebSocket,
    program: &Program,
    appearance: &mut Appearance,
) -> Result<(), axum::Error> {
    if let Some(app_id) = &program.app_id {
        let notice = json!({ "app_info": { "app_id": app_id } }).to_string();
        socket.send(Message::Text(notice.into())).await?;
        socket.send(Message::Binary(app_info::load(app_id).await.into())).await?;
    }
    if let Some(notice) = appearance_notice(appearance) {
        socket.send(notice).await?;
    }
    Ok(())
}

/// 用户还没改过外观时没有。
fn appearance_notice(appearance: &mut Appearance) -> Option<Message> {
    let current = appearance.borrow_and_update();
    current.as_ref().map(|json| Message::Text(format!(r#"{{"appearance":{json}}}"#).into()))
}

fn listen(path: &str) -> io::Result<UnixListener> {
    let _ = std::fs::remove_file(path);
    UnixListener::bind(path)
}

/// 先请整组进程退出，超时再强制结束。
async fn stop(child: &mut Child) {
    let Some(pid) = child.id() else { return };
    unsafe { libc::killpg(pid as i32, libc::SIGTERM) };
    if timeout(EXIT_GRACE, child.wait()).await.is_err() {
        unsafe { libc::killpg(pid as i32, libc::SIGKILL) };
        let _ = child.wait().await;
    }
}
