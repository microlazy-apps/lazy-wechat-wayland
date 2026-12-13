#!/bin/bash
# 用法: ./update-waypipe.sh
#
# 从 waypipe-darwin 的公开源码（版本见 waypipe.commit）加上 patches/waypipe-scroll.patch 编译 waypipe：
#   image/waypipe            微服上用的，要提交进仓库
#   target/waypipe/mac/      Mac 上用的和许可证，由 update-maypipe.sh 打包进组件
# 两端都是这个版本，滚动时才会挪动已有的画面。需要 Docker。
set -eo pipefail
cd "$(dirname "$0")"
root=$PWD
work=$root/target/waypipe/source
rm -rf "$root/target/waypipe" && mkdir -p "$work" "$root/target/waypipe/mac"
git -C "$work" init -q
git -C "$work" fetch -q --depth 1 https://github.com/J-x-Z/waypipe-darwin "$(cat waypipe.commit)"
git -C "$work" checkout -q FETCH_HEAD
git -C "$work" apply "$root/patches/waypipe-scroll.patch"

build=(cargo build --locked --release --no-default-features --features "lz4,zstd" --bin waypipe)
docker buildx build --platform linux/amd64 --output "type=local,dest=image" --file - "$work" << EOF
FROM rust:1-slim-trixie AS build
RUN apt-get update && apt-get install -y --no-install-recommends bindgen clang liblz4-dev libzstd-dev pkg-config python3
COPY . /src
WORKDIR /src
ENV CARGO_PROFILE_RELEASE_DEBUG=false CARGO_PROFILE_RELEASE_STRIP=true
RUN cargo test --locked --no-default-features --features lz4,zstd --lib scroll && ${build[*]}
FROM scratch
COPY --from=build /src/target/release/waypipe /
EOF

export CARGO_TARGET_DIR=$root/target/waypipe/build
export CARGO_PROFILE_RELEASE_DEBUG=false CARGO_PROFILE_RELEASE_STRIP=true
# 制品会公开，别带上本机的目录。
export RUSTFLAGS="--remap-path-prefix=$root=. --remap-path-prefix=$HOME=~"
(cd "$work" && "${build[@]}")
cp "$CARGO_TARGET_DIR/release/waypipe" "$work"/LICENSE* "$root/target/waypipe/mac/"
