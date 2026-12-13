# K18 · Chỉ định CLS, thu trọn và điều chỉnh có duyệt

Base `82eaec85980af927fa426bf062fcec32e81b926d`. Mọi ví dụ dữ liệu và giá dưới đây đều **GIẢ**. Không đưa dữ liệu bệnh nhân, danh mục thật, giá thật hay bí mật vào Git.

## Chốt áp dụng

| Chốt | Hợp đồng |
| --- | --- |
| S1 (đã sửa) | Mỗi chỉ định thu đúng một lần toàn bộ số phải thu sau duyệt giảm, không trả góp, không để lại dư nợ sau thu. Cùng lượt có thể thu nhiều lần, mỗi lần thu một chỉ định khác. Chưa thu vẫn ghi nhận thực hiện được. |
| S2 | Lễ tân chỉ thu theo ID chỉ định đã có, không tạo chỉ định, thêm mã dịch vụ hoặc tự sửa giá. K13 không cho thêm mã giá dành riêng cho CLS vào phiếu dịch vụ thường. |
| S3 | Máy chủ chụp mã, tên, giá và phiên bản bảng giá tại lúc chỉ định. Cập nhật bảng giá không đổi khoản cũ; giảm được duyệt ghi bản riêng, không sửa giá gốc. |
| S4 | Chỉ bác sĩ đang phụ trách lượt `in_progress` được chỉ định. Máy chủ kiểm quyền; chuyển chủ lượt thì chủ cũ mất quyền. |
| S5 | Chưa có cờ khẩn. API ghi từ chối trường lạ; WinUI không có mục đánh dấu khẩn. |

## Trạng thái và duyệt

- **Yêu cầu chưa duyệt hoặc bị từ chối không đổi số tiền, lượt thực hiện hay trạng thái chỉ định.** Lễ tân, quản lý hoặc bác sĩ có quyền đọc lượt hiện hành được lập yêu cầu kèm lý do. Mỗi chỉ định có tối đa một yêu cầu đang chờ. Quản lý duyệt hoặc từ chối bằng thao tác riêng (cùng người nếu họ có vai trò quản lý); từ chối phải ghi lý do. Máy chủ dùng khóa và kiểm lại trạng thái/số tiền trước khi duyệt.
- **Hủy:** chỉ trước khi thu và chưa thực hiện; sau duyệt không thu, không thực hiện. Không trừ doanh thu vì chưa có khoản thu.
- **Miễn thu:** chỉ trước khi thu, kể cả đã thực hiện; sau duyệt phải thu bằng 0, không tạo phiếu thu, vẫn được thực hiện nếu lượt còn hợp lệ.
- **Giảm:** chỉ trước khi thu, tối đa một lần duyệt và số tiền mới phải dương; nếu giảm tới 0 dùng miễn thu. Hủy lượt khám chặn thu và giảm; hủy/miễn chỉ định vẫn có thể duyệt nếu đúng trạng thái. Thu trọn số mới trong một lần.
- **Hoàn:** chỉ sau khi thu, có thể toàn bộ hoặc một phần của khoản đã thu, tối đa một quyết định hoàn cho chỉ định ở K18. Hoàn một phần không mở thêm khoản phải thu và không cho hoàn lần hai. Sau khi đã thu không dùng hủy/miễn/giảm. Hoàn không xóa lần thực hiện đã ghi trước đó và không cho ghi thực hiện mới sau hoàn. Hoàn có phương thức riêng; chuyển khoản phải có mã mới trong không gian mã duy nhất của K15.
- Nếu thu hoặc thực hiện làm yêu cầu đang chờ không còn đúng điều kiện, duyệt bị chặn; quản lý có thể từ chối để đóng yêu cầu. Gửi lại cùng khóa/cùng nội dung trả kết quả cũ, không ghi lần hai; tạo lần thu khác khi đã thu hoặc khi số dư kỳ vọng thay đổi trả 409. Thu thiếu/thừa trả 422.
- Yêu cầu và quyết định chỉ ghi thêm, liên kết người yêu cầu/người duyệt, thời gian, lý do và số trước/sau; sao lưu được. Không sửa hoặc xóa thanh toán gốc. K16 ghi thu/hoàn theo ngày thực hiện ghi nhận tại Việt Nam, phản ánh giảm đã dùng và miễn thu, giữ số dư tại cuối ngày và không sửa kỳ đã khóa.

## Danh mục, API và WinUI

Nguồn chỉ định là mã `clinical_index` 7 chữ số đang hoạt động (K17). Quản lý nhập giá vào bảng dịch vụ K13 với mã **`CLS_<mã>`**, ví dụ giả `CLS_9000001`. Giới hạn hiện tại 30 mục cả K13 và CLS trong một bản giá. Không tự suy giá hay ánh xạ PL01/PL02. Thiếu giá/mã ngừng dùng không chỉ định được. Cùng mã chỉ định một lần trong một lượt.

Mọi tuyến trong `/api/v2`, HTTPS. Mọi POST bắt buộc `Idempotency-Key` chuẩn repo.

| Tuyến | Nội dung |
| --- | --- |
| `GET cls/available` | Bác sĩ tra danh mục có giá. |
| `GET cls/orders` | Lễ tân/quản lý đọc. Bác sĩ cung cấp `visit_id` đang phụ trách. Số gốc `total`, số phải thu theo duyệt `due`, số đã thu gốc `paid`, số đã hoàn `refunded`, số còn phải thu `remaining` và trạng thái do máy chủ tính. |
| `POST cls/orders` | Bác sĩ chủ lượt gửi `{visit_id,code}`. |
| `POST cls/payments` | Lễ tân gửi `{order_id,expected_remaining,amount,method,transaction_code?}`. Máy chủ chỉ chấp nhận toàn bộ số còn phải thu. |
| `POST cls/perform` | Bác sĩ chủ lượt `{order_id}`, không phụ thuộc tiền. |
| `GET cls/adjustments?order_id=N` | Xem lịch sử yêu cầu/quyết định theo quyền đọc chỉ định, không trả mã ngân hàng thô. |
| `POST cls/adjustments` | `{order_id,kind,reason,amount?,method?,transaction_code?}`. `kind`: `cancel`, `no_charge`, `discount`, `refund`. Giảm nhập khoản giảm; hoàn nhập khoản hoàn/phương thức và mã nếu chuyển khoản. |
| `POST cls/adjustments/decide` | Chỉ quản lý: `{request_id,decision,reason?}`; `decision` là `approve` hoặc `reject`. |

WinUI thu theo số còn phải thu, không nhập số tiền tùy ý; các thao tác nhạy cảm xác nhận với nút an toàn mặc định. Có lịch sử yêu cầu và màn duyệt/từ chối theo quyền; không tự gửi lại khi chưa biết kết quả.

## Nâng cấp và giới hạn

Migration 017 và 018 chạy thủ công, không seed. Schema 18 chặn nâng cấp nếu phát hiện dữ liệu thu từng phần/nhiều khoản của bản thử schema 17; không tự ghép/xóa phiếu. Đối chiếu dữ liệu thử theo quy trình có kiểm soát trước khi nâng. K10 sao lưu và khôi phục bản cùng schema, giữ lịch sử và quyết toán. Dùng đúng executable tương thích để phục hồi bản schema cũ trước khi nâng; không dùng gói schema 18 khôi phục trực tiếp bản schema 16/17.

Còn để sau: nhiều lần hoàn cho cùng chỉ định, chỉ định lặp cùng mã, chức năng kỹ thuật viên, nhập/duyệt kết quả, in phiếu CLS, nghiệm thu trên máy Windows 11 thật.
