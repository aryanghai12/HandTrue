<#
.SYNOPSIS
HandTrue installer for Windows.

.DESCRIPTION
From a PowerShell prompt:
    irm https://raw.githubusercontent.com/aryanghai12/handtrue/main/install/install.ps1 | iex

From CMD / Command Prompt, where PowerShell has to be spawned first:
    powershell -ExecutionPolicy Bypass -Command "irm https://raw.githubusercontent.com/aryanghai12/handtrue/main/install/install.ps1 | iex"

To also register the hooks:
    & ([scriptblock]::Create((irm https://raw.githubusercontent.com/aryanghai12/handtrue/main/install/install.ps1))) -Enable

Environment:
    HANDTRUE_VERSION          version to install (default: latest release)
    HANDTRUE_HOME             install root (default: $env:USERPROFILE\.handtrue)
    HANDTRUE_NO_MODIFY_PATH=1 do not modify the user PATH
    HANDTRUE_DOWNLOAD_BASE    archive source: an https:// base URL or a local
                           directory (used by tests)

No administrator rights are required and nothing runs unless you pass -Enable.
#>
[CmdletBinding()]
param(
    [switch]$Enable,
    [switch]$NoModifyPath
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

function Fail($message) {
    Write-Host $message -ForegroundColor Red
    exit 1
}

$repo = if ($env:HANDTRUE_REPO) { $env:HANDTRUE_REPO } else { 'aryanghai12/handtrue' }
$releases = if ($env:HANDTRUE_DOWNLOAD_BASE) { $env:HANDTRUE_DOWNLOAD_BASE } else { "https://github.com/$repo/releases" }
$installRoot = if ($env:HANDTRUE_HOME) { $env:HANDTRUE_HOME } else { Join-Path $env:USERPROFILE '.handtrue' }
$binDir = Join-Path $installRoot 'bin'
$version = if ($env:HANDTRUE_VERSION) { $env:HANDTRUE_VERSION } else { 'latest' }

$arch = switch ($env:PROCESSOR_ARCHITECTURE) {
    'AMD64' { 'x86_64' }
    'ARM64' { 'aarch64' }
    default { $null }
}
if (-not $arch) { Fail "handtrue: unsupported architecture: $env:PROCESSOR_ARCHITECTURE" }
$target = "$arch-pc-windows-msvc"
$archive = "handtrue-$target.zip"

$base = if ($releases -like 'http*') {
    if ($version -eq 'latest') { "$releases/latest/download" } else { "$releases/download/v$($version.TrimStart('v'))" }
} else {
    $releases
}

$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("handtrue-install-" + [System.Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tmp -Force | Out-Null
try {
    $archivePath = Join-Path $tmp $archive
    $sumPath = "$archivePath.sha256"

    Write-Host "Downloading handtrue ($target)..."
    if ($base -like 'http*') {
        try {
            Invoke-WebRequest -Uri "$base/$archive" -OutFile $archivePath -UseBasicParsing
            Invoke-WebRequest -Uri "$base/$archive.sha256" -OutFile $sumPath -UseBasicParsing
        } catch {
            Fail "handtrue: download failed: $base/$archive`n  $($_.Exception.Message)"
        }
    } else {
        Copy-Item (Join-Path $base $archive) $archivePath
        Copy-Item (Join-Path $base "$archive.sha256") $sumPath
    }

    $expected = ((Get-Content $sumPath -Raw) -split '\s+')[0].Trim().ToLower()
    $actual = (Get-FileHash $archivePath -Algorithm SHA256).Hash.ToLower()
    if (-not $expected -or $expected -ne $actual) {
        Fail "handtrue: checksum mismatch for $archive`n  expected: $expected`n  actual:   $actual`nRefusing to install. The download may be corrupt or tampered with."
    }

    Expand-Archive -Path $archivePath -DestinationPath $tmp -Force
    $exe = Get-ChildItem -Path $tmp -Recurse -Filter 'handtrue.exe' | Select-Object -First 1
    if (-not $exe) { Fail "handtrue: archive did not contain handtrue.exe" }

    New-Item -ItemType Directory -Path $binDir -Force | Out-Null
    # Atomic replace: copy beside the target, then move over it.
    $staged = Join-Path $binDir 'handtrue.exe.new'
    Copy-Item $exe.FullName $staged -Force
    Move-Item $staged (Join-Path $binDir 'handtrue.exe') -Force

    $installed = & (Join-Path $binDir 'handtrue.exe') --version 2>$null
    $installedVersion = if ($installed) { ($installed -split '\s+')[1] } else { '' }

    if (-not $NoModifyPath -and $env:HANDTRUE_NO_MODIFY_PATH -ne '1') {
        $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
        if (($userPath -split ';') -notcontains $binDir) {
            $newPath = if ([string]::IsNullOrEmpty($userPath)) { $binDir } else { "$userPath;$binDir" }
            [Environment]::SetEnvironmentVariable('Path', $newPath, 'User')
            Write-Host "  Added $binDir to your user PATH (restart your terminal to pick it up)"
        }
        $env:Path = "$binDir;$env:Path"
    }

    if ($Enable) {
        & (Join-Path $binDir 'handtrue.exe') enable
        if ($LASTEXITCODE -ne 0) { Fail 'handtrue: `handtrue enable` failed' }
    }

    Write-Host ''
    Write-Host "$([char]0x2713) handtrue $installedVersion installed to $binDir\handtrue.exe"
    if ($Enable) {
        Write-Host 'Next: keep coding, and type /pickup in a new session to continue.'
    } else {
        Write-Host 'Next: handtrue enable'
    }
} finally {
    Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue
}
