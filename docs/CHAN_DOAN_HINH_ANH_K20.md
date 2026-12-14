# K20 · Chẩn đoán hình ảnh

Bản thử chỉ dùng dữ liệu **GIẢ**. Từ K21 có [in phiếu](IN_AN_K21.md); chưa tích hợp DICOM/PACS,
chưa nghiệm thu máy Windows 11 thật và không nạp mẫu hay ảnh thật trong lượt triển khai.

## H1–H5

1. **Quyền.** `imaging_tech` và `doctor` được tải/xem ảnh và tạo/sửa nháp;
   chỉ bác sĩ duyệt. Bác sĩ đã tham gia soạn hoặc điều chỉnh chuỗi nháp kể từ
   bản duyệt gần nhất không được duyệt độc lập. [KN1](KN1.md) có đúng một
   ngoại lệ: khi bật cờ tự duyệt, bác sĩ đứng tên bản gửi duyệt mới nhất
   được tự duyệt **siêu âm** của mình, kể cả bản điều chỉnh. Không áp dụng
   cho xét nghiệm, điện tim hoặc CĐHA khác.
   Quản lý được nhập danh mục cục bộ, không tự có quyền thao tác phiếu.
2. **Điều kiện.** Chỉ định phải thuộc dịch vụ được quản lý phân loại CĐHA và đã
   ghi nhận thực hiện ở K18. Không kiểm khoản thu khi làm phiếu. Thu, miễn,
   giảm, hoàn không sửa phiếu. Ca CĐHA đã bắt đầu giữ phân loại ban đầu;
   ca mới dùng danh mục đang hiệu lực. Định danh phân loại rõ, không dựa
   vào suy đoán theo tên hay nhóm CLS chữ tự do.
3. **Mẫu.** Nạp trên máy chủ; chụp nguyên cấu trúc mẫu tại lần tạo nháp,
   giữ cấu trúc đó khi sửa và điều chỉnh. Không có mẫu phù hợp thì báo thiếu
   mẫu, không tự sinh. Bản duyệt chụp thêm bệnh nhân, chỉ định/dịch vụ,
   nội dung và ảnh theo thứ tự kèm SHA-256.
4. **Ảnh.** Chỉ JPEG/PNG giải mã được, loại xác định theo byte và cấu trúc;
   tên, MIME khai báo nếu có chỉ để phát hiện mâu thuẫn, không dùng định
   danh hoặc lưu. Từ chối dữ liệu nối thêm ngoài ảnh, ảnh hỏng, nhiều luồng
   hoặc vượt giới hạn. Áp orientation lên điểm ảnh, sau đó mã hóa PNG không mất dữ liệu từ điểm
   ảnh và không mang EXIF/GPS/XMP/IPTC hay metadata tùy ý vào ảnh trả về.
5. **Toàn vẹn.** Lưu SHA-256 trên đúng byte sau mã hóa lại. Byte đã làm sạch
   nằm trong bảng riêng của PostgreSQL cục bộ, ngoài mã nguồn và webroot,
   bằng ID ngẫu nhiên 128 bit; không có đường dẫn file từ người dùng hay URL
   tĩnh. Không lưu ảnh gốc. API kiểm quyền và SHA-256 trước khi phát byte, có
   audit xem/tải. Thiếu byte hoặc lệch băm thì chỉ trả trạng thái lỗi, không
   trả ảnh. K10 sao lưu mã hóa cả metadata, byte, mẫu, phiên bản và lịch sử.
   Sao lưu và khôi phục đều kiểm thiếu byte/sai SHA-256 và đối chiếu manifest
   ảnh đã duyệt. Hỏng thì hủy cả lần khôi phục, không bỏ qua ảnh.

## Nạp danh mục mẫu tại máy chủ

Sau sao lưu và `migrate` thủ công (schema 24 đối với KN1), quản lý chạy: Nếu thử trên DB
**giả** trống, nạp mã dịch vụ từ `docs/qd1227.fake.csv` bằng `import-qd1227` trước.
Không nạp tệp GIẢ vào hệ thống vận hành.

```sh
api import-imaging --source-doc 'Nguồn GIẢ K20' --effective-from 2026-07-01 --dry-run < docs/imaging.fake.csv
api import-imaging --source-doc 'Nguồn GIẢ K20' --effective-from 2026-07-01 < docs/imaging.fake.csv
```

Lệnh dùng stdin UTF-8, hỏi token phiên quản lý trên console không hiển thị;
không đưa token hay dữ liệu thật vào dòng lệnh. Ví dụ chỉ dùng tệp GIẢ.
Mẫu thật đặt ngoài Git trong thư mục chỉ người vận hành được đọc, dọn bản
tạm sau khi kiểm tra kết quả. CSV tối đa 12 MiB, 20.000 dòng, cột
`service_code,modality,code,name,sections`. Mã dịch vụ có trong danh mục
`clinical_index` K17. Cột `modality` nhận `imaging` (thường), `ultrasound`
(siêu âm) hoặc `ecg` (điện tim); một mã chỉ có một loại trong lần nạp. Mã
K20 cũ giữ loại `imaging`; chỉ định đã khởi tạo ca giữ loại cũ, không thể
thay đổi bằng cách nạp lại. Không suy loại từ tên. Để trống ba cột cuối nếu chỉ
phân loại dịch vụ chưa có mẫu. Mẫu có tối đa 32 mục (key duy nhất, label,
required), trong đó key `conclusion` bắt buộc. Không thể trộn dòng chỉ phân
loại với dòng có mẫu cho cùng dịch vụ trong một lần nạp. Đọc lỗi theo cột/dòng
không log nội dung. Nạp toàn bộ phiên bản theo ngày hiệu lực giờ Việt Nam,
không nhập dở dang; cùng SHA-256 không tạo bản trùng. Audit nguồn, người nạp,
thời điểm, số dòng và phiên bản.

## Giới hạn và API

| Biến môi trường của tiến trình máy chủ | Mặc định | Trần cứng |
|---|---:|---:|
| `V2_IMAGING_MAX_INPUT_BYTES` | 8.388.608 byte | 12.582.912 byte |
| `V2_IMAGING_MAX_SIDE` | 4.096 pixel mỗi chiều | 8.192 pixel |
| `V2_IMAGING_MAX_PIXELS` | 12.000.000 điểm ảnh | 16.777.216 điểm ảnh |

Giá trị cấu hình không hợp lệ thì từ chối tải ảnh, không tự nới giới hạn.
Thiết lập trên môi trường của **tiến trình máy chủ**, không đưa vào cấu hình
máy trạm. Với Windows Service, người vận hành thiết lập các biến môi trường
mà dịch vụ nhận khi khởi động; đây không phải các dòng trong `service.env`
dành cho kết nối DB/TLS. Giới hạn bản đã làm sạch là 3 MiB/ảnh, tối đa 16
ảnh/chỉ định tính cả lịch sử. Máy chủ không giảm kích thước hay nén JPEG lần nữa: ảnh sau giải mã được giữ dưới dạng PNG; quá trần bản lưu thì từ chối, không lưu thay bằng byte gốc. Máy trạm giới hạn chọn tệp theo mặc định 8 MiB.

Dưới `/api/v2/imaging` (HTTPS, lược bỏ phần chung của phiên xác thực):

- `GET /orders?queue=entry|review&limit=&after=`: chỉ định CĐHA đã thực hiện;
  hàng duyệt chỉ bác sĩ và chỉ hiển thị bản mới nhất đã gửi duyệt.
- `GET /order?order_id=`: đầu chỉ định, mẫu phù hợp, ảnh, bản chính thức, bản
  đang làm và lịch sử.
- `POST /images`: `order_id`, `data_base64`, tùy chọn `declared_mime`,
  `file_name`. Trả ID ảnh. Tải lặp cùng byte đã làm sạch không tạo ảnh mới.
- `GET /image?image_id=&purpose=view|download`: audit theo mục đích, chỉ trả
  `data_base64` nếu `integrity=verified`. `integrity=corrupt` không có byte.
- `POST /reports`: `order_id`, `template_code`, `expected_template_id`, `fields`, `image_ids`,
  `expected_version_id`, `expected_official_id`, `reason`, `submit`.
  Lần lưu đầu phải gửi `expected_template_id` bằng `import_id` của mẫu đã
  hiển thị (mẫu được định danh bởi phiên bản nhập, dịch vụ của chỉ định và
  `template_code`). Thiếu hoặc `null` trả HTTP 400 `INVALID_FIELD`
  (`field=expected_template_id`); phiên bản không còn hiệu lực trả HTTP 409
  `IMAGING_TEMPLATE_CHANGED`. Cả hai đều không tạo nháp. Kiểm phiên bản và
  lưu snapshot trong cùng giao dịch, giữ khóa chia sẻ tới khi commit; CLI
  nhập danh mục giữ khóa độc quyền tương ứng. Máy trạm không gửi lại tự
  động, giữ nội dung đang soạn để người dùng sao chép trước khi tải lại.
  Sửa nháp tạo phiên bản mới từ snapshot cũ, không dùng lại mẫu hiện hành.
  Bỏ ảnh chỉ thay danh sách trong phiên bản đó,
  ghi audit, không xóa ảnh khỏi phiên bản cũ. Lưu được nháp thiếu mục; gửi
  duyệt cần mục bắt buộc, kết luận có nội dung và ít nhất một ảnh còn nguyên
  (riêng điện tim có thể dùng [PDF hợp lệ](KN1.md) thay ảnh).
- `POST /approve`: `order_id`, `version_id`; chỉ bản mới nhất đã gửi
  duyệt, chưa được duyệt. Máy chủ kiểm quyền, phân loại của ca và trạng thái
  cờ trong giao dịch duyệt; không nhận cờ từ máy trạm. Điều chỉnh bản chính
  thức bắt buộc lý do và duyệt lại. Bản cũ vẫn có hiệu lực trong thời gian chờ.
  Duyệt độc lập không có dấu; tự duyệt lưu `snapshot.self_approved=true`,
  trạng thái và phiên bản cờ, audit `imaging.self_approve` và nhãn
  **TỰ DUYỆT** trong lịch sử, trên kết quả và bản in.
- `GET /ultrasound-settings`: quản lý đọc `enabled` và `version`. Cài mới
  và nâng cấp mặc định bật. `POST /ultrasound-settings`: quản lý gửi
  `expected_version`, `enabled`; xung đột trả 409, đổi thành công ghi audit
  `imaging.settings` cùng giao dịch. Không đổi giá trị thì không tăng phiên bản
  hay ghi audit thừa. Chạy lại migration không đặt lại cờ. Trên máy trạm chọn
  **Hồ sơ phòng khám → Cấu hình tự duyệt siêu âm**. Tắt cờ không làm thay đổi
  bản đã duyệt, chỉ ngăn những lần tự duyệt mới.

POST dùng `Idempotency-Key`. Cùng tài khoản, khóa và nội dung trả lại xác
nhận cũ, không ghi lần hai. Thay đổi bản chờ/bản chính thức đồng thời trả
`STALE_VERSION`. Mã lỗi CĐHA riêng: sai định dạng, vượt giới hạn, chưa thực
hiện/sai loại, thiếu mẫu, thiếu điều kiện duyệt, tự duyệt, ảnh sai toàn vẹn.
Ảnh và nội dung điều chỉnh không được ghi trong log hệ thống.

Khi diễn tập K10, dùng ảnh điểm màu giả, xác minh đọc đúng SHA-256 sau khôi
phục và từ chối bản thử mất/đổi byte. Xem [sao lưu](SAO_LUU.md) và
[triển khai Windows](TRIEN_KHAI.md). PostgreSQL, backup và máy trạm vẫn áp
dụng các thiết lập HTTPS/quyền truy cập của bản trước.
