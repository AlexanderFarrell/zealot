# Building Zealot

How to build each part of Zealot and put it on your machines, and how to
update them after a change is merged.

| Part | What it is | Build and install |
| --- | --- | --- |
| Server | `zealot-server`: the hub, or the local server (replica) on a computer | `npm run server:update` |
| Desktop app | Zealot Desktop for macOS and Linux | `npm run desktop:update` |
| iPhone and iPad | The mobile app, with its own replica inside | `npm run tauri:ios:build`, then install over USB |
| Web app | The browser client the hub serves | `npm run build:web` |

## After a merge: what to update

Pull first (`git pull` in the checkout), then update the parts the change
touched:

- **Server code** (`crates/`, `apps/server/`): `npm run server:update` on each
  computer that runs a local server. The hub is deployed separately (see the
  deploy runbook for your hub).
- **UI code** (`packages/`, `apps/desktop/`): `npm run desktop:update` on each
  computer; rebuild and reinstall the phone app.
- **Both** (most features, for example a new sync control): do both.

`zealot-server service status` shows the version the local server runs; the
part after `+` is the git commit it was built from.

---

## Before you start (once per machine)

- **Rust** via [rustup](https://rustup.rs).
- **Node and npm**, then `npm ci` in the repository root.
- **Linux desktop builds:** Docker (the AppImage is built in a container).
- **iOS builds:** macOS with Xcode, signed in to the Apple ID of the
  development team (see [iOS](#iphone-and-ipad-ios)).

### Where builds go

Cargo writes builds to its target directory: `target/` in the repository, or
wherever `~/.cargo/config.toml` points (`[build] target-dir = "..."`, handy
for sharing one across checkouts). The scripts below ask cargo where it is,
so either works. If you look for a binary by hand, look there, not in a stale
`target/` left from before.

### macOS 27 and release builds

Release builds on macOS 27's linker failed with `mis-aligned LINKEDIT string
pool` while loading proc macros (sqlx's). `Cargo.toml` sets
`[profile.release.build-override] strip = false`, which fixes it; no
environment variable is needed any more. Older notes that set
`CARGO_PROFILE_RELEASE_BUILD_OVERRIDE_STRIP=false` did the same thing by hand.

---

## The server

### Run it while developing

```bash
cargo run -p zealot-server    # listens on 8456
```

### Build and update the installed server

```bash
npm run server:build     # release build only
npm run server:update    # build, install, restart, wait for the new version
```

`server:update`:

1. Builds release `zealot-server`.
2. Finds the binary the installed service runs (`service status` shows it;
   `~/.local/bin/zealot-server` if there is none yet).
3. Copies the new binary beside it and renames it into place, so the running
   server never sees a half-written file.
4. Runs `zealot-server service restart` and waits up to 30 seconds for the
   server to report the new version. Any failure stops it with an error.

It works the same on macOS (launchd) and Linux (systemd user service).

### Install the server for the first time

A local server needs a data folder before it can run as a service. Set one up
with `zealot-server local init` (a notebook of its own) or `zealot-server
replica init` (a copy of a hub), then:

```bash
npm run server:update            # puts the binary in ~/.local/bin
zealot-server service install    # starts at login, restarts after a crash
```

Make sure `~/.local/bin` is on your `PATH`. The whole setup, the service, and
sync are described in [local-mode.md](local-mode.md).

---

## Desktop app

```bash
npm run desktop:build     # build only
npm run desktop:update    # build and install
```

### macOS

`desktop:update` builds `Zealot Desktop.app` and installs it in
`/Applications`, replacing the old one. **Quit Zealot Desktop first** (⌘Q); the
script stops and says so if it's still running. The built app is also left at
`<target dir>/release/bundle/macos/Zealot Desktop.app`.

The app is signed ad hoc, which is enough to run on the machine that built it.
To give it to another Mac it would need a Developer ID signature and
notarisation, which these scripts don't do.

**A test copy that leaves the installed app alone:**

```bash
cd apps/desktop
npm run tauri:desktop:dev-app
```

This builds "Zealot Dev.app" (debug, bundle ID `com.zealot.desktop.dev`) with
its own storage and the Web Inspector, under
`<target dir>/debug/bundle/macos/`.

### Linux

`desktop:update` builds the AppImage in an Ubuntu 22.04 container (this avoids
the incompatible `linuxdeploy` on rolling-release hosts such as Arch), then
installs it for the logged-in user. The two steps on their own:

```bash
npm run build:desktop:appimage   # → target/release/bundle/appimage/Zealot Desktop_0.1.0_amd64.AppImage
npm run install:desktop          # install that AppImage
```

The installer copies the AppImage to `~/.local/opt/zealot-desktop`, installs
its icon and desktop entry under `~/.local/share`, and refreshes caches when
the relevant utilities are available. i3/Rofi, XFCE, and KDE all find that
launcher. To install a differently named AppImage, pass its path:

```bash
./scripts/linux-install.sh /path/to/Zealot.AppImage
```

Restart the app after installing to run the new version.

### Installers to hand out

```bash
npm run package:desktop    # builds, then copies .dmg / .deb / .AppImage to artifacts/desktop/
```

---

## iPhone and iPad (iOS)

Everything here runs on a Mac with Xcode. The build produces a signed `.ipa`;
you then install it over USB.

### One-time setup

**Rust targets:**

```bash
rustup target add aarch64-apple-ios x86_64-apple-ios aarch64-apple-ios-sim
```

**Tauri CLI:** comes with the workspace; check with `npx tauri --version`.

**Apple development team:** the team ID (`E958636EK4`) is set in
`apps/mobile/src-tauri/tauri.conf.json` under `bundle.iOS.developmentTeam`.
Override it at build time with `APPLE_DEVELOPMENT_TEAM=<id>`.

**Sign in to Xcode (once per machine):** Xcode → Settings (⌘,) → Accounts →
+ → Apple ID. Xcode then creates provisioning profiles automatically.

**Generate the Xcode project (once per machine):**

```bash
cd apps/mobile
npx tauri ios init
```

`apps/mobile/src-tauri/gen/` is git-ignored. In a second checkout or a
worktree, copy it from a checkout that has it rather than running `init`
again (leave the large build output behind):

```bash
rsync -a --exclude build --exclude Externals \
  <checkout>/apps/mobile/src-tauri/gen/apple apps/mobile/src-tauri/gen/
```

**After `tauri ios init` regenerates the project**, re-apply two patches it
drops:

```bash
# 1. Re-enable automatic signing
sed -i '' 's/CODE_SIGN_IDENTITY = "iPhone Developer";/CODE_SIGN_IDENTITY = "iPhone Developer";\n\t\t\t\tCODE_SIGN_STYLE = Automatic;/g' \
  apps/mobile/src-tauri/gen/apple/zealot-mobile.xcodeproj/project.pbxproj

# 2. Re-add the ATS exception so an HTTP dev server is reachable
/usr/libexec/PlistBuddy -c \
  "Add :NSAppTransportSecurity dict" \
  apps/mobile/src-tauri/gen/apple/zealot-mobile_iOS/Info.plist 2>/dev/null || true
/usr/libexec/PlistBuddy -c \
  "Add :NSAppTransportSecurity:NSAllowsArbitraryLoads bool true" \
  apps/mobile/src-tauri/gen/apple/zealot-mobile_iOS/Info.plist
```

### Build

```bash
npm run tauri:ios:build
```

The result is `apps/mobile/src-tauri/gen/apple/build/arm64/Zealot.ipa`.

**Signing asks for the keychain.** The first build signs with the key in your
login keychain, and macOS asks permission: click **Always Allow**. Run the
build in Terminal on the Mac itself (or over screen sharing). Over SSH, or in
any session with no screen, signing fails with `errSecInternalComponent`
("User interaction is not allowed"); running `security unlock-keychain
~/Library/Keychains/login.keychain-db` in that session first can get past it.

A build that fails can still end with exit code 0 if something else runs after
it in the same command; check for `BUILD FAILED` or for the `.ipa`.

**Simulator** (no signing, no device):

```bash
npm run tauri:ios                                   # dev build in the simulator
cd apps/mobile && npx tauri ios build --debug --target aarch64-sim
```

### Install on a device

Plug the device in over USB and unlock it. Installing replaces the Zealot app
on the device (bundle ID `com.zealot.app`) and keeps its data and server
settings.

**iOS 17 or later** (`xcrun devicectl`):

```bash
IPA=apps/mobile/src-tauri/gen/apple/build/arm64/Zealot.ipa
xcrun devicectl list devices                        # the Identifier column is <devicectl-id>
xcrun devicectl device install app --device <devicectl-id> "$IPA"
xcrun devicectl device process launch --device <devicectl-id> com.zealot.app
```

**iOS 16 and earlier** (`ios-deploy`, `brew install ios-deploy`):
`devicectl` lists such a device by ECID only and can't install to it.

```bash
ios-deploy -c -t 3                                  # find the device and its UDID
ios-deploy --id <udid> --bundle "$IPA"
```

`ios-deploy` works on newer devices too.

**The app stops launching after about 7 days.** Development-signed builds
expire unless the team is a paid developer account. Build and install again.

### A new device (once per device)

The `.ipa` only installs on devices in the team's provisioning profile.

1. Plug the device in, unlock it, and tap **Trust** if asked.
2. On the device: Settings → Privacy & Security → **Developer Mode** → on →
   Restart → **Turn On** after the reboot. If the toggle is missing, open
   Xcode → Window → Devices and Simulators with the device connected, then
   look again.
3. Check it's ready and note its hardware UDID:

   ```bash
   xcrun devicectl list devices
   xcrun devicectl device info details --device <devicectl-id> | grep -E "developerModeStatus|udid"
   ```

   (On iOS 16 and earlier, `ios-deploy -c` shows the UDID: 40 hex
   characters.)

4. Register it with the team. `tauri ios build` doesn't register devices, so
   run one Xcode build that does:

   ```bash
   cd apps/mobile/src-tauri/gen/apple
   xcodebuild -project zealot-mobile.xcodeproj -scheme zealot-mobile_iOS \
     -destination 'id=<hardware-udid>' -configuration release \
     -allowProvisioningUpdates -allowProvisioningDeviceRegistration build
   ```

   Only the signing step matters; if the build fails later (in the Rust build
   phase, say), the device is still registered. Signing errors here:

   - `No Accounts`: sign Xcode in to the Apple ID (one-time setup).
   - `PLA Update available`: accept the latest Program License Agreement at
     <https://developer.apple.com/account>, then retry.
   - `isn't registered in your developer account`: the
     `-allowProvisioningDeviceRegistration` flag is missing.

5. Build the `.ipa` again (`npm run tauri:ios:build`) so its profile includes
   the device.

To check a build includes a device before installing:

```bash
unzip -q -o "$IPA" -d /tmp/zealot-ipa
security cms -D -i /tmp/zealot-ipa/Payload/Zealot.app/embedded.mobileprovision | grep <hardware-udid>
```

---

## Android

Needs Android Studio and the NDK.

```bash
rustup target add aarch64-linux-android armv7-linux-androideabi i686-linux-android x86_64-linux-android
cd apps/mobile && npx tauri android init     # once per machine

npm run tauri:android          # dev build in the emulator
npm run tauri:android:build    # → apps/mobile/src-tauri/gen/android/app/build/outputs/
```

---

## Web app

```bash
npm run dev:web      # dev server with hot reload; proxies /api to localhost:8456
npm run build:web    # production build → apps/web/dist/
```

## Docker (full stack)

```bash
npm run docker          # build and start the backend, with the web app behind nginx
npm run build:docker    # build the images only
```

---

## npm scripts

| Script | Does |
| --- | --- |
| `npm run server:build` | Release build of `zealot-server` |
| `npm run server:update` | Build, install over the service's binary, restart, wait for the new version |
| `npm run desktop:build` | Build the desktop app for this OS (macOS `.app`, Linux AppImage) |
| `npm run desktop:update` | Build and install the desktop app |
| `npm run build:desktop:appimage` | Linux AppImage, built in a container |
| `npm run install:desktop` | Install the Linux AppImage for this user |
| `npm run package:desktop` | Build installers and copy them to `artifacts/desktop/` |
| `npm run tauri:desktop` | Desktop app in dev mode |
| `npm run tauri:ios` | iOS dev build in the simulator |
| `npm run tauri:ios:build` | iOS release build (`.ipa`) |
| `npm run tauri:android` | Android dev build in the emulator |
| `npm run tauri:android:build` | Android release build |
| `npm run dev:web` | Web dev server (port 5173) |
| `npm run build:web` | Web production build |
| `npm run dev:mobile` | Mobile frontend dev server only (port 5174) |
| `npm run build:mobile` | Mobile frontend production build |
| `npm run typecheck` | TypeScript check across all packages |
| `npm run lint` | ESLint across all packages |
| `npm run test` | Frontend unit tests |
