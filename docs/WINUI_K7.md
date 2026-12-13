# K7 — Phiếu khám trên WinUI

Chỉ thay đổi máy trạm. Máy chủ, schema và API không đổi. Dùng máy chủ thử với dữ liệu giả khi kiểm thử; ứng dụng đọc và ghi trực tiếp theo [contract phiếu K4](PHIEU_KHAM.md), qua HTTPS với CA tin cậy như [K5](WINUI_K5.md).

## Mở và làm việc trên phiếu

- Bác sĩ mở **Hàng chờ → Mở phiếu** tại lượt đang khám do mình phụ trách. Mục **Phiếu khám** cũng mở được theo ID lượt (kể cả lượt đã hoàn tất của bác sĩ đó). Máy chủ vẫn quyết định quyền đọc/ghi.
- Đầu phiếu cho biết tên/mã bệnh nhân, ngày sinh, ID/số thứ tự/ngày lượt, bác sĩ và mốc tiếp đón hoặc ghi ảnh chụp nếu có. Không suy ra giờ bắt đầu hay giới tính khi contract không cung cấp. Phiếu đã chốt dùng tên/mã/ngày sinh và tên ICD lưu trong ảnh chụp; dị ứng đọc từ chi tiết bệnh nhân hiện tại, không ghi vào ảnh chụp.
- Hai cột theo Dots. Banner dị ứng cố định ngoài vùng cuộn nội dung của phiếu; chữ luôn kèm màu. Sinh hiệu lưới ba cột dùng bảy trường API (huyết áp tách tâm thu/tâm trương); không lưu nhịp thở hoặc ghi chú nội bộ vì contract chưa có. Ô trống bỏ khỏi JSON, không đổi thành 0. Trường thập phân nhận dấu chấm hoặc dấu phẩy, tối đa một chữ số; BMI lấy từ máy chủ cho bản đã lưu. Không dùng giới hạn kiểm tra đầu vào để chẩn đoán.
- ICD tra danh mục của máy chủ. **Nháp được lưu chưa có ICD chính** bằng cách bỏ trường `primary`. **Hoàn tất bắt buộc có ICD chính**, xác nhận trước khi gửi. Client lưu nháp nếu cần, gửi version nháp và visit_version, rồi tải lại ảnh chụp và khóa sửa.
- Điều chỉnh chỉ mở từ ảnh chụp hoàn tất. Lý do bắt buộc, không gửi rỗng. Máy chủ hiện trả 400 INVALID_FIELD cho lý do điều chỉnh không hợp lệ; client xử lý cả 422. Điều chỉnh theo revision, có khóa chống gửi trùng; tải lại bản mới và quay về chỉ xem.

## Nháp, xung đột và kết nối

Tự lưu sau 30 giây khi có thay đổi, không gửi chồng. Nội dung gửi là bản chụp của đúng lần lưu; sửa tiếp trong lúc đó vẫn là thay đổi chưa lưu. Không tự lưu phiếu chỉ xem hoặc khi chỉnh bản hoàn tất. Mất kết nối giữ phần chưa lưu trong RAM; trạng thái chỉ báo đã lưu khi máy chủ xác nhận. Khi kết quả POST không rõ, giữ nguyên yêu cầu và khóa khi thử lại.

`409 STALE_VERSION` (phiên bản nháp/lượt hoặc revision không còn hiện hành) dừng tự lưu. Có thể xem và sao chép tại chỗ rồi xác nhận tải lại từ máy chủ; không có ép ghi đè. Tải thất bại không thay nháp cục bộ. Rời phiếu, đăng xuất hoặc đóng cửa sổ đều cảnh báo nếu còn nội dung chưa xác nhận. Ứng dụng không tự sao chép vào clipboard, không ghi dữ liệu bệnh nhân, nháp hoặc token xuống đĩa và không log chúng.

F2 giữ Tiếp đón; F4 giữ xem trước mẫu in của K5/K6, không gửi phiếu thật hoặc nháp sang máy in trong K7. Kê đơn vẫn ngoài phạm vi.

## Kiểm thử

Từ gốc repo, chạy `dotnet run --project client/Tests/Tests.csproj --configuration Release`. Bộ kiểm thử dùng đồng hồ giả, HTTP handler thử hợp đồng và kiểm cấu trúc XAML. Windows CI biên dịch WinUI x64 và chạy cùng bộ test; không thay cho nghiệm thu trên Windows 11 với DPI, Narrator, cuộn phiếu, phím vật lý và thiết bị in.
