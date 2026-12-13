# An toàn khi làm việc với repo công khai

Chỉ dùng dữ liệu giả tạo từ đầu cho mã mẫu, fixture, ảnh, issue, PR và CI. Không đưa hồ sơ bệnh nhân, dữ liệu nhân viên, chứng từ, bản sao CSDL, nhật ký vận hành hoặc ảnh chụp màn hình thật lên GitHub, kể cả khi đã che một phần.

Giữ khóa, chứng thư riêng, mật khẩu và chuỗi kết nối ngoài repo. Nạp cấu hình qua biến môi trường hoặc kho bí mật phù hợp. Không in biến môi trường, URL chứa mật khẩu hay nội dung tệp cấu hình ra log. Chỉ chạy test trên cụm PostgreSQL riêng có thể hủy. Test store xóa schema thử.

Trước khi đẩy, xem `git status --short`, `git diff --cached` và quét cả thư mục lẫn lịch sử theo [hướng dẫn](MOI_TRUONG_CODEX.md). Quy tắc ignore không bảo vệ tệp đã theo dõi. Gitleaks không nhận diện được mọi dữ liệu y tế.

CI chỉ đọc nội dung, không dùng pull_request_target. Artifact K12 chỉ gồm bộ cài dựng từ mã nguồn, manifest, băm và cấu hình giữ chỗ; giữ tối đa 7 ngày. Không lưu dữ liệu vận hành, CSDL, log, chứng chỉ/khóa nội bộ hoặc bí mật trong artifact. Không cấp bí mật vận hành cho mã từ PR.

Nếu lộ dữ liệu, dừng chia sẻ, báo riêng cho người quản trị, thu hồi và thay khóa ngay. Phối hợp xử lý lịch sử Git, bản sao, log và artifact đã công khai. Không dán lại nội dung bị lộ vào issue. Xóa tệp trong commit mới vẫn để lại bản cũ trong lịch sử.
