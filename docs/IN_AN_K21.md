# K21 · In chứng từ từ PDF máy chủ

Danh sách sáu loại đã chốt cho K21; **Mẫu 03/KSK đoàn và báo cáo quyết toán
K16 không thuộc sáu loại này**. Tất cả dữ liệu kiểm thử là GIẢ. K21 không
mang mẫu biểu chính thức từ v1, không ký số và không xác nhận bản giấy thay
máy in. Vận hành nội bộ, không cần mạng Internet.

| Loại | Mã API, ID | Nguồn đã chốt và quyền in |
| --- | --- | --- |
| Phiếu khám | `exam`, ID lượt | Bản phiếu khám đã hoàn tất mới nhất, gồm phiên bản điều chỉnh đã chốt; chỉ bác sĩ chủ lượt. |
| Đơn thuốc | `prescription`, ID lượt | Đơn khóa thuộc phiếu khám đã hoàn tất; thuốc/liều/số lượng theo ảnh chụp đơn, chỉ bác sĩ chủ lượt. |
| Phiếu kết quả xét nghiệm | `lab`, ID chỉ định | Kết quả **đã duyệt** mới nhất theo từng chỉ số của chỉ định đã thực hiện; chưa duyệt không in, điều chỉnh chưa duyệt không thay bản chính thức. Quyền đọc K19 (bác sĩ/kỹ thuật viên xét nghiệm). |
| Phiếu kết quả chẩn đoán hình ảnh | `imaging`, ID chỉ định | Nội dung các trường theo mẫu và bệnh nhân từ bản duyệt K20; không in nháp, không nhúng ảnh gốc/DICOM. Quyền đọc K20 (bác sĩ/kỹ thuật viên CĐHA). |
| Biên lai dịch vụ | `service_receipt`, ID lượt | Phiếu thu và dòng giá chụp K13; chỉ lễ tân, không in phiếu chưa thu. |
| Biên lai bán thuốc | `drug_receipt`, ID phiếu bán | Giá/lô/hạn và số lượng đã cấp theo phiếu K15; chỉ lễ tân. |

## P1–P6 áp dụng

Repo v2 không có tài liệu đánh số từng P. Bảng dưới là cách nhóm các mặc
định bắt buộc trong lệnh K21, không phải trích dẫn đặc tả riêng của Claude.

1. **P1 - Phạm vi:** sáu loại đúng bảng trên, không bổ sung nghiệp vụ/chứng
   từ v1, báo cáo K16 giữ riêng.
2. **P2 - PDF/F4:** máy chủ tạo PDF, mặc định duy nhất khổ F4 dọc **210 × 330
   mm** (595,2756 × 935,4331 pt); không nhầm với phím F4 hay A4. Nhúng
   Noto Sans Latin có chữ Việt, chuẩn hóa NFC và có ToUnicode để chọn/trích
   văn bản. Ký tự ngoài bộ font hiện dấu `?`; không coi đây là hỗ trợ
   mọi hệ chữ. Phân trang tự động, giới hạn 48 trang; lỗi không cấp bản in.
3. **P3 - Nguồn/quyền:** các bản ghi đã chốt theo bảng; không nhận nội dung
   hoặc cờ quyền từ client. Tên/địa chỉ/SĐT/giấy phép lấy hồ sơ phòng khám
   K17; họ tên in/chức danh/số CCHH theo T5, không in phạm vi, nơi cấp hoặc
   liên hệ khẩn. Nếu hồ sơ cơ sở chưa cấu hình thì báo trên bản in, không
   điền số giấy phép giả. K21 không đọc đường dẫn logo để in. Cùng một
   phiên bản nguồn giữ ảnh chụp lần cấp đầu, không đổi khi hồ sơ thay đổi;
   trạng thái hoàn/hủy hiện tại của biên lai vẫn ghi riêng rõ ràng.
4. **P4 - Bản đầu/in lại:** lần đầu không có “BẢN IN LẠI”. Từ lần cấp thứ
   hai, máy chủ in “BẢN IN LẠI” và số lần/thời gian trên **mọi trang**.
   Counter ổn định theo chứng từ, kể cả khi sau đó nguồn có bản điều chỉnh
   đã duyệt. Hai biên lai tiếp tục dùng bộ đếm K13/K15 để không phát bản
   gốc thứ hai nếu từng in trước nâng cấp. Không có dữ liệu để tái tạo
   hình thức bản in cũ; K21 dùng dữ liệu nguồn và lưu ảnh chụp ở lần cấp
   PDF đầu tiên. Biên lai đã hoàn/hủy chỉ in lại
   nếu có lượt in trước đó.
5. **P5 - Audit:** khi cấp PDF, khóa dòng nguồn, xác thực bản xem trước
   và số lượt đã cấp, ghi `document_prints` và `audit_log` trong cùng
   giao dịch. Ghi người, giờ, loại/ID chứng từ, lượt, phiên bản, số lần;
   bảng chỉ ghi thêm và được sao lưu K10. Lỗi render rollback. Audit ghi
   **cấp PDF**, không khẳng định máy in đã ra giấy. Đóng cửa sổ in sau
   khi cấp vẫn tính một lượt; không gửi lại khi lỗi/mất mạng.
6. **P6 - WinUI:** chọn chứng từ rồi nhấn **F4** để xem PDF máy chủ. Mặc
   định **Quay lại**; phải chủ động bấm cấp bản đầu/in lại. Client chỉ
   render trang PDF trong RAM và gửi hình trang qua hộp thoại in Windows,
   không dựng nội dung/đóng dấu cục bộ. Chọn đúng F4 210 × 330 mm dọc,
   một bản; nếu driver không hỗ trợ đúng cỡ, không phát trang. Chưa nghiệm
   thu máy in và giấy thật.

## API (HTTPS, không cache)

- GET `/api/v2/printing/preview?kind=…&id=…`: PDF có chữ **XEM TRƯỚC**,
  không tăng lượt. Trả `media_type=application/pdf`, `data_base64`,
  `print_count`, `preview_version`, `issued=false`, `reprint=false`.
- POST `/api/v2/printing/issue`: `kind,id,expected_count,preview_version,
  reprint`. PDF đã cấp dùng cùng phong bì; `issued=true`. So bản xem
  trước và số lượt dưới khóa, nên lặp đúng yêu cầu cũ hoặc tranh chấp
  không thể cấp thêm lượt. Không gửi thêm nội dung, số tiền hoặc dấu in.
- 403 cho quyền sai; 409 `PRINT_NOT_READY` khi chưa chốt hoặc không
  đủ điều kiện, `PRINT_CHANGED` khi bản xem trước/số lượt đã đổi,
  `PRINT_TOO_LONG` khi vượt giới hạn. Tải lại/xem lại, không tự retry.
- Không thêm đường mạng ngoài HTTPS API hiện hữu; không ghi PDF hoặc
  nội dung bệnh nhân vào log. Các tuyến biên lai JSON cũ giữ tương thích,
  nhưng UI K21 của sáu loại chỉ dùng PDF do máy chủ tạo.

Migration **021** thủ công, gói **0.10.0**. Sao lưu trước khi nâng cấp theo
[K10](SAO_LUU.md). Noto Sans subset của bản Noto Core Debian
(ASCII, Latin mở rộng, chữ Việt và ký tự định dạng thông dụng), nhúng vào
máy chủ; xem `api/assets/FONT-LICENSE.txt` (SIL OFL 1.1, kèm gói server).
