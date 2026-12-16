# 远程微信 Wayland

懒猫微服应用：在微服上运行微信，在 Mac 上显示成原生窗口。

- 点应用图标就弹出微信，窗口和 Dock 图标都和本机程序一样
- 直接用 Mac 的输入法，图片可以直接粘贴
- 和 Mac 互传文件：复制粘贴，或者从访达拖进聊天窗口
- 微信留在微服上运行，断网、合盖或换一台 Mac 都不掉线，重新打开就能接着用
- 按一次 Cmd+Q 关闭微信窗口，没有窗口时再按会退出微信
- 可以给窗口加彩色边框和水印，每个用户一份独立实例

在 Apple 芯片的 Mac 上，首次打开时按页面提示安装约 3 MB 的显示组件，以后自动更新。Windows、Linux、Intel Mac、手机和平板直接在网页里显示，还不支持传文件和托盘图标。手机和平板上窗口铺满屏幕，能用手机输入法打中文。

微信是腾讯的软件，首次启动时从腾讯官网下载，本仓库和镜像都不包含它。本应用不是腾讯官方出品。

## 组成

窗口显示由 [maypipe](https://github.com/loyalpartner/maypipe)（开源准备中）完成，这里存的是编译好的制品。

| 路径 | 内容 |
|---|---|
| `image/client/*.tgz` | Mac 端组件，只能用来显示本应用里的微信 |
| `image/maypiped` | 微服上的服务端，源码在 `maypiped/` |
| `image/maypipe-relay` | 没有 Mac 连着时保管微信 |
| `image/waypipe` | 微服上的 waypipe |
| `maypipe.commit` | 制品对应的 maypipe 提交 |
| `waypipe.commit` | 制品对应的 waypipe-darwin 提交 |
| `patches/` | 在 maypipe 和 waypipe 上的改动 |
| `base/`、`image/` | 基础镜像和应用镜像 |

## 构建

```sh
./build.sh base <构建机> <微服>   # 基础镜像，第一次和 base/ 改动后需要
./build.sh <微服>                 # 应用镜像和 lpk
lzc-cli lpk install wechat-wayland.lpk
```

改了 `maypiped/`、`patches/` 或要更新 maypipe 时，先运行 `./update-waypipe.sh` 和 `./update-maypipe.sh [maypipe 源码目录]`，再提交生成的制品。它们需要 maypipe 的源码、Docker，以及 Homebrew 的 `lz4`、`zstd`、`bindgen`、`xkeyboard-config`、`cargo-zigbuild`。

组件要用发布密钥签名，自动更新只接受签名对得上 `patches/update.pem` 的安装包。密钥默认在 `~/.config/lazy-wechat-wayland/sign.pem`，不在仓库里，请另外备份：弄丢了只能换新密钥，所有用户都要重新手动安装一次。

## 发布

```sh
git tag -a v0.1.1 -m '这次更新了什么'
git push origin v0.1.1
```

推送标签后自动打包、发 GitHub Release 并提交懒猫商店审核，标签的说明就是更新说明。只想打包时，在 Actions 里手动运行 Release。

## 第三方程序

镜像和 Mac 端组件里带有修改过的 [waypipe-darwin](https://github.com/J-x-Z/waypipe-darwin)，以 GPLv3 授权，许可证随组件附带。改动是滚动时挪动已有的画面，只补传差别：源码是 `waypipe.commit` 对应的提交加上 `patches/waypipe-scroll.patch`，用 `update-waypipe.sh` 编译。
