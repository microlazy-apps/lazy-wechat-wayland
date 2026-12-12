//! 程序的名称和图标，连接后先发给 maypipe，用在 Dock 里。

/// 与 maypipe 经 ssh 查询时用的是同一个脚本，输出格式也一样。
const FIND_APP: &str = include_str!("../../maypipe/src/remote/find_app.sh");

pub async fn load(app_id: &str) -> Vec<u8> {
    let output = tokio::process::Command::new("sh").args(["-c", FIND_APP, "sh", app_id]).output().await;
    output.map(|output| output.stdout).unwrap_or_default()
}
