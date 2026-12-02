# Changelog

## v0.1.0 [2026-12-02]

Bản đầu tiên: sao lưu toàn bộ máy Linux lên NAS, có giao diện để xem, chạy và khôi phục.

### Thêm
- Chụp snapshot btrfs trước khi sao lưu, nên file nào cũng ở trạng thái nhất quán, không bị nửa vời.
- Sao lưu bằng restic: chỉ gửi phần thay đổi, mã hoá trước khi rời máy. Đích là NAS qua SFTP hoặc một ổ gắn trong máy.
- Lịch tự chạy hằng ngày (mặc định 2 giờ sáng). Máy tắt lúc đến giờ thì chạy bù khi bật lại.
- Giao diện NX Backup và biểu tượng ở khay hệ thống: xem trạng thái, chạy ngay, xem các bản sao lưu, duyệt và khôi phục từng file hay thư mục từ bản sao lưu.
- Danh sách loại trừ (cache, node_modules, Docker…) bật/tắt từng mục; tự thêm luật riêng.
- Tự đặt mật khẩu sao lưu, đổi được mà không phải tải lại dữ liệu. Cài lại máy thì nhập mật khẩu cũ để dùng tiếp kho cũ.
- Gói `.deb` và `.rpm` có sẵn daemon và unit systemd, cài xong là chạy.

### Lưu ý
- Nguồn sao lưu mặc định gắn với layout btrfs của máy tác giả; máy khác cần sửa `/etc/nxbackup/config.toml`.
- Chỉ người trong nhóm `wheel` mới điều khiển được daemon.
