#!/usr/bin/env bash
# Build dependencies on Debian and Ubuntu.
set -euo pipefail

sudo apt-get update
sudo apt-get install -y \
  gcc g++ clang cmake pkg-config \
  libfontconfig-dev libwayland-dev libx11-xcb-dev libxkbcommon-x11-dev \
  libssl-dev libzstd-dev libvulkan1
