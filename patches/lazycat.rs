//! 「远程微信 Wayland」专用版：只能由懒猫客户端启动，只连这个应用，只显示微信的窗口。
//!
//! 懒猫客户端的插件能替网页运行 `catlink/<版本>/catlink`，版本由网页指定，本程序就装成其中一个。
//! 这个文件不参与主版本的编译，由 update-maypipe.sh 连同 wechat-only.patch 一起加到源码副本里。

use std::{
    ffi::{OsStr, OsString},
    fs,
    path::Path,
};

use objc2::MainThreadMarker;
use objc2_app_kit::{NSAlert, NSApplication, NSApplicationActivationPolicy};
use objc2_foundation::NSString;

use crate::display;

/// 应用在微服上的域名：`wechat-wayland.<微服名>.heiyu.space`。
const SUBDOMAIN: &str = "wechat-wayland";
const DOMAIN: &str = ".heiyu.space";

/// 把懒猫客户端给的参数换成 maypipe 的参数，并让程序用上一起打包的库。
pub fn prepare(args: Vec<OsString>) -> Result<Vec<OsString>, String> {
    if args.first().is_some_and(|arg| arg == display::SUBCOMMAND) {
        return Ok(args); // 环境变量已经从主进程继承
    }
    // 插件启动程序时设置，指向一个目录，里面的 catlink.conf 是网页给的配置。
    let conf_dir = std::env::var_os("CATLINK_CONF_DIR").ok_or("请在懒猫客户端里打开「远程微信 Wayland」")?;
    let args = connect_args(&args, &conf_dir)?;
    let exe = std::env::current_exe().map_err(|err| err.to_string())?;
    let dir = exe.parent().ok_or("找不到程序所在的目录")?;
    std::env::set_var("MAYPIPE_WAYPIPE", dir.join("waypipe"));
    std::env::set_var("XKB_CONFIG_ROOT", dir.join("xkb"));
    // 显示进程从别处的副本启动，按相对路径找不到库。
    std::env::set_var("DYLD_FALLBACK_LIBRARY_PATH", dir.join("lib"));
    Ok(args)
}

/// 给的参数是 `-s 主机`；配置每行一个 `名称=值`。
fn connect_args(args: &[OsString], conf_dir: &OsStr) -> Result<Vec<OsString>, String> {
    let host = match args {
        [flag, host] if flag == "-s" => host.to_str().unwrap_or_default(),
        _ => return Err("懒猫客户端给的参数不对".into()),
    };
    if !is_our_app(host) {
        return Err(format!("{host} 不是「远程微信 Wayland」"));
    }
    let conf = fs::read_to_string(Path::new(conf_dir).join("catlink.conf"))
        .map_err(|err| format!("读不到懒猫客户端给的配置: {err}"))?;
    let token = conf.lines().find_map(|line| line.strip_prefix("token=")).unwrap_or_default().trim();
    if token.is_empty() || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("懒猫客户端给的令牌不对".into());
    }
    Ok(vec!["-c".into(), "zstd=6".into(), format!("https://{token}@{host}").into()])
}

fn is_our_app(host: &str) -> bool {
    let device = host.strip_prefix(SUBDOMAIN).and_then(|rest| rest.strip_suffix(DOMAIN));
    let device = device.and_then(|rest| rest.strip_prefix('.')).unwrap_or_default();
    !device.is_empty() && device.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// 微信主程序是 wechat，小程序和内置浏览器是 com.tencent.wechatappex。
fn is_wechat(app_id: &str) -> bool {
    matches!(app_id, "wechat" | "com.tencent.wechatappex")
}

/// 显示进程遇到别的程序就退出。
pub fn require_wechat(app_id: Option<&str>) {
    let app_id = app_id.unwrap_or_default();
    if !is_wechat(app_id) {
        show_error(&format!("这个版本只能显示微信，不能显示「{app_id}」。"));
        std::process::exit(1);
    }
}

/// 没有终端可以看报错，弹窗告诉用户。
pub fn show_error(error: &str) {
    eprintln!("maypipe: {error}");
    let Some(mtm) = MainThreadMarker::new() else { return };
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str("远程微信"));
    alert.setInformativeText(&NSString::from_str(error));
    #[allow(deprecated)] // 新接口不会抢到前面，用户看不见
    app.activateIgnoringOtherApps(true);
    alert.runModal();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_our_app_can_be_opened() {
        let dir = tempfile::tempdir().unwrap();
        let args = |host: &str| connect_args(&["-s".into(), host.into()], dir.path().as_os_str());
        fs::write(dir.path().join("catlink.conf"), "token=abc123\n").unwrap();
        assert_eq!(
            args("wechat-wayland.box.heiyu.space").unwrap(),
            ["-c", "zstd=6", "https://abc123@wechat-wayland.box.heiyu.space"]
        );
        for host in [
            "",
            "other.box.heiyu.space",
            "wechat-wayland.heiyu.space",
            "wechat-wayland.evil.com",
            "wechat-wayland.evil.com/.heiyu.space",
            "wechat-wayland.a.b.heiyu.space",
        ] {
            assert!(args(host).is_err(), "{host}");
        }
        fs::write(dir.path().join("catlink.conf"), "token=abc@evil.com/\n").unwrap();
        assert!(args("wechat-wayland.box.heiyu.space").is_err());
    }

    #[test]
    fn only_wechat_is_shown() {
        assert!(is_wechat("wechat") && is_wechat("com.tencent.wechatappex"));
        assert!(!is_wechat("") && !is_wechat("foot") && !is_wechat("wechat.foot"));
    }
}
