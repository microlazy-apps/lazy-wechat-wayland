//! 启动程序，把画面转发给连上来的 Mac，或者浏览器里的网页。
//!
//! 程序由 `maypipe-relay` 保管，没有 Mac 连着时也一直运行，换一条连接就重新显示它的窗口。

use std::{
    io,
    path::{Path, PathBuf},
    process::{ExitStatus, Stdio},
    sync::{
        atomic::{AtomicU32, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};

use axum::extract::ws::{CloseFrame, Message, WebSocket};
use futures_util::{Sink, SinkExt, StreamExt};
use maypipe_web::ime::Ibus;
use serde_json::json;
use tokio::{
    net::UnixListener,
    process::{Child, Command},
    sync::{mpsc, oneshot, watch},
    time::{interval, sleep_until, timeout},
};
use tunnel::{Local, Tunnel};

use crate::{app_info, tray};

/// `maypipe-relay` 的目录，里面各个文件的用途见它的 `keep.rs`。
const RELAY: &str = "/tmp/maypiped-relay";
const WAYPIPE: &str = "/tmp/maypiped-waypipe";
const IBUS: &str = "/tmp/maypiped-ibus";
/// 网页上用的输入法，一直在这里等程序来连
const WEB_IBUS: &str = "/tmp/maypiped-web-ibus";
const TRAY: &str = "/tmp/maypiped-tray";
/// 程序把它的会话总线地址写到这里，没有总线的程序不写。
const BUS_ADDRESS_FILE: &str = "/tmp/maypiped-bus-address";
/// 网页支持的压缩方式，也和 Mac 上的微信专用版一致，这样程序由哪边启动都行。
const WEB_COMPRESS: &str = "zstd=6";
const PING: Duration = Duration::from_secs(5);
/// 这么久收不到任何消息（包括 ping 的回应），就当对方已经断开。
const LOST: Duration = Duration::from_secs(15);
/// 断线后会话留这么久。这期间重连，窗口原样不动；再晚就要重新打开，窗口会重建。
const KEEP: Duration = Duration::from_secs(12 * 60 * 60);

const REPLACED: &str = "已在别处打开";

/// 正常关闭；其他关闭码表示出了问题，原因写在消息里。
const CLOSE_NORMAL: u16 = 1000;
const CLOSE_FAILED: u16 = 4000;

/// 同一份数据不能同时跑两个程序，所以新连接会取代旧连接。
#[derive(Default)]
pub struct Sessions {
    current: Mutex<Option<Current>>,
    /// 程序换了连接也接着运行。转发时一直锁着，所以同时只有一条连接。
    running: tokio::sync::Mutex<Option<Running>>,
    /// 正在显示的程序的进程号，没有 Mac 连着时是 0。
    shown: AtomicU32,
}

struct Current {
    id: String,
    /// 用它结束会话，内容是告诉用户的原因。
    stop: oneshot::Sender<&'static str>,
    /// 断线重连后，把新的连接交给会话。
    reconnect: mpsc::Sender<WebSocket>,
}

struct Running {
    /// `maypipe-relay hold`，程序结束时带着同样的状态退出
    holder: Child,
    compress: String,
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
        self.replace(Some(Current { id, stop, reconnect }), REPLACED);
        let result = self.show(socket, reconnected, stopped, program, compress, appearance).await;
        self.shown.store(0, Ordering::Relaxed);
        if let Err(err) = result {
            eprintln!("maypiped: 连接失败: {err}");
        }
    }

    /// 在这条连接上显示程序，直到程序退出或对方离开。
    async fn show(
        &self,
        mut socket: WebSocket,
        mut reconnected: mpsc::Receiver<WebSocket>,
        mut stopped: oneshot::Receiver<&'static str>,
        program: &Program,
        compress: &str,
        mut appearance: Appearance,
    ) -> io::Result<()> {
        let mut running = self.running.lock().await;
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
        let Running { holder, compress: used } = Running::start_once(&mut running, program, compress)?;
        if used != compress {
            close(&mut socket, CLOSE_FAILED, format!("程序正在以 -c {used} 运行，请用同样的压缩方式")).await;
            return Ok(());
        }
        self.shown.store(holder.id().unwrap_or_default(), Ordering::Relaxed);
        // 丢掉它，程序就回到没有显示端的状态。
        let mut display = relay().args(["attach", RELAY, WAYPIPE, IBUS]).kill_on_drop(true).spawn()?;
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
                biased; // 程序退出时 `display` 也会跟着结束
                _ = &mut tray => unreachable!("一直等着"),
                status = holder.wait() => break End::Exited(status),
                status = display.wait() => break End::Broken(format!("窗口接不回来: {status:?}")),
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
        let exited = matches!(end, End::Exited(_));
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
        if exited {
            *running = None;
        }
        Ok(())
    }

    /// 在网页上显示程序，直到程序退出或网页关闭。网页自己会重连，所以这里不等它。
    pub async fn run_web(&self, socket: WebSocket, program: &Program) {
        let (stop, stopped) = oneshot::channel();
        let (reconnect, _) = mpsc::channel(1);
        self.replace(Some(Current { id: String::new(), stop, reconnect }), REPLACED);
        if let Err(err) = self.show_web(socket, stopped, program).await {
            eprintln!("maypiped: 网页连接失败: {err}");
        }
        self.shown.store(0, Ordering::Relaxed);
    }

    async fn show_web(
        &self,
        socket: WebSocket,
        stopped: oneshot::Receiver<&'static str>,
        program: &Program,
    ) -> io::Result<()> {
        let mut running = self.running.lock().await;
        let listener = listen(WAYPIPE)?;
        let Running { holder, compress } = Running::start_once(&mut running, program, WEB_COMPRESS)?;
        let supported = compress.starts_with("zstd");
        self.shown.store(holder.id().unwrap_or_default(), Ordering::Relaxed);
        let mut display = relay().args(["attach", RELAY, WAYPIPE, WEB_IBUS]).kill_on_drop(true).spawn()?;
        let started = Instant::now();
        let mut exited = false;
        let ended = async {
            if !supported {
                return "程序正在以网页不支持的压缩方式运行，请先退出它".to_owned();
            }
            tokio::select! {
                biased; // 程序退出时 `display` 也会跟着结束
                Ok(reason) = stopped => match reason {
                    REPLACED => maypipe_web::REPLACED.to_owned(),
                    reason => reason.to_owned(),
                },
                _ = holder.wait() => {
                    exited = true;
                    maypipe_web::EXITED.to_owned()
                }
                status = display.wait() => format!("窗口接不回来: {status:?}"),
            }
        };
        maypipe_web::show(socket, listener, None, ended).await;
        eprintln!("maypiped: 网页关闭了，持续 {} 秒", started.elapsed().as_secs());
        if exited {
            *running = None;
        }
        Ok(())
    }

    /// 还在的会话，重连时用；已经结束的返回 `None`。
    pub fn find(&self, id: &str) -> Option<mpsc::Sender<WebSocket>> {
        let current = self.current.lock().unwrap();
        let current = current.as_ref().filter(|current| current.id == id)?;
        (!current.reconnect.is_closed()).then(|| current.reconnect.clone())
    }

    /// 程序是否已经开始显示。waypipe 为连上它的每个程序各开一个子进程。
    pub fn is_shown(&self) -> bool {
        let holder = self.shown.load(Ordering::Relaxed);
        holder != 0
            && waypipe_children(holder).into_iter().any(|waypipe| !waypipe_children(waypipe).is_empty())
    }

    pub async fn stop(&self) {
        self.replace(None, "微服上的应用已停止");
        if let Some(mut running) = self.running.lock().await.take() {
            let _ = relay().args(["stop", RELAY]).status().await;
            let _ = running.holder.wait().await;
        }
    }

    fn replace(&self, new: Option<Current>, reason: &'static str) {
        let old = std::mem::replace(&mut *self.current.lock().unwrap(), new);
        if let Some(old) = old {
            let _ = old.stop.send(reason); // 那个会话可能已经自己结束了
        }
    }
}

/// 程序的输入框由它告诉网页，网页打的字也经它交给程序。
pub fn start_web_ime() -> io::Result<Ibus> {
    let _ = std::fs::remove_file(WEB_IBUS);
    Ibus::start(Path::new(WEB_IBUS))
}

fn waypipe_children(parent: u32) -> Vec<u32> {
    let children =
        std::fs::read_to_string(format!("/proc/{parent}/task/{parent}/children")).unwrap_or_default();
    let is_waypipe = |child: &u32| {
        std::fs::read_to_string(format!("/proc/{child}/comm")).is_ok_and(|name| name.trim() == "waypipe")
    };
    children.split_whitespace().filter_map(|child| child.parse().ok()).filter(is_waypipe).collect()
}

fn relay() -> Command {
    let mut command = Command::new("maypipe-relay");
    command.stdin(Stdio::null());
    command
}

impl Running {
    /// 程序还在运行就接着用，没有才启动。
    fn start_once<'a>(
        running: &'a mut Option<Self>,
        program: &Program,
        compress: &str,
    ) -> io::Result<&'a mut Self> {
        if running.as_mut().is_some_and(|running| !matches!(running.holder.try_wait(), Ok(None))) {
            *running = None; // 没有连接时退出了
        }
        Ok(match running {
            Some(running) => running,
            none => none.insert(Self::start(program, compress)?),
        })
    }

    fn start(program: &Program, compress: &str) -> io::Result<Self> {
        let _ = std::fs::remove_file(BUS_ADDRESS_FILE); // 上一次的总线已经不在了
        let dir = PathBuf::from(RELAY);
        let holder = relay()
            .args(["hold", RELAY, &program.command[0]])
            .args(["waypipe", "--no-gpu", "-c", compress, "-s"])
            .arg(dir.join("programs"))
            .args(["server", "--"])
            .args(&program.command)
            // 优先用 Wayland 协议输入；微信自带的 Qt 较老，只能用 IBus，由 Mac 上的 maypipe 应答。
            .env("GTK_IM_MODULE", "wayland:ibus")
            .env("QT_IM_MODULES", "wayland;ibus")
            .env("QT_IM_MODULE", "ibus")
            // 每次连接的地址都不同，程序看到这个文件变了就会重连。这个变量会盖过文件，不能有。
            .env_remove("IBUS_ADDRESS")
            .env("IBUS_ADDRESS_FILE", dir.join("address"))
            .env("MAYPIPED_BUS_ADDRESS_FILE", BUS_ADDRESS_FILE)
            .spawn()?;
        Ok(Self { holder, compress: compress.into() })
    }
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
