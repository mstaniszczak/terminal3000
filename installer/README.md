# Installer

The installer is made with [Inno Setup 6](https://jrsoftware.org/isinfo.php). What it does for the user is described in the [user guide](../docs/user/installing.md); this page is for whoever builds or releases it.

| File | What it is |
|---|---|
| `t3k.iss` | The Inno Setup script. It is not compiled by itself: it gets the name, the version and the paths as definitions |
| `licenses/console-host.txt` | The license of the console host files of Windows Terminal, which an installer can include |
| `licenses/console-host-notices.md` | The third-party notices of Windows Terminal, its `NOTICE.md` unchanged |
| `../scripts/build-installer.ps1` | Gathers the files and has Inno Setup compile the script |
| `../.github/workflows/release.yml` | Builds the installer for a version tag and drafts a release |

## Build it

```powershell
cargo build --release --locked
powershell -ExecutionPolicy Bypass -File scripts\build-installer.ps1 -ConsoleHost
```

The installer is written to `target\installer`. Without `-ConsoleHost` it holds no `conpty.dll` and `OpenConsole.exe`.

The script reads the name of the product from `crates/t3k/src/branding.rs` and the version from Cargo, and it refuses a program that reports another name or version than the source. The license texts of the crates come from their packages, so nothing has to be kept up to date by hand when a dependency changes.

## Release a version

1. Set `version` under `[workspace.package]` in `Cargo.toml`, run `cargo build` so that `Cargo.lock` follows, and commit both.
2. Tag that commit `v<version>`, for example `v0.1.0`, and push the tag.
3. The workflow builds the program and the installer and creates a **draft** release with the installer and `SHA256SUMS.txt`. It fails if the tag and the version in `Cargo.toml` differ. A tag with a `-` in it, such as `v0.1.0-rc.1`, gives a pre-release.
4. Download the installer from the draft, try it, then publish the release by hand.

The workflow runs for version tags and when it is started by hand, never for an ordinary push. Started by hand, it builds the installer and keeps it with the run for two weeks, without a release.

The installer is not signed.

## Rules for changes

- `AppGuid` in `t3k.iss` is what Windows knows an installation by. It must never change: an installer with another value does not find the earlier version and installs a second program beside it.
- When the version of the console host package that `scripts/get-conpty.ps1` names changes, take the two files in `licenses` again from <https://github.com/microsoft/terminal>.
- The folder `stage` that the script fills is installed as a whole. What should be installed is put there by the script, not listed in `t3k.iss`.

## Try it without touching a real installation

A trial build has an identity of its own, keeps its `PATH` under a registry key of its own instead of the real one, and its uninstaller looks for the hooks of Claude Code in a file of its own instead of the real settings file. The three definitions go together; the script does not compile with only some of them:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build-installer.ps1 -Output target\trial `
    -Define 'AppGuid=<a new GUID>','TrialPathKey=Software\t3k-installer-trial','TrialHooksFile=<a scratch folder>\settings.json'
```

Create the key first and give it a `Path` value to start from. Install it with `/CURRENTUSER`, since the key is looked for under the current user, and with `/DIR=` naming a scratch folder. The shortcut in the Start menu still carries the name of the product.

To try what the uninstaller does with the hooks, add them to the trial file with the installed trial program first, named by its full path, since the uninstaller only looks for hooks that run the installation it removes: `& "<the scratch folder>\t3k.exe" hooks install --file <the trial file> --apply`.
