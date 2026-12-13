# K16 · Quyết toán ngày

Chỉ dùng dữ liệu giả trong repo và kiểm thử. Không đưa dữ liệu bệnh nhân,
mã sao kê, giá thực, khóa sao lưu hay bí mật triển khai vào GitHub. K16
đối chiếu **thủ công**; không đọc sao kê/ngân hàng qua mạng, không tự thu
hoặc hoàn tiền, không tái sử dụng mã chuyển khoản K15.

## Q1–Q7

1. **Kỳ 00:00–24:00 Việt Nam.** Ngày lịch `Asia/Ho_Chi_Minh`, tức khoảng
   nửa mở từ đầu ngày (gồm mốc 00:00) đến đầu ngày kế tiếp (không gồm mốc
   này). Phân kỳ bằng mốc ghi nhận của máy chủ, không bằng đồng hồ/múi
   giờ máy trạm và không bằng ngày đăng ký khám.
2. **Lễ tân bàn giao, quản lý chốt.** Ghi tiền mặt đếm thực tế, danh sách
   chuyển khoản và lượt còn chờ thu. Giữ lại từng lượt bàn giao và lần
   trả lại. Quản lý không sửa số đếm thay lễ tân; nếu sai, trả lại có lý
   do rồi lễ tân gửi bản mới. Quản lý không tự duyệt bản do mình gửi khi
   kiêm vai. Chỉ chốt khi ngày đã hết và đã có bản bàn giao hợp lệ; ngày
   không tự khóa khi đến 00:00. Máy chủ ghi người và thời điểm.
3. **Chênh lệch giữ nguyên.** So tiền mặt đếm với sổ tiền mặt. Còn lệch
   tiền mặt hoặc mã chưa khớp sao kê thì phải có lý do khi chốt. Không
   tự cân bằng giữa tiền mặt và chuyển khoản, không điều chỉnh phiếu
   gốc để làm khớp, không ngầm chuyển chênh lệch sang ngày sau.
4. **Đã chốt không mở lại.** Báo cáo chốt là ảnh chụp bất biến. Ngày đã
   chốt không nhận ghi ngược hay thay mã gốc. Chứng từ điều chỉnh ngày
   hiện tại tham chiếu kỳ và phiếu gốc, nêu lý do và người duyệt. Hoàn
   tiền thực phải dùng đường hoàn dịch vụ hoặc trả thuốc có ghi sổ và
   mã chuyển khoản riêng, không dùng chứng từ điều chỉnh kế toán để
   thay cho thao tác hoàn thực.
5. **Đối chiếu từng mã.** Đọc sổ mã toàn hệ thống K15, đối chiếu thủ công
   từng giao dịch. Hiện người đánh dấu và thời điểm, phân biệt mã chưa
   khớp và mã của phiếu đã hủy. Không có xác nhận hàng loạt. Mã trùng
   mới vẫn bị K15 chặn; không có cách phát hành một bản ghi trùng hợp
   lệ để đổi trạng thái. Không giải phóng mã của phiếu đã hủy/hoàn.
6. **Báo cáo ngày/khoảng ngày.** Xem doanh thu dịch vụ, bán thuốc, giảm,
   hủy, hoàn, Không thu, chờ thu, tiền mặt, chuyển khoản, lệch/lý do,
   lô thuốc đã bán/trả/hủy và mã đối chiếu. Xem tới dòng phiếu/chứng từ.
   Tiền đồng nguyên 64 bit có kiểm tràn; K13/K15 không số thực. Xem trước
   A4, chỉ in khi chủ động chọn in. Không coi kiểm thử A4 là nghiệm thu
   máy in thực tế.
7. **Quyền.** Quản lý được xem các ngày và báo cáo khoảng ngày. Lễ tân chỉ
   dùng bàn giao/đối chiếu của ngày mình phụ trách, không xem báo cáo doanh
   thu dài kỳ. Bác sĩ tiếp tục xem lượt/phiếu theo K3/K4; thủ kho tiếp tục
   xem biến động lô theo K14/K15, không được cấp quyền đọc số tiền toàn
   phòng khám hay mã chuyển khoản qua K16. Ẩn điều hướng không thay thế
   kiểm quyền phía máy chủ.

Căn cứ: lệnh Q1–Q7, [thu dịch vụ](THU_TIEN_K13.md),
[bán thuốc/mã chuyển khoản](BAN_THUOC_K15.md), [sổ kho](KHO_K14.md),
[quản trị vai](WINUI_K11.md), [sao lưu](SAO_LUU.md) và
[triển khai](TRIEN_KHAI.md). Không tìm thấy văn bản Q1–Q7 riêng trong
base. Bản lưu kèm lệnh trùng với nội dung lệnh này. Quy định cũ về
công nợ hoặc mở lại trong yêu cầu tổng quan không áp dụng cho K16.

## Cách đọc số liệu

- Doanh thu đã thu không gồm chờ thu và Không thu. Báo cáo chờ thu là
  số dư cuối ngày, không cộng các số dư của nhiều ngày như doanh thu.
  Lượt chưa có dịch vụ/giá xác định không được tự gán giá.
- Chiết khấu đã áp dụng là phần giữa tổng gốc và tiền thực thu; không
  lấy số thực thu trừ giảm lần nữa. Nhật ký phê duyệt là sự kiện riêng,
  có thể gồm phê duyệt chưa được dùng.
- Chứng từ hủy loại số tương ứng khỏi doanh thu ghi nhận, không tự coi
  là tiền thực trả lại; hoàn thực mới trừ tiền mặt/chuyển khoản theo
  phương thức hoàn ở ngày hoàn. Không ép doanh thu phải bằng tổng hai
  phương thức khi có nghiệp vụ hủy hoặc điều chỉnh kế toán.
- Thuốc trả không tái nhập tồn khả dụng. Tách lần bán, nhận trả, xử lý
  hàng trả và các chứng từ hủy kho. Đối chiếu số lượng theo lô và đơn
  vị nhỏ nhất.

### Từ K18: quyết toán cận lâm sàng (CLS)

- Đếm **khoản**, không đếm bệnh nhân: một lượt có thể có cả phiếu K13 và nhiều chỉ định CLS.
  Dòng `source=cls` dùng `record_id` của chỉ định. Chờ thu cuối ngày là số phải thu
  ở thời điểm đó, sau giảm đã duyệt. Không dùng bảng giá mới để tính lại.
- Chỉ ghi sổ khi duyệt, theo ngày Việt Nam của quyết định. Yêu cầu đang chờ
  hoặc bị từ chối không đổi số liệu. Hủy trước thu loại khoản chờ, **không**
  trừ doanh thu hay tiền mặt. Không thu ghi số tiền được miễn. Giảm giá chỉ
  tính vào tổng giảm khi nhận đủ tiền theo mức đã duyệt.
- Mỗi chỉ định chỉ thu một lần. Khoản thu cộng vào doanh thu dịch vụ và
  đúng phương thức. Khoản hoàn đã duyệt trừ doanh thu và phương thức hoàn
  trong ngày duyệt, không mở lại khoản chờ và không sửa ngày thu đã chốt.
  Đối chiếu riêng từng mã: `cls_payment` gắn ID lần thu, `cls_refund` gắn ID
  yêu cầu hoàn được duyệt; `receipt_id` là ID chỉ định. Dùng quy trình
  [điều chỉnh CLS](CHI_DINH_CLS_K18.md), không thay bằng chứng từ kế toán K16.

## Nâng cấp

Sao lưu và diễn tập bằng đúng binary cũ tương thích schema 14 trước
khi nâng cấp. Dừng dịch vụ, cài gói 0.5.0 và chạy `api.exe migrate` thủ
công để lên schema 15. Bộ cài và service không tự chạy migration. Không
sửa schema hay chạy bộ fixture trên môi trường thực. Giữ binary và bản
sao cũ để quay lui. Nghiệm thu A4 và bàn phím trên Windows 11/máy in thật
trước khi áp dụng cho ca làm việc thật.

## Bàn giao, phân công và tuyến HTTPS

K15 không có lịch phân ca. K16 không suy từ một người có vai lễ tân
rằng họ được đọc mọi kỳ. Khi chưa có bản bàn giao, quyền phụ trách
đến từ phân công của quản lý hoặc bằng chứng người đó là người duy
nhất thực ghi thu của ngày. Ngày có nhiều người thu, không có lượt thu,
hoặc chỉ có khoản hoàn cần quản lý phân công. Phân công chỉ xác lập
người phụ trách, không nhập hộ tiền đếm. Sau khi đã có bàn giao, khâu
trả lại vẫn để người đứng tên gửi lại; quản lý không sửa số đã gửi. Phân
công một lần trước bàn giao; bản này chưa có quy trình đổi người sau
phân công hoặc sau khi tài khoản người đứng tên bị khóa.
Tài khoản bác sĩ/thủ kho không thể dùng đường dẫn trực tiếp để xem tiền.

| Tuyến dưới `/api/v2/settlement` | Hành vi chính |
| --- | --- |
| GET `?day=YYYY-MM-DD` | Đọc kỳ Việt Nam (bỏ ngày để dùng ngày máy chủ). Kỳ đóng đọc ảnh chụp; lễ tân chỉ có dữ liệu bàn giao cần thiết. |
| GET `/reports?from=YYYY-MM-DD&to=YYYY-MM-DD` | Quản lý đọc khoảng ngày tối đa 31 ngày, gồm cả hai mốc. |
| POST `/assign` | Quản lý phân công lễ tân đang hoạt động: `day,version,receptionist_id,reason`. |
| POST `/handover` | Lễ tân gửi `day,version,counted_cash`; máy chủ chụp sổ và danh sách chờ thu/chuyển khoản. |
| POST `/match` | Đánh dấu từng mã `day,version,code_key,matched`, kể cả đã đối chiếu nhưng chưa khớp. |
| POST `/return` | Quản lý trả `day,version,handover_id,reason`; không sửa bản cũ. |
| POST `/close` | Quản lý chốt `day,version,handover_id,reason?`, cần lý do nếu lệch hoặc còn mã chưa khớp. |
| POST `/correct` | Quản lý lập điều chỉnh kế toán ngày hiện tại: `day,version,original_day,source,record_id,amount,reason`. |

POST cần `Idempotency-Key` theo K13/K15; không tự gửi lại khi mất phản
hồi. Khi sổ đã đổi sau lần bàn giao (không tính cập nhật trạng thái
đối chiếu), quản lý trả lại để lập bản mới. Handoff và chốt là bản ghi
thêm, không cập nhật số cũ. `version` là dấu phiên bản nội dung, không
cấp quyền hoặc thay thế xác thực.

Máy trạng thái: **Mở → Đã bàn giao → Đã chốt**, hoặc **Đã bàn giao →
Trả lại → Đã bàn giao (bản mới)**. Sau chốt không có đường mở lại.
Chứng từ điều chỉnh kế toán chỉ ảnh hưởng doanh thu hiện tại, không tác
động tồn/tiền theo phương thức. Giảm điều chỉnh lũy kế không vượt khoản
đã thu; số dương chỉ đảo một phần/toàn bộ giảm đã có. Không có đường dùng
điều chỉnh kế toán như thu tiền bổ sung hoặc hoàn thực. Nếu còn điều
chỉnh trên phiếu, phải đối soát/đảo điều chỉnh hợp lệ trước khi dùng
đường hoàn/hủy của K13/K15 để tránh trừ hai lần.

Mã lỗi chính: `SETTLEMENT_CLOSED` (đã khóa), `SETTLEMENT_NOT_ENDED`
(chưa tới ngày hôm sau), `SETTLEMENT_STATE` (trạng thái hoặc bằng chứng
bàn giao đã đổi), `STALE_VERSION` (tải lại), `SETTLEMENT_CHECK` (dữ liệu
nguồn/giới hạn hoặc phiếu đang có điều chỉnh), `SETTLEMENT_DAY`,
`SETTLEMENT_AMOUNT`, `SETTLEMENT_REFERENCE`,
`SETTLEMENT_REASON_REQUIRED`. Không đủ quyền trả 403. Số tiền lỗi,
lý do, ngày hoặc tham chiếu trả lỗi gắn trường; máy trạm không tự
phân quyền lại và không tự chốt khi nhấn Enter.

Ảnh chụp kỳ giữ giới hạn dòng mã hóa K10; toàn bộ phản hồi báo cáo khoảng ngày
cũng có giới hạn khoảng 32 MiB. Nếu vượt ngưỡng, máy chủ từ
chối bàn giao/chốt với lỗi kiểm số liệu; không lưu bản không thể sao lưu
và không cắt bỏ một phần chứng từ để làm báo cáo vừa giới hạn. Bản in A4
không thay thế chứng từ thuế trong triển khai thực.
