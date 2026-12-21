# 배포용 Python 런타임 묶음을 만든다: 고정 배포본 내려받기 → SHA-256 확인 → 잠금 목록 설치 → 수집 코드 복사 → tar.gz·해시.
# 출력: build/out/runtime/{python,app}, build/out/payload.tar.gz, build/out/payload.sha256 (desktop/build.rs가 실행 파일에 넣는다)
# Windows와 Mac(Apple Silicon)에서 pwsh 7.3 이상으로 실행한다.
#Requires -Version 7.3
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$out = Join-Path $PSScriptRoot 'out'
if ($IsMacOS) {
    $name = 'cpython-3.13.18+20261026-aarch64-apple-darwin-install_only_stripped.tar.gz'
    $sha = '8392b6ea51d94391befb2c31ebe75463f045d0b69dfcf5e1bb3234e1f5fa3405'
} elseif ($IsWindows) {
    $name = 'cpython-3.13.18+20261026-x86_64-pc-windows-msvc-install_only_stripped.tar.gz'
    $sha = '7369f7a35f261222a6ac8b3a87c1c88eeebee8af945d85346202591a64038dd3'
} else { throw 'Windows와 Mac에서만 만들 수 있습니다.' }
$url = "https://github.com/astral-sh/python-build-standalone/releases/download/20261026/$($name.Replace('+', '%2B'))"

New-Item -ItemType Directory -Force $out | Out-Null
$archive = Join-Path $out $name
if (-not (Test-Path $archive)) { Invoke-WebRequest $url -OutFile $archive }
if ((Get-FileHash $archive -Algorithm SHA256).Hash -ne $sha) { throw "runtime SHA-256 mismatch: $archive" }

$runtime = Join-Path $out 'runtime'
if (Test-Path $runtime) { Remove-Item -Recurse -Force $runtime }
New-Item -ItemType Directory $runtime | Out-Null
tar -xzf $archive -C $runtime
if ($LASTEXITCODE) { throw 'runtime extract failed' }
$py = if ($IsWindows) { Join-Path $runtime 'python/python.exe' } else { Join-Path $runtime 'python/bin/python3' }
# shortcut: 버전만 고정하고 wheel 해시는 고정하지 않음. 공급망 요구가 생기면 --require-hashes 잠금으로 바꾼다.
# --isolated: 사용자의 PIP_REQUIRE_VIRTUALENV 같은 설정이 설치를 막지 않게 한다
& $py -I -m pip --isolated --disable-pip-version-check install --no-deps --no-warn-script-location -r (Join-Path $PSScriptRoot 'windows-requirements.lock')
if ($LASTEXITCODE) { throw 'pip install failed' }
& $py -I -m pip --isolated check
if ($LASTEXITCODE) { throw 'pip check failed' }

$app = New-Item -ItemType Directory -Force (Join-Path $runtime 'app')
Copy-Item (Join-Path $root 'run_batch.py'), (Join-Path $root 'sync_supa.py'), (Join-Path $root 'update_gist.py'), (Join-Path $root 'schema.sql') $app

# tar.gz: Mac 런타임의 심볼릭 링크와 실행 권한을 보존한다 (zip은 보존하지 못한다)
$payload = Join-Path $out 'payload.tar.gz'
Remove-Item $payload -ErrorAction SilentlyContinue
tar -czf $payload -C $runtime python app
if ($LASTEXITCODE) { throw 'payload archive failed' }
(Get-FileHash $payload -Algorithm SHA256).Hash.ToLower() | Set-Content -NoNewline -Encoding ascii (Join-Path $out 'payload.sha256')
