# 由 ../base 构建，见 build.sh
FROM maypipe/wechat-base:1

COPY wechat.desktop /usr/share/applications/
COPY client/ /usr/local/share/maypipe/
COPY maypiped entrypoint.sh install-wechat.sh start-wechat.sh /usr/local/bin/
ENTRYPOINT ["tini", "--", "entrypoint.sh"]
