# 远程微信 Wayland

懒猫微服应用：在微服上运行微信，在 Mac 上显示成原生窗口。

- 点应用图标就弹出微信，窗口和 Dock 图标都和本机程序一样
- 直接用 Mac 的输入法，图片可以直接粘贴
- 和 Mac 互传文件：复制粘贴，或者从访达拖进聊天窗口
- 断网或 Mac 睡眠后自动重连，微信不用重新打开
- 可以给窗口加彩色边框和水印，每个用户一份独立实例

需要 Apple 芯片的 Mac。首次打开时按页面提示安装约 3 MB 的显示组件，以后自动更新。

微信是腾讯的软件，首次启动时从腾讯官网下载，本仓库和镜像都不包含它。本应用不是腾讯官方出品。

## 组成

窗口显示由 [maypipe](https://github.com/loyalpartner/maypipe)（开源准备中）完成，这里存的是编译好的制品。

| 路径 | 内容 |
|---|---|
| `image/client/*.tgz` | Mac 端组件，只能用来显示本应用里的微信 |
| `image/maypiped` | 微服上的服务端，源码在 `maypiped/` |
| `maypipe.commit` | 制品对应的 maypipe 提交 |
| `patches/` | Mac 端组件在 maypipe 上的改动 |
| `base/`、`image/` | 基础镜像和应用镜像 |

## 构建

```sh
./build.sh base <构建机> <微服>   # 基础镜像，第一次和 base/ 改动后需要
./build.sh <微服>                 # 应用镜像和 lpk
lzc-cli lpk install wechat-wayland.lpk
```

改了 `maypiped/`、`patches/` 或要更新 maypipe 时，先运行 `./update-maypipe.sh [maypipe 源码目录]`，再提交生成的制品。它需要 maypipe 的源码，以及 Homebrew 的 `waypipe-darwin`、`cargo-zigbuild`。

组件要用发布密钥签名，自动更新只接受签名对得上 `patches/update.pem` 的安装包。密钥默认在 `~/.config/lazy-wechat-wayland/sign.pem`，不在仓库里，请另外备份：弄丢了只能换新密钥，所有用户都要重新手动安装一次。

## 发布

```sh
git tag -a v0.1.1 -m '这次更新了什么'
git push origin v0.1.1
```

推送标签后自动打包、发 GitHub Release 并提交懒猫商店审核，标签的说明就是更新说明。只想打包时，在 Actions 里手动运行 Release。

## 第三方程序

Mac 端组件里带有 [waypipe-darwin v0.11.2-darwin.1](https://github.com/J-x-Z/waypipe-darwin/releases/tag/v0.11.2-darwin.1)，以 GPLv3 授权，许可证随组件附带。
