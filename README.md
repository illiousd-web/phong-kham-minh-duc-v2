# Phòng khám Minh Đức V2

**Đang xây dựng, chưa dùng thật.** Chỉ dùng dữ liệu giả. Hiện có kiểu tiền, migration PostgreSQL, API kiểm tra sức khỏe và [xác thực, phân quyền, kiểm toán K1](docs/XAC_THUC.md). [HTTPS nội bộ K2](docs/HTTPS_NOI_BO.md) hỗ trợ TLS 1.2 và 1.3. [K3](docs/BENH_NHAN.md) bổ sung API bệnh nhân, dị ứng, tiếp đón và hàng chờ. [K4](docs/PHIEU_KHAM.md) bổ sung phiếu khám thử nghiệm. [K5](docs/WINUI_K5.md) bổ sung khung máy trạm WinUI 3. [K6](docs/WINUI_K6.md) nối Tiếp đón và Hàng chờ với API. [K7](docs/WINUI_K7.md) nối Phiếu khám với API hiện có. [K8](docs/KE_DON_K8.md) bổ sung API kê đơn thử nghiệm. [K9](docs/WINUI_K9.md) nối màn Kê đơn WinUI. [K10](docs/SAO_LUU.md) bổ sung sao lưu và khôi phục cục bộ. [K12](docs/TRIEN_KHAI.md) đóng gói triển khai máy chủ và máy trạm Windows. [K13](docs/THU_TIEN_K13.md) bổ sung thu tiền dịch vụ và biên lai A4. [K14](docs/KHO_K14.md) bổ sung kho thuốc theo lô và sổ FEFO. [K15](docs/BAN_THUOC_K15.md) bổ sung bán thuốc theo đơn khóa và mã chuyển khoản duy nhất. [K16](docs/QUYET_TOAN_K16.md) bổ sung bàn giao, đối chiếu, chốt ngày và báo cáo quyết toán. [K17](docs/DANH_MUC_K17.md) bổ sung nhập danh mục chuẩn bằng CLI và quản lý hồ sơ hành chính.

Để chạy thử, làm theo [hướng dẫn môi trường Codex](docs/MOI_TRUONG_CODEX.md) từ thư mục chứa Cargo.toml. Đọc [quy tắc an toàn repo công khai](docs/AN_TOAN_REPO_PUBLIC.md) trước khi đưa bất kỳ tệp nào lên GitHub.

- [Yêu cầu tối thiểu và các quyết định còn mở](docs/YEU_CAU_TOI_THIEU.md)
- [Kiến trúc đích và bảng đối chiếu bất biến](docs/KIEN_TRUC.md)
- [Khung V2-0A](docs/KHUNG.md) — tài liệu gốc dùng đường dẫn v2/ và có tham chiếu ngoài phần đã chép. Trong repo này, v2/ tương ứng thư mục gốc.
- [Nguồn gốc mã và tài liệu](PROVENANCE.md)

[K18](docs/CHI_DINH_CLS_K18.md) nối chỉ định cận lâm sàng với thu trọn và duyệt điều chỉnh; máy chủ chốt giá và kiểm quyền.
[K19](docs/XET_NGHIEM_K19.md) thêm nhập, duyệt độc lập, điều chỉnh kết quả và nạp danh mục xét nghiệm trên máy chủ.
[K20](docs/CHAN_DOAN_HINH_ANH_K20.md) thêm ảnh CĐHA đã loại metadata và phiếu kết quả có duyệt độc lập.
[K22](docs/LICH_HEN_K22.md) thêm lịch hẹn nội bộ cho lễ tân/quản lý và giấy hẹn A4; không gửi SMS/Zalo.
[K25](docs/KSK_DOAN_K25.md) thêm doanh nghiệp, hợp đồng, đợt khám đoàn, nhập danh sách, tiếp nhận và thanh toán theo gói giá đã chốt.

- [K24 · Thuốc kiểm soát và sổ xuất–nhập–tồn](docs/THUOC_KIEM_SOAT_K24.md)
- [K26 · Mẫu 03 khám sức khỏe đoàn, bản tạm](docs/MAU_03_K26.md)
- [K27 · Quyết toán hợp đồng khám sức khỏe đoàn](docs/QUYET_TOAN_KSK_K27.md)
- [KN2 · Phân quyền PostgreSQL, kiểm toàn vẹn và phục hồi K10](docs/KN2.md)
- [KE1/E · Chuẩn bị nghiệm thu Windows 11 trên UAT cô lập](docs/NGHIEM_THU_E.md)
