#!/usr/bin/env bash
# 本地离线符号化脚本：解析 ZeroView crash.log 中的 ImageBase 与堆栈地址，
# 结合与崩溃版本一致的符号归档（dist/symbols/<os>-<arch>/）解析函数名与源码位置。
# 脚本不会联网，也不会上传任何日志或符号文件。
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

CRASH_LOG=""
BIN_PATH=""
DSYM_PATH=""
SYMBOLIZER_ARG=""
ARCH=""

usage() {
    cat <<'EOF'
ZeroView 崩溃日志本地符号化脚本（Linux / macOS）

Usage:
  ./scripts/symbolicate.sh [options]

Options:
  --crash-log <path>    崩溃日志路径（默认自动探测 app 日志目录）
  --bin <path>          与崩溃版本一致的可执行文件（默认 dist/symbols/<os>-<arch>/zeroview）
  --dsym <path>         macOS dSYM 目录或 DWARF 文件（默认 dist/symbols/macos-*/ZeroView.dSYM）
  --symbolizer <path>   指定 llvm-symbolizer / addr2line / atos
  --arch <arch>         目标架构（默认 uname -m）
  -h, --help            显示帮助

说明:
  - Linux 优先使用 llvm-symbolizer，其次 addr2line；
  - macOS 默认使用系统自带 atos；
  - 如果缺少符号化工具，可通过官方 rustup 组件安装：rustup component add llvm-tools-preview
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --crash-log)
            CRASH_LOG="${2:-}"
            shift 2
            ;;
        --bin)
            BIN_PATH="${2:-}"
            shift 2
            ;;
        --dsym)
            DSYM_PATH="${2:-}"
            shift 2
            ;;
        --symbolizer)
            SYMBOLIZER_ARG="${2:-}"
            shift 2
            ;;
        --arch)
            ARCH="${2:-}"
            shift 2
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            echo "Unknown option: $1" >&2
            usage >&2
            exit 1
            ;;
    esac
done

UNAME_S="$(uname -s)"
case "$UNAME_S" in
    Darwin) OS="macos" ;;
    Linux)  OS="linux" ;;
    *)
        echo "Unsupported OS: $UNAME_S" >&2
        exit 1
        ;;
esac

if [[ -z "$ARCH" ]]; then
    case "$(uname -m)" in
        arm64|aarch64) ARCH="aarch64" ;;
        x86_64|amd64)  ARCH="x86_64" ;;
        *)             ARCH="$(uname -m)" ;;
    esac
fi

resolve_crash_log() {
    if [[ -n "$CRASH_LOG" ]]; then
        if [[ -f "$CRASH_LOG" ]]; then
            printf '%s' "$CRASH_LOG"
            return
        fi
        echo "Crash log not found: $CRASH_LOG" >&2
        exit 1
    fi
    local candidates=()
    if [[ -n "${ZEROVIEW_CRASH_LOG:-}" ]]; then
        candidates+=("$ZEROVIEW_CRASH_LOG")
    fi
    if [[ "$OS" == "macos" ]]; then
        candidates+=("$HOME/Library/Application Support/io.ZeroView.ZeroView/logs/crash.log")
        candidates+=("$HOME/Library/Application Support/io.ZeroView.ZeroView/logs/crash.prev.log")
    else
        candidates+=("${XDG_DATA_HOME:-$HOME/.local/share}/zeroview/logs/crash.log")
        candidates+=("${XDG_DATA_HOME:-$HOME/.local/share}/zeroview/logs/crash.prev.log")
        candidates+=("${XDG_DATA_HOME:-$HOME/.local/share}/ZeroView/logs/crash.log")
    fi
    candidates+=("$REPO_ROOT/.zeroview/logs/crash.log")
    local c
    for c in ${candidates[@]+"${candidates[@]}"}; do
        if [[ -f "$c" ]]; then
            printf '%s' "$c"
            return
        fi
    done
    echo "未找到崩溃日志，请用 --crash-log 指定路径。" >&2
    exit 1
}

resolve_bin() {
    if [[ -n "$BIN_PATH" ]]; then
        if [[ -f "$BIN_PATH" ]]; then
            printf '%s' "$BIN_PATH"
            return
        fi
        echo "Binary not found: $BIN_PATH" >&2
        exit 1
    fi
    local candidates=()
    if [[ "$OS" == "macos" ]]; then
        candidates+=("$REPO_ROOT/dist/symbols/macos-universal/zeroview")
    fi
    candidates+=("$REPO_ROOT/dist/symbols/$OS-$ARCH/zeroview")
    candidates+=("$REPO_ROOT/target/release/zeroview")
    local host_triple
    host_triple="$(rustc -vV 2>/dev/null | sed -n 's/^host: //p' || true)"
    if [[ -n "$host_triple" ]]; then
        candidates+=("$REPO_ROOT/target/$host_triple/release/zeroview")
    fi
    local c
    for c in ${candidates[@]+"${candidates[@]}"}; do
        if [[ -f "$c" ]]; then
            printf '%s' "$c"
            return
        fi
    done
    echo "未找到 zeroview 可执行文件，请用 --bin 指定与崩溃版本一致的符号归档（dist/symbols/$OS-$ARCH/zeroview）。" >&2
    exit 1
}

resolve_dsym_dwarf() {
    local candidate="$DSYM_PATH"
    if [[ -z "$candidate" && "$OS" == "macos" ]]; then
        local d
        for d in "$REPO_ROOT/dist/symbols/macos-$ARCH/ZeroView.dSYM" "$REPO_ROOT/dist/symbols/macos-universal/ZeroView.dSYM"; do
            if [[ -e "$d" ]]; then
                candidate="$d"
                break
            fi
        done
    fi
    if [[ -n "$candidate" && -e "$candidate" ]]; then
        if [[ -d "$candidate" ]]; then
            local dwarf
            dwarf="$(find "$candidate" -type f -path "*/Contents/Resources/DWARF/*" 2>/dev/null | head -n 1 || true)"
            if [[ -n "$dwarf" ]]; then
                printf '%s' "$dwarf"
                return
            fi
        elif [[ -f "$candidate" ]]; then
            printf '%s' "$candidate"
            return
        fi
    fi
}

resolve_symbolizer() {
    if [[ -n "$SYMBOLIZER_ARG" ]]; then
        if [[ -x "$SYMBOLIZER_ARG" ]]; then
            printf '%s' "$SYMBOLIZER_ARG"
            return
        fi
        if command -v "$SYMBOLIZER_ARG" >/dev/null 2>&1; then
            command -v "$SYMBOLIZER_ARG"
            return
        fi
        echo "Symbolizer not found: $SYMBOLIZER_ARG" >&2
        exit 1
    fi
    if command -v llvm-symbolizer >/dev/null 2>&1; then
        command -v llvm-symbolizer
        return
    fi
    if command -v rustc >/dev/null 2>&1; then
        local sysroot host
        sysroot="$(rustc --print sysroot 2>/dev/null || true)"
        host="$(rustc -vV 2>/dev/null | sed -n 's/^host: //p' || true)"
        if [[ -n "$sysroot" && -n "$host" && -x "$sysroot/lib/rustlib/$host/bin/llvm-symbolizer" ]]; then
            printf '%s' "$sysroot/lib/rustlib/$host/bin/llvm-symbolizer"
            return
        fi
    fi
    if [[ "$OS" == "linux" ]] && command -v addr2line >/dev/null 2>&1; then
        command -v addr2line
        return
    fi
}

CRASH_LOG_PATH="$(resolve_crash_log)"
BIN_PATH="$(resolve_bin)"
DSYM_DWARF="$(resolve_dsym_dwarf || true)"
ATOS_OBJ="$BIN_PATH"
if [[ -n "$DSYM_DWARF" ]]; then
    ATOS_OBJ="$DSYM_DWARF"
fi

ATOS_BIN=""
SYMBOLIZER_BIN=""
if [[ "$OS" == "macos" && -z "$SYMBOLIZER_ARG" ]] && command -v atos >/dev/null 2>&1; then
    ATOS_BIN="$(command -v atos)"
elif [[ "$OS" == "macos" && -n "$SYMBOLIZER_ARG" && "$(basename "$SYMBOLIZER_ARG")" == "atos" ]] && command -v atos >/dev/null 2>&1; then
    ATOS_BIN="$(command -v atos)"
else
    SYMBOLIZER_BIN="$(resolve_symbolizer || true)"
fi

TOOL_KIND=""
TOOL_PATH=""
if [[ -n "$ATOS_BIN" ]]; then
    TOOL_KIND="atos"
    TOOL_PATH="$ATOS_BIN"
elif [[ -n "$SYMBOLIZER_BIN" ]]; then
    TOOL_PATH="$SYMBOLIZER_BIN"
    if [[ "$(basename "$SYMBOLIZER_BIN")" == "addr2line" ]]; then
        TOOL_KIND="addr2line"
    else
        TOOL_KIND="llvm"
    fi
fi

ATOS_ARCH="$ARCH"
if [[ "$ATOS_ARCH" == "aarch64" ]]; then
    ATOS_ARCH="arm64"
fi

echo "崩溃日志  : $CRASH_LOG_PATH"
echo "符号二进制: $BIN_PATH"
if [[ "$OS" == "macos" ]]; then
    if [[ -n "$DSYM_DWARF" ]]; then
        echo "dSYM      : $DSYM_DWARF"
    else
        echo "dSYM      : <未找到，使用未剥离二进制>"
    fi
fi
if [[ -n "$TOOL_PATH" ]]; then
    echo "符号化工具: $TOOL_PATH ($TOOL_KIND)"
else
    echo "符号化工具: <未找到 llvm-symbolizer / addr2line / atos>"
fi
echo "（仅在本机离线解析，不上传任何日志或符号文件）"
echo ""

has_symbol_output() {
    local out="$1"
    [[ -n "$out" ]] || return 1
    local line trimmed
    while IFS= read -r line; do
        trimmed="${line#"${line%%[![:space:]]*}"}"
        [[ -z "$trimmed" ]] && continue
        if [[ "$trimmed" == "??" || "$trimmed" == "??:"* ]]; then
            continue
        fi
        if [[ "$trimmed" =~ ^0x[0-9a-fA-F]+$ ]]; then
            continue
        fi
        return 0
    done <<< "$out"
    return 1
}

transform_addr() {
    local abs="$1"
    local base="$2"
    local mode="$3"
    if [[ "$mode" == "rva" && -n "$base" ]] && (( abs >= base )); then
        printf '0x%x' "$(( abs - base ))"
    else
        printf '0x%x' "$abs"
    fi
}

symbolize_value() {
    local value="$1"
    local base="${2:-}"
    case "$TOOL_KIND" in
        llvm)
            "$TOOL_PATH" "--obj=$BIN_PATH" --demangle --inlines "$value" 2>/dev/null || true
            ;;
        addr2line)
            "$TOOL_PATH" -f -C -i -e "$BIN_PATH" "$value" 2>/dev/null || true
            ;;
        atos)
            "$TOOL_PATH" -o "$ATOS_OBJ" -arch "$ATOS_ARCH" -l "$base" "$value" 2>/dev/null || true
            ;;
    esac
}

REPORT_COUNT=0
ADDR_INDEX=0
BASE=""
HAS_ADDRS=0
HAS_SRC_FLAG=0
MODE=""
MODE_CHOSEN=0
PROBE_OUT=""
WARNED_UNRESOLVED=0
GUIDANCE_SHOWN=0

print_addr_mapping() {
    local addr="$1"
    if [[ -n "$BASE" ]] && (( addr >= BASE )); then
        printf '  %s -> RVA 0x%x\n' "$addr" "$(( addr - BASE ))"
    else
        printf '  %s\n' "$addr"
    fi
}

handle_address() {
    local addr="$1"
    local out candidate mode value rva_hex

    if [[ -z "$TOOL_PATH" ]]; then
        print_addr_mapping "$addr"
        return
    fi

    if [[ "$TOOL_KIND" == "atos" ]]; then
        if [[ -z "$BASE" ]]; then
            echo "  ${addr}"
            echo "      <缺少 ImageBase，无法使用 atos 符号化>"
            return
        fi
        out="$(symbolize_value "$addr" "$BASE")"
        echo "  [${ADDR_INDEX}] ${addr}"
        if [[ -n "$out" ]]; then
            printf '%s\n' "$out" | sed 's/^/      /'
        else
            echo "      <无输出>"
        fi
        if ! has_symbol_output "$out" && [[ "$WARNED_UNRESOLVED" -eq 0 ]]; then
            WARNED_UNRESOLVED=1
            echo "  [警告] atos 未能解析符号；请确认 --bin/--dsym 与崩溃日志对应同一构建版本。" >&2
        fi
        return
    fi

    if [[ "$MODE_CHOSEN" -eq 0 ]]; then
        MODE_CHOSEN=1
        for mode in rva raw; do
            if [[ "$mode" == "rva" && -z "$BASE" ]]; then
                continue
            fi
            candidate="$(transform_addr "$addr" "$BASE" "$mode")"
            out="$(symbolize_value "$candidate" "$BASE")"
            if has_symbol_output "$out"; then
                MODE="$mode"
                PROBE_OUT="$out"
                break
            fi
        done
        if [[ -z "$MODE" ]]; then
            if [[ -n "$BASE" ]]; then
                MODE="rva"
            else
                MODE="raw"
            fi
            candidate="$(transform_addr "$addr" "$BASE" "$MODE")"
            PROBE_OUT="$(symbolize_value "$candidate" "$BASE")"
            if [[ "$WARNED_UNRESOLVED" -eq 0 ]]; then
                WARNED_UNRESOLVED=1
                echo "  [警告] 未能解析出有效符号；请确认 --bin 与崩溃日志对应的构建版本一致。" >&2
            fi
        fi
    fi

    if [[ -n "$BASE" ]] && (( addr >= BASE )); then
        rva_hex="$(printf '0x%x' "$(( addr - BASE ))")"
        echo "  [${ADDR_INDEX}] ${addr} (RVA ${rva_hex})"
    else
        echo "  [${ADDR_INDEX}] ${addr}"
    fi
    if [[ "$ADDR_INDEX" -eq 1 && -n "$PROBE_OUT" ]]; then
        out="$PROBE_OUT"
    else
        value="$(transform_addr "$addr" "$BASE" "$MODE")"
        out="$(symbolize_value "$value" "$BASE")"
    fi
    if [[ -n "$out" ]]; then
        printf '%s\n' "$out" | sed 's/^/      /'
    else
        echo "      <无输出>"
    fi
}

while IFS= read -r event; do
    case "$event" in
        BEGIN_REPORT*)
            REPORT_COUNT=$((REPORT_COUNT + 1))
            ADDR_INDEX=0
            BASE=""
            HAS_ADDRS=0
            HAS_SRC_FLAG=0
            MODE=""
            MODE_CHOSEN=0
            PROBE_OUT=""
            echo "=== Crash report #${REPORT_COUNT} ==="
            ;;
        META\ *)
            echo "  ${event#META }"
            ;;
        IMAGEBASE\ *)
            val="${event#IMAGEBASE }"
            if [[ "$val" == 0x* ]]; then
                BASE="$val"
            fi
            echo "  ImageBase: $val"
            ;;
        HAS_SRC\ *)
            HAS_SRC_FLAG=1
            ;;
        ADDR\ *)
            HAS_ADDRS=1
            ADDR_INDEX=$((ADDR_INDEX + 1))
            handle_address "${event#ADDR }"
            ;;
        END_REPORT)
            if [[ "$HAS_ADDRS" -eq 0 ]]; then
                if [[ "$HAS_SRC_FLAG" -eq 1 ]]; then
                    echo "  堆栈已包含源码位置，无需符号化。"
                else
                    echo "  未在 Backtrace 中发现裸地址。"
                fi
            elif [[ -z "$TOOL_PATH" && "$GUIDANCE_SHOWN" -eq 0 ]]; then
                GUIDANCE_SHOWN=1
                echo "  未找到 llvm-symbolizer / addr2line / atos，无法自动解析源码位置。"
                echo "  请通过官方 rustup 组件安装：rustup component add llvm-tools-preview"
                echo "  或使用 --symbolizer 指定符号化工具路径后重新运行。"
            fi
            echo ""
            ;;
    esac
done < <(awk '
function flush_block() {
    if (started) {
        if (has_src) { print "HAS_SRC 1" }
        print "END_REPORT"
    }
    started = 0
    in_bt = 0
    has_src = 0
}
function ensure_started() {
    if (!started) {
        started = 1
        report++
        print "BEGIN_REPORT " report
    }
}
{
    sub(/\r$/, "")
}
/^=+[ \t]*$/ {
    flush_block()
    next
}
{
    if ($0 ~ /^[ \t]*$/) { next }
    ensure_started()
    if ($0 ~ /^ImageBase:[ \t]*/) {
        val = $0
        sub(/^ImageBase:[ \t]*/, "", val)
        sub(/[ \t]+$/, "", val)
        print "IMAGEBASE " val
        next
    }
    if ($0 ~ /^Backtrace:/) {
        in_bt = 1
        next
    }
    if ($0 ~ /^Recent breadcrumbs/) {
        in_bt = 0
        next
    }
    if (!in_bt && $0 ~ /^(Time|App|Session|Thread|Location|Message):/) {
        print "META " $0
        next
    }
    if (in_bt) {
        if ($0 ~ /at .*:[0-9]+/) { has_src = 1 }
        line = $0
        while (match(line, /0x[0-9a-fA-F][0-9a-fA-F][0-9a-fA-F][0-9a-fA-F][0-9a-fA-F][0-9a-fA-F]+/)) {
            addr = substr(line, RSTART, RLENGTH)
            key = report ":" tolower(addr)
            if (!(key in seen)) {
                seen[key] = 1
                print "ADDR " addr
            }
            line = substr(line, RSTART + RLENGTH)
        }
    }
}
END {
    flush_block()
}
' "$CRASH_LOG_PATH")

echo "符号化完成。"
