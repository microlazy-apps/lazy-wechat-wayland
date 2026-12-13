//! 一次连接：启动程序、转发画面，断开后结束程序。

use std::{
    io,
    path::Path,
    process::{ExitStatus, Stdio},
    sync::{
        atomic::{AtomicU32, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};

use axum::extract::ws::{CloseFrame, Message, WebSocket};
use futures_util::{Sink, SinkExt, StreamExt};
use serde_json::json;
use tokio::{
    net::UnixListener,
    process::{Child, Command},
    sync::{mpsc, oneshot, watch},
    time::{interval, sleep, sleep_until, timeout},
};
use tunnel::{Local, Tunnel};

use crate::{app_info, tray};

const WAYPIPE: &str = "/tmp/maypiped-waypipe";
const IBUS: &str = "/tmp/maypiped-ibus";
const IBUS_ADDRESS_FILE: &str = "/tmp/maypiped-ibus-address";
const TRAY: &str = "/tmp/maypiped-tray";
/// 程序把它的会话总线地址写到这里，没有总线的程序不写。
const BUS_ADDRESS_FILE: &str = "/tmp/maypiped-bus-address";
const PING: Duration = Duration::from_secs(5);
/// 这么久收不到任何消息（包括 ping 的回应），就当对方已经断开。
const LOST: Duration = Duration::from_secs(15);
/// 断线后程序留这么久，等对方重连。合上电脑过一夜也接得回来。
const KEEP: Duration = Duration::from_secs(12 * 60 * 60);
const EXIT_GRACE: Duration = Duration::from_secs(8);

/// 正常关闭；其他关闭码表示出了问题，原因写在消息里。
const CLOSE_NORMAL: u16 = 1000;
const CLOSE_FAILED: u16 = 4000;

/// 同一份数据不能同时跑两个程序，所以新连接会取代旧连接。
#[derive(Default)]
pub struct Sessions {
    current: Mutex<Option<Current>>,
    running: tokio::sync::Mutex<()>,
    /// 正在运行的 waypipe 的进程号，没有时是 0。
    waypipe: AtomicU32,
}

struct Current {
    id: String,
    /// 用它结束会话，内容是告诉用户的原因。
    stop: oneshot::Sender<&'static str>,
    /// 断线重连后，把新的连接交给会话。
    reconnect: mpsc::Sender<WebSocket>,
}

pub struct Program {
    pub command: Vec<String>,
    pub app_id: Option<String>,
}

type Appearance = watch::Receiver<Option<String>>;

#[derive(Debug)]
enum End {
    Exited(io::Result<ExitStatus>),
    Stopped(&'static str),
    /// 对方主动离开
    Left,
    /// 断线后一直没有重连
    Expired,
    /// 转发出错，重连也没用
    Broken(String),
}

/// 一条连接停下来的原因
enum Closed {
    Left,
    Expired,
    Lost(String),
    Broken(String),
}

impl From<String> for Closed {
    fn from(reason: String) -> Self {
        Self::Broken(reason)
    }
}

impl Sessions {
    pub async fn run(
        &self,
        socket: WebSocket,
        id: String,
        program: &Program,
        compress: &str,
        appearance: Appearance,
    ) {
        let (stop, stopped) = oneshot::channel();
        let (reconnect, reconnected) = mpsc::channel(1);
        self.replace(Some(Current { id, stop, reconnect }), "已在别处打开");
        let _running = self.running.lock().await;
        let result = run(socket, reconnected, program, compress, appearance, stopped, &self.waypipe).await;
        self.waypipe.store(0, Ordering::Relaxed);
        if let Err(err) = result {
            eprintln!("maypiped: 连接失败: {err}");
        }
    }

    /// 还在的会话，重连时用；已经结束的返回 `None`。
    pub fn find(&self, id: &str) -> Option<mpsc::Sender<WebSocket>> {
        let current = self.current.lock().unwrap();
        let current = current.as_ref().filter(|current| current.id == id)?;
        (!current.reconnect.is_closed()).then(|| current.reconnect.clone())
    }

    /// 程序是否已经开始显示。waypipe 为连上它的每个程序各开一个子进程。
    pub fn is_shown(&self) -> bool {
        let waypipe = self.waypipe.load(Ordering::Relaxed);
        let children = std::fs::read_to_string(format!("/proc/{waypipe}/task/{waypipe}/children"));
        children.unwrap_or_default().split_whitespace().any(|child| {
            std::fs::read_to_string(format!("/proc/{child}/comm")).is_ok_and(|name| name.trim() == "waypipe")
        })
    }

    pub async fn stop(&self) {
        self.replace(None, "微服上的应用已停止");
        let _ = self.running.lock().await;
    }

    fn replace(&self, new: Option<Current>, reason: &'static str) {
        let old = std::mem::replace(&mut *self.current.lock().unwrap(), new);
        if let Some(old) = old {
            let _ = old.stop.send(reason); // 那个会话可能已经自己结束了
        }
    }
}

async fn run(
    mut socket: WebSocket,
    mut reconnected: mpsc::Receiver<WebSocket>,
    program: &Program,
    compress: &str,
    mut appearance: Appearance,
    mut stopped: oneshot::Receiver<&'static str>,
    waypipe: &AtomicU32,
) -> io::Result<()> {
    // 排队期间又来了更新的连接。
    if let Ok(reason) = stopped.try_recv() {
        close(&mut socket, CLOSE_FAILED, reason.into()).await;
        return Ok(());
    }
    if !matches!(timeout(LOST, greet(&mut socket, program, &mut appearance)).await, Ok(Ok(()))) {
        return Ok(()); // 对方已经断开
    }
    // 顺序与 maypipe 里的 `forward` 一致。
    let listeners = vec![listen(WAYPIPE)?, listen(IBUS)?, listen(TRAY)?];
    let _ = std::fs::remove_file(BUS_ADDRESS_FILE); // 上一次的总线已经不在了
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
        .env("MAYPIPED_BUS_ADDRESS_FILE", BUS_ADDRESS_FILE)
        .stdin(Stdio::null())
        .process_group(0)
        .spawn()?;

    let group = child.id().expect("刚启动，还没等过它") as i32;
    waypipe.store(group as u32, Ordering::Relaxed);
    let started = Instant::now();
    // 没有托盘也能用，所以它断开了不影响别的。
    let tray = async {
        if let Err(err) = tray::forward(Path::new(BUS_ADDRESS_FILE), Path::new(TRAY)).await {
            eprintln!("maypiped: 托盘连不上: {err}");
        }
        std::future::pending::<()>().await
    };
    let mut tray = std::pin::pin!(tray);

    let mut tunnel = Tunnel::new(Local::Accept(listeners));
    let mut socket = Some(socket);
    let mut deadline = tokio::time::Instant::now();
    let end = loop {
        let transfer = async {
            match &mut socket {
                Some(socket) => transfer(&mut tunnel, socket, &mut appearance).await,
                None => {
                    sleep_until(deadline).await;
                    Closed::Expired
                }
            }
        };
        let closed = tokio::select! {
            _ = &mut tray => unreachable!("一直等着"),
            status = child.wait() => break End::Exited(status),
            Ok(reason) = &mut stopped => break End::Stopped(reason),
            closed = transfer => closed,
            Some(new) = reconnected.recv() => {
                eprintln!("maypiped: 重新连上了");
                socket = Some(new);
                continue;
            }
        };
        match closed {
            Closed::Left => break End::Left,
            Closed::Expired => break End::Expired,
            Closed::Broken(reason) => break End::Broken(reason),
            Closed::Lost(reason) => {
                eprintln!("maypiped: 断线，等待重连: {reason}");
                socket = None;
                deadline = tokio::time::Instant::now() + KEEP;
            }
        }
    };
    eprintln!("maypiped: 会话结束: {end:?}，持续 {} 秒", started.elapsed().as_secs());
    let (code, reason) = match end {
        End::Exited(Ok(status)) if status.success() => (CLOSE_NORMAL, "程序已退出".to_owned()),
        End::Exited(Ok(status)) => (CLOSE_FAILED, format!("程序异常退出: {status}")),
        End::Exited(Err(err)) => (CLOSE_FAILED, format!("程序异常退出: {err}")),
        End::Stopped(reason) => (CLOSE_FAILED, reason.to_owned()),
        End::Broken(reason) => (CLOSE_FAILED, reason),
        End::Left | End::Expired => (CLOSE_NORMAL, String::new()),
    };
    if let Some(socket) = &mut socket {
        close(socket, code, reason).await;
    }
    drop(reconnected); // 从现在起重连会得到 410
    stop(&mut child, group).await;
    Ok(())
}

/// 在一条连接上转发，直到它断开。
async fn transfer(tunnel: &mut Tunnel, socket: &mut WebSocket, appearance: &mut Appearance) -> Closed {
    let (mut sink, stream) = socket.split();
    let (to_peer, mut queue) = futures_channel::mpsc::channel(1);
    let to_peer = to_peer.sink_map_err(|err| Closed::Lost(err.to_string()));
    let incoming = Box::pin(futures_util::stream::unfold(stream, |mut stream| async {
        loop {
            let closed = match timeout(LOST, stream.next()).await {
                Ok(Some(Ok(Message::Binary(data)))) => return Some((Ok(data), stream)),
                Ok(Some(Ok(Message::Close(Some(frame))))) if frame.code == CLOSE_NORMAL => Closed::Left,
                Ok(Some(Ok(Message::Close(frame)))) => Closed::Lost(format!("连接被关闭: {frame:?}")),
                Ok(Some(Ok(_))) => continue,
                Ok(Some(Err(err))) => Closed::Lost(format!("接收出错: {err}")),
                Ok(None) => Closed::Lost("连接没有道别就结束了".into()),
                Err(_) => Closed::Lost(format!("{} 秒没有收到消息", LOST.as_secs())),
            };
            return Some((Err(closed), stream));
        }
    }));
    let send = async {
        let mut ping = interval(PING);
        loop {
            let message = tokio::select! {
                data = queue.next() => match data {
                    Some(data) => Message::Binary(data),
                    None => return Closed::Broken("转发已经停止".into()),
                },
                Ok(()) = appearance.changed() => match appearance_notice(appearance) {
                    Some(notice) => notice,
                    None => continue,
                },
                _ = ping.tick() => Message::Ping(Default::default()),
            };
            match timeout(LOST, sink.send(message)).await {
                Ok(Ok(())) => {}
                Ok(Err(err)) => return Closed::Lost(format!("发送出错: {err}")),
                Err(_) => return Closed::Lost(format!("{} 秒没有发送出去", LOST.as_secs())),
            }
        }
    };
    tokio::select! {
        result = tunnel.run(incoming, to_peer) => {
            result.err().unwrap_or_else(|| Closed::Broken("转发已经停止".into()))
        }
        closed = send => closed,
    }
}

async fn close(sink: &mut (impl Sink<Message> + Unpin), code: u16, reason: String) {
    let message = Message::Close(Some(CloseFrame { code, reason: reason.into() }));
    let _ = timeout(Duration::from_secs(2), sink.send(message)).await;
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
///
/// waypipe 往往最先退出，这时微信可能还在保存数据，所以要等到整组都退出，才能启动下一个。
async fn stop(child: &mut Child, group: i32) {
    let signal = |signal| unsafe { libc::killpg(group, signal) } == 0;
    let all_exited = async {
        let _ = child.wait().await;
        while signal(0) {
            sleep(Duration::from_millis(50)).await;
        }
    };
    signal(libc::SIGTERM);
    if timeout(EXIT_GRACE, all_exited).await.is_err() {
        signal(libc::SIGKILL);
        let _ = child.wait().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stopping_waits_for_the_whole_group() {
        let dir = tempfile::tempdir().unwrap();
        let (ready, saved) = (dir.path().join("ready"), dir.path().join("saved"));
        // 组长立刻退出，留下的进程收到信号后还要一会儿才保存完。
        let script =
            r#"(trap 'sleep 0.5; touch "$1"; exit' TERM; touch "$0"; while :; do sleep 0.05; done) &"#;
        let mut child =
            Command::new("sh").args(["-c", script]).args([&ready, &saved]).process_group(0).spawn().unwrap();
        let group = child.id().unwrap() as i32;
        child.wait().await.unwrap();
        while !ready.exists() {
            sleep(Duration::from_millis(10)).await;
        }
        stop(&mut child, group).await;
        assert!(saved.exists());
    }
}
