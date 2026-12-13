//! 复制粘贴文件：请求的内容交给 `files.sh`，它的输出就是回答。格式见脚本开头。

use std::process::Stdio;

use axum::{
    body::Body,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use futures_util::StreamExt;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, ChildStdout, Command},
};

const SCRIPT: &str = include_str!("../../maypipe/src/remote/files.sh");
const CHUNK: usize = 64 * 1024;
/// maypipe 最多传 1 GB，加上文件名也够了。
const MAX_SIZE: usize = 1_010_000_000;

pub async fn handle(operation: &str, body: Body) -> Response {
    if !matches!(operation, "upload" | "sizes" | "download") {
        return StatusCode::BAD_REQUEST.into_response();
    }
    match run(operation, body).await {
        Ok(output) => output.into_response(),
        Err(err) => {
            eprintln!("maypiped: 传文件失败: {err}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

/// 对方中途断开时这里会被丢弃，脚本发现输入不完整，会自己删掉收到一半的文件。
async fn run(operation: &str, body: Body) -> Result<Body, axum::BoxError> {
    let mut child = Command::new("sh")
        .args(["-c", SCRIPT, "files.sh", operation])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut stdin = child.stdin.take().expect("上面设了管道");
    let stdout = child.stdout.take().expect("上面设了管道");
    let mut body = body.into_data_stream();
    let mut received = 0;
    while let Some(data) = body.next().await {
        let data = data?;
        received += data.len();
        if received > MAX_SIZE {
            return Err("文件太大".into());
        }
        stdin.write_all(&data).await?;
    }
    drop(stdin);
    let output = futures_util::stream::unfold(Some((child, stdout)), |state| async {
        let (mut child, mut stdout) = state?;
        match read(&mut child, &mut stdout).await {
            Ok(data) if data.is_empty() => None,
            Ok(data) => Some((Ok(data), Some((child, stdout)))),
            Err(err) => Some((Err(err), None)), // 回答不完整，对方会当作失败
        }
    });
    Ok(Body::from_stream(output))
}

/// 读完而且脚本成功时返回空的。
async fn read(child: &mut Child, stdout: &mut ChildStdout) -> std::io::Result<Vec<u8>> {
    let mut data = Vec::with_capacity(CHUNK);
    if stdout.read_buf(&mut data).await? == 0 && !child.wait().await?.success() {
        return Err(std::io::Error::other("脚本失败"));
    }
    Ok(data)
}
