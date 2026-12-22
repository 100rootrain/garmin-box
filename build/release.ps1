# 릴리스 빌드: 런타임·묶음 → 다른 경로에 풀어 묶음 검증 → Python 테스트 → cargo test → 포장. 한 단계라도 실패하면 멈춘다.
# 결과: Windows는 build/out/publish/GarminBox.exe와 SHA-256, Mac(Apple Silicon)은 build/out/publish/garmin-box_<버전>_aarch64.dmg.
# 버전은 desktop/Cargo.toml의 version이다. Mac 포장과 -Publish에는 cargo-packager(cargo install cargo-packager --locked)가 필요하다.
#
# -Publish: 빌드한 파일에 업데이트 서명을 하고 latest.json과 함께 GitHub 초안에 올린다(앱의 src/update.rs가 읽는다).
#   Windows PC와 Mac에서 같은 커밋으로 한 번씩, 차례로 돌린다. 나중에 돌린 쪽이 두 플랫폼 파일이 모두 맞는지 확인하고 공개한다.
#   초안은 깔린 앱에 보이지 않는다. 서명 키: ~/.garmin-box-release/updater.key (README의 릴리스 절)
#Requires -Version 7.3
param([switch]$Publish)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$out = Join-Path $PSScriptRoot 'out'
$desktop = Join-Path $root 'desktop'

$repo = '100rootrain/garmin-box'
$keyPath = Join-Path $HOME '.garmin-box-release' 'updater.key'
$version = (Select-String -Path (Join-Path $desktop 'Cargo.toml') -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
$tag = "v$version"
# signed: 서명에 들어가는 파일 이름. 앱이 이 이름으로 버전과 플랫폼을 확인한다. asset: 업데이트가 받는 파일, files: 올리는 파일
$platforms = [ordered]@{
    'windows-x86_64' = @{ format = 'exe'; signed = "garmin-box_${version}_x64.exe"; asset = 'GarminBox.exe'; files = @('GarminBox.exe') }
    'macos-aarch64'  = @{
        format = 'app'; signed = "garmin-box_${version}_aarch64.app.tar.gz"; asset = "garmin-box_${version}_aarch64.app.tar.gz"
        files = @("garmin-box_${version}_aarch64.dmg", "garmin-box_${version}_aarch64.app.tar.gz")
    }
}
$mine = if ($IsWindows) { 'windows-x86_64' } else { 'macos-aarch64' }

# 초안의 파일 목록, 노트, latest.json(아직 없으면 $null)
function Get-Draft {
    $release = gh release view $tag -R $repo --json 'isDraft,body,assets' | ConvertFrom-Json
    if ($LASTEXITCODE) { throw "릴리스를 볼 수 없습니다: $tag" }
    if (-not $release.isDraft) { throw "$tag 은 이미 공개됐습니다. 공개한 파일은 바꾸지 않습니다. desktop/Cargo.toml의 version을 올리세요." }
    if (-not $release.body.Contains($commitMark)) { throw "초안 $tag 은 다른 커밋에서 올렸습니다. 같은 커밋으로 돌리거나 초안을 지우고 다시 시작하세요." }
    $latest = $null
    if ($release.assets | Where-Object { $_.name -eq 'latest.json' -and $_.state -eq 'uploaded' }) {
        $latest = gh release download $tag -R $repo -p latest.json -O - | Out-String | ConvertFrom-Json -AsHashtable
        if ($LASTEXITCODE) { throw 'latest.json을 받을 수 없습니다' }
    }
    @{ assets = $release.assets; latest = $latest }
}

# 공개하려면 더 있어야 하는 파일. 업데이트 파일은 서명한 그 파일이어야 한다(sha256): 다르면 깔린 앱이 모두 거절한다
function Get-Missing($draft) {
    foreach ($name in $platforms.Keys) {
        $entry = $draft.latest.platforms.$name
        foreach ($file in $platforms[$name].files) {
            $asset = $draft.assets | Where-Object { $_.name -eq $file -and $_.state -eq 'uploaded' }
            if (-not $asset -or -not $entry -or ($file -eq $platforms[$name].asset -and $asset.digest -ne "sha256:$($entry.sha256)")) { $file }
        }
    }
}

# minisign 글(base64로 감싼 공개 키나 서명) 둘째 줄의 키 ID 8바이트
function Get-KeyId([string]$wrapped) {
    $text = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($wrapped.Trim()))
    [Convert]::ToHexString([Convert]::FromBase64String(($text -split "`n")[1].Trim())[2..9])
}

# 서명하고 서명 글을 돌려준다. 비밀번호가 틀리거나 앱의 PUBLIC_KEY와 다른 키면 멈춘다
function Get-Signature([string]$file) {
    try {
        $env:CARGO_PACKAGER_SIGN_PRIVATE_KEY = (Get-Content -Raw $keyPath).Trim()
        $env:CARGO_PACKAGER_SIGN_PRIVATE_KEY_PASSWORD = $password
        cargo packager signer sign $file | Out-Host
        if ($LASTEXITCODE) { throw '서명하지 못했습니다. 비밀번호를 확인하세요.' }
    } finally {
        Remove-Item Env:CARGO_PACKAGER_SIGN_PRIVATE_KEY, Env:CARGO_PACKAGER_SIGN_PRIVATE_KEY_PASSWORD -ErrorAction SilentlyContinue
    }
    $signature = (Get-Content -Raw "$file.sig").Trim()
    $appKey = [regex]::Match((Get-Content -Raw (Join-Path $desktop 'src/update.rs')), 'const PUBLIC_KEY: &str =\s*"([^"]+)"').Groups[1].Value
    if ((Get-KeyId $signature) -ne (Get-KeyId $appKey)) { throw '서명한 키가 앱의 PUBLIC_KEY와 다릅니다. 깔린 앱이 모두 거절하므로 올리지 않습니다.' }
    $signature
}

if ($Publish) {
    # 오래 걸리는 빌드 전에 막힐 일을 먼저 확인한다
    $commit = git -C $root rev-parse HEAD
    if ($LASTEXITCODE) { throw '지금 커밋을 알 수 없습니다' }
    if (git -C $root status --porcelain --untracked-files=no) { throw '커밋하지 않은 변경이 있습니다. 커밋한 뒤 돌리세요.' }
    gh api "repos/$repo/commits/$commit" --silent
    if ($LASTEXITCODE) { throw "지금 커밋이 GitHub에 없습니다. 푸시한 뒤 돌리세요: $commit" }
    # 두 PC가 같은 소스로 빌드했는지 초안 노트로 확인한다. HTML 주석이라 릴리스 페이지에는 보이지 않는다
    $commitMark = "<!-- commit: $commit -->"
    $tags = gh release list -R $repo --limit 100 --json tagName --jq '.[].tagName'
    if ($LASTEXITCODE) { throw "릴리스 목록을 볼 수 없습니다: $repo" }
    $started = $tags -contains $tag
    if ($started) { Get-Draft | Out-Null }
    if (-not (Test-Path $keyPath)) { throw "서명 키가 없습니다: $keyPath (README의 릴리스 절)" }
    $password = Read-Host -MaskInput '서명 키 비밀번호'
    $probe = (New-TemporaryFile).FullName # 빌드가 끝난 뒤가 아니라 지금 비밀번호와 키를 확인한다
    try { Get-Signature $probe | Out-Null } finally { Remove-Item $probe, "$probe.sig" -ErrorAction SilentlyContinue }
}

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

$dist = Join-Path $out 'publish'
if (Test-Path $dist) { Remove-Item -Recurse -Force $dist }
New-Item -ItemType Directory $dist | Out-Null
$targetDir = $env:CARGO_TARGET_DIR
Push-Location $desktop
try {
    # 배포 파일을 찾는 곳에 빌드하게 고정한다. 다른 설정 때문에 그래도 다른 곳에 빌드되면, 이전 빌드를 배포하지 않고 멈추게 먼저 지운다.
    # 지우지 못하면 여기서 멈춘다
    $env:CARGO_TARGET_DIR = Join-Path $desktop 'target'
    'GarminBox', 'GarminBox.exe', 'garmin-box.app', '*.dmg' | ForEach-Object {
        $old = Join-Path $desktop 'target/release' $_
        if (Test-Path $old) { Remove-Item -Recurse -Force $old }
    }
    $env:GARMIN_BOX_TEST_PYTHON = $py
    cargo test --locked
    if ($LASTEXITCODE) { throw 'cargo tests failed' }
    if ($IsWindows) {
        cargo build --release --locked
        if ($LASTEXITCODE) { throw 'release build failed' }
        # 정적 CRT(desktop/.cargo/config.toml) 확인: RUSTFLAGS가 덮으면 재배포 패키지가 없는 PC에서 뜨지 않는다
        if (Select-String -Path (Join-Path $desktop 'target/release/GarminBox.exe') -Pattern 'VCRUNTIME140' -SimpleMatch -Encoding ascii -Quiet) { throw 'GarminBox.exe depends on VCRUNTIME140.dll' }
        Copy-Item (Join-Path $desktop 'target/release/GarminBox.exe') $dist
        Get-FileHash (Join-Path $dist 'GarminBox.exe') -Algorithm SHA256
    } else {
        cargo packager --release --formats app,dmg
        if ($LASTEXITCODE) { throw 'packaging failed' }
        Copy-Item (Join-Path $desktop 'target/release/*.dmg') $dist
        Get-ChildItem $dist -Filter *.dmg | Get-FileHash -Algorithm SHA256
    }
} finally {
    Remove-Item Env:GARMIN_BOX_TEST_PYTHON -ErrorAction SilentlyContinue
    $env:CARGO_TARGET_DIR = $targetDir
    Pop-Location
}
if (-not $Publish) { return }

# 업데이트 파일. Windows는 배포하는 EXE 그대로이고, 서명만 버전이 든 이름의 사본에 한다(내용이 같아 서명도 맞는다)
$platform = $platforms[$mine]
$signing = Join-Path $out 'signing'
if (Test-Path $signing) { Remove-Item -Recurse -Force $signing }
New-Item -ItemType Directory $signing | Out-Null
$signed = Join-Path $signing $platform.signed
if ($IsWindows) {
    Copy-Item (Join-Path $dist $platform.asset) $signed
} else {
    # 확장 속성(._ 파일)이 들어가면 푼 앱의 코드 서명이 깨진다
    tar --no-xattrs --no-mac-metadata -czf $signed -C (Join-Path $desktop 'target/release') 'garmin-box.app'
    if ($LASTEXITCODE) { throw 'app archive failed' }
    Copy-Item $signed $dist
}
$signature = Get-Signature $signed

# latest.json은 다른 PC가 올린 칸을 그대로 두고 이 PC의 칸만 바꾼다
if (-not $started) {
    gh release create $tag -R $repo --draft --target $commit --title "garmin-box $tag" --notes $commitMark
    if ($LASTEXITCODE) { throw '초안을 만들 수 없습니다' }
}
$latest = (Get-Draft).latest ?? @{ version = $version; platforms = @{} }
$latest.pub_date = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ')
$latest.platforms[$mine] = [ordered]@{
    url       = "https://github.com/$repo/releases/download/$tag/$($platform.asset)"
    signature = $signature
    format    = $platform.format
    sha256    = (Get-FileHash (Join-Path $dist $platform.asset) -Algorithm SHA256).Hash.ToLower()
}
$latestPath = Join-Path $dist 'latest.json'
$latest | ConvertTo-Json -Depth 5 | Set-Content -Encoding utf8NoBOM $latestPath
$files = @($platform.files | ForEach-Object { Join-Path $dist $_ }) # @(): 하나뿐이면 문자열이 되어 @files가 글자로 쪼개진다
gh release upload $tag -R $repo --clobber @files $latestPath
if ($LASTEXITCODE) { throw '초안에 올리지 못했습니다. 다시 돌리면 이어서 올립니다.' }

$missing = @(Get-Missing (Get-Draft))
if ($missing) {
    "초안에 올렸습니다. 아직 없거나 서명과 맞지 않는 파일: $($missing -join ', '). 다른 PC에서 같은 커밋($commit)으로 돌리면 공개됩니다."
    return
}
gh release edit $tag -R $repo --draft=false --latest
if ($LASTEXITCODE) { throw '공개하지 못했습니다' }
"공개했습니다: https://github.com/$repo/releases/tag/$tag"
