# K21 · In chứng từ từ PDF máy chủ

K21 tạo PDF cho **10 loại** từ hồ sơ v2 đã có. Không chép mẫu từ v1, không
làm Mẫu 03/KSK đoàn, không ký số và không xác nhận máy in đã ra giấy. Chứng
từ minh họa và dữ liệu kiểm thử đều là **GIẢ**.

| Loại | Mã API và ID | Nguồn đã chốt và quyền | Khổ ban đầu |
| --- | --- | --- | --- |
| Phiếu khám | `exam`, ID lượt | Phiếu khám hoàn tất, phiên bản đã chốt mới nhất; bác sĩ phụ trách. | A4 |
| Đơn thuốc | `prescription`, ID lượt | Đơn khóa của phiếu khám hoàn tất; bác sĩ phụ trách. | A5 |
| Phiếu kết quả xét nghiệm | `lab`, ID chỉ định | Bản đã duyệt mới nhất của từng chỉ số; bác sĩ, kỹ thuật viên xét nghiệm, lễ tân. | A4 |
| Phiếu kết quả chẩn đoán hình ảnh | `imaging`, ID chỉ định | Bản duyệt và ảnh chụp mẫu K20, không nhúng ảnh/DICOM; bác sĩ, kỹ thuật viên CĐHA, lễ tân. | A4 |
| Biên lai dịch vụ | `service_receipt`, ID lượt | Phiếu đã thu và giá chụp K13; lễ tân. | A4 |
| Biên lai bán thuốc | `drug_receipt`, ID phiếu bán | Phiếu đã thu, giá và lô/hạn K15; lễ tân. | A4 |
| Phiếu chỉ định | `cls_order`, ID chỉ định | Chỉ định CLS đã ghi nhận, tên/mã/giá chụp tại lúc chỉ định; bác sĩ phụ trách theo quyền K18. | A5 |
| Biên lai CLS | `cls_receipt`, ID chỉ định | Khoản thanh toán đã ghi nhận K18; không dùng giá hiện hành; lễ tân. | A4 |
| Phiếu hoàn | `refund`, ID yêu cầu hoàn CLS đã duyệt; `service_refund`, ID biên lai K13; `drug_refund`, ID khoản hoàn K15 | Khoản hoàn có quyết định/ghi sổ chính thức tương ứng. Ba nguồn dùng cùng loại chứng từ nhưng khác chuỗi số cấp; quản lý. | A4 |
| Bảng quyết toán | `settlement`, ID bàn giao đã chốt | Bản chụp đóng ngày K16; không cấp PDF từ màn tổng hợp động hay ngày chưa chốt; quản lý. | A4 |

## P1–P6 và bổ sung sau rà soát

1. **Phạm vi:** mười loại ở trên. Không thay nghiệp vụ, số tiền, trạng thái,
   biểu mẫu gốc hoặc thẩm quyền phê duyệt. Màn báo cáo khoảng ngày K16 vẫn
   dùng để xem; chứng từ quyết toán chính thức chỉ lấy từ ngày đã khóa.
2. **Khổ giấy:** WinUI có lựa chọn tại cửa sổ xem trước. Khổ dọc: A4
   **210 × 297 mm**, A5 **148 × 210 mm**, F4 **210 × 330 mm**. Lựa chọn
   cho lần in hiện tại thắng cấu hình quản lý của loại chứng từ, sau đó mới
   đến khổ ban đầu trong bảng. Không còn mặc định F4 chung. Quản lý có thể
   đặt F4 cho bất kỳ loại nào, và người in có thể chọn F4 chỉ cho lần này.
   Máy chủ dựng lại bố cục và phân trang theo diện tích từng khổ, nhúng
   Noto Sans Latin/Vietnamese, chuẩn hóa NFC, có ToUnicode; ký tự ngoài
   bộ font hiện `?`. Quá 48 trang bị từ chối, không cấp bản.
3. **Nguồn và quyền:** không nhận nội dung, số tiền hay trạng thái từ client.
   Không cấp bản cho lượt đã hủy, nguồn nháp hoặc chỉ định đã hủy. Điều
   chỉnh kết quả đang chờ duyệt không thay bản chính thức trước đó. Lễ tân
   không có thêm quyền sửa/xem nháp kết quả qua API K19/K20. Tên cơ sở,
   giấy phép và thông tin in người hành nghề theo hồ sơ K17; không lấy
   liên hệ khẩn, phạm vi hay đường dẫn logo. Biên lai K13/K15 đã có lượt
   in giữ cơ chế in lại sau hủy/hoàn tài chính, ghi rõ trạng thái; trường
   hợp này khác với **lượt khám** đã hủy, vốn luôn bị chặn.
4. **Cấp bản:** xem trước có dấu **XEM TRƯỚC** nhưng không tính lượt.
   Lần cấp đầu không có dấu **BẢN IN LẠI**; mọi trang của lần cấp lại
   đều có dấu, kèm lượt và thời gian. Đổi khổ không đặt lại số lượt.
   Biên lai dịch vụ/bán thuốc giữ số lượt cũ. Nội dung cùng phiên bản
   được đóng băng từ lần cấp đầu; tình trạng hoàn/hủy tài chính hiện tại
   của biên lai được ghi riêng khi áp dụng.
5. **Khóa và audit:** nhánh tài chính lấy hàng rào sổ K16 trước; tìm ID lượt
   từ liên kết nguồn bất biến; lấy khóa hàng **visits** rồi mới khóa/đọc
   trạng thái nguồn bằng snapshot mới. Khóa `FOR NO KEY UPDATE` xung đột
   với thao tác hủy nhưng không chặn khóa chỉ kiểm FK của bản ghi audit.
   Bảng quyết toán không thuộc một lượt riêng, khóa vào bản chốt K16.
   Khổ giấy nằm trên biên nhận cấp bất biến `document_prints`, liên kết
   từ `audit_log.document_print_id`. Khóa, ghi lượt, audit và render
   cùng giao dịch; render lỗi rollback. Nếu hủy thắng, yêu cầu cấp tới
   sau bị từ chối, không phát sinh lượt hoặc audit cấp bản. Audit ghi
   **cấp PDF**, không chứng minh bản giấy đã ra.
6. **WinUI:** **F4** hoặc nút xem trước mở PDF máy chủ với khổ hiện hành
   đúng loại chứng từ. Chọn khổ sẽ xem trước lại, không tự cấp. Trình điều khiển máy in không dựng lại nội dung:
   client dùng bộ render PDF Windows trong RAM, không dựng lại nội dung
   hay con dấu. Phải bấm riêng để cấp bản; **Quay lại** là mặc định.
   Khi in giấy, chọn đúng kích thước dọc, một bản; driver báo sai cỡ
   thì không gửi trang. Không tự thử gửi lại sau lỗi.

## Quản lý khổ giấy

Quản lý mở **Khổ giấy mặc định**, chọn A4/A5/F4 cho từng loại và lưu.
Màn hình và cả hai tuyến cấu hình yêu cầu đúng quyền `ProfileManage`
(vai `manager` hiện có). Người có quyền in không cần quyền cấu hình:
mỗi lần mở xem trước máy chủ tự trả khổ hiệu lực của đúng chứng từ.
Ba nguồn phiếu hoàn cùng dùng cấu hình `refund`.

Máy chủ kiểm toàn bộ lô trước khi lưu; sai mã, trùng loại hay khổ sai
thì từ chối cả lô. Các lượt lưu đồng thời được tuần tự hóa. Mỗi thay đổi
thật ghi `print_paper_changes` gồm người, thời điểm, loại và cặp khổ cũ/mới;
`audit_log.print_paper_change_id` liên kết cùng giao dịch. Lưu lại khổ
đang có không ghi thêm audit; lỗi giữa chừng hoàn tác toàn bộ. Seed chỉ
điền loại còn thiếu, không đặt lại giá trị quản lý đã chọn. Bản in,
số lượt và audit cũ không bị cập nhật.

## API nội bộ (chỉ HTTPS, không cache)

- GET `/api/v2/printing/preview?kind=…&id=…&paper=A4`: không ghi lượt.
  Trả `media_type=application/pdf`, `data_base64`, `print_count`,
  `preview_version`, `paper`, `issued=false`, `reprint=false`.
- POST `/api/v2/printing/issue`: `kind,id,paper,expected_count,preview_version,reprint`.
  Mã xem trước ràng buộc người thao tác, nguồn, nội dung, lượt và khổ
  giấy; không thể dùng bản xem trước A4 để cấp A5 hay phát lại lượt cũ.
  Phong bì trả về như xem trước, `issued=true`.
- Bỏ trường `paper` ở hai tuyến in thì máy chủ dùng mặc định hiện hành.
  WinUI gửi lại đúng khổ mà bản xem trước trả về để ghim lần cấp đang mở;
  nếu một client bỏ khổ khi cấp và mặc định đã đổi, mã xem trước không
  khớp: 409, phải xem lại. Chỉ chấp nhận `A4`, `A5`, `F4`; giá trị lạ
  trả 400 `INVALID_FIELD` cho `paper`. 403 khi sai
  quyền; 409 `PRINT_NOT_READY` nếu nguồn chưa đủ điều kiện, `PRINT_CHANGED`
  khi bản xem trước không còn khớp, `PRINT_TOO_LONG` khi vượt giới hạn.
- GET/PATCH `/api/v2/printing/paper-defaults` dành riêng cho quản lý.
  GET trả `{"items":[{"kind":"exam","paper":"A4"},…]}` đủ 10 dòng.
  PATCH nhận cùng cấu trúc với 1–10 loại khác nhau, trả cấu hình đầy đủ
  sau lưu. Nhập `refund` cho loại phiếu hoàn; các mã nguồn riêng chỉ dùng
  ở hai tuyến in.
- Không thêm cổng hay dịch vụ render mạng. Không ghi PDF hoặc nội dung
  bệnh nhân vào log. Tuyến biên lai JSON cũ giữ tương thích.

Migration **021–022** thủ công, gói **0.10.0**. K10 sao lưu cả cấu hình
và lịch sử thay đổi. Migration 022 không sửa biên nhận/audit in có từ 021.
Sao lưu trước khi nâng cấp theo [K10](SAO_LUU.md). Font Noto Sans Latin
đã rút gọn theo giấy phép SIL OFL 1.1, xem
[`api/assets/FONT-LICENSE.txt`](../api/assets/FONT-LICENSE.txt).
