# Khung V2-0A

> Đây là mô tả lịch sử V2-0A. Từ [K1](XAC_THUC.md), phiên bản CSDL là 2, có xác thực và phân quyền. Cả hai bộ test API và store đều xóa schema v2 trong CSDL thử riêng.

**Bản mới CHƯA thay thế bản cũ.** Bản cũ tiếp tục vận hành. Dùng kiểm kê 247 thao tác trong [tài liệu kiến trúc](../../docs/KIEN_TRUC_RUST_WINUI.md) làm đầu vào cho V2-1 và V2-1.1. Không nhập, đọc hoặc ghi dữ liệu cũ ở giai đoạn này.

## Biên crate

| Crate | Trách nhiệm |
|---|---|
| domain | Kiểu thuần, không phụ thuộc HTTP, CSDL hoặc thư viện chạy ngoài std. Proptest chỉ dùng khi kiểm thử. |
| store | tokio-postgres kết nối bất đồng bộ tới PostgreSQL riêng và chạy SQL có phiên bản. Không có ORM hay mô hình nghiệp vụ. |
| api | Axum trên Tokio, serde_json cho phản hồi kỹ thuật, middleware chung cho mã yêu cầu. Chỉ cần store ở bước này. |

Giữ tên ngắn theo trách nhiệm trong workspace riêng, không xuất bản crate. Khóa phụ thuộc trong Cargo.lock. Khi chạy chỉ cần dịch vụ và PostgreSQL cục bộ, không gọi Internet. Để dựng ngoại tuyến cần chuẩn bị toolchain và cache phụ thuộc theo lockfile trước.

## Tiền và thời gian

Money chứa số đồng Việt Nam nguyên i64. Cộng, trừ và nhân số lượng trả Result, lỗi Overflow nếu ngoài miền. Tính kết hợp của phép cộng áp dụng khi cả hai cách nhóm có tổng trung gian biểu diễn được. Không dùng số thực. Không định nghĩa phép chia. Đọc đúng dạng xuất, ví dụ `1.250.000 đ`, `−1.250.000 đ` với dấu trừ U+2212. Không ngầm đổi dấu, bỏ số 0 thừa hoặc làm tròn đầu vào.

Quy ước thời gian cho mã sau này là dùng mốc UTC cho thời điểm, đổi sang Asia/Ho_Chi_Minh khi tính ngày địa phương hoặc hiển thị dd/mm/yyyy HH:mm. Ngày lịch không tự chuyển múi giờ. Nhận thời điểm tường minh trong hàm thuần. Chưa chọn kiểu cột.

## HTTP và lỗi

Mặc định 127.0.0.1:8082. Chỉ đặt V2_BIND thành IPv4 riêng kèm cổng cụ thể trong mạng thử cô lập nếu cần thử LAN. Từ chối địa chỉ đại diện và IP công cộng. Chưa có TLS cho HTTP hoặc kết nối PostgreSQL, chưa có xác thực. Không mở cho mạng vận hành.

GET /api/v2/health trả version bản dựng, database_ok và migration_version. Chỉ có thể gọi health sau khi máy chủ đã mở cổng. Khi không kết nối được hoặc không đọc được phiên bản trong 3 giây, trả 503 và phiên bản migration null. database_ok chỉ báo đã thiết lập kết nối. Khung hiện mở kết nối cho từng lần dò.

Mỗi yêu cầu qua router nhận X-Request-Id do máy chủ tạo, tăng trong một tiến trình. Tra log stderr bằng request_id và trạng thái HTTP. Không log URL kết nối, dữ liệu đầu vào, SQL hoặc stack. Lỗi có code ổn định, message tiếng Việt và status trùng mã HTTP. NOT_FOUND tương ứng 404, METHOD_NOT_ALLOWED 405, DATABASE_UNAVAILABLE 503. Không phân nhánh theo câu thông báo.

## Migration

Chạy riêng lệnh migrate trước khi phục vụ. Chỉ có store/migrations/001.sql tạo schema v2 và bảng siêu dữ liệu v2.schema_migrations. Mỗi bước lấy khóa tư vấn PostgreSQL trong giao dịch, đọc lại phiên bản sau khi có khóa, chạy SQL và ghi số phiên bản rồi commit. Khi lỗi, giao dịch bước đó bị hủy, giữ các bước đã commit. Khóa được giải phóng theo giao dịch. Chỉ thêm bước kế tiếp vào cuối danh sách STEPS, không sửa bước đã phát hành, không tự commit bên trong SQL, không chạy lùi. Lệnh báo lỗi nếu phiên bản đích khác phiên bản hỗ trợ.

## Kiểm thử

Chuẩn bị hai CSDL PostgreSQL dùng một lần trên cụm thử độc lập. Đặt V2_STORE_TEST_URL trỏ tới v2_store_test và V2_API_TEST_URL kết thúc bằng /v2_api_test. Không dùng chung với phiên kiểm thử khác. Test store xóa bảng phiên bản và schema thử trước khi chạy. Thiếu cấu hình thì test thất bại. Cài cargo-audit và cargo-deny, chạy trong v2/

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo audit
cargo deny check licenses
```

CI Linux và Windows tạo cụm PostgreSQL tạm. Kiểm 10.000 bộ ba số nguyên với kết quả chuẩn i128, hai biên i64, dạng chuỗi sai, rollback DDL và dữ liệu, hai kết nối cùng chạy migration, chạy lại, HTTP thật qua loopback, phản hồi lỗi và mã yêu cầu. Audit cần nguồn dữ liệu tư vấn bảo mật khi kiểm CI.

## CHƯA QUYẾT — chờ V2-1

- Miền nghiệp vụ, schema, quy tắc chuyển dữ liệu từ bản cũ.
- Xác thực, vai trò, phiên và audit nghiệp vụ.
- Chia và làm tròn tiền.
- API contract nghiệp vụ và tương tác với WinUI 3, chi tiết tiếp tục ở V2-1.1.

## Kiểm tương thích trước khi mở cổng

Money giữ riêng trường số đồng. Dùng `Money::from_dong`, `Money::zero` hoặc đọc chuỗi chuẩn, lấy bản sao giá trị bằng `dong()`.

Khi đã có bảng phiên bản, lịch sử phải có đủ 1..N, mỗi số đúng một lần. Bảng rỗng, thiếu hoặc trùng phiên bản là lỗi. Trước khi mở cổng và trong khóa migration, ứng dụng từ chối lịch sử sai hoặc CSDL mới hơn mã, không tự sửa hay hạ phiên bản. Máy chủ chỉ mở cổng khi phiên bản CSDL bằng LATEST. Khi chưa có bảng, phiên bản là 0. Hiện LATEST = 1 nên 0 cũng là trường hợp duy nhất thấp hơn LATEST. Nếu thiếu migration, máy chủ dừng và báo hai phiên bản, không tự cập nhật. Từ thư mục v2 chạy `cargo run --locked -p api -- migrate` rồi khởi động lại.

Nếu CSDL thay đổi trong khi máy chủ đang chạy, health kiểm lại và trả 503 với MIGRATION_HISTORY_INVALID (phiên bản null) hoặc DATABASE_NEWER (kèm phiên bản CSDL). Nếu phát hiện ngay khi khởi động thì tiến trình dừng trước khi mở cổng, chỉ có thông báo tiếng Việt ở stderr.
