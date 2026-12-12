#!/bin/bash
# 用法:
#   ./build.sh                         打包 lpk
#   ./build.sh base <构建机> <微服>    在构建机上做基础镜像并导入微服，base/ 改动后才需要
#
# 基础镜像不在微服上构建，因为微服连不上 Docker Hub；也不用 lzc-cli 的 builder: local，
# 它（2.x）会截断基础镜像那一层，装上后报 unexpected EOF。
set -eo pipefail
cd "$(dirname "$0")"
base=$(sed -n 's/^FROM //p' image/Dockerfile)

if [ "$1" = base ]; then
  DOCKER_HOST=ssh://$2 docker buildx build --platform linux/amd64 --load --tag "$base" base
  DOCKER_HOST=ssh://$2 docker save "$base" | gzip -1 | ssh "root@$3" 'gunzip | lzc-docker load'
  exit
fi

cargo zigbuild --release --package maypiped --target x86_64-unknown-linux-musl
cp "../target/x86_64-unknown-linux-musl/release/maypiped" image/
lzc-cli project release -o wechat-wayland.lpk
