#!/bin/bash
# 用法:
#   ./build.sh base <构建机> <微服>    做基础镜像并导入微服，第一次和 base/ 改动后需要
#   ./build.sh <微服>                  在微服上做应用镜像，打包 lpk
#
# 构建机形如 user@host:port，要能连上 Docker Hub（微服连不上）。
# 镜像不放进 lpk：超过 200 MB，而且 lzc-cli 2.x 的 builder: local 会截断基础镜像，
# builder: remote 又看不到微服上已有的镜像。
set -eo pipefail
cd "$(dirname "$0")"
base=$(sed -n 's/^FROM //p' image/Dockerfile)
image=$(sed -n 's/^ *image: //p' lzc-manifest.yml)

if [ "$1" = base ]; then
  DOCKER_HOST=ssh://$2 docker buildx build --platform linux/amd64 --load --tag "$base" base
  DOCKER_HOST=ssh://$2 docker save "$base" | gzip -1 | ssh "root@$3" 'gunzip | lzc-docker load'
  exit
fi

# 微服会定期清掉没有应用在用的镜像名。内容还在应用镜像里，从它最底下的一层重新取名。
ssh "root@${1:?缺少微服地址}" "lzc-docker image inspect $base > /dev/null 2>&1 ||
  lzc-docker tag \$(lzc-docker history -q $image | grep -v missing | tail -1) $base"
COPYFILE_DISABLE=1 tar -C image --no-xattrs -c . | ssh "root@$1" lzc-docker build --tag "$image" -
./package.sh
