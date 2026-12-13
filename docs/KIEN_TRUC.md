# Kiến trúc và bất biến

## Vận hành đích

Tối đa 10 máy trạm Windows 11 chạy WinUI 3 (C#), gọi API Rust bằng HTTPS/JSON trong LAN. Máy chủ Windows 11 chạy API và PostgreSQL cục bộ. Máy trạm xác minh chứng thư máy chủ và không kết nối thẳng CSDL. Dịch vụ, danh mục và tài nguyên cần thiết nằm trong LAN để dùng được khi mất Internet. Khi mất kết nối tới máy chủ, giao diện báo lỗi và không xác nhận ghi thành công. Chưa có cơ chế ghi ngoại tuyến trên máy trạm.

Rust chia thành ba crate. `api` xác thực, kiểm quyền, điều phối thao tác và trả lỗi tiếng Việt. `domain` tính toán và kiểm quy tắc thuần. `store` quản lý giao dịch và migration, PostgreSQL giữ ràng buộc bền vững khi có nhiều người cùng ghi. WinUI hiển thị kết quả máy chủ và yêu cầu xác nhận thao tác tiền, kho.

## Phạm vi thực tế

[Khung hiện tại](KHUNG.md) mới có Money với phép toán kiểm tràn (một phần BB-T1), kiểm phiên bản CSDL trước khi mở cổng (một phần BB-B3), migration và health qua HTTP. HTTP thuần chỉ dùng trên loopback. [K2](HTTPS_NOI_BO.md) bật HTTPS cho API trong LAN. [K1](XAC_THUC.md) bổ sung xác thực, quyền và nhật ký cho quản trị người dùng (BB-A1, BB-A2). [K3](BENH_NHAN.md) có bệnh nhân, dị ứng, tiếp đón và hàng chờ. [K5](WINUI_K5.md) bổ sung khung WinUI 3. Chưa có sao lưu hay bộ cập nhật. Bảng dưới phân công trách nhiệm thiết kế theo [yêu cầu gốc](YEU_CAU_TOI_THIEU.md). Mỗi mã cần test tự động trước khi nghiệm thu.

| Mã | Tầng cưỡng chế và hành vi cần kiểm thử |
|---|---|
| BB-T1 | domain dùng Money nguyên đồng và kiểm tràn mọi phép tính. store lưu BIGINT, API từ chối số thực. |
| BB-T2 | domain tính một lần theo công thức chung cho phải thu hoặc hoàn. API dùng cùng kết quả cho màn hình và báo cáo. |
| BB-T3 | domain đánh dấu bất thường, API giữ lượt trong danh sách và chặn kết thúc. WinUI hiện “cần kiểm tra”, “CHƯA XÁC ĐỊNH” và ẩn số tiền. |
| BB-T4 | API yêu cầu khóa chống gửi trùng cho mọi lần ghi tiền. store và PostgreSQL lưu khóa duy nhất cùng giao dịch và trả kết quả cũ khi gửi lại. |
| BB-T5 | domain cho phép thu khi yêu cầu giảm phí đang chờ duyệt. |
| BB-T6 | domain khóa lượt đã kết thúc. API bắt buộc lý do mở lại, store ghi nhật ký cùng giao dịch. |
| BB-T7 | store kiểm phiên bản lượt khi ghi trong giao dịch. Chỉ một người thu thành công, API báo xung đột cho người còn lại. |
| BB-K1 | domain chọn lô theo FEFO. store khóa lô, PostgreSQL chặn tồn âm. |
| BB-K2 | PostgreSQL cấm sửa, xóa chứng từ kho và phiếu hủy đã ghi. store chỉ thêm điều chỉnh. |
| BB-K3 | store cập nhật tồn và sổ trong cùng giao dịch, đối chiếu tổng biến động từng lô. |
| BB-D1 | domain và PostgreSQL phân biệt có, không và chưa khai thác. |
| BB-D2 | domain chuẩn hóa Unicode và hoa thường, bỏ U+200B, U+200C, U+200D, U+FEFF, U+00AD, đổi NBSP thành khoảng trắng trước khi so khớp. |
| BB-D3 | API trả trạng thái chưa xác định khi thiếu dữ liệu. WinUI cảnh báo, không suy diễn thành không dị ứng. |
| BB-D4 | store tạo và kiểm lại khóa theo bộ chuẩn hóa domain hiện hành. API báo trùng thuốc đang dùng, không tự gộp hay xóa. |
| BB-S1 | API và store tra theo cả member_id và visit_id. WinUI bắt chọn khi trùng mã bệnh nhân. |
| BB-X1 | API giữ nguyên chuỗi số. domain đọc thập phân chính xác, từ chối trị tuyệt đối lớn hơn 10^15. |
| BB-X2 | domain áp dụng cận trên theo từng xét nghiệm. Cần chủ đầu tư xác nhận trường hợp bằng cận. |
| BB-G1 | domain tính ngày nghiệp vụ UTC+7 từ thời điểm UTC, độc lập múi giờ máy. |
| BB-G2 | domain tính tháng tuổi tròn, từ 31/01 tới 28/02 là 0 tháng. |
| BB-C1 | store lưu bản chụp bất biến khi ký hoặc in. API đọc bản chụp khi in lại. |
| BB-A1 | store ghi người, thời điểm, hành động, đối tượng. PostgreSQL chỉ cho thêm vào nhật ký. |
| BB-A2 | API kiểm quyền từng thao tác và dữ liệu trả về. Lễ tân không xem công nợ, quyền duyệt giảm phí thuộc quản lý. |
| BB-B1 | Dịch vụ máy chủ chỉ ghi sao lưu vào ổ nội bộ cố định, cấm ổ rời, ổ mạng và gửi ra ngoài. Đã chấp nhận rủi ro hỏng ổ hoặc mã độc. |
| BB-B2 | Dịch vụ sao lưu mã hóa, tự kiểm và giữ 14 bản. Khi phục hồi phải đối chiếu tuyệt đối tiền, công nợ, tồn kho và tệp đính kèm. |
| BB-B3 | Bộ cập nhật tự quay lui khi lỗi. API và store chặn khởi động nếu phiên bản CSDL khác mã. |
| BB-B4 | API và store chặn ghi khi đầy đĩa, bảo toàn giao dịch, duy trì đăng nhập và đọc. |
