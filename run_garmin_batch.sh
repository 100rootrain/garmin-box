#!/bin/bash
# Mac에 설치된 garmin-box로 바로 동기화한다. Windows는 run_garmin_batch.ps1을 쓴다.
state="$HOME/Library/Application Support/garmin-box"
if [[ ! -x $state/runtime/python/bin/python3 ]]; then
    echo "garmin-box가 설치되어 있지 않습니다. 먼저 setup_mac.sh를 실행하세요." >&2
    exit 1
fi
exec "$state/runtime/python/bin/python3" -E -s -X utf8 "$state/app/setup_mac.py" --sync
