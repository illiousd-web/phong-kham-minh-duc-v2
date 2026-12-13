# K15: Bán thuốc theo đơn đã khóa

Phạm vi: bán theo đơn, quản lý giá thuốc, biên lai riêng và trả thuốc.
Không thay thuốc hoặc thêm ngoài đơn, không ghi nợ, không thêm đường
bán thuốc không kê đơn. Repo và test chỉ có dữ liệu giả. Nhập giá trên
máy chủ triển khai; không đưa danh mục giá, mã giao dịch hoặc dữ liệu
bệnh nhân thật vào GitHub, gói máy trạm hay log.

## B1–B7

1. **Đơn đã khóa:** kiểm trên máy chủ rằng lượt và phiếu khám đã hoàn tất,
   có đúng đơn K8 và bệnh nhân thuộc lượt. Đơn nháp, chưa hoàn tất hoặc
   lượt đã hủy không bán. Lấy thuốc từ từng dòng đã kê.
2. **Bảng giá thuốc riêng:** quản lý công bố phiên bản mới, có người tạo
   và thời điểm hiệu lực. Không dùng bảng giá dịch vụ K13. Phiếu bán lưu
   mã/tên/đơn giá và số lượng tại lúc xác nhận; thay giá không sửa phiếu cũ.
3. **Thu đủ và xuất kho trong một giao dịch:** lễ tân xem trước lô FEFO,
   rồi chủ động xác nhận. Máy chủ kiểm lại đơn, giá, tồn theo lô, phương
   thức và mã trước khi cam kết phiếu, thu, sổ kho và audit. Gửi lại
   cùng khóa không tạo bản ghi thứ hai. Không thu một phần dư phải thu.
4. **Mua từng phần:** có thể chọn ít hơn số kê trên từng dòng, mua tiếp
   phần còn lại sau. Tổng số đã bán không vượt đơn và lần mua nào cũng
   theo tồn khả dụng tại lúc xác nhận. Số lượng là đơn vị nhỏ nhất K14.
5. **Biên lai thuốc A4 riêng:** F4 chỉ xem trước. Phải chủ động cấp bản in
   rồi chọn máy in; có đơn/lượt/bệnh nhân, từng dòng thuốc, từng lô/hạn,
   số lượng, đơn giá, tổng thu, phương thức/mã và người bán/thời điểm.
   Lần in lại có dấu IN LẠI, thời điểm, số lần và audit.
6. **Trả thuốc:** quản lý duyệt kèm lý do. Máy chủ phân bổ số trả vào
   các lô gốc của dòng đã mua theo thứ tự đã cấp; người duyệt đối chiếu
   hiện vật trước khi xác nhận. Lô thực trả không khớp thì từ chối và đối
   soát; không đổi lô trong K15. Không trả quá lượng đã mua hoặc hoàn quá
   tiền đã thu. Giữ phiếu gốc;
   tiền hoàn và thuốc trả ghi thêm, không tăng tồn khả dụng. Hủy chứng
   từ không tự coi là hoàn tiền hay nhập lại kho.
7. **Phân quyền:** lễ tân bán/thu/in; quản lý công bố giá và duyệt thao tác
   tài chính; thủ kho xử lý tiêu hủy thuốc trả theo sổ; bác sĩ xem đơn
   theo K8 và tồn khả dụng K14. Giao diện không thay thế quyền máy chủ.

Không tìm thấy văn bản riêng liệt kê B1–B7 tại base. Các cách xử lý còn
thiếu trong tài liệu cũ được thực hiện theo lệnh K15 và chốt bất biến của
[K13](THU_TIEN_K13.md), [K14](KHO_K14.md), [K8](KE_DON_K8.md) và
[K9](WINUI_K9.md). Trả thuốc/hủy phiếu không cho mua vượt lại số lượng đã kê
vì tổng được giới hạn bằng số đã bán gộp, không trừ lần trả.

## Mã chuyển khoản toàn hệ thống

Chỉ có một sổ đăng ký mã cho thu dịch vụ, bán thuốc và hoàn chuyển khoản.
Giữ chuỗi gốc để người có quyền đối chiếu; nơi so trùng chỉ dùng khóa
chung: gấp Unicode NFKD như K8, hạ chữ, bỏ dấu (kể cả đ/Đ), ký tự vô
hình và dấu kết hợp, sau đó chỉ giữ chữ và số Unicode. Khoảng trắng và
mọi dấu phân cách (gạch ngang, chấm, gạch dưới, gạch chéo...) không tham
gia khóa. Ví dụ giả: `MÃ-12.34` và `ma_1234` đều thành `ma1234`.
Đầu vào 1–100 ký tự (Unicode scalar), phải còn chữ hoặc số sau gấp; từ
chối ký tự điều khiển/xuống dòng hoặc hướng chữ có thể làm sai bản hiển
thị. Mã trùng trả **409 `TRANSFER_CODE_DUPLICATE`**, trường
`transaction_code`, không trả phiếu của người khác.
Hủy, hoàn hoặc thay giá không giải phóng mã đã đăng ký. Mã
được giữ trong cùng giao dịch với lần thu/hoàn; khi giao dịch hủy thì
không giữ mã dở dang. Mã không đi vào audit chung hoặc log dịch vụ.

Migration đọc mã đã lưu trước K15 để dựng sổ; nếu trùng thì lệnh
`api.exe migrate` dừng, báo mã chuẩn hóa và định danh chứng từ để quản
trị đối chiếu. Không tự xóa, đổi mã, hoặc chọn một bản ghi thắng. Xử lý
theo quy trình an toàn bên ngoài máy trạm, trên bản sao thử đã xác thực;
không sửa sổ thuốc hoặc thu tiền trực tiếp trong hệ thống đang chạy.
Sao lưu K10 mang cả khóa đã chiếm và bằng chứng liên kết.

## Triển khai và nghiệm thu

- Dừng ứng dụng và dùng đúng binary K14/schema 11 để sao lưu, kiểm băm
  và diễn tập khôi phục trước khi nâng cấp. Giữ bản cài cũ để quay lui.
- Cài cả hai gói Windows x64 0.4.0 (schema 14). Không có giá thuốc mặc
  định trong bộ cài; quản lý công bố giá trước khi bán. Migration là bước thủ công riêng sau
  sao lưu; bộ cài và service không chạy migration. Mở WinUI bằng HTTPS
  có xác minh chứng chỉ, token chỉ trong RAM.
- Thử bàn phím mặc định Quay lại/Enter, tranh mua cùng phần đơn trên hai
  máy trạm, lỗi chuyển khoản và đứt mạng, lô FEFO, trả/tiêu hủy, khôi phục
  và đối chiếu sổ. Biên lai in thật cần nghiệm thu trên Windows 11/máy in
  thật; CI build không đồng nghĩa đã in ra giấy.

## Hợp đồng máy chủ

HTTPS `/api/v2/drug-sales/*` dùng phiên K1/K2. Mọi số tiền và số lượng là
số nguyên JSON 64 bit. Tất cả POST ghi (trừ xem trước) có
`Idempotency-Key` như K13. Khi mất mạng hoặc chưa rõ đã ghi, đọc lại
trạng thái; không tự gửi lại và không tự dùng lại token xem trước.

| Tuyến | Nội dung chính |
| --- | --- |
| GET `prices`, POST `prices` | Đọc giá hiện hành; quản lý gửi `version` đang đọc và danh sách thay đổi `items[{drug_code,catalog_revision,price}]`. Giá gắn phiên bản danh mục K8 đang xem. |
| GET `orders` | Lượt có đơn đủ điều kiện và số lượng kê/đã bán/còn khả dụng. Không gửi nội dung chẩn đoán hoặc liều dùng cho màn thu. |
| POST `preview` | `visit_id,items[{drug_code,quantity}]`; trả tổng, giá phiên bản, từng dòng và từng lô FEFO, cùng `preview_token`. |
| POST `discount` | Quản lý xác nhận cùng giỏ và `preview_token`, gửi `amount,reason`. Nếu giỏ, bảng giá, ngày Việt Nam hoặc phiên tồn/lô thay đổi thì phải xem và duyệt lại; không tự áp giảm cũ. |
| POST `pay` | Giỏ và token còn hiệu lực, `amount,method` (`cash` hoặc `transfer`), `transaction_code?`; trả `sale_id`. Tiền thu bằng đúng số phải thu. |
| GET `receipts`, POST `print` | Chi tiết phiếu; cấp bản mới khi gửi `sale_id,print_count,status,refunded` đang xem. Không phát lại bản gốc khi lặp khóa. |
| POST `cancel` | `sale_id,reason`, quản lý hủy chứng từ chưa trả, không đảo thu hoặc đảo xuất. |
| GET `returns`, POST `request` | Tạo yêu cầu với `sale_id,items[{drug_code,quantity,returned}],reason`. `returned` là tổng số đã trả người dùng đang xem, để chặn gửi nhầm từ bản cũ. |
| POST `approve`, POST `reject` | Quản lý khác người lập gửi `request_id,reason`. Duyệt thêm `method,transaction_code?` cho hoàn; hủy yêu cầu không có hoàn hoặc hủy hàng. |
| GET `disposals`, POST `dispose` | Sổ thuốc trả riêng, liên kết đúng phiếu và lô xuất với biến động tồn bằng 0; thủ kho ghi xác nhận xử lý bằng `refund_id,reason`. |

Báo sai số lượng hoặc mã dòng ở dòng gây lỗi; các mã chính:
`SALE_QUANTITY`, `SALE_LINE_INVALID`, `SALE_PRICE_INVALID`,
`SALE_PRICE_MISSING`, `SALE_RX_LOCKED`, `STOCK_SHORTAGE`,
`STOCK_UNVERIFIED`, `STALE_VERSION` và `TRANSFER_CODE_DUPLICATE`.

**Làm tròn khi có giảm giá:** theo thứ tự dòng kê, phần thực thu của một
dòng bằng chênh lệch hai mốc làm tròn xuống của tỷ lệ tổng thực thu trên
tổng giá gốc, nhân với giá trị lũy kế đến và trước dòng đó. Hoàn từng phần
dùng chênh lệch làm tròn xuống tương tự trên số đơn vị đã trả lũy kế của
dòng. Tính bằng số nguyên có trung gian rộng; tổng khi trả toàn bộ bằng
đúng số đã thu, không cộng nhầm chênh lệch làm tròn ở từng lần. Ghi nhận
hoàn 0 đồng không có mã chuyển khoản. Đây là ghi sổ giao dịch, không gửi
yêu cầu thu/hoàn tiền sang ngân hàng.
