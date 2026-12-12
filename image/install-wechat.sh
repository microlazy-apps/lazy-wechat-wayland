#!/bin/bash
# 首次启动时从腾讯官网下载微信，装到数据目录，之后由微信自己提示更新。
set -e
url=https://dldir1v6.qq.com/weixin/Universal/Linux/WeChatLinux_x86_64.deb
app=/lzcapp/var/app
deb=/lzcapp/cache/wechat/wechat.deb
[ -x "$app/wechat/opt/wechat/wechat" ] && exit

# 上次没装完的不接着用：官网可能已经换了新版，拼起来是坏的。
rm -rf "$deb" "$app/unpacking"
curl --fail --location --silent --show-error --retry 5 --retry-all-errors --continue-at - --output "$deb" "$url"
dpkg-deb -x "$deb" "$app/unpacking"

# 容器里不能再建沙箱，微信的内置浏览器要关掉沙箱才能启动。
browser=$app/unpacking/opt/wechat/RadiumWMPF/runtime/WeChatAppEx
mv "$browser" "$browser.real"
cat > "$browser" <<'SH'
#!/bin/bash
exec "$0.real" "$@" --no-sandbox --disable-dev-shm-usage
SH
chmod +x "$browser"

mv "$app/unpacking" "$app/wechat"
rm -f "$deb"
