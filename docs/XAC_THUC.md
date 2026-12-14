# K1 — Tài khoản, phiên và kiểm toán

## Khởi tạo

**HTTP thuần chỉ lắng nghe trên loopback.** Từ K2, để phục vụ LAN phải cấu hình [HTTPS nội bộ](HTTPS_NOI_BO.md) với SAN IP đúng IP LAN cụ thể và SAN DNS dưới .internal nếu khai báo tên. Cấm địa chỉ đại diện. Nếu không đặt biến TLS, API chỉ chấp nhận IPv4 trong dải `127.0.0.0/8` (trừ đuôi .0 và .255) và IPv6 `::1`. Có thể chỉ định cổng như `127.0.0.1:3100` hoặc `[::1]:3100`. Nếu chỉ ghi IP, cổng mặc định là 8082. Nếu không đặt biến, API dùng `127.0.0.1:8082`.

Chỉ thử với dữ liệu giả. Dùng CSDL riêng minhduc_v2 qua loopback hoặc Unix socket và đặt V2_DATABASE_URL, V2_BIND theo [hướng dẫn môi trường](MOI_TRUONG_CODEX.md). Từ gốc repo, chạy lần lượt các lệnh sau, thay phần trong ngoặc nhọn bằng tên tự chọn.

Từ schema 030, dùng DSN owner riêng để migrate, DSN app để chạy CLI nghiệp vụ, và khóa toàn vẹn theo [KN2](KN2.md).

```sh
cargo run --locked -p api -- migrate
cargo run --locked -p api -- bootstrap-admin <tên-đăng-nhập>
cargo run --locked -p api
```

CLI đọc mật khẩu ẩn trên terminal hoặc một dòng từ stdin khi chạy tự động. Không truyền mật khẩu trong đối số, không lưu trong lịch sử lệnh. Chỉ khởi tạo khi bảng người dùng trống. Khóa bảng trong giao dịch ngăn hai lệnh cùng thành công. Lệnh không dùng để khôi phục tài khoản.

Tên đăng nhập cố định gồm 1–64 ký tự a–z, 0–9, dấu chấm, gạch ngang hoặc gạch dưới. Mật khẩu có ít nhất 12 ký tự, tối đa 256 byte UTF-8 và không được toàn khoảng trắng. Băm Argon2id v19 với 19.456 KiB, 2 vòng, 1 luồng, salt ngẫu nhiên 16 byte, đầu ra 32 byte. Tối đa hai phép băm chạy đồng thời trong một tiến trình.

## Hợp đồng HTTP

Tiền tố `/api/v2/`. Gửi JSON cho yêu cầu có thân. Chỉ health và login công khai. Các yêu cầu khác dùng `Authorization: Bearer <token>`. Không đưa token vào URL, log hay phiếu hỗ trợ.

| Phương thức và đường dẫn | Quyền | Trường JSON hoặc kết quả |
|---|---|---|
| GET health | Công khai | Phiên bản ứng dụng, trạng thái CSDL và migration |
| POST login | Công khai | username, password → token |
| GET session | Có phiên | id, username, display_name, locked, roles |
| POST logout | Có phiên | Hủy phiên hiện tại |
| POST password | Có phiên | current_password, new_password |
| GET users | Quản trị | Danh sách hồ sơ, không có bản băm |
| POST users | Quản trị | username, display_name, password, roles → id |
| PATCH users | Quản trị | id, display_name |
| POST users/lock, POST users/unlock | Quản trị | id |
| POST users/roles | Quản trị | id, roles thay toàn bộ vai trò |
| POST users/reset-password | Quản trị | id, new_password |
| GET debts, POST debts | Thu ngân hoặc quản lý, loại trừ lễ tân | Chưa có nghiệp vụ |
| POST discounts/approve | Quản lý | Chưa có nghiệp vụ |

roles là mảng không rỗng, không trùng, dùng mã trong v2.roles gồm reception, doctor, nurse, lab, pharmacy, cashier, manager, admin, ksk. Một người có thể kiêm nhiệm. Lễ tân luôn bị chặn công nợ, kể cả khi kiêm thu ngân. Riêng quyền thu ngân không cho duyệt giảm phí. Quản trị không mặc nhiên có quyền tài chính. Quản trị viên không thể tự khóa, mở khóa, gán vai trò hay đặt lại mật khẩu cho chính mình qua API quản trị. Đổi mật khẩu cá nhân cần mật khẩu hiện tại.

Máy chủ trả 401 khi thiếu phiên hoặc phiên hết hạn, 403 khi thiếu quyền. Ba tuyến tài chính trả 501 sau khi qua kiểm quyền. K1 không đọc hoặc ghi tiền. Theo mục 5 của [yêu cầu](YEU_CAU_TOI_THIEU.md), cần duyệt gói thu tiền riêng để triển khai và kiểm thử BB-T7 với hai người cùng thu một lượt.

Từ [K14](KHO_K14.md), schema 11 thêm vai trò `stockkeeper` (Thủ kho). Quản trị tài khoản gán vai trò qua API K1; quyền quản trị hoặc quyền nhà thuốc không tự cấp quyền kho.

## Vòng đời và nhật ký

- Năm lần sai liên tiếp khóa 15 phút và hủy toàn bộ phiên. Thử trong thời gian khóa không gia hạn khóa. Đăng nhập thành công đặt lại bộ đếm. Lỗi chung cho tên không tồn tại, mật khẩu sai và tài khoản khóa. Trường locked biểu thị khóa quản trị.
- Token có 32 byte ngẫu nhiên từ hệ điều hành, gửi dạng 64 chữ số hex. CSDL chỉ giữ SHA-256 của chuỗi token. Hạn tuyệt đối 8 giờ, nhàn rỗi 30 phút, tính bằng đồng hồ PostgreSQL. Đổi hoặc đặt lại mật khẩu, khóa tài khoản hay thay vai trò đều hủy mọi phiên của tài khoản đó.
- Mỗi thao tác được bảo vệ khóa dòng người dùng, kiểm lại phiên và đọc vai trò trong giao dịch. BB-A2 được áp dụng trước khi thực hiện nghiệp vụ. Khi lỗi, giao dịch hủy cả thao tác và bản ghi kiểm toán.
- BB-A1 dùng thời điểm máy chủ, mã hành động, ID tác nhân và ID tài khoản đích. Đăng nhập thất bại chưa xác thực nên tác nhân để trống. Tài khoản không tồn tại không có ID đích. Hành động users.list chỉ toàn bộ danh sách. Không lưu thân yêu cầu hoặc tiêu đề xác thực. Trigger cấm UPDATE, DELETE và TRUNCATE. Khi triển khai cần tách quyền migration khỏi tài khoản dịch vụ để dịch vụ không thể vô hiệu hóa trigger.
- Chạy `cargo test --workspace --locked` theo hướng dẫn môi trường. Test xóa schema v2 bằng CASCADE trong hai CSDL thử dùng một lần. Test hết hạn điều chỉnh trực tiếp mốc thời gian thử, không thay đồng hồ máy chủ.
