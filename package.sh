#!/bin/bash
# 打包 lpk，镜像用 lzc-manifest.yml 里写的地址。build.sh 和自动发布都用它。
set -eo pipefail
cd "$(dirname "$0")"
mkdir -p content
npm ci --ignore-scripts --no-audit --no-fund
cp lzc-icon.png content/icon.png
npx esbuild sdk.js --bundle --minify --format=esm --outfile=content/sdk.js
lzc-cli project release -o wechat-wayland.lpk
