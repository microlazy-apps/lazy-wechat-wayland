//! 把程序的会话总线接到隧道上，Mac 上的 maypipe 从那里取得托盘图标。

use std::{io, path::Path, time::Duration};

use tokio::{
    io::{copy_bidirectional, AsyncWriteExt},
    net::UnixStream,
    time::sleep,
};

const RETRY: Duration = Duration::from_millis(100);

/// 等程序的总线启动后连上去，转发到隧道的 `front`，直到其中一头断开。
///
/// 总线只认本机用户的身份，Mac 没有，所以由这里代为提出认证。总线的回答和之后的内容都原样转发，
/// 由 maypipe 完成剩下的握手。
pub async fn forward(address_file: &Path, front: &Path) -> io::Result<()> {
    let address = loop {
        match std::fs::read_to_string(address_file) {
            Ok(address) => break address,
            Err(_) => sleep(RETRY).await,
        }
    };
    let mut bus = UnixStream::connect(socket_path(&address)?).await?;
    let uid: String = unsafe { libc::getuid() }.to_string().bytes().map(|b| format!("{b:02x}")).collect();
    bus.write_all(format!("\0AUTH EXTERNAL {uid}\r\n").as_bytes()).await?;
    let mut tunnel = UnixStream::connect(front).await?;
    copy_bidirectional(&mut bus, &mut tunnel).await?;
    Ok(())
}

/// 地址形如 `unix:path=/tmp/dbus-XXXX,guid=...`。
fn socket_path(address: &str) -> io::Result<&str> {
    let path = address.trim().strip_prefix("unix:path=").and_then(|rest| rest.split([',', ';']).next());
    path.ok_or_else(|| io::Error::other(format!("不认识的总线地址: {address}")))
}

#[cfg(test)]
mod tests {
    use tokio::{
        io::{AsyncBufReadExt, AsyncReadExt, BufReader},
        net::UnixListener,
        time::timeout,
    };

    use super::*;

    #[tokio::test]
    async fn bus_is_authenticated_then_passed_through() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        let (bus, front) = (path("bus"), path("front"));
        let (bus_listener, tunnel) = (UnixListener::bind(&bus).unwrap(), UnixListener::bind(&front).unwrap());
        let address_file = path("address");
        let forwarding = tokio::spawn({
            let address_file = address_file.clone();
            async move { forward(&address_file, &front).await }
        });
        // 程序的总线比转发启动得晚。
        sleep(RETRY / 2).await;
        std::fs::write(&address_file, format!("unix:path={},guid=abc\n", bus.display())).unwrap();

        let test = async {
            let mut bus = BufReader::new(bus_listener.accept().await.unwrap().0);
            let mut line = String::new();
            bus.read_line(&mut line).await.unwrap();
            assert!(line.starts_with("\0AUTH EXTERNAL 3") && line.ends_with("\r\n"), "{line:?}");
            let mut tunnel = tunnel.accept().await.unwrap().0;
            bus.write_all(b"OK abc\r\n").await.unwrap();
            let mut answer = [0; 8];
            tunnel.read_exact(&mut answer).await.unwrap();
            assert_eq!(&answer, b"OK abc\r\n");
            tunnel.write_all(b"BEGIN\r\n").await.unwrap();
            line.clear();
            bus.read_line(&mut line).await.unwrap();
            assert_eq!(line, "BEGIN\r\n");
            drop((bus, tunnel));
            forwarding.await.unwrap().unwrap();
        };
        timeout(Duration::from_secs(5), test).await.unwrap();
    }

    #[test]
    fn only_socket_files_are_accepted() {
        assert_eq!(socket_path("unix:path=/tmp/dbus-a,guid=1\n").unwrap(), "/tmp/dbus-a");
        assert!(socket_path("").is_err() && socket_path("unix:abstract=/tmp/a").is_err());
    }
}
