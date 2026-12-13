# K11 — Quản trị tài khoản trên WinUI

Chỉ đổi máy trạm. K11 dùng [hợp đồng K1](XAC_THUC.md) trên HTTPS đã xác thực của K5, giữ token phiên trong RAM và không thay đổi API, CSDL hay workflow. Nghiệm thu bằng tài khoản giả trên máy chủ thử.

- **Quản trị tài khoản** chỉ xuất hiện cho vai trò `admin` từ máy chủ. Tải danh sách trực tiếp qua `GET users` (tên đăng nhập, tên hiển thị, vai trò, khóa/mở). Điều hướng và kiểm tra trước khi gửi không thay thế quyền của API.
- **Tạo tài khoản** gửi `POST users`, chọn một hay nhiều mã vai trò K1. Lỗi trùng tên (`409 CONFLICT`) hiện ngay tại tên đăng nhập. Tên, tên hiển thị và vai trò đã chọn được giữ nếu gửi lỗi; mật khẩu phải nhập lại.
- **Đổi vai trò** gửi toàn bộ tập vai trò qua `POST users/roles`; hộp hỏi hiện tập hiện tại và tập mới. **Khóa / mở khóa** dùng `POST users/lock` hoặc `POST users/unlock`. **Đặt lại mật khẩu** tài khoản khác dùng `POST users/reset-password`. K1 thu hồi mọi phiên của tài khoản đích khi đổi vai trò, khóa hoặc đặt lại; mở khóa không khôi phục phiên đã thu hồi. Sau khi máy chủ xác nhận, client đọc lại danh sách; lỗi tải lại không gửi lại thao tác.
- **Đổi mật khẩu** ở cuối thanh điều hướng, cho mọi tài khoản có phiên. Gửi `POST password` với mật khẩu hiện tại và mật khẩu mới; bản nhập lại chỉ kiểm trên máy trạm. `403 FORBIDDEN` của tuyến này hiện lỗi tại mật khẩu hiện tại. Sau khi thành công, K1 thu hồi mọi phiên; máy trạm xóa phiên và trở về Đăng nhập, không dùng API quản trị để đổi mật khẩu của mình.
- Mỗi thao tác nhạy cảm đều có nút **Quay lại** mặc định, không kích hoạt thao tác bằng Enter. Thực thi bằng chuột hoặc phím cách khi đã chọn nút riêng. Tự khóa/tự gỡ quyền/tự sửa vai trò qua tuyến quản trị bị chặn đúng K1; không gọi tuyến khác để lách. Nếu bản danh sách thấy đang tác động đến quản trị viên mở khóa cuối cùng, hộp cảnh báo nêu rõ nguy cơ mất quyền quản trị và không có nút thực thi. K1 chỉ trả khóa quản trị `locked`, không trả khóa tạm do đăng nhập sai hoặc người đang trực tuyến. Kiểm tra của client dựa trên ảnh chụp danh sách, không phải hàng rào nguyên tử toàn máy chủ.
- Ô mật khẩu luôn che, không ghi ra clipboard, file, registry hoặc log. Ô được xóa khi chuyển form, hủy, gửi (trước khi đợi phản hồi), rời màn, đóng cửa sổ hay đăng xuất. Bản sao chuỗi tạm WinUI/.NET/HTTP chỉ sống trong RAM theo vòng đời xử lý và GC; không cam kết xóa vật lý mọi bản sao RAM hoặc crash dump của hệ điều hành.
- Mất mạng hoặc phản hồi không xác định kết quả: không tự gửi lại. Kiểm tra lại trạng thái trước khi gửi thao tác mới. F2 vẫn mở Tiếp đón theo vai trò; F4 các màn lâm sàng giữ nguyên, không có in thông tin tài khoản hoặc mật khẩu.

## Kiểm thử

Từ gốc repo: `dotnet run --project client/Tests/Tests.csproj --configuration Release`. Test client dùng bộ xử lý HTTP giả để kiểm contract, mã lỗi, số lần gửi và lần đọc lại; test cấu trúc kiểm tra tiêu điểm an toàn, Enter và dọn ô mật khẩu. CI dựng WinUI 3 x64 trên Windows.

Nghiệm thu Windows 11: thử tài khoản quản trị và tài khoản thường; mở từng hộp thoại và kiểm bằng phím Enter, Tab, phím cách, chuột và Narrator; thử trùng tên, tự khóa/tự hạ quyền, mất mạng và sai mật khẩu hiện tại; xác minh dữ liệu không nhạy cảm còn sau lỗi, các ô mật khẩu trống, và phải đăng nhập lại sau đổi mật khẩu.
