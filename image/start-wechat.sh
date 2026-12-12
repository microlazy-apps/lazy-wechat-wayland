#!/bin/bash
export LANG=zh_CN.UTF-8 LANGUAGE=zh_CN
export XDG_SESSION_TYPE=wayland QT_QPA_PLATFORM=wayland GDK_BACKEND=wayland
cd "$HOME"
exec dbus-run-session -- /lzcapp/var/app/wechat/opt/wechat/wechat
