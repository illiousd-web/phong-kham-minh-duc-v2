# K9 — Kê đơn trên WinUI

Chỉ thay máy trạm, không đổi [API K8](KE_DON_K8.md), CSDL hoặc CI. Dùng máy chủ thử, danh mục và hồ sơ giả để nghiệm thu. Trên màn K9, dữ liệu hiển thị và ghi được lấy qua HTTPS từ API thật; không dùng đơn/danh mục giả lập trong client.

## Mở và làm việc

- Bác sĩ phụ trách vào **Phiếu khám → Sang kê đơn** sau khi đã lưu nháp. Cũng có thể vào **Kê đơn** và nhập ID lượt. Mở lượt đã hoàn tất để xem đơn đã lưu, không sửa. Máy chủ quyết định quyền; client không mở rộng vai trò.
- Tìm thuốc bằng mã, tên hoặc hoạt chất; gửi chuỗi tìm kiếm cho máy chủ để áp dụng chuẩn hóa không dấu của K8. Danh mục và bảng đơn hiện đủ `ingredients[]` bằng chữ, cùng trạng thái thiếu/chưa xác minh. Không dùng thuốc danh mục chưa xác minh. Với đơn đã lưu, giữ ảnh chụp tên/thành phần và kiểm lại trạng thái theo danh mục hiện tại. Nếu danh mục đã đổi, phải chọn lại thuốc trước khi ghi thay vì tự áp liều cũ lên mục đã đổi.
- Bảng cho thêm/xóa/đổi thuốc, di chuyển dòng, nhập liều text và số lượng nguyên 1–99. Lỗi cục bộ và lỗi API có `line,field` hiển thị ngay đúng dòng/trường. Sai quyền, thiếu lý do từ server và mất kết nối báo riêng ở thanh trạng thái.
- Sau xác nhận ghi thành công mới báo đã lưu và đọc lại đơn. Nếu không xác nhận được kết quả, bản nhập chỉ giữ trong RAM. Không tự PATCH lại. Đóng màn, cửa sổ hoặc đăng xuất có cảnh báo khi còn thay đổi. Khi báo xác nhận hoặc version đã cũ, chỉ tải lại theo yêu cầu; báo trước nếu sẽ thay bản nhập. Không ép ghi đè.

## Hộp cảnh báo

| Mã | Nội dung và thao tác |
|---|---|
| `RX_ALLERGY_MATCH` | Dòng và hoạt chất/tên thuốc trùng, ghi nhận dị ứng; nút lưu vượt riêng, lý do bắt buộc. |
| `RX_ALLERGY_UNKNOWN` | Chưa đủ thông tin dị ứng, các dòng chưa thể đánh giá; nút lưu vượt riêng và lý do bắt buộc. |
| `RX_ALLERGY_REVIEW_REQUIRED` | Nguyên ghi nhận dị ứng tự do và toàn bộ dòng thuốc để đối chiếu; nút xác nhận đã đối chiếu, không nhập lý do lưu vượt. |
| `RX_INGREDIENTS_MISSING` | Dòng thuốc chưa đủ hoặc chưa xác minh hoạt chất; chỉ quay lại để thay thuốc/sửa danh mục. |
| `RX_CONFIRMATION_STALE`, `STALE_VERSION` | Bỏ cả hai loại token (kể cả token mới trong cảnh báo), chặn ghi đến khi chủ động tải lại; không ghi đè. |

Nút mặc định, nhận tiêu điểm ban đầu là **Quay lại sửa đơn**. Enter không gửi, không xác nhận và không tự gửi lại. Người dùng dùng chuột hoặc phím cách trên nút xác nhận riêng. Bất kỳ thay đổi dòng hoặc lần tải danh mục/dị ứng/đơn nào cũng bỏ token cũ; lý do chỉ dùng cho đúng lần xác nhận. Không lưu các dữ liệu này xuống đĩa. Banner ở riêng bên trên vùng cuộn của đơn, không phải banner toàn cục.

F2 vẫn là Tiếp đón nếu có quyền. F4 ở K9 chỉ mở mẫu trống xem trước, không gọi máy in. Không có giá, thanh toán, tồn kho hoặc cấp phát.

## Kiểm thử

Tại gốc repo: `dotnet run --project client/Tests/Tests.csproj --configuration Release`. Bộ test dùng HTTP handler thử contract và đếm PATCH; kiểm cấu trúc XAML/ràng buộc phím bổ sung cho kiểm tra logic. Cần nghiệm thu thêm tiêu điểm, Enter/phím cách thật, Narrator và bố cục theo DPI trên Windows 11. K8 chưa có catalog-version precondition ở lần ghi không cần xác nhận; client kiểm revision đang thấy, máy chủ vẫn dùng danh mục hiện hành và kiểm lại dị ứng tại thời điểm ghi.
