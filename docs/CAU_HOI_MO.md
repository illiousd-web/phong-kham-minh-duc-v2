# K4 — Các câu hỏi cần chủ đầu tư duyệt

Các phương án dưới đây chỉ để thử nghiệm trong PR, chưa phải quy trình lâm sàng được phê duyệt. Xem [hợp đồng thử nghiệm](PHIEU_KHAM.md).

1. Đã chốt quyền chủ lượt và bàn giao: bác sĩ bắt đầu là chủ ban đầu. Chủ lượt hoặc quản lý được chuyển lượt có lý do; sau khi chuyển, chỉ bác sĩ nhận lượt có quyền thao tác chuyên môn. Không cấp quyền sửa phiếu chỉ vì có vai trò quản lý hoặc quản trị.
2. Có bắt buộc lập phiếu cho mọi lượt và xử lý nháp khi hủy ra sao? Tạm giữ luồng K3 cho lượt chưa lập phiếu. Khi có nháp phải hoàn tất qua phiếu. Hủy theo K3 giữ lại nháp và chặn sửa.
3. Cần những trường nào khi hoàn tất, có cho mã cha làm chẩn đoán không? Bản thử yêu cầu mã chính có trong danh mục. Cần duyệt cả đơn vị, độ chính xác và khoảng kiểm tra từng sinh hiệu trong tài liệu API, kể cả theo tuổi.
4. Nguồn, phiên bản, quyền sử dụng ICD và quy tắc thay danh mục là gì? Chờ CSV của chủ đầu tư. Lệnh thử thêm hoặc cập nhật theo mã, giữ mã không có trong tệp.
5. Điều chỉnh có cần người duyệt, chữ ký hoặc giới hạn thời gian không? Bản thử lưu toàn bộ bản điều chỉnh mới kèm lý do và dữ liệu nguồn tại thời điểm điều chỉnh. Không thay ảnh chụp gốc.
