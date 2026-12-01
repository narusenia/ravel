#!/usr/bin/env bash
# Documentation search and consistency checks for Ravel.
#
# The docs are split by role (see docs/README.md): rules state what must hold,
# docs/dev states how to do it, specifications state intended behaviour,
# ui-impl-status states what works today, implementation states what order to
# build in, and issues track what is broken. This script finds hits per role so
# the answer's authority is visible, and resolves the repository's identifiers
# (unit IDs like PTR-3, issue IDs like MED-CORE-09).
#
# Usage:
#   scripts/docs.sh <query>          keyword search grouped by role
#   scripts/docs.sh id <ID>          resolve a unit or issue ID
#   scripts/docs.sh panel <name>     everything about one panel
#   scripts/docs.sh check            links, index coverage, ID consistency
#   scripts/docs.sh map              print the role map

set -uo pipefail
cd "$(git rev-parse --show-toplevel)"

if command -v rg >/dev/null 2>&1; then
    search() { rg --no-heading --line-number --color=never "$@"; }
else
    search() { # $@ = pattern then paths
        local pattern="$1"
        shift
        grep -rniE --line-number "$pattern" "$@" 2>/dev/null
    }
fi

bold() { printf '\033[1m%s\033[0m\n' "$1"; }
dim() { printf '\033[2m%s\033[0m\n' "$1"; }

# Role → paths. Order is authority order: rules first, plans last.
ROLE_NAMES=(
    "規範 (.agents/rules)"
    "手順 (docs/dev)"
    "参照 (API / GPUI)"
    "設計意図 (docs/specifications)"
    "実装状況 (docs/ui-impl-status.md)"
    "要件 (docs/requirements)"
    "計画 (docs/implementation)"
    "課題 (issues)"
)
ROLE_PATHS=(
    ".agents/rules"
    "docs/dev"
    "docs/agent-api-reference.md docs/gpui-ui-guide.md"
    "docs/specifications"
    "docs/ui-impl-status.md"
    "docs/requirements"
    "docs/implementation"
    "issues"
)

cmd_search() {
    local query="$1" found=0
    for i in "${!ROLE_NAMES[@]}"; do
        # shellcheck disable=SC2086 # paths are intentionally word-split
        local hits
        hits=$(search "$query" ${ROLE_PATHS[$i]} 2>/dev/null)
        [ -z "$hits" ] && continue
        found=1
        bold "── ${ROLE_NAMES[$i]}"
        printf '%s\n' "$hits" | head -20
        local total
        total=$(printf '%s\n' "$hits" | wc -l | tr -d ' ')
        [ "$total" -gt 20 ] && dim "   … 他 $((total - 20)) 行"
        echo
    done
    if [ "$found" -eq 0 ]; then
        echo "no hits for: $query"
        return 1
    fi
    dim "上にあるものほど強い（規範 > 手順 > 設計意図 > 計画）。実装と食い違う文書は実装が正。"
}

cmd_id() {
    local id="$1"
    bold "── $id"
    case "$id" in
    CRIT-* | HIGH-* | MED-* | LOW-*)
        search "$id" issues docs | head -30
        echo
        dim "個票が正。着手順は docs/implementation/roadmap.md、引受先は個票に記載。"
        ;;
    *)
        echo "マイルストーン表 (docs/implementation/M*/README.md):"
        python3 - "$id" <<'PY'
import glob, re, sys
unit = sys.argv[1]
rows = {}  # ID -> (file, cells); columns: ID | 単位 | REQ | 依存 | 状態 | PR
for f in sorted(glob.glob('docs/implementation/M*/README.md')):
    for line in open(f, encoding='utf-8'):
        cells = [c.strip() for c in re.split(r'(?<!\\)\|', line)[1:-1]]
        if len(cells) == 6 and cells[0] not in ('ID', '') and not set(cells[0]) <= set('-'):
            rows[cells[0]] = (f, cells)
if unit not in rows:
    print('  (表に無い)')
    sys.exit(0)
f, c = rows[unit]
print(f'  {f}')
print(f'  {c[0]}  状態 {c[4]}  PR {c[5]}  REQ {c[2]}')
print(f'  単位: {c[1]}')
print(f'  依存: {c[3]}')

def expand(dep):
    toks, prev = [], ''
    for m in re.finditer(r'波 (\d)|([A-Za-z0-9]+(?:-[A-Za-z0-9]+)+)(?:〜(?:[A-Za-z0-9]+-)*(\w+))?|〜(\d+)', dep):
        if m.group(1):
            toks += sorted(k for k in rows if k.startswith(f'SWEEP-{m.group(1)}-'))
        elif m.group(2):
            toks.append(m.group(2))
            if m.group(3):
                head, _, tail = m.group(2).rpartition('-')
                if tail.isdigit() and m.group(3).isdigit():
                    toks += [f'{head}-{n}' for n in range(int(tail) + 1, int(m.group(3)) + 1)]
    return list(dict.fromkeys(toks))

deps = [t for t in expand(c[3]) if not t.startswith('REQ-')]
waiting = []
for d in deps:
    st = rows[d][1][4] if d in rows else '?'
    print(f'    {d}: {st}')
    if st not in ('✅', '❌'):
        waiting.append(d)
if c[4] == '✅':
    print('  判定: マージ済み')
elif not deps and c[3] not in ('—', ''):
    print('  判定: 依存欄が自由記述で ID を含まない。手で確認する')
elif waiting:
    print(f'  判定: 依存待ち（未了 {len(waiting)} 件: {", ".join(waiting[:8])}）')
else:
    print('  判定: 依存はすべて解決済み。着手できる')
PY
        echo
        echo "計画書:"
        grep -rn --include='*.md' "$id" docs/implementation 2>/dev/null |
            grep -v -e '/M[0-9]-[a-z-]*/README.md:' -e 'implementation/roadmap.md:' -e 'implementation/backlog.md:' | head -15
        echo
        dim "単位の内容と完了条件は計画書が正。状態と依存は M*/README.md の表だけ。順序は roadmap.md と ADR-0001。"
        ;;
    esac
}

cmd_panel() {
    local name="$1"
    local spec="docs/specifications/ui/$name.md"

    bold "── 設計意図"
    if [ -f "$spec" ]; then
        echo "  $spec"
    else
        echo "  ($spec が無い — docs/specifications/ui-spec.md の索引を確認)"
    fi

    bold "── 実装状況 (docs/ui-impl-status.md)"
    grep -n -i "$name" docs/ui-impl-status.md | cut -c1-160 | head -8

    bold "── 未実装項目と担当"
    if [ -f "$spec" ]; then
        # The spec's trailing "未実装項目" section, table rows only.
        awk '/^## .*未実装/ {inside=1; next} /^## / {inside=0} inside && /^\|/' "$spec" |
            grep -v '^| *---' | grep -v '^| *項目' | sed 's/^/  /' | head -15
    fi

    bold "── 関連計画（言及の多い順）"
    grep -rc -i "$name" docs/implementation/*-plan.md 2>/dev/null |
        awk -F: '$2 > 0 {printf "%5d  %s\n", $2, $1}' | sort -rn | head -6

    bold "── 関連 issue"
    grep -rn "panels/$name" issues 2>/dev/null |
        sed -E 's/^(issues\/[^:]+):([0-9]+):.*/  \1:\2/' | sort -u | head -8
}

cmd_check() {
    local failures=0

    bold "── リンク切れ"
    if python3 - <<'PY'; then
import glob, os, re, sys
bad = []
targets = glob.glob('docs/**/*.md', recursive=True) + glob.glob('issues/**/*.md', recursive=True)
targets += ['AGENTS.md', 'CLAUDE.md', 'README.md'] + glob.glob('.agents/rules/*.md')
for path in targets:
    if not os.path.exists(path):
        continue
    base = os.path.dirname(path)
    for m in re.finditer(r'\[[^\]]*\]\(([^)#]+\.md)\)', open(path, encoding='utf-8').read()):
        target = m.group(1)
        if target.startswith('http'):
            continue
        if not os.path.exists(os.path.normpath(os.path.join(base, target))):
            bad.append(f'{path} -> {target}')
for entry in bad:
    print(f'  MISSING {entry}')
print(f'  {len(targets)} files checked, {len(bad)} broken')
sys.exit(1 if bad else 0)
PY
        :
    else
        failures=$((failures + 1))
    fi

    bold "── 索引から辿れない文書"
    local orphans=0
    while IFS= read -r doc; do
        local name
        name=$(basename "$doc")
        # Indexes that are allowed to introduce a document.
        if ! grep -rq "$name" docs/README.md docs/dev/README.md docs/implementation/roadmap.md \
            docs/implementation/M*/README.md docs/specifications/ui-spec.md AGENTS.md 2>/dev/null; then
            echo "  ORPHAN $doc"
            orphans=$((orphans + 1))
        fi
    done < <(find docs -name '*.md' \
        -not -path 'docs/implementation/archive/*' \
        -not -path 'docs/implementation/done/*' \
        -not -name 'README.md')
    echo "  $orphans orphaned"
    [ "$orphans" -gt 0 ] && failures=$((failures + 1))

    # Informational only: a plan is listed under its milestone README's
    # 計画 heading by filename; a hit here is a hint to check by hand.
    bold "── roadmap / M*/README.md にファイル名で出てこない計画書（要確認）"
    local unlisted=0
    for plan in docs/implementation/*-plan.md docs/implementation/M*/*.md; do
        local name
        name=$(basename "$plan")
        [ "$name" = "README.md" ] && continue
        if ! grep -q "$name" docs/implementation/roadmap.md docs/implementation/M*/README.md 2>/dev/null; then
            echo "  CHECK $name"
            unlisted=$((unlisted + 1))
        fi
    done
    echo "  $unlisted 件（単位 ID で参照されているなら問題ない）"

    bold "── issue 件数と索引の一致"
    for sev in critical high medium low; do
        local counted
        case "$sev" in
        critical | high) counted=$(find "issues/$sev" -name '*.md' 2>/dev/null | wc -l | tr -d ' ') ;;
        *) counted=$(grep -rhoE "^#{2,3} (MED|LOW)-[A-Z]+-[0-9]+|^\*\*(MED|LOW)-[A-Z]+-[0-9]+" "issues/$sev" 2>/dev/null | wc -l | tr -d ' ') ;;
        esac
        local declared
        declared=$(grep -E "^\| $sev " issues/README.md | grep -oE '[0-9]+' | head -1)
        printf '  %-9s 実体 %-4s 索引 %s\n' "$sev" "$counted" "${declared:-?}"
    done
    dim "  （low / medium は 1 ファイル複数項目なので見出し数で数える。解決済みを含む）"

    # 要件は overview.md の一覧から辿れなければ発見されない。実際に
    # REQ-RENDER-004 と REQ-UI-011〜013 が追加時に載り漏れていた。
    bold "── 要件 ID が overview.md の一覧に載っているか"
    local req_missing=0
    local req_file req_id
    for req_file in docs/requirements/REQ-*.md; do
        [ -f "$req_file" ] || continue
        while IFS= read -r req_id; do
            [ -n "$req_id" ] || continue
            if ! grep -qF "| $req_id |" docs/requirements/overview.md; then
                echo "  MISSING $req_id （$(basename "$req_file")）"
                req_missing=$((req_missing + 1))
            fi
        done < <(grep -oE "^## REQ-[A-Z0-9]+-[0-9]+" "$req_file" | sed 's/^## //')
    done
    echo "  $req_missing 件が索引漏れ"
    [ "$req_missing" -gt 0 ] && failures=$((failures + 1))

    echo
    # AGENTS.md は索引であって手引きではない。長くなったら、規範は
    # .agents/rules/ へ、手順は docs/dev/ へ移す（AGENTS.md「Path-specific
    # rules」節）。ルールファイル自体も同じ上限で、超えたら観点で割る。
    bold "── 索引とルールの行数（上限 200 行）"
    local over=0 doc lines
    for doc in AGENTS.md .agents/rules/*.md; do
        [ -f "$doc" ] || continue
        # ux.md は例外。12 個の不変条件がそれぞれ「破れたときの見え方」を
        # 連れている形が本体で（UIX-0）、割ると読めなくなる。12 番だけ別
        # ファイルへ出す案は、`不変条件 12` を名指しする文書が 5 つある
        # （gpui-ui-guide / add-widget / write-a-theme / 計画書 2 つ）ので
        # 採らない。**新しい超過は落とす**ことがこの検査の目的。
        [ "$doc" = ".agents/rules/ux.md" ] && continue
        lines=$(wc -l < "$doc" | tr -d ' ')
        if [ "$lines" -gt 200 ]; then
            echo "  OVER $doc （$lines 行）"
            over=$((over + 1))
        fi
    done
    echo "  $over 件が上限超過"
    [ "$over" -gt 0 ] && failures=$((failures + 1))

    echo
    if [ "$failures" -eq 0 ]; then
        echo "docs check: clean"
    else
        echo "docs check: $failures 種類の問題"
    fi
    return "$failures"
}

cmd_map() {
    bold "文書の役割（docs/README.md より）"
    cat <<'EOF'
  規範     .agents/rules/        守るべきこと。lint と ravel-review が強制
  手順     docs/dev/             何を触るか。チェックリストが本体
  参照     docs/agent-api-reference.md, docs/gpui-ui-guide.md
  設計意図 docs/specifications/  どう振る舞うべきか（ui/ はビュー別）
  実装状況 docs/ui-impl-status.md 今どこまで動くか
  要件     docs/requirements/    REQ-<領域>-<番号>
  計画     docs/implementation/  roadmap=マイルストーン / M*/README.md=単位の状態 / 計画書=設計 / backlog=予定外
  課題     issues/               何が壊れているか（着手順は持たない）

  食い違ったときは実装が正。文書の更新義務は docs/dev/doc-checklist.md。
EOF
}

case "${1:-}" in
"" | -h | --help)
    sed -n '3,17p' "$0" | sed 's/^# \{0,1\}//'
    ;;
id)
    [ $# -ge 2 ] || {
        echo "usage: scripts/docs.sh id <PTR-3|MED-CORE-09>" >&2
        exit 2
    }
    cmd_id "$2"
    ;;
panel)
    [ $# -ge 2 ] || {
        echo "usage: scripts/docs.sh panel <viewer|timeline|node-editor|outliner|properties|media-bin>" >&2
        exit 2
    }
    cmd_panel "$2"
    ;;
check) cmd_check ;;
map) cmd_map ;;
*) cmd_search "$1" ;;
esac
