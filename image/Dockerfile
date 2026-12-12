# 由 ../base 构建，见 build.sh
FROM maypipe/wechat-base:1

COPY maypiped entrypoint.sh install-wechat.sh start-wechat.sh /usr/local/bin/
ENTRYPOINT ["tini", "--", "entrypoint.sh"]
