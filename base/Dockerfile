# waypipe 0.11 目前只在 Debian testing 里有，stable 是 0.9
FROM debian:testing-slim

RUN apt-get update && apt-get install -y --no-install-recommends \
      ca-certificates curl dbus fonts-noto-cjk fonts-noto-color-emoji locales procps tini waypipe \
      libasound2t64 libatk-bridge2.0-0t64 libatk1.0-0t64 libatomic1 libatspi2.0-0t64 libcairo2 libcups2t64 \
      libdbus-1-3 libdrm2 libegl1 libexpat1 libfontconfig1 libfreetype6 libgbm1 libgl1 libglib2.0-0t64 \
      libgtk-3-0t64 libnspr4 libnss3 libpango-1.0-0 libpulse0 libstdc++6 libudev1 libwayland-client0 \
      libwayland-cursor0 libwayland-egl1 libx11-6 libx11-xcb1 libxcb1 libxcb-cursor0 libxcb-icccm4 \
      libxcb-image0 libxcb-keysyms1 libxcb-render-util0 libxcb-render0 libxcb-shape0 libxcb-xinerama0 \
      libxcb-xkb1 libxcomposite1 libxdamage1 libxext6 libxfixes3 libxi6 libxkbcommon-x11-0 libxkbcommon0 \
      libxrandr2 libxrender1 libxtst6 xkb-data \
 && sed -i 's/^# zh_CN.UTF-8/zh_CN.UTF-8/' /etc/locale.gen && locale-gen \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --uid 1000 --create-home wechat
