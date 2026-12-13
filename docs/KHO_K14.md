# K14: Kho thuốc một điểm

Chỉ thực hành với dữ liệu giả trong repo và test. Kho thực chỉ nhập trên máy
chủ triển khai. K14 không có giá thuốc, đa kho, chuyển kho, thu tiền thuốc hay
tự xuất khi lưu đơn K8. Số lượng cấp phát ở đây là biến động kho; không thay
cho quyết định kê đơn hoặc ghi nhận người bệnh đã dùng thuốc.

## Tám mặc định áp dụng

1. **Một kho:** không chọn/mở kho thứ hai; tất cả lô nằm trong cùng một sổ.
2. **Lô và FEFO:** nhập theo mã thuốc K8, lô, hạn, ngày nhập và nguồn/chứng
   từ. Xuất từ hạn gần nhất; cùng hạn lấy ngày nhập còn hiệu lực sớm
   nhất, không tính dòng nhập đã đảo. Không có nút ghi
   đè FEFO. Ô xem trước hiển thị từng lô và số lượng; nếu tồn/lô đã đổi
   sau khi xem, phải xem và xác nhận lại.
3. **Đơn vị nhỏ nhất:** số nguyên có kiểm tràn, không thu gọn xuống số thập
   phân. K8 không có cột đơn vị tồn; K14 ghi đơn vị cho mỗi mã ở kho, không
   suy từ tên/hàm lượng. Lần nhập đầu chốt phiên bản K8 của mã. Không
   dùng lại mã đã vào kho cho thuốc đổi tên, hàm lượng hoặc hoạt chất;
   tạo mã và tên phân biệt mới để không gắn nhầm tồn cũ. Thuốc K8 chưa
   xác minh hoạt chất phải nạp lại danh mục trước khi nhập kho. Nhập gói ghi số gói,
   hệ số nguyên, số đơn vị thực. Không dùng thay đổi hệ số để sửa lịch sử.
4. **Thủ kho riêng:** nhập/xuất và lập yêu cầu hủy/kiểm kê/đảo. Quản lý
   xem sổ, tồn, cảnh báo và duyệt yêu cầu nhạy cảm. Hai vai trò có thể được
   gán cùng tài khoản, nhưng người lập không được tự duyệt. Bác sĩ/lễ tân
   chỉ tra tồn khả dụng; không xem chứng từ, người thao tác hay sổ lô.
5. **Không âm, không ghi trùng:** kiểm tồn ở máy chủ trong giao dịch có
   khóa; kiểm lại khi ghi. Hai lần thử xuất cùng lô không thể cùng lấy
   phần tồn đã hết. Bản ghi thành công có khóa chống gửi trùng, không tự
   gửi lại từ máy trạm khi chưa rõ kết quả.
6. **Chỉ ghi thêm:** giữ chứng từ và biến động gốc. Hủy, kiểm kê và đảo
   ghi thêm chứng từ/lý do/người lập/người duyệt. Dòng đảo nêu dòng gốc;
   không xóa hoặc sửa trực tiếp số cũ. Sổ lọc theo thuốc, lô, thời gian,
   loại; đối chiếu tổng biến động với tồn sau từng dòng.
7. **Cảnh báo hạn:** còn từ 0 đến 90 ngày (gồm đúng 90); ngày 91 không
   cảnh báo. Tính ngày theo Việt Nam. Hạn là ngày cuối còn khả dụng; ngày
   tiếp theo tách thành hết hạn, không xuất và không tự hủy.
8. **WinUI và vận hành:** bảng tồn theo thuốc/lô, biểu mẫu nhập/xuất,
   xác nhận Quay lại, lịch sử và cảnh báo; tồn và duyệt đều lấy từ API.
   K10 sao lưu cả sổ kho, K12 đóng gói 0.3.0, schema 11 migrate thủ công.

Cơ sở: [yêu cầu tối thiểu](YEU_CAU_TOI_THIEU.md), mục kho và BB-K1–K3,
[kiến trúc](KIEN_TRUC.md), [K8](KE_DON_K8.md), [K11](WINUI_K11.md),
[K10](SAO_LUU.md), [K12](TRIEN_KHAI.md) và lệnh K14. Không tìm thấy tài
liệu riêng chứa đủ tám mặc định kho ở base. Các chi tiết không được quy
định sẵn (cấm vượt FEFO, mốc cuối ngày hết hạn, không tự duyệt, đơn vị
ổn định trên mã K8) là cách triển khai thận trọng bám lệnh K14.

## Nâng cấp và nghiệm thu

Dừng dịch vụ, sao lưu và kiểm tra bằng **binary cũ** tương thích schema 10.
Cài gói 0.3.0 và chạy lệnh `api.exe migrate` riêng theo
[quy trình triển khai](TRIEN_KHAI.md). Bộ cài, dịch vụ và máy trạm không
chạy migration. Không tự tính tồn đầu kỳ; dùng chứng từ nhập/đối soát
được duyệt trong kho. Giữ binary tương thích với từng bản sao lưu để
diễn tập trở lại schema cũ. Không cài fixture lên kho thật.

Khi nghiệm thu trên Windows 11, kiểm điều hướng theo từng vai, bảng với
nhiều lô, focus Quay lại/Enter, tình huống mất mạng sau xác nhận, tranh
chấp tồn giữa hai máy và đối soát sổ sau khi phục hồi DB thử.

## Quyền và hợp đồng API

Các tuyến bên dưới có tiền tố `/api/v2/stock/`. Dùng phiên Bearer qua
HTTPS K2 và phản hồi không cache; Nhật ký dịch vụ không ghi token, thân
API hay tài liệu nguồn. Tiền không nằm trong API kho. Ngày nhận/hạn là
`YYYY-MM-DD`, ngày nghiệp vụ UTC+7, lượng là số nguyên JSON 64 bit.
Điều hướng WinUI không thay thế kiểm quyền của máy chủ.

| Thao tác | Thủ kho (`stockkeeper`) | Quản lý | Bác sĩ/lễ tân |
| --- | --- | --- | --- |
| Tra tồn khả dụng theo thuốc | Có | Có | Có |
| Tồn theo lô, cảnh báo, chứng từ, danh sách chờ duyệt | Có | Có | Không |
| Nhập, xem trước và xuất FEFO | Có | Không | Không |
| Lập yêu cầu hủy/kiểm kê/đảo | Có | Không | Không |
| Duyệt yêu cầu do người khác lập | Không | Có | Không |

Quyền quản trị tài khoản cho phép gán `stockkeeper`, không tự cấp quyền
kho. Nhà thuốc, thu ngân, điều dưỡng và vai trò khác không tự kế thừa
quyền này. K1 tiếp tục cấm quản trị viên tự khóa hoặc tự đổi vai trò.
Nếu sắp mất thủ kho cuối, WinUI cảnh báo để quản trị viên cân nhắc;
đây không phải một ràng buộc mới về số lượng tài khoản trên máy chủ.

| Tuyến | Trường và hành vi chính |
| --- | --- |
| GET `available?q=...` | Tìm thuốc K8, trả `drug_code,name,strength,catalog_revision,unit,available`; không trả số lô, nguồn, người thao tác hay chứng từ. |
| GET `lots?drug_code=...` | Danh sách lô, tồn vật lý, `days_left` và version dùng cho yêu cầu. |
| GET `alerts` | Lô còn tồn có `days_left <= 90`, thứ tự hạn tăng dần. Số ngày âm là hết hạn. |
| GET `ledger?drug_code=...&lot_number=...&from=...&to=...&kind=...` | Lọc tùy chọn, ngày VN, dòng mới trước; `before` là ID trang trước. |
| GET `requests?before=...` | Danh sách yêu cầu đang chờ, mới trước; `next` trống khi hết trang. |
| POST `receive` | `drug_code,catalog_revision,unit,lot_number,expires_on,received_on,pack_unit,pack_count,units_per_pack,document,source`. Lần đầu ghi đơn vị cố định. |
| POST `preview` | `drug_code,quantity` → từng `allocation` và `preview_token`. Không biến động tồn. |
| POST `issue` | `drug_code,quantity,preview_token,document`. Không nhận lô do client tự chọn. |
| POST `request` | `kind,lot_id,version,document,reason`. Hủy (`dispose`): `quantity` cần hủy; kiểm kê (`adjust`): `quantity` là số đếm thực từ 0; đảo (`reverse`): `original_id`, không nhập số lượng mới. |
| POST `approve` | `request_id`; quản lý khác người lập; xem lại tồn/version trước khi ghi. |

Một mã chứng từ nội bộ là duy nhất. Nếu một hóa đơn có nhiều thuốc,
dùng số dòng để phân biệt chứng từ kho nội bộ, lưu nguồn đối chiếu với
chứng từ gốc. Mọi POST ghi cần `Idempotency-Key` như K13. Khi mất mạng hoặc
không rõ đã lưu chưa, tải lại sổ/tồn trước khi làm tiếp; không tự gửi lại.
Yêu cầu hết hiệu lực khi lô đã biến động: không duyệt được, giữ chứng từ
và audit cũ, lập yêu cầu mới với mã chứng từ mới sau khi đối chiếu.

Mã lỗi chủ yếu: 403 `FORBIDDEN`; 409 `STOCK_SHORTAGE` (không đủ tồn),
`STOCK_STALE` (xem/lập lại từ dữ liệu mới), `STOCK_DUPLICATE` (chứng từ
đã dùng), `STOCK_UNIT` (đơn vị không trùng), `STOCK_REVERSED` (gốc đã
đảo), `STOCK_UNVERIFIED` (thuốc K8 chưa xác minh), hoặc `IDEMPOTENCY_CONFLICT` (cùng khóa khác nội dung); 422
`STOCK_INVALID` kèm trường. Chứng từ, tồn sau và audit cam kết trong cùng
giao dịch. Không lưu mã xem trước vào sổ hoặc nhật ký. Tồn theo lô là số
dư của dòng mới nhất trong chuỗi; mỗi dòng có số dư trước, biến động, số
dư sau và liên kết dòng trước. Ràng buộc PostgreSQL chặn số dư âm hoặc
tách nhánh chuỗi và cấm cập nhật/xóa các bản ghi kho.
