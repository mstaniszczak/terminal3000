<#
.SYNOPSIS
Builds the installer of the program from a release build.

.DESCRIPTION
Gathers what the installer holds in one folder: the program, its license, the
notices and license texts of what it is built from and, when asked for, the
console host files of Windows Terminal. Then it has Inno Setup 6 compile
installer\t3k.iss. The name of the product comes from
crates\t3k\src\branding.rs and the version from Cargo, so neither is written a
second time. The program must be built already and must report that name and
version; otherwise nothing is compiled.

.PARAMETER Version
The version that is expected, such as 0.1.0. When Cargo has another one,
nothing is built. This is how a release checks its tag.

.PARAMETER Source
The folder of the built t3k.exe. By default target\release of the repository.

.PARAMETER ConsoleHost
Also installs conpty.dll and OpenConsole.exe, which scripts\get-conpty.ps1
downloads and checks.

.PARAMETER ConsoleHostPackage
A package file for scripts\get-conpty.ps1 that has been downloaded already.
Means -ConsoleHost.

.PARAMETER Output
The folder the installer is written to. By default target\installer of the
repository. Its subfolder "stage" is emptied.

.PARAMETER Compiler
The path of ISCC.exe. Without it ISCC.exe is looked for on PATH and in the
usual folders of Inno Setup 6.

.PARAMETER Define
More definitions for the installer script, each as NAME=VALUE. Meant for a
trial build, which takes three together: AppGuid gives it an identity of its
own, TrialPathKey a registry key under which it keeps its PATH instead of the
real one, and TrialHooksFile a file that its uninstaller takes the hooks of
Claude Code out of instead of the real settings file.

.OUTPUTS
One object with the name and the version of the product, the path of the
installer and its SHA-256.

.EXAMPLE
cargo build --release --locked
powershell -ExecutionPolicy Bypass -File scripts\build-installer.ps1 -ConsoleHost
#>
[CmdletBinding()]
param(
    [string]$Version,
    [string]$Source,
    [switch]$ConsoleHost,
    [string]$ConsoleHostPackage,
    [string]$Output,
    [string]$Compiler,
    [string[]]$Define = @()
)

Set-StrictMode -Version 2
$ErrorActionPreference = 'Stop'

$root = Split-Path -Parent $PSScriptRoot
$target = 'x86_64-pc-windows-msvc'
$utf8 = New-Object Text.UTF8Encoding $false

function Resolve-Here([string]$path) {
    $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($path)
}

# One piece of text from a source file, or an error that names what is missing.
function Get-Match([string]$text, [string]$pattern, [string]$what, [string]$file) {
    $match = [regex]::Match($text, $pattern)
    if (-not $match.Success) {
        throw "cannot find $what in $file"
    }
    $match.Groups[1].Value
}

# A folder is written without "\" at its end: one before a quotation mark would
# change how the compiler reads its arguments.
if ($Source) { $Source = (Resolve-Here $Source).TrimEnd('\') } else { $Source = Join-Path $root 'target\release' }
if ($Output) { $Output = (Resolve-Here $Output).TrimEnd('\') } else { $Output = Join-Path $root 'target\installer' }
if ($ConsoleHostPackage) { $ConsoleHostPackage = Resolve-Here $ConsoleHostPackage }
# "powershell -File" hands a list over as one text with commas in it.
$Define = @($Define | ForEach-Object { $_ -split ',' } | Where-Object { $_ })

# The names of the product.
$brandingFile = Join-Path $root 'crates\t3k\src\branding.rs'
$branding = [IO.File]::ReadAllText($brandingFile)
$name = Get-Match $branding 'macro_rules!\s*app_name\s*\{\s*\(\)\s*=>\s*\{\s*"([^"]+)"' 'the name of the product' $brandingFile
$machineName = Get-Match $branding 'pub const APP_ID: &str =\s*"([^"]+)"' 'APP_ID' $brandingFile
$url = Get-Match $branding 'pub const PROJECT_URL: &str =\s*"([^"]+)"' 'PROJECT_URL' $brandingFile
$licenseFile = Join-Path $root 'LICENSE'
$publisher = Get-Match ([IO.File]::ReadAllText($licenseFile)) '(?m)^Copyright \(c\) \d{4}(?:-\d{4})? (.+?)\s*$' 'the copyright holder' $licenseFile

# The version, the name of the executable and the crates it is built from.
# Cargo writes UTF-8, which matters for a path with letters outside ASCII.
$encoding = [Console]::OutputEncoding
try { [Console]::OutputEncoding = $utf8 } catch { }
Push-Location $root
try {
    $json = & cargo metadata --locked --format-version 1 --filter-platform $target | Out-String
    if ($LASTEXITCODE -ne 0) {
        throw "cargo metadata failed with exit code $LASTEXITCODE"
    }
    $sysroot = (& rustc --print sysroot | Out-String).Trim()
    if ($LASTEXITCODE -ne 0) {
        throw "rustc --print sysroot failed with exit code $LASTEXITCODE"
    }
}
finally {
    Pop-Location
    try { [Console]::OutputEncoding = $encoding } catch { }
}
$metadata = $json | ConvertFrom-Json
$packages = @{}
foreach ($package in $metadata.packages) { $packages[$package.id] = $package }
$nodes = @{}
foreach ($node in $metadata.resolve.nodes) { $nodes[$node.id] = $node }

$programs = @()
foreach ($id in $metadata.workspace_members) {
    foreach ($built in $packages[$id].targets) {
        if ($built.kind -contains 'bin') {
            $programs += @{ Package = $packages[$id]; Name = $built.name }
        }
    }
}
if ($programs.Count -ne 1) {
    throw "the workspace builds $($programs.Count) programs; the installer is written for one"
}
$inCargo = $programs[0].Package.version
if ($Version -and $Version -ne $inCargo) {
    throw "version $Version is expected, but Cargo.toml has $inCargo"
}
$Version = $inCargo
$exeName = "$($programs[0].Name).exe"
# Four numbers for the version resource of the installer.
$fileVersion = Get-Match $Version '^(\d+\.\d+\.\d+)' 'three numbers in the version' 'Cargo.toml'
$fileVersion = "$fileVersion.0"

$exe = Join-Path $Source $exeName
if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) {
    throw "$exe is not there; build it first with: cargo build --release --locked"
}
$said = (& $exe --version | Out-String).Trim()
if ($said -ne "$name $Version") {
    throw "$exe says it is '$said', but the source is '$name $Version'; build it again"
}
# The installer brings no Visual C++ runtime, so the program must not need one.
if ([Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($exe)) -match '(?i)vcruntime\d+(_\d+)?d?\.dll') {
    throw "$exe needs the Visual C++ runtime ($($Matches[0])), which the installer does not bring; build it with the settings of the repository, which link the C runtime into it"
}

# The crates that are linked into the program: what the workspace depends on,
# without what only tests and build scripts use.
$seen = @{}
$queue = New-Object Collections.Queue
foreach ($id in $metadata.workspace_members) {
    $seen[$id] = $true
    $queue.Enqueue($id)
}
$crates = @()
while ($queue.Count -gt 0) {
    $id = $queue.Dequeue()
    foreach ($dependency in $nodes[$id].deps) {
        $normal = @($dependency.dep_kinds | Where-Object { $null -eq $_.kind }).Count -gt 0
        if ($normal -and -not $seen.ContainsKey($dependency.pkg)) {
            $seen[$dependency.pkg] = $true
            $queue.Enqueue($dependency.pkg)
            $crates += $packages[$dependency.pkg]
        }
    }
}
$crates = @($crates | Sort-Object { $_.name }, { $_.version })

$rule = '-' * 72
$list = New-Object Text.StringBuilder
$texts = New-Object Text.StringBuilder
$without = @()
foreach ($crate in $crates) {
    [void]$list.AppendLine("  $($crate.name) $($crate.version) ($($crate.license))")
    $folder = Split-Path -Parent $crate.manifest_path
    $files = @(Get-ChildItem -LiteralPath $folder -File |
            Where-Object { $_.Name -match '^(licen[sc]e|copying|notice|unlicense|copyright)' } |
            Sort-Object Name)
    if ($files.Count -eq 0) {
        $without += "$($crate.name) $($crate.version)"
        continue
    }
    [void]$texts.AppendLine($rule)
    [void]$texts.AppendLine("$($crate.name) $($crate.version)")
    [void]$texts.AppendLine("License: $($crate.license)")
    if ($crate.repository) {
        [void]$texts.AppendLine("Source: $($crate.repository)")
    }
    [void]$texts.AppendLine($rule)
    foreach ($file in $files) {
        [void]$texts.AppendLine()
        [void]$texts.AppendLine("[$($file.Name)]")
        [void]$texts.AppendLine()
        [void]$texts.AppendLine([IO.File]::ReadAllText($file.FullName).Trim())
    }
    [void]$texts.AppendLine()
}
if ($without.Count -gt 0) {
    throw "no license file in the package of: $($without -join ', '); the installer must ship their license texts"
}

# The folder that the installer takes as a whole.
$stage = Join-Path $Output 'stage'
if (Test-Path -LiteralPath $stage) {
    Remove-Item -LiteralPath $stage -Recurse -Force
}
New-Item -ItemType Directory -Path $stage -Force | Out-Null
Copy-Item -LiteralPath $exe -Destination (Join-Path $stage $exeName)
Copy-Item -LiteralPath $licenseFile -Destination (Join-Path $stage 'LICENSE.txt')
# The notices for code and data that the sources themselves reproduce.
Copy-Item -LiteralPath (Join-Path $root 'THIRD-PARTY-NOTICES.md') -Destination $stage

$notices = New-Object Text.StringBuilder
[void]$notices.AppendLine("Third-party licenses")
[void]$notices.AppendLine("====================")
[void]$notices.AppendLine()
[void]$notices.AppendLine("$name $Version is built from the Rust standard library and the crates listed")
[void]$notices.AppendLine("here. Their license texts follow the list. The license of $name itself is")
[void]$notices.AppendLine("in LICENSE.txt, and THIRD-PARTY-NOTICES.md names the code and data that its")
[void]$notices.AppendLine("sources reproduce.")
[void]$notices.AppendLine()
[void]$notices.Append($list.ToString())
[void]$notices.AppendLine()

if ($ConsoleHost -or $ConsoleHostPackage) {
    $arguments = @{ Destination = $stage }
    if ($ConsoleHostPackage) { $arguments.Package = $ConsoleHostPackage }
    & (Join-Path $PSScriptRoot 'get-conpty.ps1') @arguments
    $hostLicense = Join-Path $root 'installer\licenses\console-host.txt'
    [void]$notices.AppendLine("conpty.dll and OpenConsole.exe beside the program are the console host of")
    [void]$notices.AppendLine("Windows Terminal, unchanged, from the package Microsoft.Windows.Console.ConPTY.")
    [void]$notices.AppendLine("Their license text comes first.")
    [void]$notices.AppendLine()
    [void]$notices.AppendLine($rule)
    [void]$notices.AppendLine("conpty.dll, OpenConsole.exe")
    [void]$notices.AppendLine("License: MIT")
    [void]$notices.AppendLine("Source: https://github.com/microsoft/terminal")
    [void]$notices.AppendLine($rule)
    [void]$notices.AppendLine()
    [void]$notices.AppendLine([IO.File]::ReadAllText($hostLicense).Trim())
    [void]$notices.AppendLine()
    [void]$notices.AppendLine("[NOTICE.md of Windows Terminal]")
    [void]$notices.AppendLine()
    [void]$notices.AppendLine([IO.File]::ReadAllText((Join-Path $root 'installer\licenses\console-host-notices.md')).Trim())
    [void]$notices.AppendLine()
}
# The standard library is no crate of the registry; its license texts come with
# the toolchain.
[void]$notices.AppendLine($rule)
[void]$notices.AppendLine("The Rust standard library")
[void]$notices.AppendLine("License: MIT OR Apache-2.0")
[void]$notices.AppendLine("Source: https://github.com/rust-lang/rust")
[void]$notices.AppendLine($rule)
foreach ($text in 'MIT.txt', 'Apache-2.0.txt') {
    $file = Join-Path $sysroot "share\doc\rust\licenses\$text"
    if (-not (Test-Path -LiteralPath $file -PathType Leaf)) {
        throw "$file is not there; the installer must ship the license texts of the standard library"
    }
    [void]$notices.AppendLine()
    [void]$notices.AppendLine("[$text]")
    [void]$notices.AppendLine()
    [void]$notices.AppendLine([IO.File]::ReadAllText($file).Trim())
}
[void]$notices.AppendLine()
[void]$notices.Append($texts.ToString())
[IO.File]::WriteAllText((Join-Path $stage 'THIRD-PARTY-LICENSES.txt'), $notices.ToString(), $utf8)

if (-not $Compiler) {
    $found = Get-Command ISCC.exe -ErrorAction SilentlyContinue
    if ($found) {
        $Compiler = $found.Source
    }
    else {
        $folders = @(${env:ProgramFiles(x86)}, $env:ProgramFiles, (Join-Path $env:LOCALAPPDATA 'Programs')) |
            Where-Object { $_ }
        foreach ($folder in $folders) {
            $candidate = Join-Path $folder 'Inno Setup 6\ISCC.exe'
            if (Test-Path -LiteralPath $candidate -PathType Leaf) {
                $Compiler = $candidate
                break
            }
        }
    }
}
if (-not $Compiler) {
    throw 'ISCC.exe of Inno Setup 6 was not found; install Inno Setup 6 or pass -Compiler'
}

$definitions = @(
    "AppName=$name",
    "AppMachineName=$machineName",
    "AppExe=$exeName",
    "AppVersion=$Version",
    "FileVersion=$fileVersion",
    "AppUrl=$url",
    "AppPublisher=$publisher",
    "StageDir=$stage",
    "OutputDir=$Output",
    "IconFile=$(Join-Path $root 'crates\t3k\assets\t3k.ico')"
) + $Define
foreach ($definition in $definitions) {
    if ($definition -notmatch '^\w+=[^",]*$' -or $definition.EndsWith('\')) {
        throw "the definition '$definition' cannot be passed to the compiler"
    }
}
$arguments = @($definitions | ForEach-Object { "/D$_" }) + @((Join-Path $root 'installer\t3k.iss'))
# Everything but the result goes to the screen, not into what is returned.
& $Compiler @arguments | Out-Host
if ($LASTEXITCODE -ne 0) {
    throw "ISCC.exe failed with exit code $LASTEXITCODE"
}

$installer = Join-Path $Output "$machineName-$Version-x64-setup.exe"
if (-not (Test-Path -LiteralPath $installer -PathType Leaf)) {
    throw "the compiler has not written $installer"
}
[pscustomobject]@{
    Name      = $name
    Version   = $Version
    Installer = $installer
    Sha256    = (Get-FileHash -LiteralPath $installer -Algorithm SHA256).Hash.ToLowerInvariant()
}
