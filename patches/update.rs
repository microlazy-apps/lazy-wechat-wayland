//! 自动更新：网页要的版本没装时，由已经装好的旧版本下载它，再换成它运行。
//!
//! 网页能决定在 Mac 上运行什么，所以只认用发布密钥签过名的安装包。密钥只在发布者手里，
//! 微服被人控制也换不了里面的程序。

use std::{
    fs, io,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const PUBLIC_KEY: &str = include_str!("update.pem");
/// 装好的版本都有一个链接指向它，网页用这个名字启动手头的版本来更新。
const INSTALLED: &str = "maypipe";

/// 网页给的配置里要运行的版本和下载它所需的信息。
pub struct Wanted {
    version: String,
    code: String,
    signature: Vec<u8>,
}

impl Wanted {
    /// 配置里没有这几项时返回 None，网页是旧版的。
    pub fn parse(conf: &str) -> Option<Result<Self, String>> {
        let get = |name: &str| conf.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix('='));
        let version = get("version")?.trim();
        // 版本会用作目录名，下载码会拼进网址。
        let hex = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_hexdigit());
        let code = get("code").unwrap_or_default().trim();
        let signature = get("signature").and_then(|text| decode_hex(text.trim()));
        Some(match signature {
            Some(signature) if version.strip_prefix("maypipe-").is_some_and(hex) && hex(code) => {
                Ok(Self { version: version.into(), code: code.into(), signature })
            }
            _ => Err("懒猫客户端给的版本信息不对".into()),
        })
    }

    /// 正在运行的就是这个版本时什么也不做，否则换成它运行，成功就不再返回。
    pub fn switch(&self, exe: &Path, host: &str) -> Result<(), String> {
        let exe = exe.canonicalize().map_err(|err| err.to_string())?;
        let current = exe.parent().ok_or("找不到程序所在的目录")?;
        let versions = current.parent().ok_or("找不到程序所在的目录")?;
        if current.file_name().is_some_and(|name| name == self.version.as_str()) {
            return remember(versions, &self.version).map_err(|err| format!("更新失败: {err}"));
        }
        let wanted = versions.join(&self.version);
        if !wanted.exists() {
            let url = format!("https://{host}/connect/client/{}", self.code);
            self.install(&url, versions).map_err(|err| format!("更新失败: {err}"))?;
        }
        let err = Command::new(wanted.join("catlink")).args(std::env::args_os().skip(1)).exec();
        Err(format!("启动不了新版本: {err}"))
    }

    /// 在旁边的临时目录里准备好再改名，中途失败不会留下半个版本。
    fn install(&self, url: &str, versions: &Path) -> io::Result<()> {
        let work = versions.join(format!(".update-{}", std::process::id()));
        fs::create_dir(&work)?;
        let result = self.unpack(url, &work).and_then(|dir| fs::rename(dir, versions.join(&self.version)));
        let _ = fs::remove_dir_all(&work);
        result
    }

    fn unpack(&self, url: &str, work: &Path) -> io::Result<PathBuf> {
        let file = |name: &str| work.join(name);
        fs::write(file("key"), PUBLIC_KEY)?;
        fs::write(file("signature"), &self.signature)?;
        run(Command::new("/usr/bin/curl")
            .args(["--fail", "--silent", "--show-error", "--max-time", "60", "--output"])
            .args([&file("archive"), Path::new(url)]))?;
        run(Command::new("/usr/bin/openssl")
            .args(["dgst", "-sha256", "-verify"])
            .arg(file("key"))
            .arg("-signature")
            .args([file("signature"), file("archive")]))
        .map_err(|_| io::Error::other("安装包的签名不对"))?;
        let dir = file("files");
        fs::create_dir(&dir)?;
        run(Command::new("/usr/bin/tar").arg("-xzf").arg(file("archive")).arg("-C").arg(&dir))?;
        Ok(dir)
    }
}

/// 让固定的名字指向当前版本，下次更新从它开始。
fn remember(versions: &Path, version: &str) -> io::Result<()> {
    let link = versions.join(INSTALLED);
    if fs::read_link(&link).is_ok_and(|target| target == Path::new(version)) {
        return Ok(());
    }
    let temporary = versions.join(format!(".link-{}", std::process::id()));
    std::os::unix::fs::symlink(version, &temporary)?;
    fs::rename(temporary, link)
}

fn run(command: &mut Command) -> io::Result<()> {
    let output = command.stdin(Stdio::null()).output()?;
    if output.status.success() {
        return Ok(());
    }
    Err(io::Error::other(String::from_utf8_lossy(&output.stderr).trim().to_owned()))
}

fn decode_hex(text: &str) -> Option<Vec<u8>> {
    if text.is_empty() || text.len() % 2 != 0 || !text.is_ascii() {
        return None;
    }
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wanted(conf: &str) -> Option<Result<Wanted, String>> {
        Wanted::parse(conf)
    }

    #[test]
    fn version_info_is_checked() {
        assert!(wanted("token=abc").is_none());
        let good = wanted("token=abc\nversion=maypipe-1ba990ec\ncode=ff00\nsignature=3045\n").unwrap().unwrap();
        assert_eq!((good.version.as_str(), good.code.as_str()), ("maypipe-1ba990ec", "ff00"));
        assert_eq!(good.signature, [0x30, 0x45]);
        for conf in [
            "version=../evil\ncode=ff\nsignature=30",
            "version=maypipe-\ncode=ff\nsignature=30",
            "version=maypipe-1b/../x\ncode=ff\nsignature=30",
            "version=maypipe-1b\ncode=a/../b\nsignature=30",
            "version=maypipe-1b\ncode=ff\nsignature=xyz",
            "version=maypipe-1b\ncode=ff",
        ] {
            assert!(wanted(conf).unwrap().is_err(), "{conf}");
        }
    }

    #[test]
    fn unsigned_package_is_not_installed() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("fake.tgz");
        fs::write(&archive, "fake").unwrap();
        let wanted = wanted("version=maypipe-1b\ncode=ff\nsignature=3045").unwrap().unwrap();
        let error = wanted.install(&format!("file://{}", archive.display()), dir.path()).unwrap_err();
        assert_eq!(error.to_string(), "安装包的签名不对");
        // 没有留下临时目录，也没有装上
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn link_follows_the_running_version() {
        let dir = tempfile::tempdir().unwrap();
        for version in ["maypipe-1a", "maypipe-2b", "maypipe-2b"] {
            remember(dir.path(), version).unwrap();
            assert_eq!(fs::read_link(dir.path().join(INSTALLED)).unwrap(), Path::new(version));
        }
    }
}
