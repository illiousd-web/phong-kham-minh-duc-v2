# K27 · Quyết toán hợp đồng khám sức khỏe đoàn

**Phạm vi:** một bản quyết toán cho một hợp đồng KSK. Không tìm thấy đặc tả
K27 riêng tại base `255695e1558f7f5ddfde148b665d67d67063eb19`. Lát cắt này
bám [yêu cầu gốc](YEU_CAU_TOI_THIEU.md), [K25](KSK_DOAN_K25.md#thu-và-chứng-từ)
và mô hình ảnh chụp bất biến [K16](QUYET_TOAN_K16.md). Không thay chốt ngày K16.

## Nguồn và cách tính

| Chỉ tiêu | Cách tính tại một thời điểm nhất quán |
| --- | --- |
| Dự kiến | Số dòng danh sách K25 đã nhập của tất cả đợt thuộc đúng hợp đồng; không tự lấy từ giá trị ghi trên hợp đồng. |
| Đã tiếp nhận | Số thành viên đã gắn lượt K25. |
| Thực khám | Trong số đã tiếp nhận, đếm đúng lượt liên kết cùng bệnh nhân, trạng thái `completed`. Lượt chưa hoàn tất/hủy không tính ở cột này. |
| Đơn giá chốt | `ksk_contracts.amount` từ phiên bản gói đã chụp lúc lập hợp đồng. Không lấy giá gói đang dùng hoặc trường `value`. |
| Phải thu | Tổng `ksk_members.amount` của thành viên đã tiếp nhận, đúng công thức K25. Không lấy số *thực khám* nhân đơn giá và không tự điều chỉnh phí khi lượt hủy. |
| Thu, hoàn, hủy | Cộng từng loại `pay`, `refund`, `cancel` của `ksk_postings` theo đúng đợt–hợp đồng. Hủy không tự coi là đã trả tiền. |
| Đã thu ròng; còn lại | Thu trừ hoàn và hủy; phải thu trừ đã thu ròng. Tổng bằng đồng nguyên 64 bit, phát hiện tràn; số dư không hợp lệ bị từ chối. Không có thành viên/giao dịch thì các tổng tương ứng là 0. |

Không có thuế, chiết khấu, tuổi nợ, hạn trả hoặc phân bổ khoản thu xuống
từng thành viên trong K27. Không có định dạng chứng từ pháp lý mới.
Xác nhận không thu/hoàn tiền, không viết vào sổ thu và không ghi lại doanh
thu K16. Khoản tiền hợp lệ ghi sau xác nhận vẫn tra được ở sổ K25/K16,
không sửa ảnh đã chốt.

## Luồng dùng

- Trong tab hợp đồng KSK, thu ngân/quản lý xem **Quyết toán hợp đồng** của
  hợp đồng đang chọn. Dùng quyền tài chính K25: lễ tân bị từ chối, kể cả
  kiêm nhiệm. Đối chiếu số dự kiến, đã tiếp nhận và thực khám riêng.
- Nháp là dữ liệu xem trước do máy chủ tính, không ghi bản quyết toán. Chỉ
  quản lý có quyền tài chính mới xác nhận khi hợp đồng đã **đóng tiếp nhận**.
  Không bắt số dư bằng 0: đây là ảnh đối soát, không phải chứng từ trả tiền.
- WinUI yêu cầu bấm xác nhận riêng, mặc định **Quay lại**. Khi dữ liệu đã
  đổi, tải lại để kiểm trước khi xác nhận, không tự gửi lại.
- Máy chủ kiểm quyền, mã phiên bản và trạng thái. Xác nhận giữ khóa sổ K16
  và khóa hợp đồng rồi đọc lại. Chỉ một bản được ghi cho mỗi hợp đồng và
  ghi audit cùng giao dịch; cùng nguồn đã xác nhận trả cùng kết quả kể cả
  dùng lại hoặc đổi khóa yêu cầu. Không có tuyến sửa/xóa/mở lại bản chốt.

## Hợp đồng API

- POST `/api/v2/group-exam/query`: `{"action":"settlement","contract_id":1}`.
- POST `/api/v2/group-exam/command`: `{"action":"confirm_settlement","contract_id":1,"source_version":"<SHA-256 từ bản nháp>"}`,
  kèm `Idempotency-Key` theo K25. Máy khách không gửi số tiền/số lượng.
- Kết quả: `contract_id`, `status` (`draft`/`confirmed`), `can_confirm`,
  `source_version`, `snapshot`, `confirmed_by` và `confirmed_at` (giờ Việt Nam).
  Không trả chi tiết bệnh nhân, CCCD, điện thoại hay mã giao dịch.
- 403: không đủ quyền; 404 `GROUP_NOT_FOUND`: không có hợp đồng đó;
  409 `GROUP_STATE` hoặc `GROUP_STALE`: trạng thái không phù hợp hoặc
  phiên bản đã cũ; 422 `GROUP_AMOUNT`: giá trị ngoài miền tiền nguyên.

## Nâng cấp và giới hạn

- Chỉ migration 029; thêm sổ chốt bất biến theo khóa chính hợp đồng và
  nối cơ chế audit/idempotency hiện có. Không đổi dữ liệu cũ. Sao lưu K10
  trước khi chạy migrate thủ công. Binary kiểm schema 29 trước khi mở cổng;
  không tự migrate khi khởi động. Xem [triển khai](TRIEN_KHAI.md).
- Chỉ dữ liệu giả trong repo/CI. Không thu thập, lưu, log, tìm kiếm hoặc
  xuất CCCD. Không deploy, không production, không SMS/Zalo.
- **“nợ 4/5 KN2 trước dữ liệu thật”** không thuộc K27; xem [trạng thái và điều kiện vận hành KN2](KN2.md).
