# KN1 · In chứng từ và bổ sung vận hành

Base: squash merge [PR #22](https://github.com/illiousd-web/phong-kham-minh-duc-v2/pull/22), `087c2bac32bc1f4441f7647620002f3293c358ee`. Gói 0.11.0, schema 24. Sao lưu trước và chạy migration bằng lệnh quản trị viên theo [triển khai](TRIEN_KHAI.md); bộ cài và dịch vụ không tự migrate. Tài liệu, kiểm thử và bằng chứng chỉ dùng dữ liệu GIẢ.

## Logo và dấu trên PDF

Dùng nguyên tệp PNG của logo bản in Minh Đức trong tài sản bản phác Dots đã duyệt (không dùng biểu tượng WinUI thay cho logo bản in). Tệp nguồn và tệp nhúng giống từng byte, SHA-256 `d492c9356af0de86d7af1a61b8a2bfd798e8010c4b828f938c26b07d1d42053b`. Bộ dựng PDF máy chủ dùng một ảnh nhúng cho mọi trang, chừa một vùng bên phải tiêu đề; vùng dấu, thân bài và lề không đổi vì logo. Máy trạm không dựng lại logo hoặc dấu. Xem trước, cấp đầu và cấp lại ở cả A4/A5/F4 dùng cùng bộ dựng; mặc định A4 không đổi.

Không sửa PDF đã giao, biên nhận, số lượt hoặc audit cũ. K21 vẫn kiểm nguồn/quyền và đặt dấu **LƯỢT ĐÃ HỦY**, **BẢN IN LẠI** như trước. **TỰ DUYỆT** lấy từ bản duyệt của kết quả siêu âm, nằm ở một hàng riêng để không đè hai dấu K21; khi in lại dùng đúng bản chụp đã được phép in.

## Quyết toán (K16.1)

Đối chiếu [hợp đồng K16](QUYET_TOAN_K16.md), [PR #17](https://github.com/illiousd-web/phong-kham-minh-duc-v2/pull/17) và năm điểm chốt trong yêu cầu KN1. KN1 không sửa chứng từ gốc, số bàn giao hoặc báo cáo đã chốt.

1. **Đổi người phụ trách.** Quản lý dùng lại tuyến `POST /api/v2/settlement/assign`, kiểm phiên bản, lý do và vai trò/trạng thái của lễ tân nhận bàn giao. Cho đổi ở ngày mở hoặc sau khi trả bàn giao; nếu đang có bàn giao chưa trả hoặc đã chốt thì không đổi. Ghi thêm vào lịch sử phân công, kèm người cũ/mới, chủ thể, thời điểm và audit. Khóa độc quyền sổ + kiểm phiên bản ngăn hai yêu cầu cùng thắng.
2. **Đọc nhất quán.** Ba tuyến đọc quyết toán dùng một snapshot PostgreSQL `REPEATABLE READ` và khóa chia sẻ sổ K16. Đọc có thể chạy cùng giao dịch ghi quầy dùng khóa chia sẻ, nhưng không chen với thao tác chốt dùng khóa độc quyền. Không thử lại tự động khi máy chủ báo xung đột.
3. **Index.** `settlement_assignment_latest` cho phân công mới nhất theo ngày; `settlement_receipt_history` thay index cũ và hỗ trợ lịch sử theo nguồn/phiếu/ID; `settlement_discounts`, `settlement_stock_entries`, `settlement_disposals`, `settlement_cls_orders`, `settlement_cls_approved` phục vụ quét theo mốc ghi nhận giảm, sổ kho, tiêu hủy đã xác nhận, chỉ định CLS và quyết định CLS đã duyệt trong báo cáo.
4. **Lịch sử điều chỉnh.** Quản lý xem qua `GET /api/v2/settlement/corrections?source=…&record_id=…&after_id=…`, phân trang theo ID. Từ tiền gốc và các dòng điều chỉnh bất biến, hiển thị mỗi lần trước → sau, người làm, lúc làm, lý do và ngày gốc. Không thay ảnh chụp đã chốt.
5. **Trần ảnh chụp.** Giữ giới hạn **8.300.000 byte** của ảnh chụp ngày sau khi được thoát chuỗi theo định dạng K10; giữ **32 MiB** cho báo cáo khoảng ngày. Máy chủ dừng gom dữ liệu khi vượt ngân sách và kiểm lại kích thước thực. Lỗi `SETTLEMENT_SNAPSHOT_LIMIT`: không lưu ảnh một phần, không cắt dòng và không thay bản đã chốt.

## Siêu âm

Quản lý phân loại mã bằng cột `modality` của `import-imaging`: `imaging` (thường), `ultrasound` (siêu âm), `ecg` (điện tim). Không suy từ tên dịch vụ. Dữ liệu K20 cũ vẫn là `imaging`; phải nạp phân loại rõ cho ca mới, không đổi loại của ca đang được xử lý đã ghim phiên bản danh mục.

Migration tạo cờ tự duyệt mặc định **bật** kể cả DB nâng cấp; chạy lại không ghi đè nếu quản lý đã tắt. Quản lý vào **Hồ sơ phòng khám → Cấu hình tự duyệt siêu âm**, hoặc GET/POST `/api/v2/imaging/ultrasound-settings` (POST cần `expected_version,enabled` và khóa idempotency). Chỉ bác sĩ trực tiếp đứng tên bản mới nhất đã gửi duyệt của ca siêu âm được tự duyệt. Bác sĩ khác vẫn theo quy tắc duyệt độc lập và người từng soạn một phần không được giả làm người duyệt độc lập. Khóa cờ cùng giao dịch với duyệt, audit cũ/mới hoặc phiên bản cờ lúc tự duyệt. Kết quả duyệt độc lập không có dấu **TỰ DUYỆT**.

## PDF điện tim

Đính kèm điện tim là tài liệu lâm sàng, không phải đường mới để in chứng từ tiền. POST `/api/v2/imaging/ecg` nhận `order_id,file_name,data_base64` và tùy chọn `declared_mime`; chỉ ca điện tim đã thực hiện và người có quyền CĐHA. GET `/api/v2/imaging/ecg-file?file_id=…&purpose=view|download` kiểm quyền và băm trước khi trả byte. Không dùng tên tệp làm đường dẫn. Phiếu đã gửi duyệt không nhận tệp mới làm đổi snapshot.

Mỗi tệp tối đa **5 MiB (5.242.880 byte), 20 trang**, tối đa **3 tệp** một phiếu. Chỉ PDF tĩnh, một phiên bản hợp lệ; không nhận mật khẩu/mã hóa, mã lệnh, hành động, biểu mẫu hoạt động hoặc tệp nhúng. Nếu tệp có tính năng động hoặc cập nhật nhiều phiên bản, xuất lại thành PDF tĩnh rồi tải. Không ghi tệp sai hoặc audit thành công nếu từ chối. Bản ghi và audit tải lên giữ người, thời điểm, phiếu, tên, kích thước, số trang và SHA-256; không ghi nội dung/tên tệp vào log hệ thống. K10 sao lưu mã hóa cả byte và siêu dữ liệu, kiểm SHA-256 khi sao lưu, khôi phục và đọc. Không dùng chứng từ hoặc khóa thật trong Git.
