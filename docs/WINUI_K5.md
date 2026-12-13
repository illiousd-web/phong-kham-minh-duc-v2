# K5 — Khung máy trạm Minh Đức

Bản thử, chỉ dùng dữ liệu giả. K5 không đọc/ghi hồ sơ bệnh nhân, không gửi yêu cầu tiếp đón/khám/kê đơn và không dùng thiết bị in để in hồ sơ thật.

## Dựng và mở

Trên Windows 11 x64, chuẩn bị .NET SDK 10.0.405 và Windows App Runtime 1.8 x64 tương thích với Windows App SDK đã ghim trong Shell.csproj. Từ thư mục gốc:

```powershell
dotnet build client/Shell/Shell.csproj --configuration Release -p:Platform=x64
dotnet run --project client/Tests/Tests.csproj --configuration Release
```

Chạy Shell.exe trong thư mục đầu ra win-x64. Dùng địa chỉ gốc HTTPS như https://may-chu.internal:8443, đúng SAN, và [cài CA nội bộ vào kho tin cậy Windows](HTTPS_NOI_BO.md) theo hướng dẫn K2. Không nhập mật khẩu thật để thử. Không nhận URL HTTP, không chuyển hướng và không thay cơ chế xác minh chứng chỉ/tên máy của hệ điều hành. API cần đang chạy TLS (không dùng chế độ HTTP loopback).

Ứng dụng gọi POST /api/v2/login, sau đó GET /api/v2/session bằng bearer nhận được. Chỉ hiện giao diện làm việc sau khi máy chủ xác nhận danh tính/vai trò. Không lưu mật khẩu, token hoặc vai trò vào file, registry hay cấu hình; không log chúng. Đăng xuất xóa trạng thái và xóa vùng byte giữ token trước khi chờ POST /api/v2/logout; đóng cửa sổ hủy phiên **cục bộ**. Nếu POST không đến máy chủ, phiên máy chủ vẫn hết hạn theo K1. Bản sao chuỗi tạm của .NET trong HTTP/JSON chịu vòng đời GC, không cam kết xóa mọi vùng RAM hay crash dump của hệ điều hành.

## Điều hướng theo vai trò

| Màn | Mã vai trò từ GET /session |
|---|---|
| Tiếp đón | reception |
| Hàng chờ | reception, doctor, nurse |
| Phiếu khám | doctor |
| Kê đơn | doctor (trang giữ chỗ của luồng khám, không phải màn cấp thuốc) |

Gộp mục cho tài khoản kiêm nhiệm; vai trò không có màn K5 vẫn đăng nhập được nhưng không hiện mục ngoài phạm vi. Đây chỉ là lọc điều hướng UI, **không phải phân quyền nghiệp vụ**. API vẫn kiểm quyền theo K1/K3/K4. Bảng 36 DIP ở tỷ lệ 100% chỉ có hàng mẫu; cột dị ứng để trống vì API hàng chờ không trả dị ứng. Banner “Chưa xác minh” nằm ngoài vùng cuộn của riêng Phiếu khám/Kê đơn.

Nguồn thiết kế: file đã duyệt Minh-Duc-UI-Preview-v2.html của Dots. SVG trong Assets trích từ biến logo của bản đó, chỉ thêm namespace SVG và bỏ thuộc tính HTML. Theme.xaml tập trung màu/chữ theo CSS bản duyệt. Thanh trạng thái giữ bố cục trái/phải 32 DIP, dùng thông báo xác thực HTTPS thay dòng “ngoại tuyến” của bản mẫu. F2 vào Tiếp đón khi có mục này. F4 mở “Xem trước khi in” tại màn được phép; nút In mở giao diện in Windows cho trang mẫu, không tự in. Màn đăng nhập không có F2/F4 nghiệp vụ.

Test tự động kiểm vai trò, phím theo trạng thái, hợp đồng phiên, xóa token, từ chối chứng chỉ tự ký không tin cậy trên loopback và cấu trúc XAML. Đây không thay cho nghiệm thu mở cửa sổ, kiểm DPI, phím vật lý và máy in trên Windows 11.
