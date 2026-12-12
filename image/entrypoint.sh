#!/bin/bash
# 建好数据目录，再换成普通用户运行。
set -e
export HOME=/lzcapp/var/home XDG_RUNTIME_DIR=/run/user/1000 \
  MAYPIPED_DATA=/lzcapp/var/maypiped MAYPIPED_APP_ID=wechat
export MAYPIPED_CLIENT=$(echo /usr/local/share/maypipe/*.tgz)
install -d -o wechat -g wechat -m 700 "$HOME" "$MAYPIPED_DATA" "$XDG_RUNTIME_DIR" /lzcapp/var/app /lzcapp/cache/wechat
exec setpriv --reuid wechat --regid wechat --init-groups \
  maypiped --install install-wechat.sh -- start-wechat.sh
