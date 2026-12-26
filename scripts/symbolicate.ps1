<#
.SYNOPSIS
    将 ZeroView 崩溃日志（crash.log）中的堆栈地址本地符号化为源码位置（Windows）。

.DESCRIPTION
    纯本地离线符号化脚本：读取 crash.log 中每个崩溃报告块的 ImageBase 与 Backtrace 地址，
    结合同版本的 zeroview.exe + zeroview.pdb（默认位于 dist\symbols\windows-<arch>\），
    调用本机 llvm-symbolizer 解析出函数名与源码行号。脚本不会联网，也不会上传日志或符号文件。

.PARAMETER CrashLog
    崩溃日志路径。默认优先使用 ZEROVIEW_CRASH_LOG，
    否则使用 %LOCALAPPDATA%\ZeroView\ZeroView\data\logs\crash.log。

.PARAMETER Exe
    与崩溃版本一致的 zeroview.exe。默认自动选择 dist\symbols\windows-*\zeroview.exe
    或 target\release\zeroview.exe 中最新修改的文件。

.PARAMETER Pdb
    对应的 zeroview.pdb，默认与 Exe 同目录同名。

.PARAMETER Symbolizer
    llvm-symbolizer.exe 路径；默认自动搜索 PATH、rustup 工具链与常见 LLVM 安装目录。

.EXAMPLE
    .\scripts\symbolicate.ps1

.EXAMPLE
    .\scripts\symbolicate.ps1 -CrashLog "C:\logs\crash.log" -Exe "dist\symbols\windows-x86_64\zeroview.exe"
#>
[CmdletBinding()]
param(
    [string]$CrashLog = "",

    [string]$Exe = "",

    [string]$Pdb = "",

    [string]$Symbolizer = "",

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

function Resolve-CrashLogPath {
    param([string]$Requested)
    if ($Requested) {
        if (Test-Path -LiteralPath $Requested) {
            return (Resolve-Path -LiteralPath $Requested).Path
        }
        throw "Crash log not found: $Requested"
    }
    $candidates = @()
    if ($env:ZEROVIEW_CRASH_LOG) { $candidates += $env:ZEROVIEW_CRASH_LOG }
    if ($env:LOCALAPPDATA) {
        $candidates += (Join-Path $env:LOCALAPPDATA "ZeroView\ZeroView\data\logs\crash.log")
        $candidates += (Join-Path $env:LOCALAPPDATA "ZeroView\ZeroView\data\logs\crash.prev.log")
    }
    foreach ($candidate in $candidates) {
        if ($candidate -and (Test-Path -LiteralPath $candidate)) {
            return (Resolve-Path -LiteralPath $candidate).Path
        }
    }
    throw "未找到崩溃日志，请用 -CrashLog 指定路径。已尝试: $($candidates -join '; ')"
}

function Resolve-ExePath {
    param([string]$Requested)
    if ($Requested) {
        if (Test-Path -LiteralPath $Requested) {
            return (Resolve-Path -LiteralPath $Requested).Path
        }
        throw "Executable not found: $Requested"
    }
    $candidates = @()
    $symbolsRoot = Join-Path $RepoRoot "dist\symbols"
    if (Test-Path -LiteralPath $symbolsRoot) {
        $symbolsDirs = Get-ChildItem -Path (Join-Path $symbolsRoot "windows-*") -Directory -ErrorAction SilentlyContinue
        foreach ($dir in $symbolsDirs) {
            $exeCandidate = Join-Path $dir.FullName "zeroview.exe"
            if (Test-Path -LiteralPath $exeCandidate) {
                $candidates += (Get-Item -LiteralPath $exeCandidate)
            }
        }
        $candidates = @($candidates | Sort-Object LastWriteTime -Descending | ForEach-Object { $_.FullName })
    }
    $candidates += (Join-Path $RepoRoot "target\release\zeroview.exe")
    foreach ($candidate in $candidates) {
        if ($candidate -and (Test-Path -LiteralPath $candidate)) {
            return $candidate
        }
    }
    throw "未找到 zeroview.exe，请用 -Exe 指定与崩溃版本一致的符号归档二进制（dist\symbols\windows-*）。"
}

function Resolve-SymbolizerPath {
    param([string]$Requested)
    if ($Requested) {
        if (Test-Path -LiteralPath $Requested) {
            return (Resolve-Path -LiteralPath $Requested).Path
        }
        $cmd = Get-Command $Requested -ErrorAction SilentlyContinue
        if ($cmd) { return $cmd.Source }
        throw "Symbolizer not found: $Requested"
    }

    $cmd = Get-Command "llvm-symbolizer.exe" -ErrorAction SilentlyContinue
    if (-not $cmd) { $cmd = Get-Command "llvm-symbolizer" -ErrorAction SilentlyContinue }
    if ($cmd) { return $cmd.Source }

    $candidates = @()
    $rustc = Get-Command "rustc.exe" -ErrorAction SilentlyContinue
    if (-not $rustc) { $rustc = Get-Command "rustc" -ErrorAction SilentlyContinue }
    if ($rustc) {
        try {
            $sysroot = (& $rustc.Source --print sysroot 2>$null | Select-Object -First 1)
            $hostLine = (& $rustc.Source -vV 2>$null | Select-String '^host:' | Select-Object -First 1)
            if ($sysroot -and $hostLine) {
                $triple = $hostLine.ToString().Substring(5).Trim()
                $candidates += (Join-Path $sysroot "lib\rustlib\$triple\bin\llvm-symbolizer.exe")
            }
        } catch { }
    }
    if ($env:USERPROFILE) {
        $rustupRoot = Join-Path $env:USERPROFILE ".rustup\toolchains"
        if (Test-Path -LiteralPath $rustupRoot) {
            $toolchains = Get-ChildItem -Path $rustupRoot -Directory -ErrorAction SilentlyContinue
            foreach ($tc in $toolchains) {
                $rustlib = Join-Path $tc.FullName "lib\rustlib"
                if (-not (Test-Path -LiteralPath $rustlib)) { continue }
                $targets = Get-ChildItem -Path $rustlib -Directory -ErrorAction SilentlyContinue
                foreach ($target in $targets) {
                    $candidates += (Join-Path $target.FullName "bin\llvm-symbolizer.exe")
                }
            }
        }
    }
    $candidates += @(
        "C:\Program Files\LLVM\bin\llvm-symbolizer.exe",
        "D:\Program Files\LLVM\bin\llvm-symbolizer.exe",
        "C:\Program Files (x86)\LLVM\bin\llvm-symbolizer.exe"
    )
    foreach ($candidate in $candidates) {
        if ($candidate -and (Test-Path -LiteralPath $candidate)) {
            return $candidate
        }
    }
    return $null
}

function Get-PePreferredImageBase {
    param([string]$ExePath)
    try {
        $stream = [System.IO.File]::Open(
            $ExePath,
            [System.IO.FileMode]::Open,
            [System.IO.FileAccess]::Read,
            [System.IO.FileShare]::ReadWrite
        )
        try {
            $buffer = New-Object byte[] 8192
            $read = $stream.Read($buffer, 0, $buffer.Length)
        } finally {
            $stream.Dispose()
        }
        if ($read -lt 0x40) { return $null }
        $peOffset = [System.BitConverter]::ToInt32($buffer, 0x3C)
        if ($peOffset -le 0 -or ($peOffset + 0x40) -gt $read) { return $null }
        if ($buffer[$peOffset] -ne 0x50 -or $buffer[$peOffset + 1] -ne 0x45) { return $null }
        $optHeader = $peOffset + 24
        if (($optHeader + 32) -gt $read) { return $null }
        $magic = [System.BitConverter]::ToUInt16($buffer, $optHeader)
        if ($magic -eq 0x20B) {
            # PE32+: ImageBase 位于 OptionalHeader + 24（8 字节）
            return [System.BitConverter]::ToUInt64($buffer, $optHeader + 24)
        }
        if ($magic -eq 0x10B) {
            # PE32: ImageBase 位于 OptionalHeader + 28（4 字节）
            return [uint64][System.BitConverter]::ToUInt32($buffer, $optHeader + 28)
        }
    } catch { }
    return $null
}

function Test-SymbolizedOutput {
    param([string[]]$Lines)
    foreach ($line in $Lines) {
        $trimmed = $line.Trim()
        if (-not $trimmed) { continue }
        if ($trimmed.StartsWith("??")) { continue }
        if ($trimmed -match '^0x[0-9a-fA-F]+$') { continue }
        return $true
    }
    return $false
}

function Get-CandidateAddress {
    param(
        [uint64]$Address,
        [uint64]$Base,
        [uint64]$PreferredBase,
        [string]$Mode
    )
    switch ($Mode) {
        "rva" {
            if ($Base -ne [uint64]0 -and $Address -ge $Base) { return ($Address - $Base) }
            return $Address
        }
        "va" {
            if ($Base -ne [uint64]0 -and $Address -ge $Base) {
                return ($PreferredBase + ($Address - $Base))
            }
            return ($PreferredBase + $Address)
        }
        default { return $Address }
    }
}

function Format-HexAddress {
    param([uint64]$Value)
    return ("0x{0:x}" -f $Value)
}

function Invoke-Symbolizer {
    param(
        [string]$Path,
        [string]$ExePath,
        [string]$Hex
    )
    # 外部符号化器可能向 stderr 输出警告；在 Stop 模式下会变成终止性 NativeCommandError，
    # 这里局部降级为 Continue 并丢弃 stderr，只保留 stdout 的有效解析结果。
    $prev = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        $lines = @(& $Path "--obj=$ExePath" "--demangle" "--inlines" $Hex 2>$null)
    } catch {
        $lines = @()
    } finally {
        $ErrorActionPreference = $prev
    }
    return ,$lines
}

$crashPath = Resolve-CrashLogPath -Requested $CrashLog
$exePath = Resolve-ExePath -Requested $Exe
if (-not $Pdb) {
    $Pdb = [System.IO.Path]::ChangeExtension($exePath, ".pdb")
}
$pdbExists = Test-Path -LiteralPath $Pdb
$raw = [System.IO.File]::ReadAllText($crashPath, [System.Text.Encoding]::UTF8)
$symbolizerPath = Resolve-SymbolizerPath -Requested $Symbolizer
$preferredBase = Get-PePreferredImageBase -ExePath $exePath

Write-Host ("崩溃日志  : {0}" -f $crashPath)
Write-Host ("符号二进制: {0}" -f $exePath)
if ($pdbExists) {
    Write-Host ("PDB       : {0}" -f $Pdb)
} else {
    Write-Host ("PDB       : <未找到: {0}>" -f $Pdb)
}
if ($symbolizerPath) {
    Write-Host ("符号化工具: {0}" -f $symbolizerPath)
} else {
    Write-Host "符号化工具: <未找到 llvm-symbolizer>"
}
Write-Host "（仅在本机离线解析，不上传任何日志或符号文件）"
Write-Host ""

$blocks = @([regex]::Split($raw, "(?m)^=+\s*$") | Where-Object { $_.Trim().Length -gt 0 })
if ($blocks.Count -eq 0) {
    throw "Crash log 中没有可解析的崩溃报告: $crashPath"
}

$reportIndex = 0
foreach ($block in $blocks) {
    $reportIndex++
    $meta = @{}
    foreach ($line in ($block -split "`r?`n")) {
        if ($line -match '^(Time|App|Session|Thread|Location|Message):\s*(.*)$') {
            $meta[$Matches[1]] = $Matches[2].TrimEnd()
        }
    }

    $baseValue = [uint64]0
    $imageBaseDisplay = "unknown"
    $baseMatch = [regex]::Match($block, '(?m)^ImageBase:\s*(0x[0-9a-fA-F]+)\s*$')
    if ($baseMatch.Success) {
        $imageBaseDisplay = $baseMatch.Groups[1].Value
        $baseValue = [Convert]::ToUInt64($imageBaseDisplay.Substring(2), 16)
    }

    $btMatch = [regex]::Match($block, '(?ms)^Backtrace:[ \t]*\r?\n(.*?)(?=^Recent breadcrumbs|\Z)')
    $btText = ""
    if ($btMatch.Success) {
        $btText = $btMatch.Groups[1].Value
    }

    $addresses = New-Object System.Collections.Generic.List[string]
    $seen = @{}
    foreach ($m in [regex]::Matches($btText, '0x[0-9a-fA-F]{6,16}')) {
        $key = $m.Value.ToLowerInvariant()
        if (-not $seen.ContainsKey($key)) {
            $seen[$key] = $true
            [void]$addresses.Add($m.Value)
        }
    }

    Write-Host ("=== Crash report #{0} ===" -f $reportIndex)
    foreach ($key in @("Time", "App", "Session", "Thread", "Location", "Message")) {
        if ($meta.ContainsKey($key)) {
            Write-Host ("  {0}: {1}" -f $key, $meta[$key])
        }
    }
    Write-Host ("  ImageBase: {0}" -f $imageBaseDisplay)

    if ($addresses.Count -eq 0) {
        if ($btText -match '\bat\s+\S+:\d+') {
            Write-Host "  堆栈已包含源码位置，无需符号化。"
        } else {
            Write-Host "  未在 Backtrace 中发现裸地址。"
        }
        Write-Host ""
        continue
    }

    if (-not $symbolizerPath) {
        foreach ($addr in $addresses) {
            $abs = [Convert]::ToUInt64($addr.Substring(2), 16)
            if ($baseValue -ne [uint64]0 -and $abs -ge $baseValue) {
                Write-Host ("  {0} -> RVA 0x{1:x}" -f $addr, ($abs - $baseValue))
            } else {
                Write-Host ("  {0}" -f $addr)
            }
        }
        Write-Host "  未找到 llvm-symbolizer，无法自动解析源码位置。请通过官方 rustup 组件安装："
        Write-Host "    rustup component add llvm-tools-preview"
        Write-Host "  安装后重新运行，或使用 -Symbolizer 指定 llvm-symbolizer.exe 路径。"
        Write-Host ""
        continue
    }

    if (-not $pdbExists) {
        Write-Warning "未找到 PDB ($Pdb)；没有 PDB 时符号化通常只能得到 ??。请使用与崩溃版本一致的 dist\symbols\windows-* 归档。"
    }

    $preferred = [uint64]0x140000000
    if ($preferredBase) {
        $preferred = [uint64]$preferredBase
    }

    # 地址约定探测：rva（PE 模块相对地址）→ va（首选基址 + RVA）→ raw（原样）。
    $modes = New-Object System.Collections.Generic.List[string]
    if ($baseValue -ne [uint64]0) {
        [void]$modes.Add("rva")
        [void]$modes.Add("va")
    }
    [void]$modes.Add("raw")

    $probeAddr = [Convert]::ToUInt64($addresses[0].Substring(2), 16)
    $chosenMode = ""
    $probeOutput = @()
    foreach ($mode in $modes) {
        $probeValue = Get-CandidateAddress -Address $probeAddr -Base $baseValue -PreferredBase $preferred -Mode $mode
        $probeHex = Format-HexAddress $probeValue
        $out = @(Invoke-Symbolizer -Path $symbolizerPath -ExePath $exePath -Hex $probeHex)
        if (Test-SymbolizedOutput -Lines $out) {
            $chosenMode = $mode
            $probeOutput = $out
            break
        }
    }
    $probeFailed = $false
    if (-not $chosenMode) {
        $probeFailed = $true
        if ($baseValue -ne [uint64]0) { $chosenMode = "rva" } else { $chosenMode = "raw" }
        $probeValue = Get-CandidateAddress -Address $probeAddr -Base $baseValue -PreferredBase $preferred -Mode $chosenMode
        $probeOutput = @(Invoke-Symbolizer -Path $symbolizerPath -ExePath $exePath -Hex (Format-HexAddress $probeValue))
    }

    $index = 0
    foreach ($addr in $addresses) {
        $index++
        $abs = [Convert]::ToUInt64($addr.Substring(2), 16)
        $value = Get-CandidateAddress -Address $abs -Base $baseValue -PreferredBase $preferred -Mode $chosenMode
        $hex = Format-HexAddress $value
        if ($baseValue -ne [uint64]0 -and $abs -ge $baseValue) {
            Write-Host ("  [{0}] {1} (RVA 0x{2:x})" -f $index, $addr, ($abs - $baseValue))
        } else {
            Write-Host ("  [{0}] {1}" -f $index, $addr)
        }
        if ($index -eq 1 -and $probeOutput.Count -gt 0) {
            $out = $probeOutput
        } else {
            $out = @(Invoke-Symbolizer -Path $symbolizerPath -ExePath $exePath -Hex $hex)
        }
        if ($out.Count -eq 0) {
            Write-Host "      <无输出>"
        } else {
            foreach ($outLine in $out) {
                Write-Host ("      {0}" -f $outLine)
            }
        }
    }
    if ($probeFailed) {
        Write-Warning "未能把首个地址解析为有效符号；请确认 -Exe/-Pdb 与崩溃日志对应的构建版本一致。"
    }
    Write-Host ""
}

Write-Host "符号化完成。"
