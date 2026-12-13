# K8 — API kê đơn thử nghiệm

Chỉ dùng dữ liệu giả. Gói này không làm WinUI, không làm in đơn thật/cấp phát/kiểm tra tương tác thuốc/liều lâm sàng và không thay đổi phiếu K4/K7. Chạy `cargo run --locked -p api -- migrate` trước; health đọc schema 7. Xem [HTTPS](HTTPS_NOI_BO.md), [xác thực](XAC_THUC.md) và [phiếu khám](PHIEU_KHAM.md).

## Danh mục thử

`docs/drugs.fake.csv` **không phải danh mục thuốc thật** và không có dữ liệu bệnh nhân. Dùng lệnh dưới với phiên quản trị nhập tại lời nhắc ẩn (không truyền token trên dòng lệnh):

```text
cargo run --locked -p api -- import-drugs docs/drugs.fake.csv
```

CSV UTF-8 (có thể có BOM), mỗi bản ghi trên một dòng vật lý. Tiêu đề bắt buộc `code,name,ingredient,strength`. Mã dài 1–64 ký tự ASCII in hoa/số, cho phép dấu chấm và gạch nối sau ký tự đầu. Tên, hoạt chất và hàm lượng là chữ hiển thị gốc, mỗi trường 1–300 ký tự và có chữ hoặc số sau chuẩn hóa, không phải dữ liệu liều lâm sàng. Một giá trị hoạt chất đúng theo danh mục, không cấu trúc nhiều chất hay suy luận họ thuốc trong K8. Khóa tên/hoạt chất chuẩn hóa giới hạn 1.024 byte. Sai định dạng, trùng mã hoặc trùng khóa tên trong file hay đụng tên của mã khác trong CSDL đều hủy cả lần nhập. Nạp lại cùng mã và dữ liệu không nhân đôi, không tăng revision. Khi nội dung hiển thị đổi, revision tăng. Không tự gộp, tự đổi mã, hoặc xóa thuốc vắng trong file. Hai mã khác nhau có thể có cùng hoạt chất; không tự đánh đồng là cùng thuốc.

Một hàm `domain::drugs::drug_key` dùng khi nạp, tìm và đối chiếu: chuẩn hóa Unicode, bỏ dấu (cả đ/Đ), hạ chữ, bỏ ký tự vô hình/định dạng và gộp khoảng trắng Unicode. Tên gốc để hiển thị không bị ghi đè bằng khóa. Khi so dị ứng, K8 tìm **chuỗi từ đầy đủ** của tên thuốc hoặc hoạt chất trong chi tiết dị ứng đã chuẩn hóa. Dấu câu ngăn từ; không đối chiếu một phần của từ, không diễn giải lời phủ định, đồng nghĩa, tên thương mại bên ngoài danh mục hay họ thuốc. Dị ứng K3 còn là văn bản, không phải mã chất chuẩn hóa; đối chiếu này chỉ là chốt bảo vệ, không chứng minh an toàn lâm sàng.

## Tuyến và dữ liệu

Tiền tố `/api/v2/`. Cần HTTPS, `Authorization: Bearer <token>`; phản hồi `Cache-Control: no-store`. Dùng JSON, giữ giới hạn 8 KiB. Không ghi token, nội dung bệnh nhân hoặc lý do vào log HTTP.

| Phương thức | Điều kiện | Đầu vào và kết quả |
|---|---|---|
| GET `drugs` | Bác sĩ | `q` tìm một phần mã/tên/hoạt chất đã chuẩn hóa; `after` lấy trang sau. Trả `items` tối đa 50, mỗi mục có `code,name,ingredient,strength,revision`; `next` là mã mốc hoặc null. |
| GET `prescriptions` | Bác sĩ là chủ lượt hiện tại | `?visit_id=…`; trả đơn hiện lưu, hoặc 404 nếu chưa có. Dữ liệu đơn đã lưu vẫn đọc được sau hoàn tất, không tự sửa theo danh mục mới. |
| PATCH `prescriptions` | Bác sĩ là chủ lượt, lượt `in_progress`, có nháp phiếu K4 | Gửi `visit_id,version,items`, tùy chọn `confirmation_token,override_reason`; thay toàn bộ đơn. `version=0` tạo; sửa dùng version vừa đọc. |

Phiếu K4 được định danh bằng `visit_id` ở cả nháp và ảnh chụp. Đơn có một khóa chính là ID đó (FK đến lượt); bệnh nhân suy ra từ lượt. Không nhận ID bệnh nhân/phiếu khác trong thân JSON, và không nhận tên thuốc/hoạt chất cũng như dữ liệu cảnh báo dị ứng do client tự khai. Hoàn tất lượt khóa sửa đơn; điều chỉnh phiếu K4 không có trường đơn thuốc và không mở đường đổi đơn đã khóa.

Ví dụ thân JSON **chỉ kiểm thử với danh mục giả**:

```json
{"visit_id":1,"version":0,"items":[{"drug_code":"FAKE01","dosage":"Hướng dẫn giả lập A","quantity":1}]}
```

Danh sách không rỗng. Chọn mã có trong danh mục; không lặp cùng thuốc. Liều dùng là trường chữ bắt buộc, không chứa NUL, tối đa 500 ký tự (giới hạn kỹ thuật). Số lượng là số nguyên 1–99 như bản Dots; không có kiểm tra ngưỡng liều lâm sàng. Phản hồi thành công `{visit_id,version,items}`; từng dòng giữ `drug_code,name,ingredient,strength,dosage,quantity,catalog_revision` tại thời điểm lưu.

## Dị ứng, lỗi và xác nhận

- `unknown` (kể cả thiếu lịch sử) hoặc bản `present` chỉ chứa ký tự vô hình/dấu câu (không còn từ nào sau chuẩn hóa) chặn toàn đơn và trả từng số dòng. `present` chặn các dòng có tên hoặc hoạt chất trùng. `none` hoặc `present` không khớp thì lưu bình thường. Không ghi một phần và không coi `unknown` là không dị ứng.
- Sau khi nhận cảnh báo, hiển thị `allergy` (ID, trạng thái gốc, chi tiết), `blocking_lines` (số dòng từ 1, mã, tên và hoạt chất) và `review_items` (toàn bộ dòng, gồm liều, số lượng và revision danh mục). Dùng mã lỗi để phân biệt chốt chặn, không suy từ trạng thái gốc khi bản đánh giá không đọc được. Chỉ gửi lại `confirmation_token` khi người dùng xác nhận rõ và nhập `override_reason` (1–500 ký tự có nội dung). Không tự gửi lại xác nhận.
- HMAC SHA‑256 phía máy chủ buộc mã xác nhận vào bác sĩ, lượt (cả version lượt), bệnh nhân, version đơn, ID/trạng thái/chi tiết bản dị ứng hiện hành và toàn bộ dòng theo thứ tự, gồm liều, số lượng và revision danh mục. Đổi nội dung, đổi lịch sử dị ứng, bàn giao lượt, bản đơn mới hoặc đổi danh mục làm mã cũ không dùng được để lưu nội dung mới. Khởi động lại máy chủ cũng vô hiệu hóa mã chờ. Một lần lưu thành công tăng version, không thể phát lại mã để ghi thêm.
- Với `RX_CONFIRMATION_STALE`, client phải hiển thị lại đánh giá. Chỉ có mã mới nếu vẫn bị chặn; nếu hiện không bị chặn thì gửi lại không kèm mã/lý do. Không chuyển lý do đã nhập sang lần xác nhận mới một cách tự động.

| HTTP | Mã | Ý nghĩa |
|---|---|---|
| 403 | `khong_phai_chu_luot` | Bác sĩ không phải chủ lượt; mọi tuyến đơn. Vai trò không phải bác sĩ trả `FORBIDDEN`. |
| 404 | `RECORD_NOT_FOUND` | Không có lượt hoặc chưa có đơn được lưu. |
| 409 | `EXAM_LOCKED`, `RX_EXAM_REQUIRED` | Lượt không cho ghi hoặc cần lưu nháp phiếu trước. |
| 409 | `STALE_VERSION` | Đơn đã đổi; đọc lại, không tự ghi đè. |
| 409 | `RX_ALLERGY_UNKNOWN`, `RX_ALLERGY_MATCH` | Cổng dị ứng chặn; trả `allergy_state,allergy,blocking_lines,review_items,confirmation_token`. |
| 409 | `RX_CONFIRMATION_STALE` | Mã cũ/không hợp lệ; đánh giá mới như trên. |
| 422 | `RX_OVERRIDE_REASON` | Đã có xác nhận đúng nhưng thiếu/null/rỗng lý do sau chuẩn hóa. |
| 400 | `RX_DRUG_NOT_FOUND`, `RX_DUPLICATE_DRUG`, `RX_LINE_INVALID` | Sai dòng thuốc/liều/số lượng; trả `line` và `field`. Trường bắt buộc bị bỏ hoặc sai kiểu JSON trả lỗi input hiện có. |

## Giao dịch và audit

Kiểm tra quyền dùng `authorize_visit`. Giao dịch READ COMMITTED giữ khóa lượt đến commit, kiểm version đơn và sự tồn tại của nháp. Khóa dòng bệnh nhân xung đột với mọi lần K3 ghi lịch sử dị ứng, đọc lịch sử sau khi có khóa để dùng ảnh chụp mới. Khóa chia sẻ bảng danh mục xung đột khi nhập; đánh giá từ một trạng thái danh mục giữ đến commit. Cập nhật đơn và audit cùng giao dịch, lỗi audit cũng hủy ghi đơn. Lần lưu lại luôn đánh giá dị ứng hiện tại, không coi quyết định ghi trước đó là quyền lưu vượt lâu dài.

Audit bất biến ghi bác sĩ, thời điểm và ID lượt/phiếu/đơn (cùng ID nghiệp vụ). `rx.override` lưu version đơn, loại chặn, dòng thuốc liên quan tại thời điểm đó, ảnh chụp dị ứng và lý do; không lưu mã xác nhận. `rx.save` và `rx.view` không ghi nội dung bệnh nhân/đơn. Coi audit vượt là thông tin nhạy cảm, chỉ truy cập trong phạm vi quản trị được phép. Không xuất nhật ký này lên repo công khai.
