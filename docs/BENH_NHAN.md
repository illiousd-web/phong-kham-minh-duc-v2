# K3 — Bệnh nhân, tiếp đón và hàng chờ

API máy chủ đang phát triển. Chỉ dùng dữ liệu giả. Chạy `cargo run --locked -p api -- migrate` trước khi khởi động máy chủ. Health phải trả `migration_version` bằng 7. Xem [xác thực](XAC_THUC.md) và [HTTPS trong LAN](HTTPS_NOI_BO.md).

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
| PATCH visits | Chủ lượt, quản lý hoặc lễ tân theo trạng thái | `visit_id`, `version`, `status` bằng `cancelled`, `reason` theo bảng bên dưới |
| POST visits/transfer | Chủ lượt hoặc quản lý | `visit_id`, `version`, `doctor_id` người nhận, `reason` bắt buộc |
| POST queue | Lễ tân | `visit_id`, `version` lượt |
| GET queue | Lễ tân, bác sĩ, điều dưỡng, quản lý | `?date=2026-12-13&status=waiting&after=0&limit=25`, tất cả tham số đều tùy chọn |
| PATCH queue | Bác sĩ | `visit_id`, `version`, `status` bằng `in_progress` hoặc `completed` |

Quyền gắn với vai trò K1. Một người có thể kiêm nhiệm. Quản trị không tự có quyền đọc hồ sơ. Lễ tân không được đọc nội dung khai thác dị ứng. K6 cho phép quản lý xem hàng chờ qua quyền đọc riêng, không cấp thêm quyền đọc chi tiết bệnh nhân, lượt khám hay quyền bắt đầu khám. Danh sách tìm kiếm và hàng chờ không trả thông tin dị ứng. Khi cần quyết định lâm sàng, bác sĩ hoặc điều dưỡng phải đọc chi tiết bệnh nhân.

### Gửi lại an toàn

Bốn POST tạo mới (`patients`, `patients/allergies`, `visits`, `queue`) bắt buộc đúng một header `Idempotency-Key`. Máy trạm sinh ngẫu nhiên ít nhất 16 byte, mã hóa thành 32–64 chữ số hex. Dùng khóa riêng cho mỗi thao tác, không dùng token phiên làm khóa. Lưu khóa và nội dung cho đến khi nhận kết quả. Nếu mất kết nối, giữ nguyên cả hai khi thử lại. POST tìm kiếm chỉ đọc nên không cần khóa.

- Khóa phân biệt hoa thường, phạm vi theo ID người dùng và tuyến, dùng được giữa các phiên của cùng người. Máy chủ kiểm lại quyền trước mỗi lần trả kết quả.
- Máy chủ lưu SHA-256 của khóa, HMAC-SHA-256 của lệnh đã phân tích với khóa do máy trạm gửi, và kết quả tạo ban đầu. Thứ tự trường JSON, khoảng trắng ngoài chuỗi và việc bỏ qua hoặc gửi null cho trường tùy chọn của POST không làm thay đổi lệnh. Thay đổi nội dung chuỗi nghiệp vụ được xem là lệnh khác. Trường xác nhận `confirm_duplicates` được loại khỏi nội dung tính HMAC để lần thử lại vẫn nhận đúng kết quả gốc.
- Cùng khóa, cùng lệnh trả lại HTTP 200 và kết quả gốc, kể cả khi bản ghi đã thay đổi. Không cấp số hay ghi audit tạo mới lần nữa. Dùng GET để lấy trạng thái mới nhất. Khác nội dung trả 409 `IDEMPOTENCY_CONFLICT`. Nếu giao dịch hủy thì khóa chưa được sử dụng. K3 chưa tự xóa các kết quả đã lưu.
- Giao dịch K1 giữ khóa dòng người dùng đến khi hoàn tất. Các yêu cầu cùng người được xử lý tuần tự. Khóa chính của `request_receipts` bảo vệ thêm ở CSDL. Không lưu thân yêu cầu, tên, số điện thoại, thông tin khai thác dị ứng hay khóa gốc trong bảng này.

### Bệnh nhân và dị ứng

`full_name` từ 1 đến 120 ký tự sau chuẩn hóa khoảng trắng và Unicode NFC. `birth_date` theo YYYY-MM-DD, không sau ngày Việt Nam hiện tại. `phone` có 7–15 chữ số sau khi bỏ khoảng trắng và các dấu phân cách `- . ( ) /`, cho phép dấu + ở đầu. Nếu chưa có số, bỏ trường hoặc gửi null. PATCH giữ trường không gửi, null xóa ngày sinh hoặc điện thoại. Không cho sửa mã. Tài liệu gốc chưa ấn định mẫu mã. K3 dùng `BN` và ID thập phân đệm ít nhất 8 chữ số, ví dụ `BN00000001`. Số lớn hơn 8 chữ số giữ nguyên. IDENTITY không quay vòng, mã sinh tự động có UNIQUE, trigger chặn đổi ID, xóa và TRUNCATE. Giao dịch hủy có thể làm khuyết số.

POST tạo bệnh nhân trả `id`, `code`, `version` và trạng thái ban đầu `allergy.state = unknown`. GET chi tiết trả thông tin hành chính, `active_visit_id` hoặc null và, khi có quyền lâm sàng, `allergy`. POST tìm kiếm theo một phần họ tên, mã đầy đủ hoặc điện thoại chính xác. Tên và mã không phân biệt hoa thường. Khi tìm tên, máy chủ bỏ dấu tiếng Việt và xem đ như d. Chuỗi rỗng trả danh sách theo ID. Không dùng quy tắc bỏ dấu tên bệnh nhân để đối chiếu thuốc.

| state | Ý nghĩa | details |
|---|---|---|
| unknown | Chưa khai thác, cảnh báo “Dị ứng chưa xác định” | null |
| none | Đã khai thác và không có dị ứng | null |
| present | Có dị ứng | Bắt buộc 1–1000 ký tự sau chuẩn hóa |

Ngay khi tạo bệnh nhân, máy chủ thêm dòng unknown. Mỗi lần khai thác hoặc đính chính thêm một dòng đầy đủ mới có `actor_id` và `recorded_at` UTC. POST trả ID dòng, patient_id và phiên bản bệnh nhân mới. Các lần ghi cùng bệnh nhân được tuần tự hóa bằng cập nhật version trước khi cấp ID lịch sử. Dòng ID mới nhất là trạng thái hiện hành. Thiếu lịch sử cũng trả unknown và cảnh báo. Trigger CSDL chặn UPDATE, DELETE, TRUNCATE. Chưa triển khai danh mục thuốc và khớp dị ứng khi kê đơn.

### Cảnh báo hồ sơ có thể trùng

Máy chủ kiểm tra cả POST patients và PATCH patients trên dữ liệu sau khi áp dụng thay đổi. Khi sửa, loại trừ chính ID đang sửa. Cảnh báo nếu **tên chuẩn hóa trùng** và có ít nhất một trong hai thông tin cùng giá trị ở cả hai hồ sơ.

- `name_birth_date` khi cùng ngày sinh.
- `name_phone` khi cùng điện thoại đã chuẩn hóa. Ví dụ `090 000 0123`, `+84 (90) 000-0123` và `84900000123` đều có khóa `0900000123`. Tìm theo điện thoại cũng dùng khóa này.
- Tên sử dụng cùng quy tắc tìm kiếm. Loại ký tự vô hình theo BB-D2, chuẩn hóa Unicode, gộp khoảng trắng, chuyển chữ thường, bỏ dấu kết hợp và đổi đ thành d. Không coi hai giá trị thiếu là bằng nhau. Cùng tên nhưng thiếu cả hai thông tin đối chiếu không đủ để chặn. Khác tên vẫn được dùng chung số điện thoại.

Trong giao dịch PostgreSQL READ COMMITTED, máy chủ lấy khóa tư vấn theo tên chuẩn hóa trước khi đọc ứng viên. Khi sửa, khóa cả tên cũ và mới theo thứ tự tăng của giá trị băm. Đọc lại phiên bản dưới khóa dòng. Hai yêu cầu đồng thời cùng tên phải lần lượt kiểm tra cả ngày sinh và điện thoại. Khóa trùng do băm chỉ làm tăng thời gian chờ.

Ví dụ phản hồi HTTP 409 với dữ liệu giả. Trường mã xác nhận dưới đây chỉ là ký hiệu minh họa.

```json
{
  "status": 409,
  "code": "DUPLICATE_PATIENT",
  "message": "Cảnh báo trùng hồ sơ. Kiểm tra lại danh sách trước khi xác nhận. Nếu danh sách trống, bỏ xác nhận cũ và thử lại",
  "candidates": [{
    "code": "BN00000001", "full_name": "Đặng Mẫu", "birth_date": "2000-01-01",
    "phone_masked": "***123", "reasons": ["name_birth_date", "name_phone"]
  }],
  "confirmation_token": "<mã do máy chủ cấp>"
}
```

1. Lễ tân đối chiếu toàn bộ ứng viên. Nếu đúng bệnh nhân, dùng hồ sơ sẵn có. Không tự gộp hồ sơ hoặc tự gửi xác nhận. Danh sách chỉ hiện ba số cuối điện thoại hoặc null.
2. Nếu quyết định vẫn tạo hoặc sửa, gửi lại đúng yêu cầu với trường chuỗi `confirm_duplicates` ở cấp ngoài cùng, bằng `confirmation_token` vừa nhận. PATCH đặt trường này cạnh `id`, `version`, `patient`. POST giữ nguyên `Idempotency-Key`. Cảnh báo 409 không ghi bệnh nhân, bản ghi thành công hay kết quả chống trùng. Sau khi tạo thành công, gửi lại cùng khóa và dữ liệu có hoặc không kèm xác nhận đều nhận kết quả cũ.
3. Mã HMAC-SHA-256 ràng buộc người thực hiện, thao tác, khóa POST hoặc ID và phiên bản PATCH, dữ liệu đề nghị và toàn bộ danh sách ứng viên theo ID, gồm phiên bản và thông tin nhận diện chưa che. Không dùng cờ boolean. Máy chủ tính lại trước khi ghi. Nếu danh sách hoặc thông tin thay đổi, kiểm lại cảnh báo mới. Khi không còn ứng viên mà vẫn gửi mã cũ, máy chủ trả danh sách rỗng và mã null, cần thử lại không kèm mã. Phiên bản hồ sơ đích cũ trả `STALE_VERSION`.
4. Khóa ký ngẫu nhiên chỉ nằm trong bộ nhớ tiến trình. Khởi động lại máy chủ sẽ yêu cầu xác nhận lại các cảnh báo đang chờ. Không đưa mã vào log. Khi quyết định ghi dù có trùng, audit lưu người thực hiện, thao tác `patient.create` hoặc `patient.edit`, hồ sơ đích và `reviewed_patient_ids` chứa ID các ứng viên đã xác nhận.

### Lượt khám và hàng chờ

Một lượt dùng chung `id` và `version` cho cả tiếp đón và hàng chờ. Chỉ một lượt hoạt động mỗi bệnh nhân trên mọi ngày, theo chỉ mục duy nhất có điều kiện. Khi gặp 409 `ACTIVE_VISIT`, dùng `active_visit` trong phản hồi gồm `id`, `patient_id`, `version`, `status`, `service_date`, `queue_number` và `carried_over`. Mở lượt hiện có để tiếp tục, hoàn tất hoặc hủy đúng quyền rồi mới đăng ký lại. Không tự hủy lượt qua ngày.

1. POST visits tạo `registered` với `queue_number` null. Lượt trả `id`, `patient_id`, `version`, `service_date`, `status`, `queue_number`, `doctor_id` (null nếu chưa phân công). GET visits trả thêm `registered_at` UTC.
2. POST queue chuyển `registered` sang `waiting`, cấp số bằng phép tăng nguyên tử trên bộ đếm ngày trong giao dịch.
3. PATCH queue chuyển `waiting` sang `in_progress`, sau đó sang `completed`. Đây là trạng thái phục vụ, xem [K4](PHIEU_KHAM.md) về phiếu khám. Chưa triển khai chức năng gọi khám.
4. PATCH visits hủy theo bảng quyền bên dưới. Cả `completed` và `cancelled` là trạng thái cuối. Số đã cấp không dùng lại khi hủy.

`registered_at` là timestamptz do PostgreSQL cấp. Ngày phục vụ là cột sinh từ thời điểm này theo `Asia/Ho_Chi_Minh`, giữ nguyên khi đưa vào hàng chờ muộn. Ví dụ 16:59:59 UTC ngày 31/12/2024 thuộc 31/12, còn 17:00:00 UTC cùng ngày thuộc 01/01/2025. Mỗi ngày cấp số từ 1.

**GET queue không truyền date** trả tất cả lượt đang hoạt động trên mọi ngày, gồm registered chưa có số, waiting và in_progress. Có thể lọc từng trạng thái này. `carried_over` bằng true khi lượt còn hoạt động và ngày phục vụ trước ngày hiện tại tại Việt Nam. Thứ tự tăng theo ngày phục vụ, số thứ tự (chưa có số xếp cuối ngày), thời điểm tiếp đón và ID lượt.

**GET queue có date** chỉ trả lượt của ngày phục vụ đó, kể cả chưa vào hàng, đã hoàn tất hoặc đã hủy. Có thể lọc bất kỳ trạng thái hợp lệ nào. Qua nửa đêm không tự chuyển ngày, cấp lại số hay đóng lượt. Lượt registered hôm trước vào hàng hôm sau vẫn dùng bộ đếm của ngày tiếp đón. Ví dụ lượt số 7 lúc 23:59 vẫn là số 7 lúc 00:01. Lượt mới của ngày mới lấy số từ bộ đếm riêng.

Danh sách trả `items` và `next` (null nếu hết). Limit mặc định 25, từ 1 đến 100. Truyền nguyên next vào after cho bệnh nhân hoặc hàng chờ, giữ bộ lọc. Với hàng chờ nhiều ngày hoặc lượt chưa đánh số, next là chuỗi chứa vị trí sắp xếp. Khi lọc ngày và trang kết thúc ở lượt đã có số, next vẫn là số như trước. Lịch sử dị ứng theo ID giảm, truyền next vào before.

### Phân quyền thay đổi lượt và phiếu

| Thao tác | Người được phép | Điều kiện |
|---|---|---|
| Đăng ký và đưa vào hàng chờ | Lễ tân | Đăng ký tạo lượt mới; đưa vào hàng chờ từ `registered`. |
| Bắt đầu | Bác sĩ được phân công | Không cần lý do. Nếu lượt chờ chưa có chủ, bác sĩ đầu tiên bấm bắt đầu nhận lượt trong cùng giao dịch. |
| Sửa nháp, hoàn tất K3/K4, điều chỉnh phiếu | Bác sĩ phụ trách hiện tại | Chỉ điều chỉnh phiếu đã hoàn tất. Nếu có nháp, hoàn tất qua phiếu K4. |
| Hủy lượt `waiting` | Chủ lượt, quản lý hoặc lễ tân | Bắt buộc có lý do. Không hủy lượt mới đăng ký chưa vào hàng chờ. |
| Hủy lượt `in_progress` | Chủ lượt hoặc quản lý | Bắt buộc có lý do. Giữ nháp và khóa sửa. |
| Chuyển lượt `waiting` hoặc `in_progress` | Chủ lượt hoặc quản lý | Bắt buộc có lý do; chuyển cho bác sĩ khác có tài khoản đang hoạt động. |
| Hủy hoặc chuyển lượt `completed` / `cancelled` | Không ai | Trạng thái cuối. |

`PATCH /api/v2/visits` nhận `visit_id`, `version`, `status: "cancelled"` và `reason`. `POST /api/v2/visits/transfer` nhận `visit_id`, `version`, `doctor_id` (người nhận) và `reason`; trả lượt với chủ và phiên bản mới, giữ trạng thái, số hàng chờ và nháp. Nếu lượt vẫn đang chờ, chỉ bác sĩ được chuyển đến mới có thể bắt đầu.

Quyền, trạng thái và phiên bản được kiểm tra dưới khóa dòng của lượt. Từ K6:

- Nếu bác sĩ thiếu quyền **chủ lượt**, trả HTTP 403 với JSON gồm `status: 403`, `code: "khong_phai_chu_luot"` và `message` tiếng Việt. Áp dụng cho PATCH queue (bắt đầu/hoàn tất), PATCH visits (hủy), POST visits/transfer, PATCH exams, POST exams/finish và POST exams/corrections. POST visits và POST queue vẫn kiểm tra vai trò lễ tân, không đòi chủ lượt vì đây là bước tạo và đưa vào hàng chờ.
- Thiếu vai trò trả 403 `FORBIDDEN`, xung đột phiên bản hoặc trạng thái trả 409. Không ghi thay đổi khi từ chối.
- Kiểm lý do sau khi kiểm quyền, trạng thái và phiên bản. Hủy/chuyển cả lượt đang chờ và đang khám phải có lý do. Thiếu trường, null, rỗng hoặc chỉ còn khoảng trắng sau chuẩn hóa trả HTTP 422: hủy dùng `CANCEL_REASON`, chuyển dùng `INVALID_FIELD` kèm `field: "reason"`. Dài quá 500 ký tự sau chuẩn hóa hoặc chứa NUL vẫn trả 400. Không áp dụng quy tắc 422 này cho lý do điều chỉnh phiếu K4.

Không ghi bí mật hay nội dung bệnh án trong lý do. Hủy ghi `visit.cancel`; chuyển ghi `queue.transfer` với người chuyển, chủ trước, người nhận và lý do trong cùng giao dịch. Khi hủy, hoàn tất hoặc chuyển cùng phiên bản chỉ một thay đổi được ghi.

### Ví dụ chỉ dùng dữ liệu giả

Gửi POST patients với khóa mới và thân sau.

```json
{"full_name":"Bệnh nhân giả lập","birth_date":"2000-02-29"}
```

Nếu trả ID 1 và version 1, gửi POST visits với `{"patient_id":1}` và khóa mới. Với lượt ID 7, version 1, gửi POST queue với `{"visit_id":7,"version":1}` và một khóa khác. Dùng ID và phiên bản thực nhận cho từng bước. Bác sĩ có thể POST patients/allergies với `{"patient_id":1,"version":1,"state":"present","details":"Chất giả lập A"}` nếu phiên bản bệnh nhân vẫn là 1.

### Xung đột và kiểm toán

PATCH và POST thay đổi bản ghi hiện có cần phiên bản vừa đọc. Mỗi lần thành công tăng version nguyên tử trong cùng giao dịch. Dị ứng dùng version bệnh nhân. Các trạng thái hàng chờ dùng version lượt. Khi nhận 409 `STALE_VERSION`, tải lại và đối chiếu trước khi sửa. Không tự ghi đè. 409 `INVALID_TRANSITION` báo chuyển sai thứ tự. Dữ liệu sai hoặc thiếu khóa trả 400, phiên không hợp lệ 401, thiếu quyền 403, không tìm thấy hồ sơ 404, dịch vụ chưa sẵn sàng 503.

Migration 003 thêm `patients`, `allergy_history`, `visits`, `queue_counters`, `request_receipts` và hai khóa ngoại patient_id, visit_id vào audit_log. Migration 004 thêm khóa điện thoại sinh tự động cho cả hồ sơ đã có, chỉ mục không duy nhất, đồng hồ chung của hàng chờ và các cột kiểm toán xác nhận trùng, hủy lượt. Không gộp hay xóa hồ sơ trùng lịch sử. Nhật ký ghi người, thời điểm, hành động và ID đích khi có. Không ghi điều kiện tìm kiếm, nội dung hồ sơ hoặc thông tin xác thực. Bản ghi nghiệp vụ, kết quả chống trùng và audit cùng commit hoặc cùng hủy. Migration 006 bổ sung chủ lượt và nhật ký bàn giao; lấy lại chủ lượt cũ từ sự kiện `queue.start` gần nhất. Tách quyền migration khỏi tài khoản dịch vụ khi triển khai.
