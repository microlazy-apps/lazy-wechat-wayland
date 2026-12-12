#!/bin/bash
# 做 Mac 上的微信专用版，放到 image/client/。补丁打在源码副本上，不动主版本的代码。
set -eo pipefail
cd "$(dirname "$0")"
root=$(cd ../.. && pwd)
work=$root/target/wechat-client

mkdir -p "$work"
rsync -a --delete --exclude=/target --exclude=/lazycat --exclude='.*' "$root/" "$work/source/"
cp lazycat.rs "$work/source/src/"
patch --directory "$work/source" --strip 1 --no-backup-if-mismatch < wechat-only.patch
export CARGO_TARGET_DIR=$work/target
(cd "$work/source" && cargo test lazycat && cargo build --release)

# 连同 waypipe 和用到的库一起打包，用户不用另装 Homebrew。
package=$work/package
rm -rf "$package"
mkdir -p "$package/lib"
cp "$CARGO_TARGET_DIR/release/maypipe" "$package/catlink"
cp -L "$(command -v waypipe)" "$package/waypipe"
cp -RL "$(brew --prefix xkeyboard-config)/share/X11/xkb" "$package/xkb"
cp -L "$(brew --prefix waypipe-darwin)"/LICENSE* "$package/"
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
rm -rf ../image/client && mkdir ../image/client
COPYFILE_DISABLE=1 tar -czf "../image/client/$version.tgz" --no-xattrs -C "$package" .
echo "已生成 $version.tgz"
