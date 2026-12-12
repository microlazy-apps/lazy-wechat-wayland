#!/bin/bash
export LANG=zh_CN.UTF-8 LANGUAGE=zh_CN
export XDG_SESSION_TYPE=wayland QT_QPA_PLATFORM=wayland GDK_BACKEND=wayland
cd "$HOME"
# 总线每次的地址都不同，告诉 maypiped，它要从总线上取托盘图标。先写好再改名，免得读到一半。
exec dbus-run-session -- sh -c '
  echo "$DBUS_SESSION_BUS_ADDRESS" > "$MAYPIPED_BUS_ADDRESS_FILE.new"
  mv "$MAYPIPED_BUS_ADDRESS_FILE.new" "$MAYPIPED_BUS_ADDRESS_FILE"
  exec /lzcapp/var/app/wechat/opt/wechat/wechat'
