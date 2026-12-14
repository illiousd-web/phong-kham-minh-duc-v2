# K22: Lịch hẹn nội bộ và giấy hẹn A4

Gói 0.12.0, schema 25. Sao lưu trước và nâng cấp thủ công theo [triển khai](TRIEN_KHAI.md); không có down migration trong quy ước hiện tại. Dữ liệu minh họa và kiểm thử đều **GIẢ**. Không đặt lịch công khai, không gọi hàng chờ, không thu tiền, không SMS/Zalo, không thêm cấu hình nhà cung cấp hoặc thu thêm số điện thoại.

## Quyền, lịch và lưu vết

- Lễ tân và quản lý đọc, đặt, dời, hủy, cập nhật trạng thái, xem trước và cấp giấy hẹn. Bác sĩ, điều dưỡng, quản trị kỹ thuật và các vai trò khác không có quyền K22 riêng; tài khoản kiêm nhiệm dùng quyền lễ tân/quản lý nếu được cấp. Không mở rộng quyền truy cập bệnh án.
- Hẹn độc lập gắn bệnh nhân. Hẹn từ lượt khám có ID lượt nguồn cùng bệnh nhân để truy vết và lấy ngày nghiệp vụ cho nút hẹn nhanh. Lịch hẹn đến hay hoàn thành không tự đăng ký/đổi trạng thái lượt khám. Không thêm danh mục bác sĩ, phòng hay phân lịch tài nguyên.
- Trạng thái ban đầu là `scheduled`. Có thể chuyển sang `arrived`, `no_show` hoặc `cancelled`; chỉ `arrived` mới chuyển tới `completed`. Không ghi vắng mặt trước giờ hẹn. Ba trạng thái `completed`, `no_show`, `cancelled` là trạng thái cuối, không mở lại; tạo lịch hẹn mới nếu nghiệp vụ cần. Chỉ dời lịch còn `scheduled`; hủy cần lý do. Máy chủ không cho tạo/dời về quá khứ.
- `timestamptz` là thời điểm tuyệt đối. Ngày lịch theo `Asia/Ho_Chi_Minh`: lọc cả ngày đầu/cuối theo khoảng nửa mở ở hai mốc nửa đêm, không theo múi giờ máy trạm. Ví dụ giờ **GIẢ** 16:59:59 UTC thuộc ngày Việt Nam cũ, 17:00:00 UTC bắt đầu ngày Việt Nam mới. Cặp bệnh nhân–thời điểm không trùng trong các lịch ở trạng thái `scheduled` hoặc `arrived`. Mỗi thao tác ghi kiểm phiên bản/khóa CSDL, lịch sử và kiểm toán cùng giao dịch. Hẹn lại giữ cùng ID; sự kiện giữ giờ và trạng thái trước–sau, lý do hủy, người thực hiện và thời điểm. Audit chung không ghi nội dung hẹn.
- Hẹn nhanh +7/+14/+30 là cộng ngày lịch Việt Nam, lấy ngày lượt nguồn nếu có, hôm nay nếu không. Chỉ điền ngày đích `dd/MM/yyyy`, không đổi giờ đang chọn hoặc tự lưu. Có thể sửa ngày/giờ trước khi xác nhận. Chưa có quy ước giờ hẹn mặc định, nên tạo mới để trống giờ và yêu cầu người dùng chọn; hẹn lại giữ giờ cũ cho đến khi người dùng sửa.

## API

Các đường dẫn dưới đây có tiền tố `/api/v2/`, cần phiên HTTPS hợp lệ, trả `Cache-Control: no-store`. Không truyền tên bệnh nhân trong URL. Ngày lọc dạng ISO `YYYY-MM-DD`; giờ lưu RFC 3339 có múi giờ. Các POST ghi bắt buộc `Idempotency-Key` theo [K3](BENH_NHAN.md#gửi-lại-an-toàn); POST tìm kiếm chỉ đọc, không cần khóa.

| Tuyến | Dữ liệu chính |
|---|---|
| GET `appointments/{id}` | Chi tiết lịch và phiên bản hiện tại |
| GET `appointments` | Danh sách theo ngày/khoảng ngày, trạng thái, có thể lọc ID bệnh nhân |
| POST `appointments/search` | Bộ lọc `from/to/status/q/offset/limit`. Tìm theo tên không dấu hoặc mã. Kết quả `items/next`. Tối đa 31 ngày và 100 mục một trang. |
| POST `appointments/patients` | Tìm bệnh nhân để đặt hẹn; chỉ trả ID, mã và tên |
| POST `appointments` | `patient_id`, `visit_id` nếu có, `scheduled_at`, `reason`, `preparation` nếu có |
| POST `appointments/{id}/reschedule` | `version`, `scheduled_at` mới |
| POST `appointments/{id}/cancel` | `version`, `reason` |
| POST `appointments/{id}/status` | `version`, trạng thái đích |

Ngày lịch hẹn và ngày lọc phải nằm trong khoảng **01/01/1601–31/12/9999** theo ngày Việt Nam. Kiểm cả ngày sau khi đổi múi giờ; không tự cộng hẹn nhanh nếu kết quả vượt khoảng. Tạo hoặc hẹn lại vẫn cần thời điểm sau hiện tại. Lịch cũ có giờ ngoài khoảng trả `scheduled_at: null` khi đọc: WinUI báo ngày không hợp lệ, không tự điền ngày khác; máy chủ không sửa hoặc cấp giấy hẹn cho bản ghi đó.

Nội dung và lý do hủy: **1–500 ký tự Unicode**; ghi chú chuẩn bị: **tối đa 1.000**; từ khóa: **tối đa 120**. Đếm điểm mã Unicode trước khi chuẩn hóa khoảng trắng, không đếm byte UTF-8, đơn vị UTF-16 hay cụm chữ hiển thị. Không cắt ngắn khi nhập; nội dung đã nhập giữ dấu tổ hợp khi lưu/đọc, với quy tắc khoảng trắng và ký tự vô hình cũ. Giấy hẹn chuẩn hóa dấu khi dàn chữ. Riêng tuyến tạo hẹn có trần **19.024 byte JSON** để chứa cả biểu diễn Unicode thoát dài nhất của hai trường và các trường điều khiển; vượt trần ở POST lịch hẹn trả lỗi tiếng Việt `422 APPOINTMENT_FIELD` (trường `body`), không lưu dở dang. Hẹn lại chỉ đổi ngày giờ; không có trường lý do hẹn lại theo hợp đồng K22.

Từ chối thao tác không có quyền (403), không thấy lịch (404), trường không hợp lệ (422), phiên bản cũ, trùng lịch hoặc chuyển sai trạng thái (409). Đọc lại lịch để kiểm tra khi có xung đột; không tự ghi đè và không tự thử lại thao tác nhạy cảm. Quản lý dùng tìm kiếm theo phạm vi lịch hẹn, không được cấp quyền đọc hồ sơ chi tiết.

## Giấy hẹn

Dùng cơ chế xem trước/cấp bản K21 qua `printing/preview` và `printing/issue`, với `kind=appointment` và ID lịch; gửi `expected_count/preview_version/reprint` khi cấp theo hợp đồng K21. Giấy hẹn cố định A4 dọc, không thêm vào nhóm mặc định A4/A5/F4 của 10 chứng từ K21. Khung đầu lấy thông tin cơ sở từ cấu hình quản lý; dùng giờ Việt Nam kèm thứ, tên/mã bệnh nhân, lý do, ghi chú đã nhập, ngày cấp và khu vực ký. Không có số điện thoại hay thông tin bệnh án không cần cho giấy hẹn. Xem trước không tính lượt; in lại có dấu K21. Lịch đã hủy có nhãn **LỊCH HẸN ĐÃ HỦY**; sau khi trạng thái hoặc giờ hẹn thay đổi, tải lại xem trước để dùng bản hiện hành. Không tự gửi tới máy in.

## Câu hỏi cần duyệt

- Giữ quyền lịch hẹn cho lễ tân/quản lý hay bổ sung vai bác sĩ chỉ cho lượt phụ trách?
- Có cần quy định giờ mặc định hoặc giờ làm việc, danh sách phòng/bác sĩ và kiểm trùng tài nguyên? K22 chưa xem chúng là ràng buộc.
- Có cho hủy sau khi đã ghi nhận đến không? K22 không cho; ba trạng thái cuối không được mở lại.
- Chưa nghiệm thu máy in hoặc Windows 11 vận hành thật; thay đổi chỉ được thử bằng dữ liệu giả.

## Sao lưu và phục hồi

Danh mục sao lưu K10 biết hai bảng lịch và lịch sử. Sao lưu/khôi phục cả lịch, mốc hẹn cũ, sự kiện hủy, bộ đếm ID và chứng từ in đã cấp; đối chiếu bằng PostgreSQL dùng dữ liệu giả. Bản sao schema 24 vẫn phục hồi bằng phiên bản máy chủ tương ứng trước khi nâng cấp thủ công lên 25; không ép dùng khác phiên bản.
