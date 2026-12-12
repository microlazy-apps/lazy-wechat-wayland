# 在 Mac 上安装显示组件。放进函数里，免得没下载完就执行了一半。
install() {
  if [ "$(uname -s)" != Darwin ] || [ "$(/usr/sbin/sysctl -n hw.optional.arm64 2>/dev/null)" != 1 ]; then
    echo '显示组件只支持 Apple 芯片的 Mac。' >&2
    return 1
  fi
  parent="$HOME/Library/Application Support/catlink"
  target="$parent/{{client}}"
  if [ ! -e "$target" ]; then
    mkdir -p "$parent" && new=$(mktemp -d "$parent/.maypipe-XXXXXX") || return 1
    echo '正在下载显示组件…'
    # 解压完再改名，免得装到一半就被启动。
    if ! curl -fsSL -o "$new/client.tgz" 'https://{{host}}/connect/client/{{code}}' ||
      ! tar -xzf "$new/client.tgz" -C "$new" || ! rm "$new/client.tgz" || ! mv "$new" "$target"; then
      rm -rf "$new"
      echo '没有装上。请检查网络，刷新应用页面，再复制一次命令。' >&2
      return 1
    fi
  fi
  echo '装好了，回到懒猫微服，微信会自动打开。'
}
install
