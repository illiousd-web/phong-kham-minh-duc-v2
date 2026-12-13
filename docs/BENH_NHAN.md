# K3 — Bệnh nhân, tiếp đón và hàng chờ

API máy chủ đang phát triển. Chỉ dùng dữ liệu giả. Chạy `cargo run --locked -p api -- migrate` trước khi khởi động máy chủ. Health phải trả `migration_version` bằng 3. Xem [xác thực](XAC_THUC.md) và [HTTPS trong LAN](HTTPS_NOI_BO.md).

## Hợp đồng và quyền

Tất cả đường dẫn dưới đây có tiền tố `/api/v2/`, cần `Authorization: Bearer <token>` và trả JSON với `Cache-Control: no-store`. Dùng JSON cho thân yêu cầu, giới hạn 8 KiB. Không đưa thông tin bệnh nhân, khóa hoặc token vào URL hay log. Dùng ID nội bộ khi truy vấn. Các trường không khai báo trong thân JSON bị từ chối.

| Tuyến | Vai trò được phép | Đầu vào |
|---|---|---|
| POST patients | Lễ tân | `full_name`, tùy chọn `birth_date`, `phone` |
| PATCH patients | Lễ tân | `id`, `version`, `patient` chứa các trường cần đổi |
| GET patients | Lễ tân, bác sĩ, điều dưỡng | `?id=1` |
| POST patients/search | Lễ tân, bác sĩ, điều dưỡng | `q`, tùy chọn `after`, `limit` |
| GET patients/allergies | Bác sĩ, điều dưỡng | `?patient_id=1&before=10&limit=25`, chỉ bắt buộc patient_id |
| POST patients/allergies | Bác sĩ, điều dưỡng | `patient_id`, `version` bệnh nhân, `state` và `details` khi có dị ứng |
| POST visits | Lễ tân | `patient_id` |
| GET visits | Lễ tân, bác sĩ, điều dưỡng | `?id=1` |
| PATCH visits | Lễ tân | `visit_id`, `version`, `status` bằng `cancelled` |
| POST queue | Lễ tân | `visit_id`, `version` lượt |
| GET queue | Lễ tân, bác sĩ, điều dưỡng | `?date=2026-12-13&status=waiting&after=0&limit=25`, chỉ bắt buộc date |
| PATCH queue | Bác sĩ | `visit_id`, `version`, `status` bằng `in_progress` hoặc `completed` |

Quyền gắn với vai trò K1. Một người có thể kiêm nhiệm. Quản trị không tự có quyền đọc hồ sơ. Lễ tân không được đọc nội dung khai thác dị ứng. Danh sách tìm kiếm và hàng chờ không trả thông tin dị ứng. Khi cần quyết định lâm sàng, bác sĩ hoặc điều dưỡng phải đọc chi tiết bệnh nhân.

### Gửi lại an toàn

Bốn POST tạo mới (`patients`, `patients/allergies`, `visits`, `queue`) bắt buộc đúng một header `Idempotency-Key`. Máy trạm sinh ngẫu nhiên ít nhất 16 byte, mã hóa thành 32–64 chữ số hex. Dùng khóa riêng cho mỗi thao tác, không dùng token phiên làm khóa. Lưu khóa và nội dung cho đến khi nhận kết quả. Nếu mất kết nối, giữ nguyên cả hai khi thử lại. POST tìm kiếm chỉ đọc nên không cần khóa.

- Khóa phân biệt hoa thường, phạm vi theo ID người dùng và tuyến, dùng được giữa các phiên của cùng người. Máy chủ kiểm lại quyền trước mỗi lần trả kết quả.
- Máy chủ lưu SHA-256 của khóa, HMAC-SHA-256 của lệnh đã phân tích với khóa do máy trạm gửi, và kết quả tạo ban đầu. Thứ tự trường JSON, khoảng trắng ngoài chuỗi và việc bỏ qua hoặc gửi null cho trường tùy chọn của POST không làm thay đổi lệnh. Thay đổi nội dung chuỗi được xem là lệnh khác.
- Cùng khóa, cùng lệnh trả lại HTTP 200 và kết quả gốc, kể cả khi bản ghi đã thay đổi. Không cấp số hay ghi audit tạo mới lần nữa. Dùng GET để lấy trạng thái mới nhất. Khác nội dung trả 409 `IDEMPOTENCY_CONFLICT`. Nếu giao dịch hủy thì khóa chưa được sử dụng. K3 chưa tự xóa các kết quả đã lưu.
- Giao dịch K1 giữ khóa dòng người dùng đến khi hoàn tất. Các yêu cầu cùng người được xử lý tuần tự. Khóa chính của `request_receipts` bảo vệ thêm ở CSDL. Không lưu thân yêu cầu, tên, số điện thoại, thông tin khai thác dị ứng hay khóa gốc trong bảng này.

### Bệnh nhân và dị ứng

`full_name` từ 1 đến 120 ký tự sau chuẩn hóa khoảng trắng và Unicode NFC. `birth_date` theo YYYY-MM-DD, không sau ngày Việt Nam hiện tại. `phone` có 7–15 chữ số, cho phép dấu + ở đầu. PATCH giữ trường không gửi, null xóa ngày sinh hoặc điện thoại. Không cho sửa mã. Tài liệu gốc chưa ấn định mẫu mã. K3 dùng `BN` và ID thập phân đệm ít nhất 8 chữ số, ví dụ `BN00000001`. Số lớn hơn 8 chữ số giữ nguyên. IDENTITY không quay vòng, mã sinh tự động có UNIQUE, trigger chặn đổi ID, xóa và TRUNCATE. Giao dịch hủy có thể làm khuyết số.

POST tạo bệnh nhân trả `id`, `code`, `version` và trạng thái ban đầu `allergy.state = unknown`. GET chi tiết trả thông tin hành chính, `active_visit_id` hoặc null và, khi có quyền lâm sàng, `allergy`. POST tìm kiếm theo một phần họ tên, mã đầy đủ hoặc điện thoại chính xác. Tên và mã không phân biệt hoa thường. Khi tìm tên, máy chủ bỏ dấu tiếng Việt và xem đ như d. Chuỗi rỗng trả danh sách theo ID. Không dùng quy tắc bỏ dấu tên bệnh nhân để đối chiếu thuốc.

| state | Ý nghĩa | details |
|---|---|---|
| unknown | Chưa khai thác, cảnh báo “Dị ứng chưa xác định” | null |
| none | Đã khai thác và không có dị ứng | null |
| present | Có dị ứng | Bắt buộc 1–1000 ký tự sau chuẩn hóa |

Ngay khi tạo bệnh nhân, máy chủ thêm dòng unknown. Mỗi lần khai thác hoặc đính chính thêm một dòng đầy đủ mới có `actor_id` và `recorded_at` UTC. POST trả ID dòng, patient_id và phiên bản bệnh nhân mới. Các lần ghi cùng bệnh nhân được tuần tự hóa bằng cập nhật version trước khi cấp ID lịch sử. Dòng ID mới nhất là trạng thái hiện hành. Thiếu lịch sử cũng trả unknown và cảnh báo. Trigger CSDL chặn UPDATE, DELETE, TRUNCATE. Chưa triển khai danh mục thuốc và khớp dị ứng khi kê đơn.

### Lượt khám và hàng chờ

Một lượt dùng chung `id` và `version` cho cả tiếp đón và hàng chờ. Chỉ một lượt hoạt động mỗi bệnh nhân trên mọi ngày, theo chỉ mục duy nhất có điều kiện. Khi gặp 409 `ACTIVE_VISIT`, tra `active_visit_id` trong GET patients rồi đọc lượt hiện có. Không tự hủy lượt qua ngày.

1. POST visits tạo `registered` với `queue_number` null. Lượt trả `id`, `patient_id`, `version`, `service_date`, `status`, `queue_number`. GET visits trả thêm `registered_at` UTC.
2. POST queue chuyển `registered` sang `waiting`, cấp số bằng phép tăng nguyên tử trên bộ đếm ngày trong giao dịch.
3. PATCH queue chuyển `waiting` sang `in_progress`, sau đó sang `completed`. Đây là trạng thái phục vụ, chưa triển khai phiếu khám hay chức năng gọi khám.
4. PATCH visits chỉ hủy từ `registered` hoặc `waiting`. Cả `completed` và `cancelled` là trạng thái cuối. Số đã cấp không dùng lại khi hủy.

`registered_at` là timestamptz do PostgreSQL cấp. Ngày phục vụ là cột sinh từ thời điểm này theo `Asia/Ho_Chi_Minh`, giữ nguyên khi đưa vào hàng chờ muộn. Ví dụ 16:59:59 UTC ngày 31/12/2024 thuộc 31/12, còn 17:00:00 UTC cùng ngày thuộc 01/01/2025. Mỗi ngày cấp số từ 1. GET queue chỉ trả lượt đã có số của ngày yêu cầu. Bỏ status trả mọi trạng thái đã vào hàng, kể cả đã hủy. Có thể lọc waiting, in_progress, completed hoặc cancelled.

Danh sách trả `items` và `next` (null nếu hết). Limit mặc định 25, từ 1 đến 100. Truyền next vào after cho bệnh nhân theo ID tăng hoặc hàng chờ theo số tăng. Lịch sử dị ứng theo ID giảm, truyền next vào before.

### Ví dụ chỉ dùng dữ liệu giả

Gửi POST patients với khóa mới và thân sau.

```json
{"full_name":"Bệnh nhân giả lập","birth_date":"2000-02-29"}
```

Nếu trả ID 1 và version 1, gửi POST visits với `{"patient_id":1}` và khóa mới. Với lượt ID 7, version 1, gửi POST queue với `{"visit_id":7,"version":1}` và một khóa khác. Dùng ID và phiên bản thực nhận cho từng bước. Bác sĩ có thể POST patients/allergies với `{"patient_id":1,"version":1,"state":"present","details":"Chất giả lập A"}` nếu phiên bản bệnh nhân vẫn là 1.

### Xung đột và kiểm toán

PATCH và POST thay đổi bản ghi hiện có cần phiên bản vừa đọc. Mỗi lần thành công tăng version nguyên tử trong cùng giao dịch. Dị ứng dùng version bệnh nhân. Các trạng thái hàng chờ dùng version lượt. Khi nhận 409 `STALE_VERSION`, tải lại và đối chiếu trước khi sửa. Không tự ghi đè. 409 `INVALID_TRANSITION` báo chuyển sai thứ tự. Dữ liệu sai hoặc thiếu khóa trả 400, phiên không hợp lệ 401, thiếu quyền 403, không tìm thấy hồ sơ 404, dịch vụ chưa sẵn sàng 503.

Migration 003 thêm `patients`, `allergy_history`, `visits`, `queue_counters`, `request_receipts` và hai khóa ngoại patient_id, visit_id vào audit_log. Nhật ký ghi người, thời điểm, hành động và ID đích khi có. Không ghi điều kiện tìm kiếm, nội dung hồ sơ hoặc thông tin xác thực. Bản ghi nghiệp vụ, kết quả chống trùng và audit cùng commit hoặc cùng hủy. Tách quyền migration khỏi tài khoản dịch vụ khi triển khai.
