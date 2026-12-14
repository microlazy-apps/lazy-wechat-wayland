# 由 ../base 构建，见 build.sh
FROM maypipe/wechat-base:1

COPY wechat.desktop /usr/share/applications/
COPY client/ /usr/local/share/maypipe/
# 支持滚动时挪动画面，代替 Debian 自带的，见 update-waypipe.sh
COPY waypipe /usr/bin/
COPY maypiped maypipe-relay entrypoint.sh install-wechat.sh start-wechat.sh /usr/local/bin/
# 微信自带的 Qt 找不到这个程序就不启用 IBus。真正的服务由 Mac 上的 maypipe 提供，这里只占个位。
RUN ln -s /bin/true /usr/local/bin/ibus-daemon
ENTRYPOINT ["tini", "--", "entrypoint.sh"]
