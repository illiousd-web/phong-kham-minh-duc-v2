# K13: Thu tiền dịch vụ

Chỉ thu dịch vụ khám. Không có công nợ, thu một phần, kho, thanh toán thuốc
hay kết nối ngân hàng. Phương thức chuyển khoản chỉ ghi nhận mã đối chiếu do
người thao tác nhập sau khi đã xác minh thanh toán thực tế. Không ghi mã
giao dịch vào log hoặc lưu nội dung không cần thiết ở máy trạm.

## Triển khai và bảng giá

Sao lưu theo [SAO_LUU.md](SAO_LUU.md), dừng dịch vụ và chạy migration thủ công
theo [TRIEN_KHAI.md](TRIEN_KHAI.md) để lên schema 10 ở gói 0.2.0. Giữ
cả binary K12 để khôi phục bản sao schema 9 nếu phải quay lui. Bộ cài và dịch vụ
không chạy migration, không nạp giá. Sau khi khởi động, quản lý vào
**Bảng giá** và công bố bảng đầu tiên. Bảng phải có dịch vụ mã `KHAM`,
tên **Khám bệnh**. Bản mới có người tạo và thời điểm hiệu lực do máy chủ
ghi, hiệu lực ngay khi công bố thành công. Bản trước không bị sửa/xóa.
Dữ liệu trong [prices.fake.json](../api/src/prices.fake.json) chỉ để chạy
thử, không phải giá áp dụng. Giá thật chỉ nhập trên môi trường triển khai,
không gửi tệp giá thật lên GitHub, không đóng vào gói máy trạm.

## Quyền và trạng thái

| Vai trò | Đọc bảng giá hiện hành | Quản lý bảng giá | Thu tiền |
| --- | --- | --- | --- |
| Lễ tân | Có | Không | Chọn dịch vụ, thu, cấp bản in; xem chi tiết |
| Quản lý | Có | Có | Giảm, hủy, hoàn, đóng Không thu; xem chi tiết |
| Bác sĩ | Có | Không | Không |
| Vai trò khác | Không, trừ khi kiêm vai trò ở trên | Không | Không |

Điều hướng WinUI chỉ để ẩn/hiện mục; máy chủ kiểm quyền từng tuyến.
Màn Thu tiền tách tài chính khỏi trạng thái khám, không dùng trạng thái
đã thu để thay đổi máy trạng thái chuyên môn:

- **Chờ thu**: chỉ sau khi hoàn tất khám. K4 gắn đúng lượt, bệnh nhân và
  bản phiếu khám bằng khóa ngoại. Lượt đã hoàn tất trước migration K13
  không được tự đưa vào chờ thu; đối soát ngoài hệ thống nếu cần. Nếu lượt
  đi qua luồng K3 hợp lệ không lập phiếu, tham chiếu phiếu là `null`, không
  tạo phiếu giả.
  Danh sách chọn sẵn Khám bệnh; lễ tân có thể chỉnh danh sách trước khi
  giảm/thu. Mỗi lần lưu chọn dịch vụ tạo ảnh chụp mới gồm mã, tên,
  đơn giá và phiên bản bảng giá; không sửa ảnh chụp cũ.
- **Đã thu**: thu một lần, đúng số còn phải thu. `cash` không lưu mã;
  `transfer` bắt buộc mã giao dịch. Số phải thu = tổng chụp trừ giảm đã
  duyệt. Không thu thiếu/dư. Giảm toàn bộ có thể ghi nhận thu 0 bằng tiền mặt.
- **Hủy phiếu** và **Đã hoàn**: quản lý, bắt lý do; bản thu gốc giữ nguyên.
  Hủy phiếu không ghi nhận hoàn tiền. Hoàn có số tiền và phương thức;
  chuyển khoản hoàn cần mã riêng. Hoàn đúng một lần, không quá số đã thu.
  K13 không mở lại để thu lần hai hoặc tạo lịch sử kép qua cả hủy và hoàn.
- **Không thu**: quản lý đóng với lý do khi người bệnh bỏ về (đang chờ/đang
  khám) hoặc sau hoàn tất mà chưa thu. Với lượt còn mở dùng đường hủy
  lượt hiện có; không ghi đè phiếu khám đã hoàn tất. Đã thu không được
  dùng đường Không thu.
- **Cần kiểm tra**: dữ liệu tiền bất nhất không biến thành 0; máy chủ từ
  chối kết thúc, và không trả số tiền giả định.

Giảm, hủy, hoàn và Không thu thêm bản ghi điều chỉnh và audit cùng giao
dịch PostgreSQL. Nhật ký ghi người, thời điểm, lượt/phiếu, trước/sau và lý
do; lý do tác nghiệp không nhập thông tin lâm sàng hoặc bí mật. Giá,
dòng chụp, thu, điều chỉnh và lần in đều chỉ ghi thêm. Sao lưu K10 bao
gồm sổ thu và số thứ tự, nhưng không giữ phiên đăng nhập.

## Hợp đồng HTTPS JSON

Tiền truyền bằng **số nguyên JSON có dấu 64 bit, đơn vị đồng**. CSDL lưu
`BIGINT`, Rust tính bằng `Money` có kiểm tràn, WinUI dùng số nguyên C#
và dấu chấm tách nhóm theo định dạng Việt Nam, không đổi qua số thực.
Số âm, chênh lệch tổng, giá hết hiệu lực khi chọn và ghi theo bản cũ
đều bị từ chối. Mốc giờ API là UTC ISO 8601; hiển thị giờ nghiệp vụ Việt Nam.

Các tuyến bên dưới có tiền tố `/api/v2/`. Mỗi lệnh POST nhận
`Idempotency-Key` độc lập (32–64 ký tự hex); ghi khóa và thay đổi trong
cùng giao dịch. Không tự gửi lại từ WinUI khi mất phản hồi. Tải lại trước
khi thao tác mới. Ghi thu đồng thời cho một lượt có đúng một bản thu.

| Tuyến | Dữ liệu |
| --- | --- |
| GET `billing/prices` | `version`, `effective_at`, `created_by`, `items[{code,name,price}]`. Phiên bản 0 nghĩa là chưa cấu hình giá. |
| POST `billing/prices` | `version` đang xem, toàn bộ `items` của bản mới. |
| GET `billing?status=pending&after=0` | Trang `{items,next}`; lọc `pending\|active\|paid\|cancelled\|refunded\|no_charge`. `active` chỉ quản lý. |
| GET `billing?visit_id=...` | Chi tiết lượt, lựa chọn, giá chụp, tiền, phương thức, trạng thái và thông tin in. |
| POST `billing/select` | `price_version`, `codes[]`. |
| POST `billing/pay` | `amount`, `method` (`cash` / `transfer`), `transaction_code?`. |
| POST `billing/discount` | `amount`, `reason`. |
| POST `billing/cancel` | `reason`. |
| POST `billing/refund` | `amount`, `method`, `transaction_code?`, `reason`. |
| POST `billing/no-charge` | `reason`. |
| POST `billing/print` | Cấp một bản in hợp lệ và trả ảnh chụp để in. |

Các lệnh ghi theo lượt đều gửi `visit_id`, `visit_version`, `version`
đã đọc. Tiền không được phép tự thay đổi ở client nếu phiên bản cũ.
Các mã lỗi chính: `BILL_REASON_REQUIRED`, `BILL_TRANSACTION_REQUIRED`,
`BILL_AMOUNT_INVALID`, `BILL_FULL_AMOUNT_REQUIRED`, `BILL_SERVICE_INVALID`
(422); `BILL_LOCKED`, `BILL_CHECK_REQUIRED`, `BILL_PRINT_REPLAY`,
`STALE_VERSION` (409). Chưa đăng nhập trả 401, sai quyền trả 403.

## Biên lai A4 và thử nghiệm Windows

Chọn phiếu đã thu, bấm **F4** để xem trước; xem trước không cấp số lần in và
không gửi máy in. Chỉ khi chủ động bấm in, máy chủ mới ghi lần cấp bản in.
Nút an toàn mặc định là **Quay lại**; Enter không gửi lệnh thu, hoàn, hủy,
duyệt hoặc in. Lần cấp đầu cho phiếu đang Đã thu mới là bản gốc. Mọi bản
sau mang **IN LẠI**, số lần và thời điểm; nếu đã hủy/hoàn, bản in thể hiện
trạng thái đó kể cả chưa in lần nào. Gửi lại cùng khóa không cấp thêm bản
gốc. Nhật ký phản ánh lần máy chủ cấp bản in, không xác nhận máy in đã
thực sự ra giấy. Nếu đã cấp nhưng hủy hộp in, lần tiếp theo là bản in lại.

K13 cung cấp bố cục A4 để nghiệm thu, không tuyên bố là mẫu chứng từ điện
tử/thuế đã được phê duyệt. Kiểm tra thủ công trên Windows 11 và máy in:
khổ giấy, việc cắt/tiếp trang với nhiều dịch vụ và tên dài, bàn phím,
hủy in, in lại, dấu Hủy/Đã hoàn, rồi mới dùng thật.
