# K17 · Danh mục chuẩn và hồ sơ hành chính

## Nguồn và giới hạn

- Địa giới hai cấp: tỉnh/thành → xã/phường. Mã xã chính thức theo CV 1027/2025, không dùng mã thuế TMS làm mã xã, không cắt mã xã để suy ra mã tỉnh. Địa chỉ cũ nếu có ghi ở ô chi tiết, không lập cấp huyện.
- Dân tộc: 54 mã nguồn và hai lựa chọn riêng “Người nước ngoài”, “Không rõ”. Nghề nghiệp theo danh sách ngắn có mã do quản lý cung cấp (T3), chưa xác định văn bản chuẩn. Tệp mẫu 10 nghề **GIẢ** không phải danh mục khuyến nghị.
- Kỹ thuật TT23, PL01 và PL02 (PL02 từ 01/07/2026); mã dùng chung cận lâm sàng QĐ1227 đợt 1. K17 chỉ lưu và tra cứu. Chưa gắn dịch vụ hay thay bảng giá (K18), không chép giá, kết quả hoặc chỉ số thực.
- Đối chiếu **tiêu đề CSV** tại `illiousd-web/phong-kham-minh-duc@cece936776f1e17e31d5eb5ae66dce14c47ee66e`: `du_lieu/danh_muc/{dan_toc,tinh_xa}.csv` và `data/danh_muc_goc/{DVHC_XA_CV1027_2025,TT23_PL01_DANH_MUC_KY_THUAT,TT23_PL02_DANH_MUC_KY_THUAT_TU_01072026,QD1227_MA_DUNG_CHUNG_CLS_DOT1}.csv`. Không đưa nguồn thật vào kho mã, CI, gói cài hay tệp thử. Mọi tệp K17 `docs/*.fake.csv` là **dữ liệu GIẢ**, chỉ nạp vào CSDL thử tách biệt.

## Quy cách tệp đầu vào

CSV UTF-8 có hoặc không có BOM, dấu phẩy, tiêu đề đúng thứ tự dưới đây, một bản ghi trên mỗi dòng, tối đa 12 MiB / 20.000 dòng dữ liệu. Ô có dấu phẩy phải đặt trong nháy kép; nháy kép trong ô được viết hai lần. Giữ số 0 đầu mã. Không thêm dòng chú thích, cột thừa hay dòng trống. Tên mục tối đa 300 ký tự, mã tối đa 80, ô khác tối đa 4.000.

| Lệnh và tệp mẫu GIẢ | Tiêu đề | Kiểm tra |
|---|---|---|
| `import-dvhc` · [dvhc.fake.csv](dvhc.fake.csv) | `Mã tỉnh (BNV),Tên tỉnh/TP mới,Mã phường/xã mới,Tên Phường/Xã mới,Tên Quận huyện TMS (cũ),Nguồn mã xã,Mã ĐVHC chính thức` | Tỉnh 2 chữ số, xã chính thức 5 chữ số. Một mã tỉnh không được có hai tên hoặc ngược lại. Các xã cùng tỉnh không trùng tên. Cột mã TMS chỉ để tham chiếu, cột huyện cũ không tạo cấp hành chính. Cột cuối phải được xác minh trước khi nạp. |
| `import-dvhc` · định dạng CV1027 | `stt,ma_xa,ten_xa,ten_tinh` | Không có mã tỉnh trong nguồn này. Nạp định dạng đủ mã ở trên trước. Tên tỉnh phải khớp duy nhất sau chuẩn hóa không dấu với tỉnh đang hoạt động; không khớp thì báo `parent_code`, không tự tạo mã. Đây vẫn là bản thay thế **đầy đủ** cả hai cấp. |
| `import-ethnic` · [ethnic.fake.csv](ethnic.fake.csv) | `Mã dân tộc,Tên dân tộc,Tên gọi khác` | Mã 01–54. Không đưa mã `FOREIGN`/`UNKNOWN` vào tệp, máy chủ thêm hai lựa chọn này. Tệp thử chỉ có tập con. Khi vận hành, kiểm đủ 54 mã trước khi nạp, sau nạp đối chiếu 56 mục. |
| `import-occupation` · [occupation.fake.csv](occupation.fake.csv) | `code,name` | Mã và tên không rỗng; mã duy nhất. |
| `import-tt23` · [tt23-pl01.fake.csv](tt23-pl01.fake.csv) | `stt,ma_ky_thuat,ten_chuong,ten_ky_thuat` | Khóa PL01 là mã kỹ thuật gốc. |
| `import-tt23` · [tt23-pl02.fake.csv](tt23-pl02.fake.csv) | `stt,stt_trong_chuong,ten_chuong,ma_lien_ket_pl01,ten_ky_thuat` | Khóa PL02 là STT gốc, không sinh mã. Giữ chuỗi liên kết. Chỉ mảnh khớp chính xác PL01 mới được coi là khớp, mảnh khác đánh dấu `needs_review`. |
| `import-qd1227` · [qd1227.fake.csv](qd1227.fake.csv) | `nhom,stt_trong_phu_luc,ma_dung_chung,ten,ma_kt_tt23,ten_kt_tt23,ma_loinc,ten_loinc,thanh_phan,thuoc_tinh,thoi_gian,he_mau,phuong_phap,don_vi` | Mã dùng chung gồm 7 chữ số. Không nối giá hay chỉ định. |

## Nạp trên máy chủ

1. Sao lưu và xác minh bằng K10, nâng cấp schema thủ công. Dùng máy chủ cục bộ, tài khoản hệ điều hành được phép và phiên **quản lý** đang hiệu lực. Đặt nguồn ở thư mục tạm có quyền hạn chế, tách khỏi repo và không đồng bộ lên đám mây. Kiểm tra xuất xứ, mã, ngày hiệu lực và phạm vi đầy đủ của từng tệp.
2. Chạy từ **cmd.exe** (không dùng PowerShell để chuyển mã tệp). CSV đi qua stdin, token phiên nhập ẩn riêng tại console, không đưa vào đối số, tệp hay nhật ký. Không có tuyến nạp qua HTTP. Các ví dụ bên dưới dành riêng cho CSDL thử; thay nguồn/ngày bằng giá trị đã duyệt khi triển khai. `--effective-from` là siêu dữ liệu, **không phải lịch kích hoạt**. Nạp đúng vào thời điểm muốn áp dụng vì bản mới có hiệu lực ngay khi giao dịch thành công.

```bat
api.exe import-dvhc --source-doc "GIẢ CV1027" --effective-from 2026-07-01 --dry-run < docs\dvhc.fake.csv
api.exe import-ethnic --source-doc "GIẢ dân tộc" --effective-from 2026-07-01 --dry-run < docs\ethnic.fake.csv
api.exe import-occupation --source-doc "GIẢ nghề" --effective-from 2026-07-01 --dry-run < docs\occupation.fake.csv
api.exe import-tt23 --source-doc "GIẢ TT23 PL01" --effective-from 2026-06-01 --dry-run < docs\tt23-pl01.fake.csv
api.exe import-tt23 --source-doc "GIẢ TT23 PL02" --effective-from 2026-07-01 --dry-run < docs\tt23-pl02.fake.csv
api.exe import-qd1227 --source-doc "GIẢ QĐ1227" --effective-from 2026-07-01 --dry-run < docs\qd1227.fake.csv
```

3. Kiểm `added` (mới), `updated` (đổi nội dung hoặc dùng lại), `inactive` (sẽ ngừng dùng), `errors`, `issues` (tối đa 30 số dòng và trường lỗi). Khi một dòng lỗi, toàn bộ lô bị từ chối, không có thay đổi áp dụng; sửa nguồn rồi kiểm lại. Không nạp tệp chỉ chứa phần tăng thêm. Bản mới sẽ ngừng dùng **mọi mã có trong bản hiện tại nhưng thiếu trong tệp** của cùng loại. Với địa giới, cả tỉnh và xã được xử lý cùng giao dịch. Với TT23, nhận diện PL01/PL02 theo tiêu đề và thay thế từng phụ lục riêng.
4. Nếu số liệu đúng và tệp không đổi, chạy lại cùng lệnh **bỏ `--dry-run`**. Phiên bản, dòng lịch sử, mục hiện hành và audit cùng giao dịch. `catalog_versions` giữ loại, nguồn, ngày hiệu lực, thời điểm, ID người nạp, số mục và SHA-256 trên byte gốc. Nạp lại cùng SHA-256 của cùng loại không tạo bản mới, kể cả khi đã có bản khác sau đó. Không đổi phiên bản bằng cách chỉ thay cờ nguồn/ngày. Cả lượt `--dry-run` và lần nạp trùng đều không ghi dữ liệu. Sau thành công, xem danh sách phiên bản, so sánh số mục và SHA-256 với tệp gốc trước khi xóa bản tạm.
5. Xóa **đúng tệp tạm** đã dùng ngoài repo, không xóa kho lưu văn bản chính thức hay bản sao lưu. Ví dụ sau khi xác minh đích trong PowerShell: `Remove-Item -LiteralPath 'C:\NapTam\ban-nap.csv' -Confirm`. Không dùng ký tự đại diện. Xóa tệp thông thường không bảo đảm xóa vật lý; áp dụng chính sách lưu trữ và mã hóa của đơn vị.

## API tra cứu chỉ đọc

Dùng HTTPS và phiên K1. Quản lý, quản trị, lễ tân, bác sĩ, thủ kho được tra cứu; kỹ thuật viên `lab` chỉ xem CLS/PL01/PL02. Không phát sinh quyền sửa danh mục hay xem hồ sơ khác. Hai tuyến trả `{total,items}`, phân trang `offset` ≥ 0 và `limit` mặc định 30, tối đa 100; xã tối đa 30 kết quả mỗi trang.

- `GET /api/v2/catalogs/versions?kind=province`: danh sách phiên bản mới nhất trước, mỗi mục có `id,kind,source_doc,effective_from,imported_at,imported_by,row_count,sha256`.
- `GET /api/v2/catalogs?kind=commune&parent_code=98&q=xa`: `kind` thuộc `province,commune,ethnicity,occupation,clinical_index,technical_pl01,technical_pl02`. Riêng xã bắt buộc `parent_code`. Tìm `q` theo mã/tên/bí danh, không dấu, không phân biệt hoa thường, tối đa 100 ký tự. Không dùng ô này để nhập dữ liệu cá nhân. Mặc định chỉ mục đang dùng. `include_inactive=true` để kiểm tra cả mục ngừng dùng. `version_id` đọc đúng ảnh chụp cũ theo loại và ID kể cả mã ngừng dùng; `active` phản ánh trạng thái sử dụng hiện nay. Mục ngừng dùng không được chọn cho hồ sơ mới.

## Hồ sơ hành chính và quyền máy chủ

| Tuyến trong `/api/v2` | Quyền và hành vi |
| --- | --- |
| `GET patients/administrative?id=<id>` | Lễ tân đọc; bác sĩ chỉ đọc khi chính mình phụ trách lượt của bệnh nhân ở trạng thái `registered`, `waiting` hoặc `in_progress`. Chỉ có lượt cũ đã hoàn tất/hủy, lượt chưa được giao hoặc lượt của bác sĩ khác: HTTP 403 `FORBIDDEN`. |
| `PATCH patients/administrative` | Lễ tân sửa; gửi `{id,version,patient:{...}}` với phiên bản hồ sơ và các trường đã thay đổi trong `patient`. Bỏ trường thì giữ nguyên, gửi `null` thì xóa. Lịch sử cũ → mới nằm trong hồ sơ bảo vệ của bệnh nhân, không đưa giá trị vào log vận hành. |
| `GET/PATCH clinic-profile` | Quản lý đọc/sửa một hồ sơ phòng khám. GET trả phiên bản mới nhất (0 nếu chưa khai); PATCH cần `expected_version` và lý do; tên bắt buộc khi lập lần đầu và không được xóa. Các trường còn lại: địa chỉ, SĐT, số giấy phép, người chịu trách nhiệm, đường dẫn logo tương đối trong thư mục logo phía máy chủ. Chưa đọc tệp logo hay đổi mẫu in. |
| `GET practitioners`, `GET/PATCH users/practitioner` | Quản lý liệt kê tài khoản có vai trò bác sĩ, xem theo `user_id` và lưu phiên bản chỉ ghi thêm: họ tên in, chức danh, số CCHH, phạm vi, ngày cấp ISO và nơi cấp. Không thay đổi vai trò/quyền của tài khoản. |

Các PATCH hành chính yêu cầu `Idempotency-Key` 32–64 ký tự hex: cùng khóa/cùng nội dung trả lại phiên bản đã xác nhận, đổi nội dung cùng khóa bị từ chối. Biên nhận chỉ lưu phiên bản, không sao chép thông tin nhạy cảm. Hai bản sửa cùng phiên bản cũ chỉ một bản thắng; bản còn lại nhận HTTP 409. Thủ kho được tra danh mục, nhưng không được đọc/sửa các hồ sơ này, trừ khi có thêm vai trò phù hợp. WinUI chỉ hiện tính năng theo vai trò; máy chủ kiểm quyền ở từng tuyến.

### T1–T5 và ranh giới

1. **T1:** Không thêm CCCD/hộ chiếu hay luồng tìm định danh. Giữ nguyên mã bệnh nhân hiện có.
2. **T2:** Tiếp đón chỉ bắt buộc họ tên; trường hành chính mới đều có thể bỏ trống. Hồ sơ K16 cũ vẫn hợp lệ.
3. **T3:** Nghề nghiệp dùng danh mục ngắn có mã do quản lý nhập. Tệp nghề trong repo chỉ là 10 dòng dữ liệu giả.
4. **T4:** Chỉ tỉnh/thành và xã/phường theo mã hai cấp. Số nhà/thôn và địa chỉ cũ khai trong ô chữ tự do. Không đoán mã địa bàn từ tên.
5. **T5:** Dữ liệu dành cho K21: họ tên in, chức danh, số CCHH. Phạm vi chỉ lưu, không in; K17 không đổi mẫu in.

Bản nháp qua `GET /api/v2/exams` đọc hành chính hiện tại chỉ khi chính bác sĩ phụ trách lượt ở `registered`, `waiting` hoặc `in_progress`; nháp còn sót ở lượt hoàn tất hoặc đã hủy trả HTTP 403 `FORBIDDEN`. Phiếu đã chốt vẫn đọc ảnh chụp bất biến theo quyền chủ lượt K7, không thay bằng hồ sơ hiện tại. Phiếu hoàn tất chụp thông tin hành chính tại lần chốt phiếu; sửa hồ sơ bệnh nhân hoặc điều chỉnh chuyên môn sau đó không thay bản chụp. Phiếu đã chốt từ K16 không được điền dữ liệu hồi tố. Không đổi đơn thuốc, kho/bán thuốc, K13–K16, K18, K21 hoặc Vercel.

Migration 016 chỉ chạy thủ công. Khi nâng từ K16, giữ nguyên hồ sơ, mã bệnh nhân, phiên bản lâm sàng và chứng từ đã có. Sao lưu K10 giữ hồ sơ, phiên bản danh mục, lịch sử và biên nhận; sau khôi phục lịch sử vẫn có trigger cấm UPDATE/DELETE/TRUNCATE. Kho sao lưu chứa hồ sơ thật khi vận hành nên chỉ giữ trong kho mã hóa của máy chủ theo [SAO_LUU.md](SAO_LUU.md), không đưa lên repo.
