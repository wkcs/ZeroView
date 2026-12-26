<#
.SYNOPSIS
    ZeroView cross-platform installer packaging script (Windows entrypoint).

.DESCRIPTION
    Builds release binaries and generates ZeroView installer/distribution packages.
    On Windows, automatically locates Windows SDK fxc.exe (GPUI HLSL shader compiler)
    and rc.exe (resource compiler), builds zeroview.exe with embedded icon/metadata,
    and produces:
      - Portable archive: ZeroView-<version>-windows-<arch>-portable.zip
      - Native GUI installer: ZeroView-<version>-windows-<arch>-setup.exe (zero external deps)
      - Inno Setup installer (if iscc.exe is installed): ZeroView-<version>-windows-<arch>-inno-setup.exe
      - WiX MSI installer (if wix.exe is installed): ZeroView-<version>-windows-<arch>.msi

    When run on macOS or Linux via PowerShell 7+ (pwsh), delegates to scripts/package.sh.

.EXAMPLE
    .\scripts\package.ps1
    .\scripts\package.ps1 -Format native,zip -SkipTests
    .\scripts\package.ps1 -Arch aarch64 -Format all
#>

[CmdletBinding()]
param(
    [ValidateSet("auto", "windows", "macos", "linux", "all")]
    [string]$Target = "auto",

    [string[]]$Format = @("all"),

    [ValidateSet("auto", "x86_64", "aarch64", "universal")]
    [string]$Arch = "auto",

    [string]$Version = "",

    [string]$OutDir = "",

    [switch]$SkipBuild,

    [switch]$RunTests,

    [switch]$Offline,

    [switch]$SkipSymbols,

    [switch]$Help
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

if ($Help) {
    Get-Help $MyInvocation.MyCommand.Path -Detailed
    exit 0
}

$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$RepoRoot = (Resolve-Path (Join-Path $ScriptDir "..")).Path

# Detect host OS across Windows PowerShell 5.1 and PowerShell 7+
$HostIsWindows = ($env:OS -eq "Windows_NT")
if (Get-Variable -Name IsMacOS -ErrorAction SilentlyContinue) {
    if ($IsMacOS) { $HostIsWindows = $false; $HostOs = "macos" }
    elseif ($IsLinux) { $HostIsWindows = $false; $HostOs = "linux" }
    else { $HostOs = "windows" }
} else {
    $HostOs = "windows"
}

if ($Target -eq "auto") {
    $Target = $HostOs
}

if (-not $HostIsWindows) {
    $BashArgs = @("$ScriptDir/package.sh", "--target", $Target, "--arch", $Arch)
    foreach ($fmt in $Format) {
        $BashArgs += @("--format", $fmt)
    }
    if ($Version) { $BashArgs += @("--version", $Version) }
    if ($OutDir) { $BashArgs += @("--out-dir", $OutDir) }
    if ($SkipBuild) { $BashArgs += "--skip-build" }
    if ($RunTests) { $BashArgs += "--run-tests" }
    if ($Offline) { $BashArgs += "--offline" }
    if ($SkipSymbols) { $BashArgs += "--skip-symbols" }
    & bash @BashArgs
    exit $LASTEXITCODE
}

function Read-WorkspaceVersion {
    param([string]$CargoTomlPath)
    $content = Get-Content -Path $CargoTomlPath -Raw -Encoding UTF8
    if ($content -match '(?ms)\[workspace\.package\].*?^version\s*=\s*"([^"]+)"') {
        return $Matches[1]
    }
    throw "Could not determine workspace version from $CargoTomlPath"
}

function Find-WinSdkTool {
    param(
        [string]$ToolName,
        [string]$SdkArch
    )
    $inPath = Get-Command $ToolName -ErrorAction SilentlyContinue
    if ($inPath) {
        return $inPath.Source
    }

    $kitRoots = @(
        "C:\Program Files (x86)\Windows Kits\10\bin",
        "D:\Windows Kits\10\bin",
        "C:\Program Files\Windows Kits\10\bin"
    )
    foreach ($root in $kitRoots) {
        if (-not (Test-Path $root)) { continue }
        $versions = Get-ChildItem -Path $root -Directory | Sort-Object Name -Descending
        foreach ($ver in $versions) {
            foreach ($archFolder in @($SdkArch, "x64")) {
                $candidate = Join-Path (Join-Path $ver.FullName $archFolder) $ToolName
                if (Test-Path $candidate) {
                    return $candidate
                }
            }
        }
    }
    return $null
}

function Find-InnoSetup {
    $cmd = Get-Command "iscc.exe" -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    $candidates = @(
        "C:\Program Files (x86)\Inno Setup 6\ISCC.exe",
        "C:\Program Files\Inno Setup 6\ISCC.exe",
        "D:\Program Files (x86)\Inno Setup 6\ISCC.exe",
        "D:\software\Inno Setup 6\ISCC.exe"
    )
    foreach ($c in $candidates) {
        if (Test-Path $c) { return $c }
    }
    return $null
}

function Find-Wix {
    $cmd = Get-Command "wix.exe" -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    $dotnetTool = Join-Path $env:USERPROFILE ".dotnet\tools\wix.exe"
    if (Test-Path $dotnetTool) { return $dotnetTool }
    return $null
}

function Sign-IfConfigured {
    param(
        [string]$FilePath,
        [string]$SdkArch
    )
    $pfx = $env:WINDOWS_SIGN_CERT_PFX
    if ([string]::IsNullOrWhiteSpace($pfx) -or -not (Test-Path $pfx)) {
        return
    }
    $signtool = Find-WinSdkTool -ToolName "signtool.exe" -SdkArch $SdkArch
    if (-not $signtool) {
        Write-Warning "WINDOWS_SIGN_CERT_PFX is set, but signtool.exe was not found. Skipping signing."
        return
    }
    Write-Host "Signing $FilePath ..." -ForegroundColor Cyan
    $signArgs = @("sign", "/fd", "SHA256", "/f", $pfx)
    if ($env:WINDOWS_SIGN_CERT_PASSWORD) {
        $signArgs += @("/p", $env:WINDOWS_SIGN_CERT_PASSWORD)
    }
    $tsUrl = if ($env:WINDOWS_TIMESTAMP_URL) { $env:WINDOWS_TIMESTAMP_URL } else { "http://timestamp.digicert.com" }
    $signArgs += @("/tr", $tsUrl, "/td", "SHA256", $FilePath)
    & $signtool @signArgs
    if ($LASTEXITCODE -ne 0) {
        throw "signtool failed for $FilePath"
    }
}

function New-ZipArchiveDeterministic {
    param(
        [string]$SourceDir,
        [string]$ZipPath
    )
    Add-Type -AssemblyName System.IO.Compression
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    if (Test-Path $ZipPath) { Remove-Item -Force $ZipPath }
    [System.IO.Compression.ZipFile]::CreateFromDirectory(
        $SourceDir,
        $ZipPath,
        [System.IO.Compression.CompressionLevel]::Optimal,
        $false
    )
}

function Build-NativeWindowsInstaller {
    param(
        [string]$AppVersion,
        [string]$TargetArch,
        [string]$SdkArch,
        [string]$StageDir,
        [string]$OutputExePath,
        [string]$RcExePath
    )

    $nativeDir = Join-Path $RepoRoot "packaging\windows\native-installer"
    $workDir = Join-Path $RepoRoot "target\packaging-native-$TargetArch"
    New-Item -ItemType Directory -Force -Path $workDir | Out-Null

    $stubExe = Join-Path $workDir "zeroview-setup-stub.exe"
    $payloadZip = Join-Path $workDir "payload.zip"

    # Build payload zip
    New-ZipArchiveDeterministic -SourceDir $StageDir -ZipPath $payloadZip

    # Compile Windows resource (.ico + manifest + VersionInfo) for the setup executable
    $resArg = @()
    if ($RcExePath -and (Test-Path $RcExePath)) {
        $verParts = ($AppVersion -replace '[^0-9\.]', '').Split('.')
        $maj = if ($verParts.Count -ge 1 -and $verParts[0]) { $verParts[0] } else { "0" }
        $min = if ($verParts.Count -ge 2 -and $verParts[1]) { $verParts[1] } else { "1" }
        $pat = if ($verParts.Count -ge 3 -and $verParts[2]) { $verParts[2] } else { "0" }

        $rcFile = Join-Path $workDir "setup.rc"
        $resFile = Join-Path $workDir "setup.res"

        # Copy icon & manifest into workDir with pure ASCII relative names so rc.exe always resolves them
        Copy-Item -Force (Join-Path $RepoRoot "assets\icons\zeroview.ico") (Join-Path $workDir "zeroview.ico")
        Copy-Item -Force (Join-Path $nativeDir "setup.manifest") (Join-Path $workDir "setup.manifest")

        $rcText = @"
#pragma code_page(65001)
1 ICON "zeroview.ico"
1 24 "setup.manifest"
1 VERSIONINFO
FILEVERSION $maj,$min,$pat,0
PRODUCTVERSION $maj,$min,$pat,0
FILEFLAGSMASK 0x3fL
FILEFLAGS 0x0L
FILEOS 0x40004L
FILETYPE 0x1L
FILESUBTYPE 0x0L
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904B0"
        BEGIN
            VALUE "CompanyName", "ZeroView"
            VALUE "FileDescription", "ZeroView Installer"
            VALUE "FileVersion", "$AppVersion"
            VALUE "InternalName", "ZeroView-Setup"
            VALUE "OriginalFilename", "ZeroView-Setup.exe"
            VALUE "ProductName", "ZeroView Setup"
            VALUE "ProductVersion", "$AppVersion"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x409, 1200
    END
END
"@
        [System.IO.File]::WriteAllText($rcFile, $rcText, [System.Text.UTF8Encoding]::new($false))
        Push-Location $workDir
        try {
            & $RcExePath /nologo /c65001 /fo "setup.res" "setup.rc"
            if ($LASTEXITCODE -eq 0 -and (Test-Path $resFile)) {
                $resArg = @("-C", "link-arg=$resFile")
            } else {
                Write-Warning "rc.exe failed for native setup stub; continuing without embedded setup icon."
            }
        } finally {
            Pop-Location
        }
    }

    $rustTarget = if ($TargetArch -eq "aarch64") { "aarch64-pc-windows-msvc" } else { "x86_64-pc-windows-msvc" }
    $mainRs = Join-Path $nativeDir "main.rs"
    $rustcArgs = @(
        "--edition", "2021",
        "-O",
        "--target", $rustTarget,
        "-C", "strip=symbols"
    ) + $resArg + @($mainRs, "-o", $stubExe)

    Write-Host "Compiling ZeroView native GUI installer stub ($rustTarget)..." -ForegroundColor Cyan
    & rustc @rustcArgs
    if ($LASTEXITCODE -ne 0) {
        throw "Failed to compile native Windows installer stub"
    }

    # Combine stub + zip + u64_le(offset) + "ZVINST01"
    $stubBytes = [System.IO.File]::ReadAllBytes($stubExe)
    $zipBytes = [System.IO.File]::ReadAllBytes($payloadZip)
    $offsetBytes = [System.BitConverter]::GetBytes([uint64]$stubBytes.Length)
    if (-not [System.BitConverter]::IsLittleEndian) {
        [Array]::Reverse($offsetBytes)
    }
    $magicBytes = [System.Text.Encoding]::ASCII.GetBytes("ZVINST01")

    $outStream = [System.IO.File]::Open($OutputExePath, [System.IO.FileMode]::Create, [System.IO.FileAccess]::Write)
    try {
        $outStream.Write($stubBytes, 0, $stubBytes.Length)
        $outStream.Write($zipBytes, 0, $zipBytes.Length)
        $outStream.Write($offsetBytes, 0, $offsetBytes.Length)
        $outStream.Write($magicBytes, 0, $magicBytes.Length)
    } finally {
        $outStream.Dispose()
    }
}

# Handle non-Windows targets requested from Windows
if ($Target -eq "macos" -or $Target -eq "linux" -or $Target -eq "all") {
    if ($Target -eq "macos") {
        Write-Warning "GPUI on macOS requires Apple Metal shader tools (xcrun/metal) and macOS AppKit SDK, which cannot be cross-compiled from Windows."
        Write-Host "Run './scripts/package.sh' on macOS, or trigger the GitHub Actions release workflow: 'gh workflow run release.yml'." -ForegroundColor Yellow
        exit 1
    }
    if ($Target -eq "linux") {
        Write-Warning "GPUI on Linux requires Wayland, XCB, Vulkan, Fontconfig, and FreeType development headers."
        Write-Host "Run './scripts/package.sh' on Linux (or inside WSL/Docker with Ubuntu deps installed), or trigger GitHub Actions: 'gh workflow run release.yml'." -ForegroundColor Yellow
        exit 1
    }
    if ($Target -eq "all") {
        Write-Host "Note: Building Windows installers locally. macOS and Linux installers require native OS runners or GitHub Actions (.github/workflows/release.yml)." -ForegroundColor Yellow
    }
}

# Resolve version, arch, output directory
if (-not $Version) {
    $Version = Read-WorkspaceVersion -CargoTomlPath (Join-Path $RepoRoot "Cargo.toml")
}
if ($Arch -eq "auto" -or $Arch -eq "universal") {
    $Arch = if ($env:PROCESSOR_ARCHITECTURE -eq "ARM64") { "aarch64" } else { "x86_64" }
}
$HostArch = if ($env:PROCESSOR_ARCHITECTURE -eq "ARM64") { "aarch64" } else { "x86_64" }
$IsNativeArch = ($Arch -eq $HostArch)
$RustTarget = if ($Arch -eq "aarch64") { "aarch64-pc-windows-msvc" } else { "x86_64-pc-windows-msvc" }
$SdkArch = if ($Arch -eq "aarch64") { "arm64" } else { "x64" }

if (-not $OutDir) {
    $OutDir = Join-Path $RepoRoot "dist"
}
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

# Normalize comma-separated formats (e.g. "native,zip")
$RequestedFormats = @()
foreach ($item in $Format) {
    foreach ($part in $item.Split(',')) {
        $trimmed = $part.Trim().ToLowerInvariant()
        if ($trimmed) { $RequestedFormats += $trimmed }
    }
}
if ($RequestedFormats -contains "all") {
    $WantZip = $true
    $WantNative = $true
    $WantInno = $true
    $WantMsi = $true
    $RequireInno = $false
    $RequireMsi = $false
} else {
    $WantZip = ($RequestedFormats -contains "zip")
    $WantNative = ($RequestedFormats -contains "native") -or ($RequestedFormats -contains "exe")
    $WantInno = ($RequestedFormats -contains "inno") -or ($RequestedFormats -contains "exe")
    $WantMsi = ($RequestedFormats -contains "msi")
    $RequireInno = ($RequestedFormats -contains "inno")
    $RequireMsi = ($RequestedFormats -contains "msi")
}

# Auto-configure GPUI_FXC_PATH & rc.exe
if (-not $env:GPUI_FXC_PATH -or -not (Test-Path $env:GPUI_FXC_PATH)) {
    $fxc = Find-WinSdkTool -ToolName "fxc.exe" -SdkArch $SdkArch
    if ($fxc) {
        $env:GPUI_FXC_PATH = $fxc
        Write-Host "Using Windows SDK fxc.exe: $fxc" -ForegroundColor DarkGray
    } else {
        Write-Warning "fxc.exe not found automatically. GPUI release builds may fail without GPUI_FXC_PATH."
    }
}
$RcExe = Find-WinSdkTool -ToolName "rc.exe" -SdkArch $SdkArch
if ($RcExe -and -not $env:RC) {
    $env:RC = $RcExe
}

Push-Location $RepoRoot
try {
    if ($RunTests) {
        Write-Host "Running headless unit tests..." -ForegroundColor Cyan
        $testArgs = @("test", "-p", "zeroview-core", "-p", "zeroview-theme", "-p", "zeroview-workspace", "-p", "zeroview-export")
        if ($Offline) { $testArgs += "--offline" }
        & cargo @testArgs
        if ($LASTEXITCODE -ne 0) { throw "Cargo tests failed" }
    }

    $BinaryPath = if ($IsNativeArch) {
        Join-Path $RepoRoot "target\release\zeroview.exe"
    } else {
        Join-Path $RepoRoot "target\$RustTarget\release\zeroview.exe"
    }
    if (-not $SkipBuild) {
        Write-Host "Building ZeroView v$Version ($RustTarget, release)..." -ForegroundColor Cyan
        $buildArgs = @("build", "--release", "-p", "zeroview-app")
        if (-not $IsNativeArch) { $buildArgs += @("--target", $RustTarget) }
        if ($Offline) { $buildArgs += "--offline" }
        & cargo @buildArgs
        if ($LASTEXITCODE -ne 0) { throw "Cargo release build failed" }
    }

    if (-not (Test-Path $BinaryPath)) {
        $AltBin = if ($IsNativeArch) {
            Join-Path $RepoRoot "target\$RustTarget\release\zeroview.exe"
        } else {
            Join-Path $RepoRoot "target\release\zeroview.exe"
        }
        if ($SkipBuild -and (Test-Path $AltBin)) {
            $BinaryPath = $AltBin
        } else {
            throw "Release binary not found at $BinaryPath"
        }
    }

    Sign-IfConfigured -FilePath $BinaryPath -SdkArch $SdkArch

    # 归档调试符号到独立的 dist/symbols 目录（不进入安装包、便携包与 SHA256SUMS）。
    if (-not $SkipSymbols) {
        $SymbolsDir = Join-Path $OutDir "symbols\windows-$Arch"
        if (Test-Path $SymbolsDir) { Remove-Item -Recurse -Force $SymbolsDir }
        New-Item -ItemType Directory -Force -Path $SymbolsDir | Out-Null
        Copy-Item -Force $BinaryPath (Join-Path $SymbolsDir "zeroview.exe")
        $PdbPath = Join-Path (Split-Path -Parent $BinaryPath) "zeroview.pdb"
        if (Test-Path $PdbPath) {
            Copy-Item -Force $PdbPath (Join-Path $SymbolsDir "zeroview.pdb")
            Write-Host "Archived Windows symbols: $SymbolsDir (zeroview.exe + zeroview.pdb)" -ForegroundColor DarkGray
        } else {
            Write-Warning "PDB not found at $PdbPath; archived only zeroview.exe (symbolication data missing)."
        }
    }

    # Stage portable directory
    $StageName = "ZeroView-$Version-windows-$Arch"
    $StageDir = Join-Path $RepoRoot "target\packaging-stage\$StageName"
    if (Test-Path $StageDir) { Remove-Item -Recurse -Force $StageDir }
    New-Item -ItemType Directory -Force -Path (Join-Path $StageDir "assets") | Out-Null

    Copy-Item -Force $BinaryPath (Join-Path $StageDir "zeroview.exe")
    Copy-Item -Force (Join-Path $RepoRoot "assets\icons\zeroview.ico") (Join-Path $StageDir "assets\zeroview.ico")
    Copy-Item -Force (Join-Path $RepoRoot "README.md") (Join-Path $StageDir "README.md")
    Copy-Item -Force (Join-Path $RepoRoot "ARCHITECTURE.md") (Join-Path $StageDir "ARCHITECTURE.md")
    [System.IO.File]::WriteAllText(
        (Join-Path $StageDir "install-meta.txt"),
        "name=ZeroView`nversion=$Version`narch=$Arch`nplatform=windows`n",
        [System.Text.UTF8Encoding]::new($false)
    )

    $ProducedFiles = @()

    # 1. Portable ZIP
    if ($WantZip) {
        $ZipOut = Join-Path $OutDir "ZeroView-$Version-windows-$Arch-portable.zip"
        Write-Host "Creating portable ZIP: $ZipOut" -ForegroundColor Green
        New-ZipArchiveDeterministic -SourceDir $StageDir -ZipPath $ZipOut
        $ProducedFiles += $ZipOut
    }

    # 2. Built-in Zero-Dependency Native GUI Setup (.exe)
    if ($WantNative) {
        $NativeOut = Join-Path $OutDir "ZeroView-$Version-windows-$Arch-setup.exe"
        Write-Host "Creating Native GUI Installer: $NativeOut" -ForegroundColor Green
        Build-NativeWindowsInstaller `
            -AppVersion $Version `
            -TargetArch $Arch `
            -SdkArch $SdkArch `
            -StageDir $StageDir `
            -OutputExePath $NativeOut `
            -RcExePath $RcExe
        Sign-IfConfigured -FilePath $NativeOut -SdkArch $SdkArch
        $ProducedFiles += $NativeOut
    }

    # 3. Inno Setup (.exe)
    if ($WantInno) {
        $Iscc = Find-InnoSetup
        if ($Iscc) {
            $InnoBase = if ($WantNative) {
                "ZeroView-$Version-windows-$Arch-inno-setup"
            } else {
                "ZeroView-$Version-windows-$Arch-setup"
            }
            $InnoOut = Join-Path $OutDir "$InnoBase.exe"
            $ArchMode = if ($Arch -eq "aarch64") { "arm64" } else { "x64compatible" }
            Write-Host "Creating Inno Setup Installer: $InnoOut" -ForegroundColor Green
            & $Iscc `
                "/DAppVersion=$Version" `
                "/DRepoRoot=$RepoRoot" `
                "/DBinaryPath=$BinaryPath" `
                "/DOutputDir=$OutDir" `
                "/DOutputBaseFilename=$InnoBase" `
                "/DArchAllowed=$ArchMode" `
                "/DArchInstall64=$ArchMode" `
                (Join-Path $RepoRoot "packaging\windows\zeroview.iss")
            if ($LASTEXITCODE -ne 0) { throw "Inno Setup (iscc.exe) failed" }
            Sign-IfConfigured -FilePath $InnoOut -SdkArch $SdkArch
            $ProducedFiles += $InnoOut
        } elseif ($RequireInno) {
            throw "Inno Setup (iscc.exe) requested but not found. Install Inno Setup 6 or omit '-Format inno' to use the built-in native installer."
        } else {
            Write-Host "Inno Setup (iscc.exe) not found — skipped optional Inno package (native Setup.exe already generated)." -ForegroundColor DarkGray
        }
    }

    # 4. WiX MSI (.msi)
    if ($WantMsi) {
        $WixExe = Find-Wix
        if ($WixExe) {
            $MsiOut = Join-Path $OutDir "ZeroView-$Version-windows-$Arch.msi"
            $WixArch = if ($Arch -eq "aarch64") { "arm64" } else { "x64" }
            # MSI Package Version 仅支持纯数字三元组，预发布后缀保留在安装包文件名中
            $MsiVersion = ($Version -split '[-+]')[0]
            Write-Host "Creating MSI Installer: $MsiOut" -ForegroundColor Green
            & $WixExe build `
                -arch $WixArch `
                -d "AppVersion=$MsiVersion" `
                -d "RepoRoot=$RepoRoot" `
                -d "BinaryPath=$BinaryPath" `
                -d "IconPath=$(Join-Path $RepoRoot 'assets\icons\zeroview.ico')" `
                -o $MsiOut `
                (Join-Path $RepoRoot "packaging\windows\zeroview.wxs")
            if ($LASTEXITCODE -ne 0) { throw "WiX (wix.exe) failed" }
            Sign-IfConfigured -FilePath $MsiOut -SdkArch $SdkArch
            $ProducedFiles += $MsiOut
        } elseif ($RequireMsi) {
            throw "WiX Toolset (wix.exe) requested but not found. Install via 'dotnet tool install --global wix'."
        } else {
            Write-Host "WiX Toolset (wix.exe) not found — skipped optional MSI package." -ForegroundColor DarkGray
        }
    }

    # Write SHA256SUMS
    if ($ProducedFiles.Count -gt 0) {
        $SumFile = Join-Path $OutDir "SHA256SUMS-windows-$Arch.txt"
        $Lines = foreach ($f in $ProducedFiles) {
            $hash = (Get-FileHash -Path $f -Algorithm SHA256).Hash.ToLowerInvariant()
            "$hash  $([System.IO.Path]::GetFileName($f))"
        }
        [System.IO.File]::WriteAllLines($SumFile, $Lines, [System.Text.UTF8Encoding]::new($false))

        Write-Host "`nPackaged Windows artifacts:" -ForegroundColor Cyan
        foreach ($f in $ProducedFiles) {
            $item = Get-Item $f
            $mb = [math]::Round($item.Length / 1MB, 2)
            Write-Host ("  - {0} ({1} MB)" -f $item.FullName, $mb)
        }
        Write-Host "  - $SumFile"
    }
} finally {
    Pop-Location
}
