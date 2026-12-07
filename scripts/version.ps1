<#
.SYNOPSIS
    ZeroView 统一版本管理脚本（Windows PowerShell 原生实现）。

.DESCRIPTION
    与 scripts/version.sh 保持完全一致的子命令与校验语义：
      - current                             输出当前工作区版本号（真源：Cargo.toml）
      - check [-ExpectTag vX.Y.Z]           校验 Cargo.toml / Cargo.lock / 打包模板 / CHANGELOG.md 版本一致
              [-AllowUnreleased]
      - bump <patch|minor|major|X.Y.Z[-pre]> 原子升级所有版本位点并滚转 CHANGELOG.md
              [-Date YYYY-MM-DD] [-DryRun] [-NoChangelog] [-NoLock] [-Commit] [-Tag]
      - notes [version]                     从 CHANGELOG.md 提取指定版本（默认当前版本）的发布说明

.EXAMPLE
    .\scripts\version.ps1 current
    .\scripts\version.ps1 check
    .\scripts\version.ps1 check -ExpectTag v0.2.0
    .\scripts\version.ps1 bump minor -DryRun
    .\scripts\version.ps1 bump patch -Commit -Tag
    .\scripts\version.ps1 notes 0.2.0
#>
[CmdletBinding()]
param(
    [Parameter(Position = 0)]
    [ValidateSet("current", "check", "bump", "notes", "help")]
    [string]$Command = "help",

    [Parameter(Position = 1)]
    [string]$Target = "",

    [string]$ExpectTag = "",
    [switch]$AllowUnreleased,
    [string]$Date = "",
    [switch]$DryRun,
    [switch]$NoChangelog,
    [switch]$NoLock,
    [switch]$Commit,
    [switch]$Tag
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$RepoRoot = if ($env:ZEROVIEW_REPO_ROOT) {
    $env:ZEROVIEW_REPO_ROOT
} else {
    (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
}

$CargoToml = Join-Path $RepoRoot "Cargo.toml"
$CargoLock = Join-Path $RepoRoot "Cargo.lock"
$InnoIss = Join-Path $RepoRoot "packaging\windows\zeroview.iss"
$NativeInstallerRs = Join-Path $RepoRoot "packaging\windows\native-installer\main.rs"
$ChangelogMd = Join-Path $RepoRoot "CHANGELOG.md"

$WorkspaceCrates = @(
    "zeroview-core",
    "zeroview-theme",
    "zeroview-workspace",
    "zeroview-export",
    "zeroview-app"
)

$Utf8NoBom = [System.Text.UTF8Encoding]::new($false)
$SemverPattern = '^([0-9]|[1-9][0-9]*)\.([0-9]|[1-9][0-9]*)\.([0-9]|[1-9][0-9]*)(-[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?$'

function Show-Usage {
    @"
ZeroView 版本管理工具（PowerShell）

用法：
  .\scripts\version.ps1 current
  .\scripts\version.ps1 check [-ExpectTag vX.Y.Z] [-AllowUnreleased]
  .\scripts\version.ps1 bump <patch|minor|major|X.Y.Z[-pre]> [-Date YYYY-MM-DD] [-DryRun] [-NoChangelog] [-NoLock] [-Commit] [-Tag]
  .\scripts\version.ps1 notes [version]
"@
}

function Read-WorkspaceVersion {
    $content = [System.IO.File]::ReadAllText($CargoToml, $Utf8NoBom)
    if ($content -match '(?ms)^\[workspace\.package\].*?^version\s*=\s*"([^"]+)"') {
        return $Matches[1]
    }
    throw "无法从 $CargoToml 读取 [workspace.package].version"
}

function Read-InnoVersion {
    $content = [System.IO.File]::ReadAllText($InnoIss, $Utf8NoBom)
    if ($content -match '(?m)^\s*#define\s+AppVersion\s+"([^"]+)"') {
        return $Matches[1]
    }
    return ""
}

function Read-NativeInstallerVersion {
    $content = [System.IO.File]::ReadAllText($NativeInstallerRs, $Utf8NoBom)
    if ($content -match '(?m)^const\s+DEFAULT_VERSION:\s*&str\s*=\s*"([^"]+)"') {
        return $Matches[1]
    }
    return ""
}

function Read-LockCrateVersion([string]$CrateName) {
    $content = [System.IO.File]::ReadAllText($CargoLock, $Utf8NoBom)
    $escaped = [regex]::Escape($CrateName)
    if ($content -match "(?ms)^\[\[package\]\]\r?\nname\s*=\s*`"$escaped`"\r?\nversion\s*=\s*`"([^`"]+)`"") {
        return $Matches[1]
    }
    return ""
}

function Test-ChangelogHeading([string]$Section) {
    if (-not (Test-Path $ChangelogMd)) { return $false }
    $content = [System.IO.File]::ReadAllText($ChangelogMd, $Utf8NoBom)
    $escaped = [regex]::Escape("## [$Section]")
    return ($content -match "(?m)^$escaped")
}

function Get-NextVersion([string]$Current, [string]$Spec) {
    $core = ($Current -split '-')[0]
    $parts = $core.Split('.')
    $major = [int]$parts[0]
    $minor = [int]$parts[1]
    $patch = [int]$parts[2]

    switch ($Spec) {
        "patch" { return "$major.$minor.$($patch + 1)" }
        "minor" { return "$major.$($minor + 1).0" }
        "major" { return "$($major + 1).0.0" }
        default {
            if ($Spec.StartsWith("v")) {
                throw "版本号 '$Spec' 不应包含 'v' 前缀，请直接传入 SemVer（例如 $($Spec.Substring(1))）。"
            }
            if ($Spec -notmatch $SemverPattern) {
                throw "非法 SemVer 版本号 '$Spec'（合法示例：0.2.0、1.0.0-rc.1）。"
            }
            return $Spec
        }
    }
}

function Update-CargoTomlVersion([string]$NewVer) {
    $content = [System.IO.File]::ReadAllText($CargoToml, $Utf8NoBom)
    $pattern = '(?ms)(^\[workspace\.package\].*?^version\s*=\s*")([^"]+)(")'
    if ($content -notmatch $pattern) {
        throw "未能定位 Cargo.toml 中的 [workspace.package].version"
    }
    $updated = [regex]::Replace($content, $pattern, "`${1}$NewVer`${3}", 1)
    [System.IO.File]::WriteAllText($CargoToml, $updated, $Utf8NoBom)
}

function Update-InnoVersion([string]$NewVer) {
    $content = [System.IO.File]::ReadAllText($InnoIss, $Utf8NoBom)
    $pattern = '(?m)(^\s*#define\s+AppVersion\s+")([^"]+)(")'
    if ($content -notmatch $pattern) {
        throw "未能定位 packaging/windows/zeroview.iss 中的 AppVersion"
    }
    $updated = [regex]::Replace($content, $pattern, "`${1}$NewVer`${3}", 1)
    [System.IO.File]::WriteAllText($InnoIss, $updated, $Utf8NoBom)
}

function Update-NativeInstallerVersion([string]$NewVer) {
    $content = [System.IO.File]::ReadAllText($NativeInstallerRs, $Utf8NoBom)
    $pattern = '(?m)(^const\s+DEFAULT_VERSION:\s*&str\s*=\s*")([^"]+)(")'
    if ($content -notmatch $pattern) {
        throw "未能定位 packaging/windows/native-installer/main.rs 中的 DEFAULT_VERSION"
    }
    $updated = [regex]::Replace($content, $pattern, "`${1}$NewVer`${3}", 1)
    [System.IO.File]::WriteAllText($NativeInstallerRs, $updated, $Utf8NoBom)
}

function Update-Changelog([string]$NewVer, [string]$ReleaseDate) {
    if (-not (Test-Path $ChangelogMd)) {
        $seed = @"
# 变更日志（Changelog）

本文件记录 ZeroView 的主要版本变更，格式遵循 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)，版本号遵循 [语义化版本 2.0.0](https://semver.org/lang/zh-CN/)。

## [Unreleased]

## [$NewVer] - $ReleaseDate

### 变更

- 待补充本次发布变更说明。
"@ + "`n"
        [System.IO.File]::WriteAllText($ChangelogMd, $seed, $Utf8NoBom)
        return
    }

    if (Test-ChangelogHeading $NewVer) {
        Write-Host "提示：CHANGELOG.md 已包含 [$NewVer] 节，保留现有条目。"
        return
    }
    if (-not (Test-ChangelogHeading "Unreleased")) {
        throw "CHANGELOG.md 缺少 '## [Unreleased]' 节，无法自动滚转。"
    }

    $content = [System.IO.File]::ReadAllText($ChangelogMd, $Utf8NoBom)
    $eol = if ($content.Contains("`r`n")) { "`r`n" } else { "`n" }
    $hasBody = $false
    if ($content -match '(?ms)^## \[Unreleased\]\r?\n(.*?)(?=^## \[|\z)') {
        if ($Matches[1].Trim().Length -gt 0) { $hasBody = $true }
    }

    $replacement = if ($hasBody) {
        "## [Unreleased]$eol$eol## [$NewVer] - $ReleaseDate"
    } else {
        "## [Unreleased]$eol$eol## [$NewVer] - $ReleaseDate$eol$eol### 变更$eol$eol- 待补充本次发布变更说明。"
    }
    $updated = [regex]::Replace($content, '(?m)^## \[Unreleased\]', $replacement, 1)
    [System.IO.File]::WriteAllText($ChangelogMd, $updated, $Utf8NoBom)
}

function Invoke-Check([string]$TagToExpect, [bool]$SkipCurrentInChangelog) {
    $errors = @()
    $wsVer = Read-WorkspaceVersion
    if ($wsVer -notmatch $SemverPattern) {
        $errors += "Cargo.toml 版本号 '$wsVer' 不符合 SemVer 规范"
    }

    if (-not (Test-Path $CargoLock)) {
        $errors += "缺少 Cargo.lock：$CargoLock"
    } else {
        foreach ($crate in $WorkspaceCrates) {
            $lockVer = Read-LockCrateVersion $crate
            if ($lockVer -ne $wsVer) {
                $errors += "Cargo.lock 中 $crate 版本为 '$lockVer'，与 Cargo.toml ($wsVer) 不一致"
            }
        }
    }

    if (Test-Path $InnoIss) {
        $innoVer = Read-InnoVersion
        if ($innoVer -ne $wsVer) {
            $errors += "packaging/windows/zeroview.iss 兜底版本为 '$innoVer'，与 Cargo.toml ($wsVer) 不一致"
        }
    }

    if (Test-Path $NativeInstallerRs) {
        $nativeVer = Read-NativeInstallerVersion
        if ($nativeVer -ne $wsVer) {
            $errors += "packaging/windows/native-installer/main.rs DEFAULT_VERSION 为 '$nativeVer'，与 Cargo.toml ($wsVer) 不一致"
        }
    }

    if (-not (Test-Path $ChangelogMd)) {
        $errors += "缺少 CHANGELOG.md"
    } else {
        if (-not (Test-ChangelogHeading "Unreleased")) {
            $errors += "CHANGELOG.md 缺少 '## [Unreleased]' 预留节"
        }
        if (-not $SkipCurrentInChangelog -and -not (Test-ChangelogHeading $wsVer)) {
            $errors += "CHANGELOG.md 缺少当前版本 '## [$wsVer]' 变更记录"
        }
    }

    if ($TagToExpect) {
        $expected = "v$wsVer"
        if ($TagToExpect -ne $expected) {
            $errors += "发布标签 '$TagToExpect' 与 Cargo.toml 版本 '$wsVer'（期望 '$expected'）不一致"
        }
    }

    if ($errors.Count -gt 0) {
        foreach ($err in $errors) {
            [Console]::Error.WriteLine("✗ $err")
        }
        [Console]::Error.WriteLine("版本一致性校验失败：共发现 $($errors.Count) 处不一致。")
        exit 1
    }

    Write-Output "✓ 版本一致性校验通过：v${wsVer}（Cargo.toml / Cargo.lock / 打包模板 / CHANGELOG.md 全部同步）"
}

function Invoke-Notes([string]$VersionArg) {
    $ver = if ($VersionArg) { $VersionArg.TrimStart('v') } else { Read-WorkspaceVersion }
    if (-not (Test-Path $ChangelogMd)) {
        throw "未找到 $ChangelogMd"
    }
    $content = [System.IO.File]::ReadAllText($ChangelogMd, $Utf8NoBom)
    $escaped = [regex]::Escape("## [$ver]")
    if ($content -match "(?ms)^$escaped[^\r\n]*\r?\n(.*?)(?=^## \[|\z)") {
        $body = $Matches[1].Trim()
        if ($body.Length -gt 0) {
            Write-Output $body
            return
        }
    }
    throw "在 CHANGELOG.md 中未找到非空的 [$ver] 发布说明。"
}

switch ($Command) {
    "help" {
        Show-Usage
    }
    "current" {
        Write-Output (Read-WorkspaceVersion)
    }
    "check" {
        Invoke-Check -TagToExpect $ExpectTag -SkipCurrentInChangelog $AllowUnreleased.IsPresent
    }
    "notes" {
        Invoke-Notes -VersionArg $Target
    }
    "bump" {
        if (-not $Target) {
            throw "bump 需要指定目标版本（patch | minor | major | X.Y.Z[-pre]）。"
        }
        $releaseDate = if ($Date) { $Date } else { (Get-Date).ToString("yyyy-MM-dd") }
        if ($releaseDate -notmatch '^\d{4}-\d{2}-\d{2}$') {
            throw "-Date 必须符合 YYYY-MM-DD 格式，收到 '$releaseDate'。"
        }

        $currentVer = Read-WorkspaceVersion
        $nextVer = Get-NextVersion -Current $currentVer -Spec $Target
        if ($nextVer -eq $currentVer) {
            throw "目标版本 '$nextVer' 与当前版本相同，无需升级。"
        }

        if (($Commit -or $Tag) -and -not $DryRun) {
            $dirty = (& git -C $RepoRoot status --porcelain)
            if ($dirty) {
                throw "使用 -Commit / -Tag 前工作区必须保持干净，请先提交或暂存其他修改。"
            }
            if ($Tag) {
                & git -C $RepoRoot rev-parse -q --verify "refs/tags/v$nextVer" *> $null
                if ($LASTEXITCODE -eq 0) {
                    throw "Git 标签 'v$nextVer' 已存在。"
                }
            }
        }

        Write-Host "ZeroView 版本升级：${currentVer} -> ${nextVer}（日期：${releaseDate}）"
        if ($DryRun) {
            Write-Host "[dry-run] 将更新 Cargo.toml / Cargo.lock / 打包模板 / CHANGELOG.md"
            return
        }

        Update-CargoTomlVersion $nextVer
        if (Test-Path $InnoIss) { Update-InnoVersion $nextVer }
        if (Test-Path $NativeInstallerRs) { Update-NativeInstallerVersion $nextVer }

        if (-not $NoLock) {
            Write-Host "正在同步 Cargo.lock..."
            Push-Location $RepoRoot
            try {
                & cargo metadata --format-version 1 --offline *> $null
                if ($LASTEXITCODE -ne 0) {
                    & cargo metadata --format-version 1 *> $null
                    if ($LASTEXITCODE -ne 0) { throw "cargo metadata 刷新 Cargo.lock 失败" }
                }
            } finally {
                Pop-Location
            }
        }

        if (-not $NoChangelog) {
            Update-Changelog -NewVer $nextVer -ReleaseDate $releaseDate
        }

        Invoke-Check -TagToExpect "" -SkipCurrentInChangelog $NoChangelog.IsPresent

        if ($Commit) {
            $files = @("Cargo.toml", "Cargo.lock")
            if (Test-Path $InnoIss) { $files += "packaging/windows/zeroview.iss" }
            if (Test-Path $NativeInstallerRs) { $files += "packaging/windows/native-installer/main.rs" }
            if (-not $NoChangelog -and (Test-Path $ChangelogMd)) { $files += "CHANGELOG.md" }
            & git -C $RepoRoot add @files
            & git -C $RepoRoot commit -m "chore(release): 发布 v$nextVer"
        }

        if ($Tag) {
            & git -C $RepoRoot tag -a "v$nextVer" -m "Release v$nextVer"
            Write-Host "✓ 已创建附注标签：v${nextVer}（推送发布可执行：git push origin main v${nextVer}）"
        }
    }
}
