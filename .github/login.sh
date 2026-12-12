#!/bin/bash
# 登录懒猫开发者账号，后面的步骤里 lzc-cli 从 LZC_CLI_TOKEN 读取登录状态。
set -euo pipefail
token=$(curl -fsS https://account.lazycat.cloud/api/login/signin \
  --data-urlencode "username=$LAZYCAT_USERNAME" \
  --data-urlencode "password=$LAZYCAT_PASSWORD" | jq -r '.data.token // empty')
[ -n "$token" ] || { echo "::error::登录失败"; exit 1; }
echo "::add-mask::$token"
echo "LZC_CLI_TOKEN=$token" >> "$GITHUB_ENV"
