#!/bin/bash
# Mac 설치: 고정 버전 Python 내려받기 → SHA-256 확인 → 패키지 설치 → setup_mac.py 실행.
# Python·Git 없이 macOS 기본 도구만 쓴다. 다시 실행하면 앱 파일만 갱신한다.
set -euo pipefail
umask 077

[[ $(uname -s) == Darwin ]] || { echo "Mac에서만 쓸 수 있습니다. Windows는 GarminBox.exe를 쓰세요." >&2; exit 1; }
case $(uname -m) in
    arm64) arch=aarch64 sha=8392b6ea51d94391befb2c31ebe75463f045d0b69dfcf5e1bb3234e1f5fa3405 ;;
    x86_64) arch=x86_64 sha=7412c19d896c99431b74a18a5643e110449a7f9590fbab179c3e5ab27b9aa9e3 ;;
    *) echo "지원하지 않는 CPU입니다: $(uname -m)" >&2; exit 1 ;;
esac

src=$(cd "$(dirname "$0")" && pwd)
lock=$src/build/windows-requirements.lock   # 패키지 버전은 Windows 배포와 같게 유지한다
state="$HOME/Library/Application Support/garmin-box"
marker="$sha $(shasum -a 256 < "$lock")"

mkdir -p "$state"
# 강제 종료로 남은 설치만 지운다. 다른 터미널에서 진행 중인 설치는 건드리지 않는다
find "$state" -maxdepth 1 -name 'runtime.new*' -mtime +1 -exec rm -rf {} +
new=
if [[ $(cat "$state/runtime/marker" 2>/dev/null || true) == "$marker" ]]; then
    py=$state/runtime/python/bin/python3
else
    echo "Python 실행 환경을 준비합니다. 인터넷 속도에 따라 몇 분 걸릴 수 있습니다."
    new=$(mktemp -d "$state/runtime.new.XXXXXX")
    trap 'rm -rf "$new"' EXIT
    archive=$new/python.tar.gz
    curl -fL --retry 3 --progress-bar -o "$archive" \
        "https://github.com/astral-sh/python-build-standalone/releases/download/20261026/cpython-3.13.18%2B20261026-$arch-apple-darwin-install_only_stripped.tar.gz"
    echo "$sha  $archive" | shasum -a 256 -c - >/dev/null || { echo "내려받은 Python이 손상됐습니다. 다시 실행하세요." >&2; exit 1; }
    tar -xzf "$archive" -C "$new"
    rm "$archive"
    py=$new/python/bin/python3
    # --isolated: 사용자의 PIP_REQUIRE_VIRTUALENV 같은 설정이 설치를 막지 않게 한다
    "$py" -I -m pip --isolated --disable-pip-version-check install -q --no-deps --no-warn-script-location -r "$lock"
    "$py" -I -m pip --isolated --disable-pip-version-check check
    echo "$marker" > "$new/marker"
    echo "✓ Python 실행 환경 준비"
fi
# exec 뒤에는 trap이 실행되지 않는다. "$new"는 setup_mac.py가 배치하거나 지운다
exec "$py" -E -s -X utf8 "$src/setup_mac.py" --install "$src" ${new:+"$new"}
