<p align="center"><img src=".github/icon.png" width="128" alt="nxbackup"></p>

# nxbackup

Sao lưu toàn hệ thống của máy này lên NAS, dùng btrfs snapshot để dữ liệu nhất
quán và restic để dedup + mã hoá.

## Giấy phép

[![CC BY-NC-SA 4.0](https://img.shields.io/badge/license-CC%20BY--NC--SA%204.0-lightgrey.svg)](https://creativecommons.org/licenses/by-nc-sa/4.0/deed.vi)

Mã nguồn nxbackup theo **[CC BY-NC-SA 4.0](LICENSE)** — © 2026 Hồ Thái Thăng (@thangho98):

- **BY** — dùng lại phải ghi công tác giả và dẫn link repo gốc.
- **NC** — **không dùng cho mục đích thương mại** (không bán, không đưa vào sản phẩm/dịch vụ thu tiền).
- **SA** — bản sửa đổi phải phát hành **cùng giấy phép** này (công khai mã nguồn của bản sửa).

## Kiến trúc

```
┌─────────────────┐   Unix socket, JSON-lines    ┌──────────────────────┐
│  GUI (Tauri)    │ ───────────────────────────► │  nxbackupd (root)    │
│  chạy dưới user │ ◄─────────────────────────── │  systemd service     │
└─────────────────┘   reply + event tiến độ      └──────────┬───────────┘
                                                            │
                                        ┌───────────────────┴─────────────┐
                                        │ 1. btrfs snapshot -r các subvol │
                                        │ 2. bind-mount về /run/…/mnt     │
                                        │ 3. restic backup                │
                                        │ 4. xoá snapshot                 │
                                        └─────────────────────────────────┘
```

GUI không cần quyền root: mọi việc cần root do daemon làm. Quyền truy cập được
kiểm soát bằng chủ sở hữu socket (`root:wheel`, chmod 0660), nên chỉ user trong
nhóm `wheel` mới điều khiển được.

## Vì sao snapshot trước khi backup

Backup trực tiếp từ filesystem đang chạy sẽ bắt được file ở trạng thái nửa vời.
Snapshot btrfs là nguyên tử và gần như không tốn gì, nên không có lý do bỏ qua.

Các subvolume được bind-mount về một đường dẫn **cố định** (`/run/nxbackup/mnt`)
thay vì đường dẫn có timestamp. Restic nhận diện snapshot cha theo path; nếu
path đổi mỗi lần chạy thì restic coi như dữ liệu mới hoàn toàn và mất tác dụng
incremental.

Hệ quả: path lưu trong repo có tiền tố `/run/nxbackup/mnt`. Daemon tự chuyển đổi
qua lại nên GUI luôn hiển thị đường dẫn thật, và khôi phục dùng cú pháp
`snapshotID:subpath` của restic để bỏ tiền tố.

## Layout btrfs của máy này

| Filesystem | Subvolume | Mount | Backup |
|---|---|---|---|
| nvme0n1p2 | `@` | `/` | có |
| nvme0n1p2 | `@root` | `/root` | có |
| nvme0n1p2 | `@srv` | `/srv` | có |
| nvme0n1p2 | `@cache` | `/var/cache` | không (cache) |
| nvme0n1p2 | `@tmp` | `/var/tmp` | không (tạm) |
| nvme0n1p2 | `@log` | `/var/log` | không |
| sda1 `homedisk` | `@home` | `/home` | có |
| nvme0n1p1 | — (vfat) | `/boot` | có, bind-mount |

`@cache`, `@tmp`, `@log` là subvolume riêng nên trong snapshot của `@` chúng chỉ
là thư mục rỗng — không cần loại trừ thêm.

`/boot` cũng là mount riêng nên cũng rỗng trong snapshot của `@`, nhưng nội dung
của nó — kernel, initramfs, `intel-ucode.img`, `limine.conf`, `EFI/` — lại đúng
là thứ máy cần để boot sau khi khôi phục. Nó là vfat, không snapshot được, nên
nguồn này dùng `bind_path` thay cho `subvol`: daemon bind-mount thẳng `/boot`
(read-only) vào cây snapshot. Đổi lại, `/boot` được đọc *sống* chứ không nguyên
tử như các subvolume — chấp nhận được vì nó chỉ đổi lúc cập nhật kernel.

## Cài đặt

### Từ gói (Debian/Ubuntu, Fedora)

Tải `.deb` hoặc `.rpm` ở trang [Releases](https://github.com/oh-my-oops/nxbackup/releases).
Gói có cả giao diện, daemon và unit systemd; cài xong daemon và lịch backup tự bật.

```bash
sudo apt install ./nxbackup-vX.Y.Z-linux-x86_64.deb    # Debian/Ubuntu
sudo dnf install ./nxbackup-vX.Y.Z-linux-x86_64.rpm    # Fedora
sudo usermod -aG wheel $USER                           # chỉ nhóm wheel điều khiển được daemon; đăng nhập lại
```

Nguồn sao lưu mặc định đang gắn với layout btrfs của máy tác giả (xem bảng ở
trên). Máy khác phải sửa `[[sources]]` trong `/etc/nxbackup/config.toml` cho
đúng UUID và subvolume của mình trước lần backup đầu.

### Từ mã nguồn (Arch/CachyOS…)

```bash
sudo packaging/install.sh          # daemon + systemd unit + bật lịch
cd gui && bun install && bun run tauri build --no-bundle
sudo install -Dm755 ../target/release/nxbackup-gui /usr/local/bin/nxbackup-gui
```

Sau khi cài, mở **NX Backup** từ menu ứng dụng, hoặc dùng dòng lệnh:

```bash
nxbackupd status        # trạng thái, lần chạy cuối
nxbackupd run-backup    # chạy ngay, chờ xong, exit code phản ánh kết quả
```

## Cấu hình

`/etc/nxbackup/config.toml` (GUI sửa file này qua daemon):

- `[repo]` — `kind = "sftp"` với host/user/port/path, hoặc `kind = "local"`
- `[[sources]]` — subvolume nào cần backup. Nguồn có `bind_path` thì bind-mount
  đường dẫn thật thay vì snapshot (dùng cho `/boot`)
- `[[excludes]]` — pattern loại trừ, bật/tắt từng cái trong GUI. Luật tự thêm
  trong GUI có `custom = true` và chỉ những luật đó mới xoá được
- `[schedule]` — cú pháp `OnCalendar` của systemd; daemon ghi vào drop-in
  `nxbackup-backup.timer.d/schedule.conf` và reload systemd
- `[retention]` — `keep_last`/`daily`/`weekly`/`monthly`/`yearly`

Kết nối SSH dùng `/etc/nxbackup/ssh_config` do daemon sinh ra. Nhờ vậy nút "Thử
kết nối" đi đúng đường mà backup sẽ đi, kể cả khoá và cổng.

## Mật khẩu sao lưu — đọc phần này

Lần đầu mở app, bạn phải tự đặt mật khẩu (tối thiểu 12 ký tự) trước khi backup
được. Daemon không tự sinh mật khẩu, và không có mật khẩu thì mọi job đều bị từ
chối ngay.

**Quên mật khẩu là mất toàn bộ backup.** restic không có cửa sau, không có cách
đặt lại. Hãy cất nó vào trình quản lý mật khẩu ngay sau khi đặt.

Mật khẩu được lưu ở `/etc/nxbackup/repo-password` (chmod 0600, root). File này
bắt buộc phải có: backup theo lịch chạy bằng root lúc 2 giờ sáng, không có ai gõ
mật khẩu hộ. Nó không phải bản sao lưu — ổ hỏng là mất luôn file, nên thứ thật
sự cứu bạn là mật khẩu bạn còn nhớ.

Đổi mật khẩu ở tab **Cấu hình → Mật khẩu sao lưu**. Đổi xong mật khẩu cũ hết tác
dụng ngay; dữ liệu đã sao lưu không bị mã hoá lại và không phải tải lên lại,
restic chỉ bọc lại master key.

### Cài lại máy, dùng lại repo cũ

Cài nxbackup lên máy mới, trỏ vào đúng thư mục repo trên NAS, rồi nhập mật khẩu
cũ. Daemon thử mật khẩu với repo trước khi lưu: sai thì báo lỗi và không ghi đè,
đúng thì nhận lại toàn bộ snapshot cũ.

## Khôi phục

Mặc định GUI khôi phục ra thư mục tạm để đối chiếu trước, an toàn hơn ghi đè
trực tiếp. Khôi phục toàn hệ thống lên máy đang chạy có thể làm máy không boot
được — trường hợp đó nên boot từ USB rồi restore.

Khôi phục thủ công bằng restic:

```bash
sudo restic -r sftp:nxbackup-target:/Backup/nxbackup \
  -o sftp.args="-F /etc/nxbackup/ssh_config" \
  --password-file /etc/nxbackup/repo-password \
  restore latest:/run/nxbackup/mnt/home/alice/Projects \
  --target /tmp/khoi-phuc
```

### Khôi phục khi máy này không còn

Không cần nxbackup, chỉ cần restic và mật khẩu. Máy nào cũng được, hệ điều hành
nào cũng được:

```bash
restic -r sftp:user@nas:/Backup/nxbackup snapshots   # restic sẽ hỏi mật khẩu
restic -r sftp:user@nas:/Backup/nxbackup restore latest --target /tmp/khoi-phuc
```

Đây là lý do mật khẩu phải là thứ bạn nhớ được, chứ không phải chuỗi ngẫu nhiên
nằm trên cái ổ vừa hỏng.

Snapshot có gốc là `/run/nxbackup/mnt`, bên trong là nguyên cây hệ thống — kể cả
`/boot`, nên bung ra là có sẵn kernel, initramfs và cấu hình Limine. Vẫn phải tự
tạo lại phân vùng, tạo subvolume và cài lại bootloader vào ESP; backup không lo
được phần đó.

Khoá SSH tới NAS nằm ở `/etc/nxbackup/id_ed25519` — trên chính cái ổ có thể đã
hỏng. Nếu không lấy được nó thì đăng nhập NAS bằng mật khẩu (`restic -r
sftp:user@nas:...` sẽ hỏi), hoặc mount share qua SMB rồi trỏ restic vào đường dẫn
local. Repo restic chỉ là một thư mục, đường nào tới cũng được.

## Log

Hai nơi, ghi song song:

```bash
journalctl -u nxbackup-backup.service -S today   # lần chạy theo lịch
less /var/log/nxbackup/nxbackup.2026-09-05.log   # một file mỗi ngày, giữ 60 ngày
```

journald bị giới hạn dung lượng (500 MB trên máy này) nên chỉ giữ được vài ngày,
mà lỗi backup thường tới lúc cần mới đi tìm. Vì vậy daemon giữ thêm bản của
riêng nó ở `/var/log/nxbackup/`, xoay vòng mỗi ngày.

Chi tiết từng dòng của một job — output của restic — mang target `nxbackup::job`
và **chỉ vào file**. Nếu cho nó ra stdout luôn thì khi chạy theo lịch mỗi dòng sẽ
xuất hiện hai lần trong journald, dưới hai unit khác nhau, vì `nxbackupd
run-backup` đã chuyển tiếp sẵn rồi.

Nhờ vậy backup bấm tay từ GUI cũng để lại dấu vết: trước đây chúng chỉ đi qua
socket tới GUI đang mở, đóng app là mất sạch, journald chỉ còn đúng dòng "job N
kết thúc".

## Phát triển

```bash
cargo test --workspace        # test protocol
cargo build --workspace
cd gui && bun test            # test bộ chuyển đổi lịch chạy
cd gui && bun run tauri dev   # GUI với hot reload
```

Build GUI để cài đặt phải dùng `bun run tauri build --no-bundle`. Chạy
`cargo build -p nxbackup-gui` sẽ ra binary trỏ vào dev server và mở lên chỉ thấy
trang trắng.

## Icon

Nguồn duy nhất là `gui/src-tauri/icons/icon.svg`. Sửa file đó rồi chạy:

```bash
./packaging/make-icons.sh      # cần rsvg-convert và imagemagick
```

Script sinh lại mọi kích thước, file .ico/.icns, và bản có chấm đỏ cho tray lúc
backup thất bại. Tray, launcher và taskbar đều dùng chung ảnh này — trước đây
tray lấy logo mặc định của Tauri còn `.desktop` trỏ vào icon `drive-harddisk`
của theme, nên hai chỗ hiện hai hình khác nhau.

## Ngôn ngữ

Giao diện có tiếng Việt và tiếng Anh, từ điển ở `gui/src/locales/`. Menu tray
dựng bằng Rust nên không đọc được từ điển; frontend đẩy chuỗi sang qua lệnh
`set_tray_labels` mỗi khi đổi ngôn ngữ. Thông báo lỗi do daemon trả về luôn là
tiếng Việt, không dịch.

Daemon chạy thử không qua systemd:

```bash
sudo ./target/debug/nxbackupd daemon
```
