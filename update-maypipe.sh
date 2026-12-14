#!/bin/bash
# 用法: ./update-maypipe.sh [maypipe 源码目录，默认 ../maypipe]
#
# 用 maypipe 已提交的代码重新编译三个制品，编好后要提交进仓库：
#   image/client/*.tgz   Mac 上的微信专用版，打了 patches/ 里的补丁
#   image/maypiped       微服上的服务端
#   image/maypipe-relay  没有 Mac 连着时保管微信
# 要先运行 update-waypipe.sh，还需要 Node.js（编译网页）。
# 只改应用本身（镜像、应用信息）时不用运行，也不需要 maypipe 的源码。
set -eo pipefail
source=$(cd "${1:-$(dirname "$0")/../maypipe}" && pwd)
cd "$(dirname "$0")"
root=$PWD
# 发布密钥，自动更新只认用它签名的组件。弄丢了就得让所有用户重新手动安装一次。
key=${SIGN_KEY:-$HOME/.config/lazy-wechat-wayland/sign.pem}
openssl=/usr/bin/openssl
"$openssl" ec -in "$key" -pubout 2> /dev/null | cmp - patches/update.pem || { echo "发布密钥和 patches/update.pem 对不上: $key"; exit 1; }
work=$root/target/maypipe

# 都在源码副本里进行，不动 maypipe 仓库。maypiped 要用到其中的 crates/tunnel，所以也放进去一起编译。
rm -rf "$work" && mkdir -p "$work/crates"
git -C "$source" archive HEAD | tar -x -C "$work"
cp -R maypiped "$work/crates/"
cp Cargo.lock "$work/"
export CARGO_TARGET_DIR=$root/target/build
# 制品会公开，别带上本机的目录。
export RUSTFLAGS="--remap-path-prefix=$root=. --remap-path-prefix=$HOME=~"
(cd "$work" && cargo test --package maypiped &&
  cargo zigbuild --release --package maypiped --package maypipe-relay --target x86_64-unknown-linux-musl)
cp "$work/Cargo.lock" .
cp "$CARGO_TARGET_DIR/x86_64-unknown-linux-musl/release/"{maypiped,maypipe-relay} image/

cp patches/*.rs patches/update.pem "$work/crates/maypipe/src/"
patch --directory "$work" --strip 1 --no-backup-if-mismatch < patches/wechat-only.patch
(cd "$work" && cargo test --package maypipe lazycat && cargo build --release --package maypipe)

# 连同 waypipe 和用到的库一起打包，用户不用另装 Homebrew。
package=$root/target/package
rm -rf "$package"
mkdir -p "$package/lib"
cp "$CARGO_TARGET_DIR/release/maypipe" "$package/catlink"
cp target/waypipe/mac/* "$package/"
cp -RL "$(brew --prefix xkeyboard-config)/share/X11/xkb" "$package/xkb"
chmod -R u+w "$package"
for program in catlink waypipe; do
  for library in $(otool -L "$package/$program" | sed -n 's/^\t\(.*homebrew[^ ]*\) .*/\1/p'); do
    name=$(basename "$library")
    cp -L "$library" "$package/lib/$name"
    chmod u+w "$package/lib/$name"
    install_name_tool -id "@executable_path/lib/$name" "$package/lib/$name"
    install_name_tool -change "$library" "@executable_path/lib/$name" "$package/$program"
  done
done
codesign --force --sign - "$package"/lib/*.dylib "$package/waypipe" "$package/catlink"

# 版本随内容变化，网页据此判断用户装的是不是最新的。
version=maypipe-$(cat "$package"/{catlink,waypipe} "$package"/lib/* | shasum -a 256 | cut -c1-8)
rm -rf image/client && mkdir image/client
COPYFILE_DISABLE=1 tar -czf "image/client/$version.tgz" --no-xattrs -C "$package" .
"$openssl" dgst -sha256 -sign "$key" "image/client/$version.tgz" | xxd -p | tr -d '\n' > "image/client/$version.sig"
echo "已生成 $version.tgz"
git -C "$source" rev-parse HEAD > maypipe.commit
