# K19 · Kết quả xét nghiệm

Bản này không in phiếu kết quả. Không có khoảng tham chiếu thật trong Git,
migration, tệp thử, tài liệu hay log. Không lấy số từ tệp XLSX v1.
Mọi ví dụ và ca kiểm thử trong repo là **GIẢ**, không dùng để diễn giải lâm sàng.

## Quyền và trạng thái

| Chốt | Máy chủ |
|---|---|
| X1 | `doctor` và `lab_tech` xem màn xét nghiệm, nhập và đề nghị điều chỉnh. Các vai trò khác bị từ chối. Vai trò `lab` cũ không tự được cấp quyền mới. |
| X2 | Chỉ `doctor` duyệt, không có cờ cho phép tự duyệt. Bác sĩ từng nhập hoặc sửa trong chuỗi bản nháp kể từ lần duyệt trước không được duyệt chuỗi đó. |
| X3 | Phải có ghi nhận đã thực hiện ở K18. Không kiểm tiền khi nhập hoặc duyệt; thu, miễn, giảm, hoàn không sửa dữ liệu xét nghiệm. |
| X4 | Quản lý nạp phiên bản danh mục qua `import-lab` trên máy chủ, không qua HTTP và không dùng tệp thật trong repo. |
| X5 | Máy chủ tính cờ; payload có cờ bị từ chối. Cờ nguy kịch màu đỏ kèm chữ; không tự duyệt, không chặn duyệt. |

Mỗi mã chỉ số chỉ có một bản mới nhất chờ duyệt. Sửa nháp tạo một dòng lịch sử,
không sửa đè. Duyệt tạo bản ghi độc lập và làm bản đang chờ thành bản chính
thức. Điều chỉnh bản chính thức cần lý do; bản chính thức cũ vẫn hiển thị
tới khi bác sĩ khác duyệt bản mới. Bản duyệt đóng băng tên, đơn vị, giá trị,
khoảng và cờ tính lúc nhập. Đổi danh mục, thông tin bệnh nhân hoặc trạng thái
thu phí không diễn giải lại bản đã có. Với chỉ số đã ngừng dùng, chỉ sửa/
điều chỉnh kết quả có sẵn bằng định nghĩa lịch sử khi không còn định nghĩa
đang dùng; không tạo kết quả đầu tiên bằng mã đã ngừng.

Số dùng chuỗi thập phân dấu chấm, tối đa 18 chữ số phần nguyên và đúng giới
hạn phần thập phân khai trong danh mục (0–9, không làm tròn). Hệ thống so sánh
chính xác với khoảng khớp giới tính và tuổi tính theo số ngày tại ngày nhập
`Asia/Ho_Chi_Minh`. Ưu tiên hàng khớp giới tính, rồi hàng không phân biệt.
Thiếu ngày sinh không khớp hàng có ràng buộc tuổi; vẫn có thể dùng hàng không
ràng buộc tuổi. Hai biên bình thường bao hàm; ngưỡng nguy kịch bao hàm về
phía ngoài và phải nằm ngoài khoảng thường. Kết quả chữ hoặc không có khoảng
khớp nhận `reference_missing`, không gắn nhãn bình thường.

## Nạp ở máy chủ

1. Sao lưu theo [K10](SAO_LUU.md), dừng ứng dụng trong thời gian bảo trì,
   chạy migration 019 thủ công bằng lệnh `migrate`, kiểm schema 19 rồi mới chạy dịch vụ.
2. Kiểm mã dịch vụ đã có trong QĐ1227 (K17). Đặt CSV thật ở thư mục hạn chế
   quyền **ngoài nơi lưu mã nguồn**, không gửi tệp hoặc kết quả có số thật lên Git.
3. Dùng máy chủ, với `V2_DATABASE_URL` từ cấu hình bí mật và tài khoản **quản lý**.
   Lệnh hỏi mã phiên ở đầu vào không hiển thị. Ví dụ tên tệp dưới đây chỉ dùng mẫu GIẢ:

   ```sh
   api import-lab --source-doc 'Nguồn GIẢ để diễn tập' --effective-from 2030-01-01 --dry-run < docs/lab.fake.csv
   api import-lab --source-doc 'Nguồn GIẢ để diễn tập' --effective-from 2030-01-01 < docs/lab.fake.csv
   ```

UTF-8, thứ tự cột:
`service_code,code,name,unit,value_type,decimals,display_order,active,sex,min_age_days,max_age_days,low,high,critical_low,critical_high`.
Mỗi dòng chỉ số nhập mã dịch vụ, mã chỉ số (1–40 ký tự A–Z, 0–9, dấu gạch, gạch dưới hoặc dấu chấm), tên, đơn vị, kiểu `number` hoặc
`text`, số chữ số thập phân (trống với chữ), thứ tự và `true|false`.
Bảy cột cuối để trống nếu không có khoảng, (bắt buộc với kết quả chữ), hoặc điền cận dưới/trên
(`low`, `high`) và chiều phân nhóm hoặc ngưỡng nguy kịch nếu có.
Mỗi cận hoặc ngưỡng có tối đa 18 chữ số phần nguyên và 9 chữ số phần thập phân. Giới tính: `Nam`, `Nữ`, `Khác`, hoặc trống. Tuổi nguyên theo ngày, bỏ trống
mỗi cận để không giới hạn phía đó. Nhiều dòng cùng mã phải có cùng siêu dữ
liệu; khoảng tuổi không chồng lấn trong cùng nhóm giới. Tệp tối đa 12 MiB/
20.000 dòng dữ liệu. Lỗi báo mã/cột/dòng, không in giá trị ngưỡng; lỗi từ
bất kỳ dòng nào hủy cả lô. Một lần nhập là **toàn bộ** danh mục, không phải
bản vá. Phiên bản có hiệu lực gần nhất đến hôm nay được dùng; trong cùng ngày
hiệu lực, phiên bản nhập sau được dùng. Tệp có cùng SHA-256 không tạo phiên
bản trùng. Lịch sử giữ nguồn, ngày hiệu lực, người và thời điểm nhập.
Sau khi kiểm số dòng và thử tra cứu, xử lý tệp nguồn theo quy định lưu giữ
của phòng khám và dọn bản tạm ở máy chủ. Không đưa tệp thật sang môi trường test.

## API nội bộ v2

- `GET /api/v2/lab/orders?queue=entry|review&after=&limit=`: danh sách chỉ
  định đã thực hiện có chỉ số xét nghiệm đang dùng hoặc đã có lịch sử, hàng duyệt chỉ bác sĩ và chỉ hiện bản đang chờ; mã cờ
  được tổng hợp theo dòng hàng chờ. `next` dùng làm con trỏ.
- `GET /api/v2/lab/order?order_id=`: đầu chỉ định, chỉ số, bản chính thức,
  bản đang chờ và lịch sử. Không trả dữ liệu thanh toán.
- `POST /api/v2/lab/results`: `order_id,code,value,unit,expected_version_id,
  expected_official_id,reason`. Hai ID so khớp bản mới nhất và bản chính thức
  đang hiển thị; bỏ qua hoặc gửi null nếu chưa có. Điều chỉnh mới bắt buộc
  lý do, sửa bản điều chỉnh chờ duyệt có thể kế thừa lý do đã lưu.
- `POST /api/v2/lab/approve`: `order_id,code,version_id`, đúng bản chờ duyệt.
  Hai lệnh POST trả `{id}`, yêu cầu `Idempotency-Key`; gửi lại cùng người,
  khóa và nội dung chỉ trả kết quả cũ. Máy chủ khóa hàng chỉ định rồi kiểm
  lại bản chờ / bản chính thức sau khi lấy khóa. Xung đột `STALE_VERSION`
  (409); tự duyệt `LAB_SELF_APPROVAL` (403); chưa thực hiện
  `LAB_NOT_PERFORMED` (409); sai quyền 403; sai trường 400 kèm tên trường.
- Cờ: `normal`, `low`, `high`, `critical`, `reference_missing`. Giá trị và
  cận gửi dạng chuỗi để không đổi độ chính xác.

K10 sao lưu danh mục và khoảng tham chiếu đã nạp, kết quả, bản duyệt và lịch
sử. Không tự chạy migration/nhập danh mục khi khởi động. Nghiệm thu thao tác
trên Windows 11 thật và in phiếu kết quả để sau.
