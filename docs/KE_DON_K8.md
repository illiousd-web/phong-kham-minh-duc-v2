# K8 — API kê đơn thử nghiệm

Chỉ dùng dữ liệu giả. K8 không làm WinUI, không in đơn thật/cấp phát/kiểm tra tương tác hoặc liều lâm sàng, không thay đổi luồng phiếu K4/K7. Chạy `cargo run --locked -p api -- migrate` trước; health đọc schema 9. Xem [HTTPS](HTTPS_NOI_BO.md), [xác thực](XAC_THUC.md) và [phiếu khám](PHIEU_KHAM.md).

## Danh mục và từng hoạt chất (C1)

`docs/drugs.fake.csv` **không phải danh mục thuốc thật** và không có dữ liệu bệnh nhân. Chạy lệnh dưới, nhập token phiên quản trị ở lời nhắc ẩn:

```text
cargo run --locked -p api -- import-drugs docs/drugs.fake.csv
```

CSV UTF-8 (có thể có BOM), mỗi bản ghi một dòng. Giữ tiêu đề `code,name,ingredient,strength`. Mã ASCII in hoa/số, 1–64 ký tự, cho phép chấm/gạch nối sau ký tự đầu. Ô `ingredient` là **danh sách tên riêng**, phân cách bằng dấu chấm phẩy ASCII (`Chất Mẫu Một;Chất Mẫu Hai`); một tên vẫn là danh sách một phần tử. Không dùng dấu cộng, phẩy, slash, gạch đứng, dấu & hoặc chấm phẩy Unicode làm dấu ngăn ngầm. Thiếu thành phần hoặc có hoạt chất trùng khóa trong cùng thuốc hủy toàn lô. Tên thuốc, ô hoạt chất và hàm lượng đều tối đa 300 ký tự; tên hiển thị giữ nguyên nội dung từng thành phần. Khóa tên/hoạt chất chuẩn hóa tối đa 1.024 byte. Lô sai format, mã trùng hoặc trùng khóa tên với mã khác hủy nguyên tử. Không tự gộp mã thuốc; hai thuốc khác có thể chứa cùng hoạt chất.

Migration 008 giữ nguyên một dòng lịch sử cho mỗi giá trị hoạt chất v7 và đánh dấu chưa xác minh vì v7 không bảo đảm trường chữ tự do là một hoạt chất đơn. Cần nạp lại CSV theo từng hoạt chất trước khi kê những thuốc này. Không tự tách hay đoán nghĩa dữ liệu cũ. Nhập lại danh mục đã xác minh, cùng mã và cùng nội dung, không nhân đôi hoặc tăng revision. Đổi tên/hoạt chất/thứ tự/hàm lượng hoặc xác minh lại legacy làm tăng revision.

`domain::drugs::drug_key` là khóa chung khi nạp, tìm và so dị ứng: NFKD, bỏ dấu kể cả đ/Đ, hạ chữ, bỏ ký tự vô hình/định dạng và gọn khoảng trắng. Bộ so khớp tìm chuỗi từ đầy đủ của tên thuốc **hoặc từng hoạt chất** trong chi tiết dị ứng. Không suy luận đồng nghĩa, tên thương mại bên ngoài danh mục, họ thuốc hoặc lời phủ định.

## Tuyến và dữ liệu

Mọi tuyến dưới tiền tố `/api/v2/`, dùng HTTPS, bearer phiên, phản hồi `Cache-Control: no-store`. Không log token, hồ sơ bệnh nhân hoặc lý do. Giữ giới hạn JSON 8 KiB.

| Phương thức | Điều kiện và contract |
|---|---|
| GET `drugs` | Bác sĩ; `q` tìm mã/tên/**hoạt chất bất kỳ**, `after` theo mã mốc. Kết quả `{items,next}`, tối đa 50; mỗi mục `code,name,ingredients,strength,revision,ingredients_verified`. Không cho chọn thuốc thiếu hoặc chưa xác minh hoạt chất để lưu đơn. |
| GET `prescriptions` | Bác sĩ là chủ lượt hiện tại, `?visit_id=…`; đọc được sau hoàn tất. Chưa có đơn trả 404. Đơn lưu trước schema 8 vẫn có danh sách một phần tử chuyển từ dữ liệu lịch sử khi đọc, không sửa audit. |
| PATCH `prescriptions` | Bác sĩ là chủ của lượt **đang khám** và đã có nháp K4. Gửi `visit_id,version,items`, tùy chọn đúng một trong `confirmation_token` (lưu vượt) hoặc `review_confirmation_token` (đã đối chiếu). `override_reason` chỉ đi cùng lưu vượt. |

Phiếu K4 dùng `visit_id` xuyên suốt nháp và ảnh chụp, cũng là khóa đơn; bệnh nhân suy ra từ lượt. Không nhận ID bệnh nhân/phiếu khác hoặc hoạt chất tự khai từ client. Hoàn tất lượt khóa sửa đơn; điều chỉnh K4 không có trường đơn và không mở quyền sửa đơn đã khóa.

```json
{"visit_id":1,"version":0,"items":[{"drug_code":"FAKE04","dosage":"Hướng dẫn giả lập A","quantity":1}]}
```

PATCH thay toàn bộ đơn. Version 0 tạo, sửa dùng version vừa đọc. Danh sách không rỗng; mã có trong danh mục và không lặp cùng thuốc; liều là chữ bắt buộc, không chứa NUL, tối đa 500 ký tự; số lượng nguyên 1–99 như Dots. Thành công trả `{visit_id,version,items}`. Dòng đã lưu là ảnh chụp `drug_code,name,ingredients,strength,dosage,quantity,catalog_revision` chứ không tra lại tên sau này.

## Cổng dị ứng và xác nhận (C2)

- `none`: lưu bình thường, không gửi xác nhận. `unknown` (hoặc thiếu lịch sử/chi tiết không còn từ đọc được sau chuẩn hóa): chặn toàn đơn. Nếu trùng bất kỳ tên thuốc/hoạt chất nào: chặn các dòng liên quan và trả `blocking_lines[].matched_ingredients` (tên hiển thị thực), `matched_name` và số dòng từ 1. Lưu vượt hai trường hợp này cần **`confirmation_token` + `override_reason`**.
- `present` và không có trùng tự động: vẫn **chặn để bác sĩ đối chiếu nội dung dị ứng tự do**. Client hiển thị bản `allergy` và toàn bộ `review_items`; chỉ sau thao tác xác nhận rõ ràng mới gửi lại **`review_confirmation_token`**, không gửi lý do lưu vượt. Không dùng cờ boolean, không dùng token của luồng khác, không tự động xác nhận. Bỏ token cục bộ ngay khi người dùng sửa nội dung.
- HMAC SHA‑256 ràng buộc mục đích (đối chiếu/lưu vượt), bác sĩ, lượt và version lượt, bệnh nhân, version đơn, ID/trạng thái/chi tiết dị ứng, toàn bộ dòng theo thứ tự gồm **từng hoạt chất**, liều, số lượng và revision danh mục. Thay đổi dữ liệu làm mã cũ không dùng được. Tải lại đánh giá khi nhận mã mới; không tự gửi lại lý do/mã. Khởi động lại máy chủ cũng vô hiệu mã chờ.

| HTTP | Mã và hướng xử lý |
|---|---|
| 403 | `khong_phai_chu_luot` với bác sĩ không phải chủ, cả đọc/ghi. Vai trò không phải bác sĩ trả `FORBIDDEN`. |
| 404 | `RECORD_NOT_FOUND`: không có lượt hoặc chưa có đơn lưu. |
| 409 | `EXAM_LOCKED`, `RX_EXAM_REQUIRED`: lượt không cho ghi hoặc cần có nháp. `STALE_VERSION`: đơn đã đổi, đọc lại thay vì ghi đè. |
| 409 | `RX_INGREDIENTS_MISSING`: thiếu, không đủ hoặc chưa xác minh hoạt chất; trả `line`, `field`; không cấp mã lưu vượt, sửa danh mục trước. |
| 409 | `RX_ALLERGY_UNKNOWN`, `RX_ALLERGY_MATCH`: cảnh báo lưu vượt; dùng `confirmation_token`. |
| 409 | `RX_ALLERGY_REVIEW_REQUIRED`: bác sĩ phải đối chiếu ghi nhận với đơn; dùng `review_confirmation_token`. Không được coi là “không dị ứng”. |
| 409 | `RX_CONFIRMATION_STALE`: mã cũ/sai loại; trả đánh giá mới với đúng loại mã nếu vẫn cần xác nhận. Khi hết chặn, cả hai mã là null. |
| 422 | `RX_OVERRIDE_REASON`: mã lưu vượt đúng nhưng lý do thiếu/null/rỗng sau chuẩn hóa. |
| 400 | `RX_DRUG_NOT_FOUND`, `RX_DUPLICATE_DRUG`, `RX_LINE_INVALID` có `line,field`; lỗi cấu trúc JSON, cả hai mã hoặc lý do dùng sai luồng trả lỗi input hiện có. |

Các cảnh báo dị ứng trả `allergy_state,allergy,blocking_lines,review_items,confirmation_token,review_confirmation_token` chỉ sau khi đã kiểm chủ lượt. `blocking_lines` rỗng ở luồng đã đối chiếu; `review_items` vẫn có toàn bộ dòng.

## Giao dịch, audit và phạm vi auth

Kiểm chủ lượt dùng `authorize_visit`. PATCH đơn chạy READ COMMITTED trên kết nối riêng để đọc dữ liệu mới sau khi chờ khóa; đường lưu nội bộ từ chối isolation khác. Giữ khóa lượt, khóa dòng bệnh nhân (xung đột với ghi dị ứng K3), và khóa chia sẻ hai bảng danh mục/hoạt chất (xung đột nhập) đến commit. Kiểm version, chốt dị ứng, ghi đơn và audit cùng một giao dịch. Hai yêu cầu cùng version không thể cùng thắng.

`rx.override` ghi kiểu chặn, bản dị ứng, lý do và dòng thuốc gây chặn cùng version đơn. `rx.review` ghi riêng trong `rx_review`: `NO_AUTOMATIC_MATCH`, ảnh chụp dị ứng, toàn bộ dòng đã đối chiếu và version đơn; không ghi mã xác nhận. Cả hai giữ người, thời điểm và ID lượt/phiếu/đơn. Audit append-only, nhạy cảm, không công khai. `rx.save`/`rx.view` không ghi nội dung hồ sơ.

So với base, `auth.rs` chỉ thêm kiểu lỗi dùng chung: `RxExamRequired` (thiếu nháp), `RxLine` (mã/trường/dòng, gồm thiếu hoạt chất), `RxOverrideReason` (422), `RxAllergy` (cảnh báo có cấu trúc). Đã rút phần mở rộng READ COMMITTED cho toàn nhóm Examine; không đổi vai trò, kiểm Bearer, khóa tài khoản, hạn phiên hoặc kiểm thu hồi.
