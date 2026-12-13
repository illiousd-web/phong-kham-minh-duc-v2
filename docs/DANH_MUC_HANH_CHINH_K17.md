# K17 · Danh mục chuẩn và hồ sơ hành chính

## Đối chiếu trước khi chuyển

Nguồn v1: [`cece9367`](https://github.com/illiousd-web/phong-kham-minh-duc/tree/cece936776f1e17e31d5eb5ae66dce14c47ee66e),
[D0](https://github.com/illiousd-web/phong-kham-minh-duc/blob/cece936776f1e17e31d5eb5ae66dce14c47ee66e/docs/D0_DANH_MUC_CHUAN.md)
và [L1–L2](https://github.com/illiousd-web/phong-kham-minh-duc/blob/cece936776f1e17e31d5eb5ae66dce14c47ee66e/docs/L1_L2_HO_SO.md).
Base v2 `0b8082d66a71b38f51e3a1b526e65e7dcb2057d6` sau squash K16.
Chỉ đối chiếu tài liệu, schema hoặc mã xử lý; không chép các CSV gốc hay một bản ghi người bệnh/nhân viên/vận hành từ v1.

| Nguồn v1 | V2 ở base | K17 |
|---|---|---|
| Tiếp đón, hồ sơ cơ bản, chống trùng, hàng chờ; dị ứng | K3/K6, `patients`, `visits`, `allergy_history` | Giữ API, mã bệnh nhân, quyền, xác nhận trùng và phiên bản cũ; bổ sung hồ sơ hành chính qua tuyến riêng. |
| ICD-10, chẩn đoán và chỉ định khám | K4/K7, API ICD và phiếu khám có phiên bản | Không thay bộ ICD, cổng chẩn đoán hay phiếu đã khóa. Các cờ chuyên môn D0 chưa tích hợp được ghi là câu hỏi mở. |
| Giá dịch vụ/thanh toán; danh mục thuốc và lô; kết sổ | K8/K13/K14/K15/K16 | Không nhập lại, không tự liên kết mã kỹ thuật hoặc thay giá, thuốc, tồn, phiếu, quyết toán. |
| D0 chỉ số CLS/LOINC, kỹ thuật PL01/PL02 | Chưa có danh mục tham chiếu riêng | Chuyển kho danh mục, tìm/lọc và nạp có nguồn/phiên bản; giữ mã gốc PL01, STT nguồn PL02 và liên kết gốc. Không tự gắn vào giá hay tạo luồng CLS mới. |
| D0 và L1 tỉnh/xã, dân tộc, nghề | Chưa có danh mục chọn cho hồ sơ | Bổ sung các loại; tỉnh/xã có quan hệ cha–con; tách danh mục xã TMS và danh mục xã ĐVHC 5 chữ số, không suy mã tỉnh; nghề cho nhập chữ khi chưa có nguồn chuẩn. |
| L1 hồ sơ hành chính, số giấy tờ, địa chỉ | K3 có tên, ngày sinh và điện thoại | Bổ sung loại/số giấy tờ, nơi làm việc/học tập, dân tộc, nghề, địa chỉ chi tiết/xã/tỉnh. Không điền lại dữ liệu cũ. Lễ tân sửa, quyền đọc số đầy đủ được kiểm riêng và audit không ghi số. |
| L2 hồ sơ người hành nghề | K1/K11 đã có tài khoản và vai trò | Giữ K1; bổ sung metadata hành chính riêng, không cấp thêm quyền lâm sàng, không chép dữ liệu nhân viên thật, không chứa khóa/chứng thư. |

## Câu hỏi mở / không làm thay các gói hiện có

- Không tự chuyển nguồn danh mục nghề thật, không suy đoán mã, ngày văn bản hay đối sánh xã từ tên; chỉ giữ cấu trúc và dùng fixture giả. Việc chọn nguồn cập nhật khi triển khai do chủ dự án xác nhận.
- Không tự nối CLS/LOINC, PL01/PL02 với hệ thống xét nghiệm/dịch vụ; cần hợp đồng cho các luồng chỉ định và liên kết giá cụ thể. Không chép dữ liệu nguồn công khai thật vào repo K17.
- Chưa chuyển cài đặt tỉnh mặc định của phòng khám v1. K3 tạo bệnh nhân trước khi mở biểu mẫu hành chính; cần chốt thời điểm và quyền áp dụng mặc định cho hồ sơ thực sự mới, tránh gán nhầm vào hồ sơ cũ. Danh mục ĐVHC độc lập cho đối chiếu theo mã và tên tỉnh nguồn, không tự tạo liên kết TMS. Cập nhật mã đã được đối chiếu đi qua lần nạp quản trị có xem trước, chưa có màn ghép tay riêng như D0.
- Không thêm các điều kiện trẻ dưới 72 tháng vào cổng kê đơn K8, sửa hồ sơ đã khóa, mẫu in đã phát hành, ký số/chứng thư hoặc tự bật chặn chuyên môn dựa trên hồ sơ hành chính. Các cổng này cần chốt riêng trước khi sửa hợp đồng đã merge.

## Hợp đồng v2 và quyền

Các tuyến dưới đây dùng HTTPS LAN, Bearer token chỉ trong bộ nhớ máy trạm,
và trả `Cache-Control: no-store`. Phân quyền kiểm lại ở máy chủ. Dữ liệu
hành chính không thêm vào danh sách Tiếp đón/Hàng chờ, phiên đăng nhập,
phiếu khám, toa, hóa đơn, báo cáo hoặc audit tài chính hiện có.

| Tuyến dưới `/api/v2` | Quyền và thao tác |
|---|---|
| GET `catalogs` | Quản trị, lễ tân, bác sĩ; vai `lab` chỉ đọc chỉ số/kỹ thuật. Tra theo loại/từ khóa. Xã cần mã tỉnh; chỉ gợi ý mục còn dùng. Cấu trúc thống nhất, tên và bí danh tìm không dấu. |
| POST `catalogs/preview`, POST `catalogs/import` | Quản trị. Kiểm cả tập trước khi ghi; bước áp dụng ràng buộc tài khoản, nội dung và phiên bản đã xem. Tối đa 12 MiB/20.000 mục, xem tối đa 30 dòng; trả số thêm/cập nhật/ngừng. Tập sai/trùng không nạp dở. Loại bỏ mục chỉ ngừng dùng, không xóa hoặc sửa ảnh chụp hồ sơ. |
| GET `patients/administrative?id=...` | Lễ tân hoặc bác sĩ có lượt thuộc bệnh nhân. Mỗi lần nhận đầy đủ số giấy tờ ghi một sự kiện audit, không ghi giá trị số. Admin đơn thuần và điều dưỡng không được cấp quyền đọc mới. |
| PATCH `patients/administrative` | Lễ tân sửa từng trường, `{id,version,patient:{…}}`; không gửi là giữ nguyên, `null` là xóa. Phiên bản hành chính độc lập, bắt đầu từ 0; không làm thay đổi phiên bản K3/dị ứng. |
| POST `patients/document-search` | Tìm khớp toàn bộ số qua thân HTTPS, phân trang. Kết quả không có số đầy đủ. Phía bác sĩ giới hạn theo bệnh nhân của mình. |
| GET/PATCH `users/practitioner` | Chỉ quản trị. GET bằng `user_id`; PATCH `{user_id,version,print_name?,professional_title?,license_number?,scopes?}`. `null` xóa trường chữ, `[]` xóa danh sách; thiếu trường là giữ nguyên. Phiên bản riêng, lịch sử chỉ ghi thêm, không cấp quyền. |

Hồ sơ giấy tờ: CCCD/định danh 12 chữ số ASCII; hộ chiếu 6–40 chữ/số
ASCII; loại Không có không nhận số. Hồ sơ trùng số được cảnh báo, không
áp UNIQUE và không tự nhập làm một. Danh sách chỉ hiện bốn ký tự cuối
(với chuỗi ngắn, che hết), không đưa số vào URL, audit, tên fixture hay
thông điệp lỗi. Xã phải thuộc tỉnh đã chọn; mã địa giới chính thức và mã
nguồn giữ riêng. Nếu đợt nạp TMS không cung cấp mã chính thức, giữ mã chính thức đã có của đúng mã TMS, không đối sánh theo tên. Tên/mã đã gắn giữ nguyên khi đổi tên hoặc ngừng mục
tham chiếu, không tự sửa hồ sơ lịch sử.

L2 chỉ chuyển họ tên in dự kiến, chức danh, số giấy phép và phạm vi
chuyên môn đúng danh sách v1. Không đính kèm chứng thư, không nhập sê-ri
hay khóa thật, không dùng metadata mới để sửa chứng từ đã phát hành hoặc
đổi điều kiện cho phép ký/duyệt. Xem [mã nghiệp vụ L2 ở v1](https://github.com/illiousd-web/phong-kham-minh-duc/blob/cece936776f1e17e31d5eb5ae66dce14c47ee66e/app/practitioners.py).

## Nhập danh mục và triển khai

K17 nhận danh mục chuẩn hóa qua JSON, không tự đọc Excel/PDF/CSV v1,
không tự tải nguồn và không tự nạp khi cài/migrate. Chọn loại riêng cho
PL01 và PL02, giữ STT chuỗi của PL02 như nguồn; không tự đặt mã kỹ
thuật. Cần chuẩn hóa tệp nguồn bên ngoài trước khi nạp và đối chiếu bản
xem trước. Ngày văn bản có thể bỏ trống nếu chưa xác minh. Dấu SHA-256 của bản xem trước gắn với nội dung JSON đã phân tích, người xem và bản danh mục liên quan đang dùng; đó không phải hash từng byte của tệp v1. Bản repo,
gói cài và test không kèm danh mục thật hay hồ sơ thật.

Sao lưu bằng đúng binary schema 15 trước khi nâng cấp. Dừng dịch vụ và
chạy `api.exe migrate` thủ công cho schema 16, gói 0.6.0. Không tự
chạy migration khi cài hay bật dịch vụ. K10 mang cấu trúc tham chiếu,
lịch sử nạp, hồ sơ hành chính/người hành nghề và audit; bảo vệ bản sao
như dữ liệu nghiệp vụ, không để bản sao ở repo công khai. Không chuyển
bản sao qua các phiên bản schema một cách tự động.
