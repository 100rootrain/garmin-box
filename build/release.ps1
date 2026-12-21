# 릴리스 빌드: 런타임·묶음 → 다른 경로에 풀어 묶음 검증 → Python 테스트 → cargo test → 포장. 한 단계라도 실패하면 멈춘다.
# 결과: Windows는 build/out/publish/GarminBox.exe와 SHA-256, Mac(Apple Silicon)은 build/out/publish/garmin-box_<버전>_aarch64.dmg.
# 버전은 desktop/Cargo.toml의 version이다. Mac 포장에는 cargo-packager(cargo install cargo-packager --locked)가 필요하다.
#Requires -Version 7.3
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$out = Join-Path $PSScriptRoot 'out'
$desktop = Join-Path $root 'desktop'
& (Join-Path $PSScriptRoot 'build-runtime.ps1')

# 빌드 경로와 다른 곳에 풀어 경로 고정·네이티브 라이브러리 누락을 확인한다
$check = Join-Path $out 'relocated-check'
if (Test-Path $check) { Remove-Item -Recurse -Force $check }
New-Item -ItemType Directory $check | Out-Null
tar -xzf (Join-Path $out 'payload.tar.gz') -C $check
if ($LASTEXITCODE) { throw 'payload extract failed' }
$py = if ($IsWindows) { Join-Path $check 'python/python.exe' } else { Join-Path $check 'python/bin/python3' }
& $py -I -X utf8 (Join-Path $root 'tools/verify_bundle.py') --repo $root --output (Join-Path $out 'bundle-result.json')
if ($LASTEXITCODE) { throw 'bundle verification failed' }

Push-Location $root
try {
    & $py -I -X utf8 -m unittest discover -s tests -t . -v
    if ($LASTEXITCODE) { throw 'python tests failed' }
} finally { Pop-Location }

$publish = Join-Path $out 'publish'
if (Test-Path $publish) { Remove-Item -Recurse -Force $publish }
New-Item -ItemType Directory $publish | Out-Null
Push-Location $desktop
try {
    $env:GARMIN_BOX_TEST_PYTHON = $py
    cargo test --locked
    if ($LASTEXITCODE) { throw 'cargo tests failed' }
    if ($IsWindows) {
        cargo build --release --locked
        if ($LASTEXITCODE) { throw 'release build failed' }
        # 정적 CRT(desktop/.cargo/config.toml) 확인: RUSTFLAGS가 덮으면 재배포 패키지가 없는 PC에서 뜨지 않는다
        if (Select-String -Path (Join-Path $desktop 'target/release/GarminBox.exe') -Pattern 'VCRUNTIME140' -SimpleMatch -Encoding ascii -Quiet) { throw 'GarminBox.exe depends on VCRUNTIME140.dll' }
        Copy-Item (Join-Path $desktop 'target/release/GarminBox.exe') $publish
        Get-FileHash (Join-Path $publish 'GarminBox.exe') -Algorithm SHA256
    } else {
        Remove-Item (Join-Path $desktop 'target/release/*.dmg') -ErrorAction SilentlyContinue
        cargo packager --release --formats app,dmg
        if ($LASTEXITCODE) { throw 'packaging failed' }
        Copy-Item (Join-Path $desktop 'target/release/*.dmg') $publish
        Get-ChildItem $publish -Filter *.dmg | Get-FileHash -Algorithm SHA256
    }
} finally {
    Remove-Item Env:GARMIN_BOX_TEST_PYTHON -ErrorAction SilentlyContinue
    Pop-Location
}
