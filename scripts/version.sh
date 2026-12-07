#!/usr/bin/env bash
# ZeroView 统一版本管理脚本（兼容 macOS bash 3.2 / Linux / Git Bash）
#
# 功能：
#   current                             输出当前工作区版本号（真源：Cargo.toml）
#   check [--expect-tag <vX.Y.Z>]       校验 Cargo.toml / Cargo.lock / 打包模板 / CHANGELOG.md 版本一致
#         [--allow-unreleased]
#   bump <patch|minor|major|X.Y.Z[-pre]> 原子升级所有版本位点并滚转 CHANGELOG.md
#         [--date YYYY-MM-DD] [--dry-run] [--no-changelog] [--no-lock] [--commit] [--tag]
#   notes [version]                     从 CHANGELOG.md 提取指定版本（默认当前版本）的发布说明
#
# 环境变量：
#   ZEROVIEW_REPO_ROOT                  覆盖仓库根目录（用于隔离测试）

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="${ZEROVIEW_REPO_ROOT:-$(cd "$SCRIPT_DIR/.." && pwd)}"

CARGO_TOML="$REPO_ROOT/Cargo.toml"
CARGO_LOCK="$REPO_ROOT/Cargo.lock"
INNO_ISS="$REPO_ROOT/packaging/windows/zeroview.iss"
NATIVE_INSTALLER_RS="$REPO_ROOT/packaging/windows/native-installer/main.rs"
CHANGELOG_MD="$REPO_ROOT/CHANGELOG.md"

WORKSPACE_CRATES=(
    "zeroview-core"
    "zeroview-theme"
    "zeroview-workspace"
    "zeroview-export"
    "zeroview-app"
)

usage() {
    cat <<'EOF'
ZeroView 版本管理工具

用法：
  scripts/version.sh current
  scripts/version.sh check [--expect-tag <vX.Y.Z>] [--allow-unreleased]
  scripts/version.sh bump <patch|minor|major|X.Y.Z[-pre]> [选项]
  scripts/version.sh notes [version]

bump 选项：
  --date YYYY-MM-DD    指定写入 CHANGELOG.md 的发布日期（默认当天）
  --dry-run            仅预览目标版本与待修改文件，不写入磁盘
  --no-changelog       跳过 CHANGELOG.md 滚转更新
  --no-lock            跳过刷新 Cargo.lock（仅限离线无 cargo 环境调试）
  --commit             升级并校验通过后自动创建 release 提交
  --tag                升级并校验通过后自动创建附注标签 v<version>
  -h, --help           显示此帮助信息

示例：
  bash scripts/version.sh current
  bash scripts/version.sh check
  bash scripts/version.sh check --expect-tag v0.2.0
  bash scripts/version.sh bump minor --dry-run
  bash scripts/version.sh bump patch --commit --tag
  bash scripts/version.sh notes 0.2.0
EOF
}

is_valid_semver() {
    local v="$1"
    printf '%s\n' "$v" | grep -Eq '^([0-9]|[1-9][0-9]*)\.([0-9]|[1-9][0-9]*)\.([0-9]|[1-9][0-9]*)(-[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?$'
}

read_workspace_version() {
    awk '
        /^\[workspace\.package\]/ { in_ws=1; next }
        /^\[/ && in_ws { in_ws=0 }
        in_ws && /^version[[:space:]]*=/ {
            gsub(/.*=[[:space:]]*"|".*/, "", $0)
            print $0
            exit
        }
    ' "$CARGO_TOML"
}

read_inno_version() {
    awk '
        /^[[:space:]]*#define[[:space:]]+AppVersion[[:space:]]+"/ {
            sub(/^[[:space:]]*#define[[:space:]]+AppVersion[[:space:]]+"/, "", $0)
            sub(/".*$/, "", $0)
            print $0
            exit
        }
    ' "$INNO_ISS"
}

read_native_installer_version() {
    awk '
        /^const[[:space:]]+DEFAULT_VERSION:[[:space:]]*&str[[:space:]]*=[[:space:]]*"/ {
            sub(/^const[[:space:]]+DEFAULT_VERSION:[[:space:]]*&str[[:space:]]*=[[:space:]]*"/, "", $0)
            sub(/".*$/, "", $0)
            print $0
            exit
        }
    ' "$NATIVE_INSTALLER_RS"
}

read_lock_crate_version() {
    local crate="$1"
    awk -v target="$crate" '
        /^\[\[package\]\]/ { in_pkg=1; matched=0; next }
        /^\[/ && in_pkg { in_pkg=0; matched=0 }
        in_pkg && $0 == "name = \"" target "\"" { matched=1; next }
        in_pkg && matched && /^version[[:space:]]*=/ {
            gsub(/.*=[[:space:]]*"|".*/, "", $0)
            print $0
            exit
        }
    ' "$CARGO_LOCK"
}

has_changelog_heading() {
    local section="$1"
    awk -v sec="$section" '
        index($0, "## [" sec "]") == 1 { found=1; exit }
        END { exit(found ? 0 : 1) }
    ' "$CHANGELOG_MD"
}

compute_next_version() {
    local current="$1"
    local spec="$2"

    # 提取主版本三元组（剥离可能存在的预发布后缀）
    local core="${current%%-*}"
    local major minor patch
    IFS='.' read -r major minor patch <<< "$core"

    case "$spec" in
        patch)
            printf '%s.%s.%s\n' "$major" "$minor" "$((patch + 1))"
            ;;
        minor)
            printf '%s.%s.0\n' "$major" "$((minor + 1))"
            ;;
        major)
            printf '%s.0.0\n' "$((major + 1))"
            ;;
        v*)
            echo "错误：版本号 '$spec' 不应包含 'v' 前缀，请直接传入 SemVer（例如 ${spec#v}）。" >&2
            return 1
            ;;
        *)
            if ! is_valid_semver "$spec"; then
                echo "错误：非法 SemVer 版本号 '$spec'（合法示例：0.2.0、1.0.0-rc.1）。" >&2
                return 1
            fi
            printf '%s\n' "$spec"
            ;;
    esac
}

update_cargo_toml_version() {
    local new_ver="$1"
    local tmp
    tmp="$(mktemp "$REPO_ROOT/Cargo.toml.tmp.XXXXXX")"
    awk -v new_ver="$new_ver" '
        /^\[workspace\.package\]/ { in_ws=1; print; next }
        /^\[/ && in_ws { in_ws=0 }
        in_ws && !updated && /^version[[:space:]]*=/ {
            print "version = \"" new_ver "\""
            updated=1
            next
        }
        { print }
        END {
            if (!updated) exit 2
        }
    ' "$CARGO_TOML" > "$tmp" || {
        rm -f "$tmp"
        echo "错误：未能更新 Cargo.toml 中的 [workspace.package].version" >&2
        return 1
    }
    mv "$tmp" "$CARGO_TOML"
}

update_inno_version() {
    local new_ver="$1"
    local tmp
    tmp="$(mktemp "$REPO_ROOT/packaging/windows/zeroview.iss.tmp.XXXXXX")"
    # 保留原始行尾（CRLF 或 LF）
    local has_crlf=0
    if grep -q $'\r' "$INNO_ISS"; then
        has_crlf=1
    fi
    awk -v new_ver="$new_ver" -v crlf="$has_crlf" '
        {
            sub(/\r$/, "", $0)
            if (!updated && $0 ~ /^[[:space:]]*#define[[:space:]]+AppVersion[[:space:]]+"/) {
                match($0, /^[[:space:]]*/)
                indent = substr($0, RSTART, RLENGTH)
                line = indent "#define AppVersion \"" new_ver "\""
                updated = 1
            } else {
                line = $0
            }
            if (crlf == 1) {
                printf "%s\r\n", line
            } else {
                printf "%s\n", line
            }
        }
        END {
            if (!updated) exit 2
        }
    ' "$INNO_ISS" > "$tmp" || {
        rm -f "$tmp"
        echo "错误：未能更新 packaging/windows/zeroview.iss 中的 AppVersion" >&2
        return 1
    }
    mv "$tmp" "$INNO_ISS"
}

update_native_installer_version() {
    local new_ver="$1"
    local tmp
    tmp="$(mktemp "$REPO_ROOT/packaging/windows/native-installer/main.rs.tmp.XXXXXX")"
    awk -v new_ver="$new_ver" '
        !updated && /^const[[:space:]]+DEFAULT_VERSION:[[:space:]]*&str[[:space:]]*=[[:space:]]*"/ {
            print "const DEFAULT_VERSION: &str = \"" new_ver "\";"
            updated = 1
            next
        }
        { print }
        END {
            if (!updated) exit 2
        }
    ' "$NATIVE_INSTALLER_RS" > "$tmp" || {
        rm -f "$tmp"
        echo "错误：未能更新 packaging/windows/native-installer/main.rs 中的 DEFAULT_VERSION" >&2
        return 1
    }
    mv "$tmp" "$NATIVE_INSTALLER_RS"
}

roll_changelog() {
    local new_ver="$1"
    local release_date="$2"

    if [[ ! -f "$CHANGELOG_MD" ]]; then
        cat > "$CHANGELOG_MD" <<EOF
# 变更日志（Changelog）

本文件记录 ZeroView 的主要版本变更，格式遵循 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)，版本号遵循 [语义化版本 2.0.0](https://semver.org/lang/zh-CN/)。

## [Unreleased]

## [$new_ver] - $release_date

### 变更

- 待补充本次发布变更说明。
EOF
        return 0
    fi

    if has_changelog_heading "$new_ver"; then
        echo "提示：CHANGELOG.md 已包含 [$new_ver] 节，保留现有条目。"
        return 0
    fi

    if ! has_changelog_heading "Unreleased"; then
        echo "错误：CHANGELOG.md 缺少 '## [Unreleased]' 节，无法自动滚转。" >&2
        return 1
    fi

    # 检查 [Unreleased] 下是否已有实质条目（非空白行）
    local unreleased_has_body
    unreleased_has_body="$(awk '
        index($0, "## [Unreleased]") == 1 { in_u=1; next }
        in_u && /^## \[/ { in_u=0 }
        in_u && $0 ~ /[^[:space:]]/ { has=1; exit }
        END { print (has ? 1 : 0) }
    ' "$CHANGELOG_MD")"

    local tmp
    tmp="$(mktemp "$REPO_ROOT/CHANGELOG.md.tmp.XXXXXX")"
    awk -v new_ver="$new_ver" -v rel_date="$release_date" -v has_body="$unreleased_has_body" '
        !inserted && index($0, "## [Unreleased]") == 1 {
            print $0
            print ""
            print "## [" new_ver "] - " rel_date
            if (has_body == 0) {
                print ""
                print "### 变更"
                print ""
                print "- 待补充本次发布变更说明。"
            }
            inserted = 1
            next
        }
        { print }
        END {
            if (!inserted) exit 2
        }
    ' "$CHANGELOG_MD" > "$tmp" || {
        rm -f "$tmp"
        echo "错误：滚转 CHANGELOG.md 失败。" >&2
        return 1
    }
    mv "$tmp" "$CHANGELOG_MD"
}

cmd_current() {
    local ver
    ver="$(read_workspace_version)"
    if [[ -z "$ver" ]]; then
        echo "错误：无法从 $CARGO_TOML 读取 [workspace.package].version" >&2
        return 1
    fi
    printf '%s\n' "$ver"
}

cmd_check() {
    local expect_tag=""
    local allow_unreleased=0

    while [[ $# -gt 0 ]]; do
        case "$1" in
            --expect-tag)
                expect_tag="${2:-}"
                shift 2
                ;;
            --allow-unreleased)
                allow_unreleased=1
                shift
                ;;
            -h|--help)
                usage
                return 0
                ;;
            *)
                echo "错误：check 不支持参数 '$1'" >&2
                return 1
                ;;
        esac
    done

    local errors=0
    local ws_ver
    ws_ver="$(read_workspace_version)"
    if [[ -z "$ws_ver" ]]; then
        echo "✗ 无法读取 Cargo.toml [workspace.package].version" >&2
        return 1
    fi
    if ! is_valid_semver "$ws_ver"; then
        echo "✗ Cargo.toml 版本号 '$ws_ver' 不符合 SemVer 规范" >&2
        errors=$((errors + 1))
    fi

    # 1. 校验 Cargo.lock 中的工作区 crate 版本
    if [[ ! -f "$CARGO_LOCK" ]]; then
        echo "✗ 缺少 Cargo.lock：$CARGO_LOCK" >&2
        errors=$((errors + 1))
    else
        local crate lock_ver
        for crate in "${WORKSPACE_CRATES[@]}"; do
            lock_ver="$(read_lock_crate_version "$crate")"
            if [[ "$lock_ver" != "$ws_ver" ]]; then
                echo "✗ Cargo.lock 中 $crate 版本为 '${lock_ver:-<未找到>}'，与 Cargo.toml ($ws_ver) 不一致" >&2
                errors=$((errors + 1))
            fi
        done
    fi

    # 2. 校验 Windows Inno Setup 兜底版本
    if [[ -f "$INNO_ISS" ]]; then
        local inno_ver
        inno_ver="$(read_inno_version)"
        if [[ "$inno_ver" != "$ws_ver" ]]; then
            echo "✗ packaging/windows/zeroview.iss 兜底版本为 '${inno_ver:-<未找到>}'，与 Cargo.toml ($ws_ver) 不一致" >&2
            errors=$((errors + 1))
        fi
    fi

    # 3. 校验 Windows 原生安装器兜底版本
    if [[ -f "$NATIVE_INSTALLER_RS" ]]; then
        local native_ver
        native_ver="$(read_native_installer_version)"
        if [[ "$native_ver" != "$ws_ver" ]]; then
            echo "✗ packaging/windows/native-installer/main.rs DEFAULT_VERSION 为 '${native_ver:-<未找到>}'，与 Cargo.toml ($ws_ver) 不一致" >&2
            errors=$((errors + 1))
        fi
    fi

    # 4. 校验 CHANGELOG.md
    if [[ ! -f "$CHANGELOG_MD" ]]; then
        echo "✗ 缺少 CHANGELOG.md" >&2
        errors=$((errors + 1))
    else
        if ! has_changelog_heading "Unreleased"; then
            echo "✗ CHANGELOG.md 缺少 '## [Unreleased]' 预留节" >&2
            errors=$((errors + 1))
        fi
        if [[ "$allow_unreleased" -eq 0 ]] && ! has_changelog_heading "$ws_ver"; then
            echo "✗ CHANGELOG.md 缺少当前版本 '## [$ws_ver]' 变更记录" >&2
            errors=$((errors + 1))
        fi
    fi

    # 5. 若指定了发布标签，强制校验 tag == v<version>
    if [[ -n "$expect_tag" ]]; then
        local expected="v$ws_ver"
        if [[ "$expect_tag" != "$expected" ]]; then
            echo "✗ 发布标签 '$expect_tag' 与 Cargo.toml 版本 '$ws_ver'（期望 '$expected'）不一致" >&2
            errors=$((errors + 1))
        fi
    fi

    if [[ "$errors" -gt 0 ]]; then
        echo "版本一致性校验失败：共发现 $errors 处不一致。" >&2
        return 1
    fi

    echo "✓ 版本一致性校验通过：v${ws_ver}（Cargo.toml / Cargo.lock / 打包模板 / CHANGELOG.md 全部同步）"
}

cmd_notes() {
    local target_ver="${1:-}"
    if [[ -z "$target_ver" ]]; then
        target_ver="$(cmd_current)"
    fi
    target_ver="${target_ver#v}"

    if [[ ! -f "$CHANGELOG_MD" ]]; then
        echo "错误：未找到 $CHANGELOG_MD" >&2
        return 1
    fi

    local output
    output="$(awk -v ver="$target_ver" '
        index($0, "## [" ver "]") == 1 { in_sec=1; found=1; next }
        in_sec && /^## \[/ { in_sec=0; exit }
        in_sec { lines[++n] = $0 }
        END {
            if (!found) exit 2
            start = 1
            while (start <= n && lines[start] ~ /^[[:space:]]*$/) start++
            end = n
            while (end >= start && lines[end] ~ /^[[:space:]]*$/) end--
            if (start > end) exit 3
            for (i = start; i <= end; i++) print lines[i]
        }
    ' "$CHANGELOG_MD")" || {
        echo "错误：在 CHANGELOG.md 中未找到非空的 [$target_ver] 发布说明。" >&2
        return 1
    }

    printf '%s\n' "$output"
}

cmd_bump() {
    if [[ $# -lt 1 ]]; then
        echo "错误：bump 需要指定目标版本（patch | minor | major | X.Y.Z[-pre]）。" >&2
        usage >&2
        return 1
    fi

    local spec="$1"
    shift

    local release_date
    release_date="$(date +%Y-%m-%d)"
    local dry_run=0
    local no_changelog=0
    local no_lock=0
    local do_commit=0
    local do_tag=0

    while [[ $# -gt 0 ]]; do
        case "$1" in
            --date)
                release_date="${2:-}"
                shift 2
                ;;
            --dry-run)
                dry_run=1
                shift
                ;;
            --no-changelog)
                no_changelog=1
                shift
                ;;
            --no-lock)
                no_lock=1
                shift
                ;;
            --commit)
                do_commit=1
                shift
                ;;
            --tag)
                do_tag=1
                shift
                ;;
            -h|--help)
                usage
                return 0
                ;;
            *)
                echo "错误：bump 不支持参数 '$1'" >&2
                return 1
                ;;
        esac
    done

    if ! printf '%s\n' "$release_date" | grep -Eq '^[0-9]{4}-[0-9]{2}-[0-9]{2}$'; then
        echo "错误：--date 必须符合 YYYY-MM-DD 格式，收到 '$release_date'。" >&2
        return 1
    fi

    local current_ver next_ver
    current_ver="$(cmd_current)"
    next_ver="$(compute_next_version "$current_ver" "$spec")"

    if [[ "$next_ver" == "$current_ver" ]]; then
        echo "错误：目标版本 '$next_ver' 与当前版本相同，无需升级。" >&2
        return 1
    fi

    if [[ "$do_commit" -eq 1 || "$do_tag" -eq 1 ]]; then
        if [[ "$dry_run" -eq 0 ]]; then
            local dirty
            dirty="$(git -C "$REPO_ROOT" status --porcelain)"
            if [[ -n "$dirty" ]]; then
                echo "错误：使用 --commit / --tag 前工作区必须保持干净，请先提交或暂存其他修改。" >&2
                return 1
            fi
        fi
        if [[ "$do_tag" -eq 1 ]] && git -C "$REPO_ROOT" rev-parse -q --verify "refs/tags/v$next_ver" >/dev/null 2>&1; then
            echo "错误：Git 标签 'v$next_ver' 已存在。" >&2
            return 1
        fi
    fi

    echo "ZeroView 版本升级：${current_ver} -> ${next_ver}（日期：${release_date}）"
    if [[ "$dry_run" -eq 1 ]]; then
        echo "[dry-run] 将更新以下文件："
        echo "  - Cargo.toml ([workspace.package].version)"
        [[ "$no_lock" -eq 0 ]] && echo "  - Cargo.lock (workspace crate 版本同步)"
        [[ -f "$INNO_ISS" ]] && echo "  - packaging/windows/zeroview.iss (#define AppVersion)"
        [[ -f "$NATIVE_INSTALLER_RS" ]] && echo "  - packaging/windows/native-installer/main.rs (DEFAULT_VERSION)"
        [[ "$no_changelog" -eq 0 ]] && echo "  - CHANGELOG.md ([Unreleased] -> [$next_ver] - $release_date)"
        [[ "$do_commit" -eq 1 ]] && echo "[dry-run] 将提交：chore(release): 发布 v$next_ver"
        [[ "$do_tag" -eq 1 ]] && echo "[dry-run] 将创建附注标签：v$next_ver"
        return 0
    fi

    update_cargo_toml_version "$next_ver"
    [[ -f "$INNO_ISS" ]] && update_inno_version "$next_ver"
    [[ -f "$NATIVE_INSTALLER_RS" ]] && update_native_installer_version "$next_ver"

    if [[ "$no_lock" -eq 0 ]]; then
        echo "正在同步 Cargo.lock..."
        (
            cd "$REPO_ROOT"
            cargo metadata --format-version 1 --offline >/dev/null 2>&1 \
                || cargo metadata --format-version 1 >/dev/null
        )
    fi

    if [[ "$no_changelog" -eq 0 ]]; then
        roll_changelog "$next_ver" "$release_date"
    fi

    if [[ "$no_changelog" -eq 1 ]]; then
        cmd_check --allow-unreleased
    else
        cmd_check
    fi

    if [[ "$do_commit" -eq 1 ]]; then
        local files=("Cargo.toml" "Cargo.lock")
        [[ -f "$INNO_ISS" ]] && files+=("packaging/windows/zeroview.iss")
        [[ -f "$NATIVE_INSTALLER_RS" ]] && files+=("packaging/windows/native-installer/main.rs")
        [[ "$no_changelog" -eq 0 && -f "$CHANGELOG_MD" ]] && files+=("CHANGELOG.md")
        git -C "$REPO_ROOT" add "${files[@]}"
        git -C "$REPO_ROOT" commit -m "chore(release): 发布 v$next_ver"
    fi

    if [[ "$do_tag" -eq 1 ]]; then
        git -C "$REPO_ROOT" tag -a "v$next_ver" -m "Release v$next_ver"
        echo "✓ 已创建附注标签：v${next_ver}（推送发布可执行：git push origin main v${next_ver}）"
    fi
}

main() {
    if [[ $# -lt 1 ]]; then
        usage
        return 1
    fi

    local subcmd="$1"
    shift

    case "$subcmd" in
        current)
            cmd_current "$@"
            ;;
        check)
            cmd_check "$@"
            ;;
        bump)
            cmd_bump "$@"
            ;;
        notes)
            cmd_notes "$@"
            ;;
        -h|--help|help)
            usage
            ;;
        *)
            echo "错误：未知子命令 '$subcmd'" >&2
            usage >&2
            return 1
            ;;
    esac
}

main "$@"
