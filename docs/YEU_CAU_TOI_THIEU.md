# Yêu cầu tối thiểu — Phần mềm phòng khám Minh Đức (bản mới)

Tài liệu gốc của bản mới. Bản cũ (repo phong-kham-minh-duc) đã ngừng phát triển theo quyết định chủ đầu tư 12/12/2026; KHÔNG dùng làm chuẩn đối chiếu tự động. Nội dung dưới đây tổng hợp từ các quyết định đã chốt trong quá trình làm bản cũ. Mục nào chưa chắc ghi [CẦN ĐỐI CHIẾU] và phải hỏi chủ đầu tư trước khi thiết kế phần đó.

## 1. Bối cảnh vận hành
- Máy chủ: Windows 11, i3, RAM 8 GB, trong LAN, không Internet khi chạy.
- Máy trạm: Windows 11, ứng dụng WinUI 3 (C#), tối đa 10 máy; 2–3 người dùng đồng thời thường xuyên.
- Ưu tiên: (1) đúng tiền, (2) dễ dùng, (3) nhanh.
- Giao diện: ưu tiên màn hình máy tính tỷ lệ thông thường (1366×768, 1920×1080); dùng được bằng bàn phím; mỗi màn một việc chính; lỗi tiếng Việt cạnh ô nhập; xác nhận trước thao tác tiền/kho. Logo nhận diện mới.
- Bộ cài tự chạy; thông báo lỗi tiếng Việt.

## 2. Vai trò (tối thiểu)
Lễ tân, bác sĩ, điều dưỡng, kỹ thuật viên xét nghiệm, dược/nhà thuốc, thu ngân, quản lý, quản trị, nhân viên khám đoàn (KSK). Một người có thể kiêm nhiều vai trò.
- Lễ tân KHÔNG xem công nợ.
- Duyệt giảm phí: quản lý (không phải thu ngân).

## 3. Quy trình nghiệp vụ cần có
1. Tiếp đón: tìm/tạo bệnh nhân (mã bệnh nhân duy nhất), tạo lượt khám, hàng chờ.
2. Khám: phiếu khám, chẩn đoán (ICD), dị ứng, chỉ định cận lâm sàng/thủ thuật, kê đơn.
3. Xét nghiệm (M5): nhập kết quả số/định tính, khoảng tham chiếu theo giới/tuổi, cờ cao/thấp, duyệt, in phiếu.
4. Kê đơn/nhà thuốc (M6): danh mục thuốc, hoạt chất/hàm lượng, khớp dị ứng, cấp thuốc theo lô; thuốc kiểm soát đặc biệt.
5. Kho: nhập theo lô, hạn dùng, xuất FEFO, phiếu hủy, báo cáo xuất nhập tồn.
6. Thu ngân: thu, hoàn, giảm phí có duyệt, công nợ, quyết toán (kết thúc tài chính) và mở lại có lý do.
7. Khám sức khỏe đoàn (KSK): đoàn, danh sách thành viên, Mẫu 03, quyết toán/thanh toán đoàn, phiếu hủy.
8. Báo cáo: doanh thu, công nợ, xuất nhập tồn, báo cáo ngày.
9. In ấn: phiếu khám, đơn thuốc, phiếu xét nghiệm, Mẫu 03, biên lai — PDF/Word.
10. Quản trị: người dùng/vai trò, danh mục (dịch vụ, giá, thuốc, ICD, xét nghiệm), nhập giá.
11. Vận hành: sao lưu, khôi phục, cập nhật/quay lui, kiểm tra sức khỏe hệ thống (KIEM_TRA).

## 4. Bất biến bắt buộc (BB)
TIỀN
- BB-T1 Tiền là số nguyên đồng; không số thực; mọi phép tính kiểm tràn.
- BB-T2 Một công thức duy nhất cho số còn phải thu / phải hoàn của một lượt; mọi màn hình/báo cáo dùng chung.
- BB-T3 Lượt dữ liệu bất thường (vd. giảm phí đã duyệt vượt phí còn lại): vẫn hiện trong danh sách, gắn "cần kiểm tra", hiện CHƯA XÁC ĐỊNH, không hiện con số, không cho kết thúc tài chính.
- BB-T4 Chống thu trùng: mọi thao tác ghi tiền có khóa chống gửi trùng (idempotency); gửi lại không tạo bản ghi thứ hai.
- BB-T5 Lượt đang chờ duyệt giảm phí vẫn được thu (quyết định (a)).
- BB-T6 Kết thúc tài chính khóa lượt; mở lại bắt buộc lý do, ghi nhật ký.
- BB-T7 Hai người thu cùng lúc một lượt: chỉ một thành công, người kia nhận lỗi rõ ràng.
KHO
- BB-K1 Tồn theo lô không âm; xuất theo hạn dùng sớm trước (FEFO).
- BB-K2 Chứng từ kho/phiếu hủy đã ghi không sửa/xóa, chỉ ghi bút toán điều chỉnh.
- BB-K3 Tồn lô luôn khớp sổ biến động.
DỊ ỨNG
- BB-D1 Ba trạng thái: có / không / chưa khai thác — không gộp "chưa khai thác" thành "không".
- BB-D2 Chuẩn hóa tên thuốc để khớp dị ứng: bỏ ký tự vô hình/định dạng (U+200B, U+200C, U+200D, U+FEFF, U+00AD), NBSP → khoảng trắng, chuẩn hóa Unicode, không phân biệt hoa thường (quyết định A, 12/12/2026).
- BB-D3 Thiếu thông tin dị ứng → hiện cảnh báo "chưa xác định", không hiện "không dị ứng", không suy đoán.
- BB-D4 Khóa tìm kiếm danh mục thuốc luôn khớp quy tắc chuẩn hóa hiện hành; trùng khóa giữa thuốc đang dùng → báo, không tự gộp/xóa.
KHÁM SỨC KHỎE ĐOÀN
- BB-S1 Mở hồ sơ theo định danh thành viên (member_id) + lượt (visit_id), không chỉ mã bệnh nhân; trùng mã → bắt chọn, không tự mở.
XÉT NGHIỆM
- BB-X1 Đọc số chính xác thập phân; giá trị tuyệt đối > 10^15 bị từ chối chính xác (quyết định A, 12/12/2026).
- BB-X2 Cận trên loại trừ/đúng cận theo quy ước đã định [CẦN ĐỐI CHIẾU từng loại xét nghiệm].
THỜI GIAN
- BB-G1 Mọi "ngày" nghiệp vụ theo giờ Việt Nam (UTC+7), không theo giờ máy.
- BB-G2 Tháng tuổi: sinh 31/01 → ngày 28/02 tính 0 tháng (quyết định B, 12/12/2026, thận trọng khi kê thuốc trẻ em).
CHỮ KÝ / BẢN IN
- BB-C1 Bản đã ký/đã in không đổi khi dữ liệu nguồn đổi về sau (lưu ảnh chụp dữ liệu tại lúc ký).
AUDIT / QUYỀN
- BB-A1 Nhật ký thao tác chỉ ghi thêm, không sửa/xóa; mỗi thao tác ghi ai, khi nào, việc gì, đối tượng.
- BB-A2 Phân quyền kiểm ở máy chủ, không chỉ ẩn nút ở giao diện.
SAO LƯU / CẬP NHẬT
- BB-B1 Sao lưu CHỈ trên máy chủ (không ổ rời, không ổ mạng, không ra ngoài) — quyết định 10/12/2026; rủi ro hỏng ổ/mã độc đã được chấp nhận và ghi rõ.
- BB-B2 Sao lưu mã hóa, tự kiểm, giữ 14 bản; khôi phục phải khớp tuyệt đối tiền/công nợ/tồn kho/tệp đính kèm.
- BB-B3 Cập nhật hỏng tự quay lui; máy chủ không chạy khi phiên bản CSDL khác phiên bản mã.
- BB-B4 Đầy đĩa: chặn ghi, vẫn đăng nhập/xem được, không mất dữ liệu.

## 5. Quy tắc phát triển
- Một task Codex duy nhất cho repo này; Rin + ChatGPT rà; Claude chốt merge; Rin merge.
- Repo đang PUBLIC: không dữ liệu thật, không bí mật, fixture chỉ dữ liệu giả lập.
- Tiền/quyết toán/kho làm sau cùng, cần chủ đầu tư duyệt từng gói.
- Mỗi bất biến BB phải có test tự động trước khi tính năng liên quan được coi là xong.

## 6. Câu hỏi mở (hỏi chủ đầu tư khi tới phần đó)
- Danh mục báo cáo bắt buộc và mẫu in chính thức (Mẫu 03, đơn thuốc, biên lai) [CẦN ĐỐI CHIẾU].
- Quy ước cờ xét nghiệm từng loại [CẦN ĐỐI CHIẾU].
- Có cần chuyển dữ liệu từ bản cũ không (nếu bản cũ chưa dùng thật thì có thể không cần).
- Tính năng gọi khám: làm hay không.
