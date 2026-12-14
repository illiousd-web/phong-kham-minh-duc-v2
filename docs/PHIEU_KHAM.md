# K4 — API phiếu khám thử nghiệm

Chỉ dùng dữ liệu giả. Xem [câu hỏi mở](CAU_HOI_MO.md). Chạy `cargo run --locked -p api -- migrate` để lên phiên bản 9. Dùng phiên K1 và HTTPS K2.

## Danh mục

Chạy `cargo run --locked -p api -- import-icd <đường-dẫn-CSV>` trên máy chủ. Nhập token phiên quản trị tại lời nhắc ẩn. Không đặt token trên dòng lệnh. CSV UTF-8 phân cách bằng dấu phẩy, tiêu đề `code,name,parent`. Để trống parent ở cấp gốc. Mã dài 1–20 ký tự chữ hoa ASCII hoặc số, cho phép dấu chấm và gạch nối sau ký tự đầu. Tên tiếng Việt tối đa 300 ký tự. Cả tệp và audit cùng giao dịch. Trùng mã trong tệp, thiếu cha hay có vòng lặp đều hủy. Không tải danh mục qua mạng. Test tự sinh FAKE00 đến FAKE29, hoàn toàn giả lập.

KD1 bổ sung `api import-icd <tệp.csv> --dry-run`: kiểm cùng quy tắc và mã cha sẵn có, hoàn tác toàn bộ; xem [quy trình KD1](CHUYEN_DOI_DANH_MUC_KD1.md).

## Phiếu và quyền

Tất cả tuyến dưới `/api/v2/` yêu cầu bác sĩ. Với phiếu cụ thể phải là bác sĩ phụ trách hiện tại của lượt. Nếu bác sĩ ghi phiếu không phải chủ lượt, trả HTTP 403 `khong_phai_chu_luot`. Chủ ban đầu là bác sĩ bắt đầu khám; xem quy tắc chuyển lượt và hủy trong [tài liệu hàng chờ](BENH_NHAN.md#phân-quyền-thay-đổi-lượt-và-phiếu). Thời điểm lưu timestamptz. Ngày phục vụ dùng nguyên ngày của lượt theo Asia/Ho_Chi_Minh.

| Tuyến | Thao tác |
|---|---|
| GET icd | Tìm theo q (mã hoặc tên không phân biệt dấu, đ/d, hoa thường). parent lọc con trực tiếp. Trang 50 mã, truyền next vào after. |
| PATCH exams | Gửi visit_id, version và toàn bộ content. Version 0 tạo nháp trong lượt in_progress. Mỗi lần sửa tăng version. Sai phiên bản trả 409 STALE_VERSION. |
| GET exams | Truy vấn visit_id, mặc định bản hiện tại. Thêm revision để đọc ảnh chụp cụ thể. |
| POST exams/finish | Gửi visit_id, version của nháp, visit_version của lượt. Chốt ảnh số 1, bỏ nháp và chuyển lượt sang completed cùng giao dịch. |
| POST exams/corrections | Gửi visit_id, revision hiện tại, reason điều chỉnh 1–500 ký tự và toàn bộ content thay thế. Thêm bản mới, giữ nguyên mọi bản cũ. |

Hai POST bắt buộc Idempotency-Key theo [K3](BENH_NHAN.md). Gửi lại cùng nội dung và khóa nhận kết quả cũ. Ảnh chụp chứa dữ liệu phiếu, BMI, mã và tên chẩn đoán, mã, tên, ngày sinh bệnh nhân và ngày phục vụ. Không tra lại tên ICD khi đọc bản đã chốt. Trigger chặn sửa, xóa và TRUNCATE ảnh chụp. Audit ghi người, thời điểm, hành động, ID lượt, không ghi nội dung khám.

Ví dụ nháp giả lập sau khi nạp mã thử tương ứng.

```json
{"visit_id":1,"version":0,"content":{"pulse":75,"systolic":120,"diastolic":75,"temperature_c":36.5,"height_cm":200,"weight_kg":80.2,"spo2":98,"reason":"Thử","clinical":"Mẫu","primary":"FAKE01","secondary":["FAKE02"],"conclusion":"Giả lập"}}
```

Giới hạn tạm để thử, không phải ngưỡng chẩn đoán. Mạch 20–250 lần/phút, huyết áp tâm thu 40–300 và tâm trương 20–200 mmHg (tâm thu lớn hơn tâm trương), SpO2 1–100%, đều nguyên. Nhiệt độ 30–45 °C, cân nặng 0,1–500 kg, chiều cao 20–260 cm, tối đa một chữ số thập phân. Sai miền trả 400 INVALID_FIELD kèm field và message tiếng Việt. Lý do khám, khám lâm sàng, kết luận mỗi trường tối đa 4.000 ký tự trong giới hạn thân 8 KiB của API.

BMI = kg / m², null khi thiếu cân nặng hoặc chiều cao. Với W là cân nặng theo 0,1 kg và H là chiều cao theo 0,1 cm, lấy phần nguyên của (W × 1.000.000 + phần nguyên H²/2) / H² để được BMI theo phần mười. Làm tròn nửa lên một chữ số, ví dụ 80,2 kg và 200 cm cho 20,05 → 20,1.
