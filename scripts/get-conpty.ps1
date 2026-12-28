<#
.SYNOPSIS
Puts conpty.dll and OpenConsole.exe of Windows Terminal beside t3k.exe.

.DESCRIPTION
Takes the two x64 files from the package Microsoft.Windows.Console.ConPTY on
nuget.org, in the version pinned here, and copies them into one folder. The
package has to have the pinned SHA-256 and both files a valid signature of
Microsoft Corporation; otherwise nothing is copied. Without the two files
Terminal 3000 uses the console host of Windows.

.PARAMETER Destination
The folder of t3k.exe. By default target\release of the repository.

.PARAMETER Package
A package file that has been downloaded already. Without it the package is
downloaded.

.EXAMPLE
powershell -ExecutionPolicy Bypass -File scripts\get-conpty.ps1

.EXAMPLE
powershell -ExecutionPolicy Bypass -File scripts\get-conpty.ps1 -Destination C:\tools\t3k
#>
[CmdletBinding()]
param(
    [string]$Destination,
    [string]$Package
)

Set-StrictMode -Version 2
$ErrorActionPreference = 'Stop'

$version = '1.25.261218001'
$sha256 = '86E2D70F26646B6D717471D31D3C66651DE9C2D96FD3E893A798E1682C9054ED'
$url = "https://api.nuget.org/v3-flatcontainer/microsoft.windows.console.conpty/$version/microsoft.windows.console.conpty.$version.nupkg"
# The name a file gets and where it lies in the package.
$files = @(
    @{ Name = 'conpty.dll'; Entry = 'runtimes/win-x64/native/conpty.dll' },
    @{ Name = 'OpenConsole.exe'; Entry = 'build/native/runtimes/x64/OpenConsole.exe' }
)

function Resolve-Here([string]$path) {
    $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($path)
}

if ($Destination) {
    $Destination = Resolve-Here $Destination
}
else {
    $Destination = Join-Path (Split-Path -Parent $PSScriptRoot) 'target\release'
}

$work = Join-Path ([IO.Path]::GetTempPath()) ('t3k-conpty-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $work | Out-Null
try {
    # A copy of its own, so that what is checked is what is extracted.
    $archive = Join-Path $work 'package.nupkg'
    if ($Package) {
        Copy-Item -LiteralPath (Resolve-Here $Package) -Destination $archive
    }
    else {
        [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
        $ProgressPreference = 'SilentlyContinue'
        Write-Host "Downloading $url"
        Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $archive
    }

    $found = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash
    if ($found -ne $sha256) {
        throw "the package has the SHA-256 $found, not $sha256 of version $version; nothing was copied"
    }

    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [IO.Compression.ZipFile]::OpenRead($archive)
    try {
        foreach ($file in $files) {
            $entry = $zip.GetEntry($file.Entry)
            if (-not $entry) {
                throw "the package does not hold $($file.Entry); nothing was copied"
            }
            [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, (Join-Path $work $file.Name))
        }
    }
    finally {
        $zip.Dispose()
    }

    foreach ($file in $files) {
        $signature = Get-AuthenticodeSignature -LiteralPath (Join-Path $work $file.Name)
        if ($signature.Status -ne 'Valid') {
            throw "the signature of $($file.Name) is not valid ($($signature.Status)); nothing was copied"
        }
        $signer = $signature.SignerCertificate.Subject
        if ($signer -notmatch '(^|, )O=Microsoft Corporation(,|$)') {
            throw "$($file.Name) is signed by '$signer', not by Microsoft Corporation; nothing was copied"
        }
    }

    New-Item -ItemType Directory -Path $Destination -Force | Out-Null
    # Both files are written beside their places first and then renamed, and a
    # file that is there is renamed away, not overwritten: that works while a
    # terminal is using it. A failure brings the old files back.
    $replaced = @()
    try {
        foreach ($file in $files) {
            Copy-Item -LiteralPath (Join-Path $work $file.Name) `
                -Destination (Join-Path $Destination "$($file.Name).new") -Force
        }
        foreach ($file in $files) {
            $target = Join-Path $Destination $file.Name
            $old = $null
            if (Test-Path -LiteralPath $target) {
                $old = "$target.$([Guid]::NewGuid().ToString('N')).old"
                Move-Item -LiteralPath $target -Destination $old
            }
            $replaced += @{ Target = $target; Old = $old }
            Move-Item -LiteralPath "$target.new" -Destination $target
        }
    }
    catch {
        foreach ($done in $replaced) {
            Remove-Item -LiteralPath $done.Target -Force -ErrorAction SilentlyContinue
            if ($done.Old) {
                Move-Item -LiteralPath $done.Old -Destination $done.Target -Force
            }
        }
        throw
    }
    finally {
        foreach ($file in $files) {
            Remove-Item -LiteralPath (Join-Path $Destination "$($file.Name).new") -Force -ErrorAction SilentlyContinue
        }
    }
    foreach ($done in $replaced) {
        if ($done.Old) {
            Remove-Item -LiteralPath $done.Old -Force -ErrorAction SilentlyContinue
            if (Test-Path -LiteralPath $done.Old) {
                Write-Warning "$($done.Old) is in use; delete it after closing Terminal 3000"
            }
        }
    }
    Write-Host "conpty.dll and OpenConsole.exe $version are in $Destination"
}
finally {
    Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
}
