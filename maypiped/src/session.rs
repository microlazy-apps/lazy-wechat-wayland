//! 一次连接：启动程序、转发画面，断开后结束程序。

use std::{
    io,
    process::{ExitStatus, Stdio},
    sync::Mutex,
    time::Duration,
};

use axum::extract::ws::{CloseFrame, Message, WebSocket};
use futures_channel::mpsc;
use futures_util::{SinkExt, StreamExt};
use tokio::{
    net::UnixListener,
    process::{Child, Command},
    sync::oneshot,
    time::{interval, timeout},
};
use tunnel::Local;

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

enum End {
    Exited(io::Result<ExitStatus>),
    Replaced,
    Disconnected,
}

impl Sessions {
    pub async fn run(&self, socket: WebSocket, command: &[String], compress: &str) {
        let (keep, replaced) = oneshot::channel();
        *self.current.lock().unwrap() = Some(keep);
        let _running = self.running.lock().await;
        if let Err(err) = run(socket, command, compress, replaced).await {
            eprintln!("maypiped: 连接失败: {err}");
        }
    }

    pub async fn stop(&self) {
        self.current.lock().unwrap().take();
        let _ = self.running.lock().await;
    }
}

async fn run(
    socket: WebSocket,
    command: &[String],
    compress: &str,
    mut replaced: oneshot::Receiver<()>,
) -> io::Result<()> {
    // 排队期间又来了更新的连接。
    if !matches!(replaced.try_recv(), Err(oneshot::error::TryRecvError::Empty)) {
        return Ok(());
    }
    // 顺序与 maypipe 里的 `forward` 一致。
    let listeners = vec![listen(WAYPIPE)?, listen(IBUS)?];
    let ibus = format!("unix:path={IBUS}");
    // Qt 只认地址文件，并检查其中的进程是否还在。
    let address = format!("IBUS_ADDRESS={ibus}\nIBUS_DAEMON_PID={}\n", std::process::id());
    std::fs::write(IBUS_ADDRESS_FILE, address)?;
    let mut child = Command::new("waypipe")
        .args(["-c", compress, "-s", WAYPIPE, "server", "--"])
        .args(command)
        // 优先用 Wayland 协议输入；微信自带的 Qt 较老，只能用 IBus，由 Mac 上的 maypipe 应答。
        .env("GTK_IM_MODULE", "wayland:ibus")
        .env("QT_IM_MODULES", "wayland;ibus")
        .env("QT_IM_MODULE", "ibus")
        .env("IBUS_ADDRESS", ibus)
        .env("IBUS_ADDRESS_FILE", IBUS_ADDRESS_FILE)
        .stdin(Stdio::null())
        .process_group(0)
        .spawn()?;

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
