# garmin-box

[![README: Korean](https://img.shields.io/badge/README-Korean-blue)](README.md)

Stores Garmin Connect activities in Supabase and shows yearly and all-time
statistics in a GitHub profile gist. On Windows, a single `GarminBox.exe`
handles installation, connection checks, the first sync, and the daily task. On a
Mac, the `garmin-box` app shows the same window ([Mac](#mac)).

> **Note:** Garmin blocks logins from cloud/data-center IP addresses (such as OCI)
> with HTTP 429. Download Garmin data only from a PC on a normal home or office
> IP address.

## Requirements

- A Windows 10/11 64-bit PC or an Apple Silicon (M1 or later) Mac, and internet access.
  Python and Git are not needed.
- Your Garmin Connect email and password. If two-step verification is on, you
  enter the code during the connection check.
- A Supabase database connection string. In Supabase's **Connect** dialog, choose
  **Session pooler** (port 5432). Direct connection is IPv6-only and may not be
  reachable from your network. Both a URI (`postgresql://...`) and
  key=value conninfo (`host=... password=...`) work. In a URI, write `@`, `/`,
  and `%` in the password as `%40`, `%2F`, and `%25`; in conninfo, leave them as
  they are.
  [Find your connection string](https://supabase.com/docs/guides/database/connecting-to-postgres)
- A GitHub token with only the gist scope
  ([create](https://github.com/settings/tokens/new?scopes=gist&description=garmin-box))
  and the gist that shows the statistics ([new gist](https://gist.github.com/)),
  entered as a URL or ID.

Sections 1-3 are for Windows. For a Mac, see [Mac](#mac).

## 1. Install

1. Download `GarminBox.exe` from the
   [latest release](https://github.com/100rootrain/garmin-box/releases/latest)
   and run it. The file is not code-signed, so if SmartScreen appears choose
   **More info → Run anyway**.
2. The program installs itself and its Python runtime into
   `%LOCALAPPDATA%\garmin-box` and adds `garmin-box` to the Start menu. No
   administrator rights are needed.
3. Enter the Garmin email and password, Supabase connection string, GitHub
   token, gist URL or ID, and the daily run time.
4. Press **연결 확인** (check connection). It checks the Garmin login, the
   Supabase connection, and the GitHub token and gist owner. It does not change
   tables or the gist.
5. Choose the gist file to update (default `garmin-stats`). The window shows
   whether the gist is public and which file will be updated.
6. Press **설정 시작** (start setup). It saves the settings, creates the
   Supabase table, uploads all activities, updates the gist, and registers the
   daily task. The first sync can take a while. If a step fails, it stops there;
   fix the cause and press it again.

> Windows accounts whose user name contains non-ASCII characters (for example
> `C:\Users\홍길동`) are not supported yet. The program says so at startup and
> installs nothing.

Passwords and tokens are stored as plain text in
`%USERPROFILE%\.GarminDb\GarminConnectConfig.json` and
`%USERPROFILE%\.garmin-box.env`. Access is limited to the current user, SYSTEM,
and Administrators; the files are not encrypted.

## 2. Daily automatic run

- A Task Scheduler task named `garmin-box` runs at the time you entered.
- It runs only while you are signed in to Windows. Your Windows password is
  never requested.
- If the PC was off, it runs after your next sign-in. It also runs on battery;
  sleep and power settings are not changed.
- It downloads recent activities and fills any gap with a full download.
  Supabase and the gist are updated only when every Garmin activity is present.

## 3. Reopening

Open `garmin-box` from the Start menu.

- Saved settings and the latest sync result are shown. Saved passwords and
  tokens are hidden; leaving a field empty keeps the saved value.
- To change settings, edit the values and press **연결 확인 → 설정 시작**.
- **지금 동기화** (sync now) runs a sync immediately.
- To change only the run time, edit **매일 실행 시각** (daily run time) and press
  **자동 실행 등록** (register daily run). **자동 실행 해제** (stop daily run)
  removes it. The registered time is shown at the bottom of the window.
- If the latest result says Garmin re-authentication is needed, leave the
  password field empty and press **연결 확인** to sign in again (enter the code
  if asked).
- One Windows user supports one Garmin account. Once a local activity database
  exists, the Garmin email cannot be changed to another account.
- Activities deleted on Garmin can remain in the Supabase and gist statistics;
  the sync result shows a warning when that happens.

## 4. Updating

- When you open `garmin-box`, it looks for a new version and downloads it in the
  background. When you see **새 버전을 받았습니다** (new version downloaded), close
  the window. The update is installed after the window closes; settings and the
  daily run are kept.
- If a sync is running, the update waits until it finishes.
- Files without a valid release-key signature are never installed. If a download
  or installation fails, the reason appears in the progress log and it is tried
  again the next time you open the app.
- The daily run does not look for updates. Open the window once to update.
- Version 0.1.0 cannot update itself. Download and run the new `GarminBox.exe`
  once.

## Mac

The window and buttons are the same as on Windows. Only Apple Silicon (M1 or
later) Macs are supported.

### Install

1. Download `garmin-box_<version>_aarch64.dmg` from the
   [latest release](https://github.com/100rootrain/garmin-box/releases/latest),
   open it, and drag `garmin-box` into the **Applications** folder.
2. Open `garmin-box` from Applications. The app has no Apple developer
   signature, so the first attempt says it cannot be opened. Click
   **Open Anyway** in **System Settings → Privacy & Security**, then open it
   again. If you use Terminal, running
   `xattr -d com.apple.quarantine ~/Downloads/garmin-box_<version>_aarch64.dmg`
   before opening the dmg skips this step.
3. The app installs itself and its Python runtime into
   `~/Library/Application Support/garmin-box`. No administrator rights are
   needed.
4. The rest is the same as on Windows: enter the values, then
   **연결 확인** (check connections), choose the gist file, and
   **설정 시작** (start setup); see steps 3–6 of [1. Install](#1-install).

Passwords and tokens are stored as plain text in
`~/.GarminDb/GarminConnectConfig.json` and `~/.garmin-box.env`. Only your own
account can read them; the files are not encrypted.

### Daily automatic run

- It runs at the time you entered, only while you are logged in.
- If the Mac was asleep, it runs after waking. If it was off, it runs once after
  your next login. Power settings are not changed.
- macOS may notify you that a background item was added. Turning it off in
  **System Settings → General → Login Items** stops the daily run.

### Reopening

Open `garmin-box` from Applications or Spotlight. It works as described in
[3. Reopening](#3-reopening).

### Moving from the terminal install

If you installed with the old terminal commands, install the new app and open
it once. Saved settings and activity data are kept. The app removes
`~/Applications/garmin-box.command` and the old collection code, and if the
daily run was registered it registers it again at the same time for the new
app.

### Updating and uninstalling

Updates work as on Windows: open the window, then close it (see
[4. Updating](#4-updating)). An app opened directly from the dmg cannot be
replaced, so open it from Applications. To update by hand, replace the app in
Applications with `garmin-box` from the new dmg and open it once. To uninstall, press **자동 실행 해제**
(stop daily run) in the app, then delete `garmin-box` from Applications and
`~/Library/Application Support/garmin-box`. To remove the saved password and
tokens as well, delete `~/.GarminDb` and `~/.garmin-box.env`.

## Advanced

### Manual run

`run_garmin_batch.ps1` and `run_garmin_batch_hidden.vbs` run the installed
`%LOCALAPPDATA%\garmin-box\GarminBox.exe --sync`. Before installation they only
show a notice.

    powershell -ExecutionPolicy Bypass -File .\run_garmin_batch.ps1

On a Mac, `./run_garmin_batch.sh` syncs with the installed program.

### Disabling an old manual task

If you registered `run_garmin_batch_hidden.vbs` or `run_garmin_batch.ps1` in
Task Scheduler yourself, setup finds that task, names it, and does not enable
the new task. Set the named task to **Disabled** in Task Scheduler, then press
**자동 실행 등록** (register daily run). Old tasks are never deleted
automatically.

### Linux / OCI

Do not download Garmin data on cloud servers such as OCI; cloud IPs may receive
HTTP 429. Download on a Windows PC or Mac, then copy `garmin_activities.db` to
`$HOME/HealthData/DBs/garmin_activities.db` on the server. For another location,
add `GARMIN_SQLITE=/path/to/garmin_activities.db` to `$HOME/.garmin-box.env`
on the server. Set `SUPA_DSN`, `GITHUB_TOKEN`, and `GIST_ID` in the same file.

    python3 -m venv .venv
    .venv/bin/pip install -r requirements.txt
    set -a
    source "$HOME/.garmin-box.env"
    set +a
    .venv/bin/python sync_supa.py
    .venv/bin/python update_gist.py

### Development

The setup app (Rust) lives in `desktop/`. On Windows or an Apple Silicon Mac you
need PowerShell 7.3 or later (`pwsh`) and [Rust](https://rustup.rs/); the Rust
version is pinned by `desktop/rust-toolchain.toml`. Packaging on a Mac also
needs `cargo install cargo-packager --locked`.

    pwsh build/build-runtime.ps1   # bundled Python runtime and app payload (build/out)
    cd desktop && cargo test       # test Python: GARMIN_BOX_TEST_PYTHON (default python3)
    pwsh build/release.ps1         # verify bundle, run all tests, then GarminBox.exe or the dmg in build/out/publish

On Windows, point the Rust tests at the bundled Python with
`$env:GARMIN_BOX_TEST_PYTHON = (Resolve-Path build\out\runtime\python\python.exe)`.

Run the Python tests like this:

    python3.13 -m venv .venv
    .venv/bin/pip install --no-deps -r build/windows-requirements.lock
    .venv/bin/python -m unittest discover -s tests -t . -v

To preview the statistics only, run `.venv/bin/python update_gist.py --dry-run`.

### Releasing

Run the release once on a Windows PC and once on an Apple Silicon Mac. Both need
a `gh` login and `cargo install cargo-packager --locked`.

1. Raise `version` in `desktop/Cargo.toml`, run `cargo check` to update
   `Cargo.lock`, then commit and push both. Installed apps only accept a higher
   version.
2. On one machine, run `pwsh build/release.ps1 -Publish`. After the build and all
   tests it signs the update file and uploads it with `latest.json` to a GitHub
   draft. Installed apps cannot see drafts.
3. Write the release notes in the draft. Keep the first line,
   `<!-- commit: ... -->`; it proves that both machines built the same source.
4. On the other machine, check out the same commit and run the same command. When
   the files for both platforms match, it publishes the release and marks it as
   latest. Do not run it on both machines at the same time.

The script writes `latest.json`. Apps read the version, download URLs, and
signatures from that file in the latest release. Never replace files in a
published release; raise the version and release again.

**Signing key:** the private key is `~/.garmin-box-release/updater.key`
(`%USERPROFILE%\.garmin-box-release\updater.key` on Windows); copy it to the other
machine too. The public key is `PUBLIC_KEY` in `desktop/src/update.rs`. The key
was created with
`cargo packager signer generate --path ~/.garmin-box-release/updater.key`. Back up
the key and its password separately. Without them, installed apps can no longer
update themselves and users must download the new app by hand. Never commit the
private key.

Never commit secrets. See `.gitignore` for `.env`, logs, and token files.
