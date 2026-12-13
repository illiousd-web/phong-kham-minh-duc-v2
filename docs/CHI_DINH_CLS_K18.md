# K18 · Chỉ định cận lâm sàng và thu tiền

Base `82eaec85980af927fa426bf062fcec32e81b926d`. Dữ liệu thử GIẢ. Không nạp danh mục, người bệnh hay giá thật từ repo.

## S1–S5 đã chốt

| Mặc định | Hợp đồng K18 |
| --- | --- |
| S1 | Có thể ghi nhiều lần thu theo một chỉ định. Chỉ đồng nguyên dương, không thu vượt số còn lại; máy chủ tính tổng/đã thu/còn lại. Có thể ghi nhận thực hiện khi chưa thu hoặc mới thu một phần. Hai quầy cùng thu dựa trên dư nợ cũ chỉ một thao tác thắng. |
| S2 | Lễ tân xem chỉ định thật và thu theo ID; không tạo chỉ định, thêm mã dịch vụ hay sửa tổng. Thu K13 không nhận mã dành riêng cho CLS. |
| S3 | Bác sĩ gửi mã danh mục, không gửi giá. Máy chủ chụp tên, đơn giá và phiên bản bảng giá đang hiệu lực trong giao dịch tạo chỉ định. Đổi bảng giá không đổi chỉ định cũ. |
| S4 | Chỉ bác sĩ đang phụ trách lượt `in_progress` được tạo chỉ định và ghi nhận thực hiện. Máy chủ kiểm vai trò, sở hữu lượt và khóa lượt. Bác sĩ khác hoặc bác sĩ đã chuyển lượt không có quyền. |
| S5 | Không có cờ khẩn trong dữ liệu, API hay WinUI. API ghi từ chối trường lạ. |

## Danh mục và giá

K18 sử dụng mã dùng chung CLS 7 chữ số đang hoạt động trong `clinical_index` (K17, QĐ1227). Quản lý cấu hình giá trong bảng giá dịch vụ K13 với mã **`CLS_<mã>`**. Ví dụ **GIẢ**: `CLS_9000001` tương ứng `9000001`; giá thử **100.000 đồng**, không phải giá thực tế. Không tự suy giá hoặc ánh xạ PL01/PL02. Bảng giá dùng giới hạn K13 hiện có: tối đa 30 mã trong một phiên bản, tính cả mã CLS. Mã thiếu giá, ngừng dùng hoặc sai danh mục không tạo được chỉ định. Một mã chỉ được chỉ định một lần trong cùng lượt. Tiền khám và các dịch vụ K13 không có tiền tố đó tiếp tục luồng cũ.

Migration 017 chạy thủ công, không seed. Nếu một bảng giá K13 trước K18 đã dùng tiền tố `CLS_`, migration dừng để quản lý đối chiếu và xử lý xung đột; không âm thầm đổi loại dịch vụ lịch sử. K10 bảo toàn ba bảng CLS và các mã chuyển khoản khi sao lưu/khôi phục bản cùng schema. Giữ gói K17 để khôi phục bản sao schema 16 trước khi nâng cấp; không dùng gói K18 phục hồi trực tiếp bản sao schema 16.

## API và WinUI

Tuyến ở `/api/v2`, HTTPS. `Idempotency-Key` bắt buộc khi ghi; gửi lại đúng khóa/nội dung không tạo lần thứ hai, dùng lại khóa với nội dung khác bị từ chối. Phân trang theo `after`, `limit`, kết quả `{items,next}`.

| Tuyến | Điều kiện/Giá trị |
| --- | --- |
| `GET cls/available` | Bác sĩ tìm theo mã/tên trong danh mục đã có giá; `q` và `after` tùy chọn. |
| `GET cls/orders` | Lễ tân/quản lý đọc; bác sĩ phải cung cấp `visit_id` mình đang phụ trách ở `registered`, `waiting` hoặc `in_progress`. Trả số tiền và trạng thái do máy chủ tính. |
| `POST cls/orders` | `{visit_id,code}`. Bác sĩ hiện hành chỉ định, không nhận tiền hay ngưỡng do client truyền. |
| `POST cls/payments` | `{order_id,expected_remaining,amount,method,transaction_code?}`. Lễ tân thu tiền mặt/chuyển khoản, chuyển khoản có mã duy nhất toàn hệ thống K15. Khi số còn phải thu đã đổi, trả 409 để tải lại. |
| `POST cls/perform` | `{order_id}`. Bác sĩ chủ lượt ghi nhận một lần, không xét đã thu hay chưa. Không phải nhập hoặc duyệt kết quả xét nghiệm. |

WinUI có mục Cận lâm sàng; bác sĩ chọn lượt theo mã lượt và tra dịch vụ có giá, lễ tân chỉ chọn chỉ định do máy chủ trả về để thu, quản lý xem. Không tự gửi lại sau lỗi. Thu mỗi lần vào quyết toán K16 theo ngày ghi nhận; dư phải thu là số tại cuối kỳ, không cộng dồn giữa các ngày. Ngày đã khóa từ chối giao dịch tài chính ghi ngược. Không đổi phiếu K13, K15 hay dữ liệu đã quyết toán.

**Để sau:** hủy/hoàn/điều chỉnh chỉ định CLS, chỉ định lặp cùng mã, nút đánh dấu khẩn, thao tác kỹ thuật viên và nhập/duyệt kết quả, mẫu in CLS. Hủy lượt ngăn thu tiếp; khoản chưa xử lý không tự xóa khỏi sổ. Chưa nghiệm thu thao tác trên máy Windows 11 thật.
