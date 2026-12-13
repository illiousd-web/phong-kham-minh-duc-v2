# K6 — Tiếp đón và Hàng chờ trên WinUI

Dùng máy chủ thử với **dữ liệu giả**. [Hướng dẫn dựng máy trạm và CA HTTPS](WINUI_K5.md) tiếp tục áp dụng. Không dùng API HTTP loopback. Tiếp đón/hàng chờ gọi API qua token phiên của K5; client không lưu dữ liệu bệnh nhân, token hay khóa thao tác xuống đĩa và không log chúng.

## Tiếp đón

1. Tìm theo tên, mã hồ sơ hoặc điện thoại. Đối chiếu mã/ngày sinh trước khi chọn. Nếu chưa có hồ sơ, tạo bằng họ tên, ngày sinh YYYY-MM-DD và điện thoại (hai trường sau không bắt buộc).
2. Nếu có thể trùng, đối chiếu danh sách có mã hồ sơ, ngày sinh và số điện thoại đã che. Chỉ khi người dùng xác nhận mới gửi lại mã xác nhận máy chủ. Không tự gộp hoặc bỏ qua cảnh báo.
3. Bấm **Đưa vào hàng chờ**. Client gọi POST visits rồi POST queue theo ID/phiên bản vừa nhận. Nếu đã có lượt **registered**, tiếp tục lượt đó; nếu lượt đã nằm trong hàng, báo lượt hiện có. Không tạo thêm lượt. Mỗi bước ghi dùng khóa chống gửi trùng riêng, giữ nguyên dữ liệu/khóa khi chưa biết kết quả. Nếu mất kết nối, thử lại ngay trên màn đang mở. Sau khi đóng/đăng xuất, tra cứu hồ sơ và lượt trước khi thao tác tiếp, vì trạng thái thử lại chỉ nằm trong phiên.

## Hàng chờ

- Bảng 36 DIP, lấy các lượt đang hoạt động (kể cả qua ngày), có phân trang/tải lại. Quản lý được xem bảng này, không vì thế được mở hồ sơ bệnh nhân hay bắt đầu khám.
- Các nút Bắt đầu/Hủy/Chuyển phản ánh [ma trận trên máy chủ](BENH_NHAN.md#phân-quyền-thay-đổi-lượt-và-phiếu). Bắt đầu không có lý do. Hủy/Chuyển bắt buộc lý do trước khi gửi, máy chủ vẫn kiểm tra. Chuyển nhập ID số nội bộ của bác sĩ nhận đã được xác định; chưa có danh bạ chọn bác sĩ để không mở rộng quyền đọc người dùng. Tải lại bảng sau khi thử thao tác; nếu tải lại lỗi, không cho tiếp tục dùng hàng cũ để ghi.
- Bác sĩ/điều dưỡng dùng **Xem nhãn** để đọc chi tiết của bệnh nhân trong ngữ cảnh lượt. Ba nhãn có chữ “Có dị ứng”, “Không ghi nhận”, “Chưa xác minh”. Quản lý/lễ tân không có quyền lâm sàng chỉ thấy “Giới hạn quyền”; đây không phải trạng thái dị ứng. API tìm kiếm và bảng hàng chờ không tiết lộ dị ứng. Phiếu khám/Kê đơn K5 còn giữ chỗ, không đưa banner ra shell.
- F2 vẫn là Tiếp đón; F4 vẫn là xem trước bản in mẫu (không in hồ sơ thật). Máy chủ luôn quyết định quyền ghi cuối cùng.

Chạy từ gốc repo: `dotnet run --project client/Tests/Tests.csproj --configuration Release`. Kiểm thử client dùng HTTP handler giả cho hợp đồng, test TLS loopback thật cho tình huống chứng chỉ không được tin cậy; Rust CI dùng PostgreSQL thật cho phân quyền và chuyển trạng thái. Không thay nghiệm thu WinUI tương tác, trình đọc màn hình và thiết bị in trên Windows 11.
