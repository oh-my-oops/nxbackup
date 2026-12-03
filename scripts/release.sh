#!/usr/bin/env bash
# Phát hành nxbackup (theo kiểu scripts/release.sh của auto-sync):
#   test → tăng version → commit + tag → build gói Linux (.deb .rpm) → push → GitHub Release.
#
#   scripts/release.sh [patch|minor|major|vX.Y.Z] [--dry-run] [--tag-only] [-y]
#   scripts/release.sh --from-tag vX.Y.Z [--dry-run]
#
#   patch (mặc định) 0.1.0 → 0.1.1 · minor → 0.2.0 · major → 1.0.0 · hoặc ghi rõ vX.Y.Z
#   --dry-run  chỉ build + kiểm từ cây làm việc hiện tại; không commit, tag, push, đăng gì
#   --tag-only chỉ tăng version, commit, tag rồi push (vài giây); CI build + đăng Release
#   --from-tag build + đăng Release cho tag vX.Y.Z đã có, HEAD phải đứng đúng ở tag đó.
#              Workflow .github/workflows/release.yml chạy cái này khi có tag v* mới.
#   -y         không hỏi xác nhận
#
# Cách phát hành thường ngày: `scripts/release.sh patch --tag-only` trên máy mình, runner
# tự host (label home) thấy tag thì build + tạo GitHub Release.
#
# Mỗi gói chứa cả GUI (nxbackup-gui) lẫn daemon (nxbackupd) và các unit systemd:
# GUI một mình không làm được gì. Không làm AppImage vì AppImage không cài được
# daemon root và unit systemd.
#
# Ghi chú phát hành: nếu CHANGELOG.md có mục "## vX.Y.Z" thì dùng làm nội dung release,
# không có thì GitHub tự sinh từ danh sách commit.
#
# Build nặng: bọc bằng `systemd-run --user --scope -p MemoryMax=16G`; cargo chạy tối đa
# $JOBS job (mặc định 4).
set -euo pipefail

REPO=oh-my-oops/nxbackup
CONF=gui/src-tauri/tauri.conf.json
JOBS=${JOBS:-4}
export CARGO_BUILD_JOBS=$JOBS

RED='\033[0;31m' GREEN='\033[0;32m' YELLOW='\033[1;33m' CYAN='\033[0;36m' NC='\033[0m'
info() { echo -e "${CYAN}▸${NC} $*"; }
ok()   { echo -e "${GREEN}✓${NC} $*"; }
warn() { echo -e "${YELLOW}!${NC} $*"; }
fail() {
  echo -e "${RED}✗${NC} $*" >&2
  # In CI the job log is all anyone sees: show the end of the build log too.
  if (( ${FROM_TAG:-0} )) && [[ -f ${LOG:-} ]]; then tail -n 80 "$LOG" >&2; fi
  exit 1
}

BUMP=patch DRY=0 YES=0 TAG_ONLY=0 FROM_TAG=0
for a in "$@"; do
  case "$a" in
    patch|minor|major|v[0-9]*.[0-9]*.[0-9]*) BUMP=$a ;;
    --dry-run)  DRY=1 ;;
    --tag-only) TAG_ONLY=1 ;;
    --from-tag) FROM_TAG=1 YES=1 ;;
    -y)         YES=1 ;;
    *) fail "Tham số lạ: $a (xem đầu file scripts/release.sh)" ;;
  esac
done

(( TAG_ONLY && FROM_TAG )) && fail "--tag-only và --from-tag không đi chung được"
(( TAG_ONLY && DRY )) && fail "--tag-only và --dry-run không đi chung được"
if (( FROM_TAG )) && [[ $BUMP != v* ]]; then fail "--from-tag cần tag dạng vX.Y.Z"; fi

cd "$(git rev-parse --show-toplevel)"
ROOT=$PWD
export PATH="$PATH:$HOME/.cargo/bin"

# ── Kiểm tra trước ───────────────────────────────────────────────────
for c in git cargo bun jq python3 sha256sum; do
  command -v "$c" >/dev/null || fail "Thiếu lệnh: $c"
done
if (( FROM_TAG )); then
  # CI checks out the tag itself (detached HEAD): build exactly that commit.
  [[ $(git rev-parse HEAD) == $(git rev-parse -q --verify "$BUMP^{commit}") ]] ||
    fail "HEAD không đứng ở tag $BUMP"
  if (( ! DRY )); then
    command -v gh >/dev/null || fail "Thiếu gh (GitHub CLI)"
    gh auth status >/dev/null 2>&1 || fail "gh chưa đăng nhập (CI: đặt GH_TOKEN)"
  fi
elif (( ! DRY )); then
  if (( ! TAG_ONLY )); then
    command -v gh >/dev/null || fail "Thiếu gh (GitHub CLI)"
    gh auth status >/dev/null 2>&1 || fail "gh chưa đăng nhập: gh auth login"
  fi
  [[ $(git rev-parse --abbrev-ref HEAD) == main ]] || fail "Phải đứng ở nhánh main"
  if [[ -n $(git status --porcelain --untracked-files=no) ]]; then
    git status --short --untracked-files=no
    fail "Còn thay đổi chưa commit (file ở trên). Commit hoặc stash trước."
  fi
  git fetch -q origin main
  git merge-base --is-ancestor origin/main HEAD || fail "main đang thiếu commit của origin/main: git pull trước"
fi

# ── Tính version ─────────────────────────────────────────────────────
APP_VER=$(jq -r .version "$CONF")
LATEST_TAG=$(git tag -l 'v*' --sort=-v:refname | head -1)
if (( FROM_TAG )); then
  NUM=${BUMP#v}
  [[ $APP_VER == "$NUM" ]] || fail "Tag $BUMP nhưng $CONF ghi version $APP_VER (tag phải do --tag-only tạo)"
  LATEST_TAG=$BUMP
elif [[ -z $LATEST_TAG && $BUMP == patch ]]; then
  NUM=$APP_VER   # bản phát hành đầu tiên: giữ version hiện tại
else
  BASE=$(printf '%s\n%s\n' "${LATEST_TAG#v}" "$APP_VER" | grep . | sort -V | tail -1)
  IFS=. read -r MA MI PA <<<"$BASE"
  case "$BUMP" in
    patch) NUM="$MA.$MI.$((PA + 1))" ;;
    minor) NUM="$MA.$((MI + 1)).0" ;;
    major) NUM="$((MA + 1)).0.0" ;;
    v*)    NUM=${BUMP#v} ;;
  esac
fi
NEW=v$NUM
if (( ! DRY && ! FROM_TAG )); then
  git rev-parse -q --verify "refs/tags/$NEW" >/dev/null && fail "Tag $NEW đã có"
  [[ -z $(git ls-remote --tags origin "refs/tags/$NEW") ]] || fail "Tag $NEW đã có trên origin"
fi
# Packages carry the version that is in the files right now; a dry run does not bump.
PKG_VER=$( ((DRY && ! FROM_TAG)) && echo "$APP_VER" || echo "$NUM")

echo
echo -e "  ${CYAN}Kế hoạch phát hành${NC}$( ((DRY)) && echo ' (chạy thử, không đăng gì)')"
echo    "  ─────────────────────────────────────"
echo -e "  Version:  ${LATEST_TAG:-chưa có tag} (app $APP_VER) → ${GREEN}$NEW${NC}"
echo    "  GitHub:   https://github.com/$REPO/releases/tag/$NEW"
echo    "  Linux:    $( ((TAG_ONLY)) && echo 'CI build sau khi push tag' || echo '.deb .rpm (GUI + daemon + systemd unit)')"
echo    "  ─────────────────────────────────────"
if (( ! YES )); then
  read -rp "Làm tiếp? (y/N) " r
  [[ $r =~ ^[Yy]$ ]] || exit 0
fi

OUT=dist/$NEW
rm -rf "$OUT" && mkdir -p "$OUT"
LOG=$OUT/build.log

# ── Test (CI runs it; --tag-only leaves it to CI) ────────────────────
# The GUI crate embeds gui/dist at compile time, so the frontend is built first.
if (( ! TAG_ONLY )); then
  info "Build giao diện + cargo test…"
  (cd gui && bun install --frozen-lockfile && bun run build) >>"$LOG" 2>&1 || fail "Build giao diện lỗi, xem $LOG"
  cargo test --workspace --locked >>"$LOG" 2>&1 || fail "Test lỗi, xem $LOG"
  ok "Test qua"
fi

# ── Tăng version, commit, tag (huỷ lại nếu bước sau lỗi trước khi push) ──
PUSHED=0 TAGGED=0 COMMITTED=0
rollback() {
  (( TAGGED && ! PUSHED )) || return 0
  warn "Có lỗi trước khi push: xoá tag $NEW$( ((COMMITTED)) && echo ' và bỏ commit phát hành') (thay đổi version vẫn giữ trong cây làm việc)."
  git tag -d "$NEW" >/dev/null 2>&1 || true
  (( COMMITTED )) && git reset -q --soft HEAD~1 || true
}
trap rollback EXIT

if (( ! DRY && ! FROM_TAG )); then
  if [[ $NUM != "$APP_VER" ]]; then
    python3 - "$NUM" <<'PY'
import re, sys
v = sys.argv[1]
def sub(path, pat, rep, count=1):
    s = open(path).read()
    s2, n = re.subn(pat, rep, s, count=count, flags=re.M)
    assert n == count, f"{path}: không tìm thấy chỗ ghi version"
    open(path, "w").write(s2)
sub("gui/src-tauri/tauri.conf.json", r'^(  "version": )"[^"]*"', rf'\g<1>"{v}"')
sub("Cargo.toml", r'^(version = )"[^"]*"', rf'\g<1>"{v}"')
for crate in ("nxbackup-gui", "nxbackup-protocol", "nxbackupd"):
    sub("Cargo.lock", rf'(name = "{crate}"\nversion = )"[^"]*"', rf'\g<1>"{v}"')
sub("gui/package.json", r'^(  "version": )"[^"]*"', rf'\g<1>"{v}"')
PY
    git add gui/src-tauri/tauri.conf.json Cargo.toml Cargo.lock gui/package.json
    git commit -q -m "Release $NEW"
    COMMITTED=1
  fi
  git tag -a "$NEW" -m "nxbackup $NEW"
  TAGGED=1
  ok "Tag $NEW$( ((COMMITTED)) && echo ' + commit đổi version') (chưa push)"
fi

if (( TAG_ONLY )); then
  info "Push main + tag $NEW…"
  git push -q origin main
  git push -q origin "$NEW"
  PUSHED=1
  trap - EXIT
  echo
  ok "Đã push tag $NEW — CI build + đăng Release:"
  echo "  https://github.com/$REPO/actions/workflows/release.yml"
  exit 0
fi

# ── Build ────────────────────────────────────────────────────────────
info "Build daemon…"
cargo build --release --locked -p nxbackupd >>"$LOG" 2>&1 || fail "Build daemon lỗi, xem $LOG"

# Files that go into the packages. The units in packaging/ point at
# /usr/local/bin (where install.sh puts things); packages install to /usr/bin.
STAGE=$ROOT/target/pkg
rm -rf "$STAGE" && mkdir -p "$STAGE"
for u in nxbackupd.service nxbackup-backup.service nxbackup-backup.timer; do
  sed 's|/usr/local/bin/|/usr/bin/|g; s|/usr/local/share/doc/|/usr/share/doc/|g' "packaging/$u" >"$STAGE/$u"
done
# Tauri installs the icon under the binary's name, nxbackup-gui.
sed 's|/usr/local/bin/|/usr/bin/|g; s|^Icon=.*|Icon=nxbackup-gui|' packaging/nxbackup-tray.desktop >"$STAGE/nxbackup-tray.desktop"

FILES=$(jq -n --arg r "$ROOT" --arg s "$STAGE" '{
  "/usr/bin/nxbackupd":                              "\($r)/target/release/nxbackupd",
  "/usr/lib/systemd/system/nxbackupd.service":       "\($s)/nxbackupd.service",
  "/usr/lib/systemd/system/nxbackup-backup.service": "\($s)/nxbackup-backup.service",
  "/usr/lib/systemd/system/nxbackup-backup.timer":   "\($s)/nxbackup-backup.timer",
  "/etc/xdg/autostart/nxbackup-tray.desktop":        "\($s)/nxbackup-tray.desktop",
  "/usr/share/doc/nxbackup/README.md":               "\($r)/README.md"
}')
SCRIPTS=$(jq -n --arg p "$ROOT/packaging/linux" '{
  postInstallScript: "\($p)/postinst.sh",
  preRemoveScript:   "\($p)/prerm.sh",
  postRemoveScript:  "\($p)/postrm.sh"
}')
jq -n --argjson f "$FILES" --argjson s "$SCRIPTS" '{bundle: {
  category: "Utility",
  publisher: "oh my oops!",
  homepage: "https://github.com/oh-my-oops/nxbackup",
  shortDescription: "Sao lưu toàn hệ thống lên NAS (btrfs snapshot + restic)",
  longDescription: "Chụp snapshot btrfs rồi sao lưu bằng restic (mã hoá, chỉ gửi phần thay đổi) lên NAS qua SFTP. Gồm daemon root chạy bằng systemd, lịch sao lưu hằng ngày và giao diện NX Backup.",
  linux: {
    deb: ({files: $f, depends: ["restic", "btrfs-progs", "openssh-client"]} + $s),
    rpm: ({files: $f, depends: ["restic", "btrfs-progs", "openssh-clients"]} + $s)
  }
}}' >"$STAGE/tauri.pkg.json"

info "Build gói Linux (.deb .rpm)…"
# Tauri reuses the workspace target/, so target/release/bundle is at the root.
# The frontend was built above already.
(cd gui && bun run tauri build --bundles deb,rpm --config "$STAGE/tauri.pkg.json" \
  --config '{"build":{"beforeBuildCommand":""}}') >>"$LOG" 2>&1 || fail "Build gói Linux lỗi, xem $LOG"

ASSETS=()
B=target/release/bundle
for f in "$B"/deb/*_"$PKG_VER"_*.deb "$B"/rpm/*-"$PKG_VER"-*.rpm; do
  [[ -f $f ]] || fail "Không thấy gói Linux $f"
  ext=${f##*.}
  dst=$OUT/nxbackup-$NEW-linux-x86_64.$ext
  cp "$f" "$dst" && ASSETS+=("$dst")
done
ok "Linux: ${#ASSETS[@]} gói"

(cd "$OUT" && sha256sum nxbackup-* >SHA256SUMS)
ASSETS+=("$OUT/SHA256SUMS")

if (( DRY )); then
  trap - EXIT
  echo
  ok "Chạy thử xong, không đăng gì. File ở $OUT:"
  ls -lh "$OUT" | tail -n +2
  exit 0
fi

# ── Push + GitHub Release ────────────────────────────────────────────
if (( ! FROM_TAG )); then
  info "Push main + tag $NEW…"
  git push -q origin main
  git push -q origin "$NEW"
  PUSHED=1
fi
trap - EXIT

NOTES=$OUT/notes.md
if [[ -f CHANGELOG.md ]]; then
  awk -v h="## $NEW" 'index($0, h) == 1 {on = 1; next} on && /^## v/ {exit} on' CHANGELOG.md >"$NOTES"
fi
NOTE_ARGS=(--generate-notes)
[[ -s $NOTES ]] && NOTE_ARGS=(--notes-file "$NOTES")
gh release create "$NEW" "${ASSETS[@]}" --repo "$REPO" --title "nxbackup $NEW" "${NOTE_ARGS[@]}"
ok "GitHub Release $NEW"

echo
echo -e "  ${GREEN}Phát hành $NEW xong${NC}"
echo    "  Release:  https://github.com/$REPO/releases/tag/$NEW"
