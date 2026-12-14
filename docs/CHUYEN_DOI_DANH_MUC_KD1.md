# KD1: chuyển danh mục ICD, xét nghiệm và chẩn đoán hình ảnh từ v1 sang v2

**KD1 chỉ xây công cụ chuyển tệp và diễn tập bằng dữ liệu GIẢ. Chưa nạp dữ liệu thật, chưa chạm hệ vận hành.** Không đưa CSV/XLSX thật, thông tin bệnh nhân, bảng giá, bí mật hoặc đầu ra thật vào Git, PR, CI, log hay artifact công khai. Đây không phải công cụ chuyển bệnh án, kết quả xét nghiệm, giá dịch vụ hoặc tệp ảnh.

## 1. Chốt ánh xạ trước khi chuyển

[K17](DANH_MUC_K17.md#nguồn-và-giới-hạn) ghi nhận việc đối chiếu tiêu đề CSV địa giới, dân tộc, TT23 và QĐ1227 ở v1. Các tiêu đề đó không phải định dạng xuất ICD, chỉ số XN hoặc mẫu CĐHA; không dùng tệp TT23/QĐ1227 làm nguồn thay thế cho ba nhóm KD1. Dùng hợp đồng v2 theo [Phiếu khám](PHIEU_KHAM.md), [K19](XET_NGHIEM_K19.md), [K20](CHAN_DOAN_HINH_ANH_K20.md) và [KN1](KN1.md). Chỉ chọn ánh xạ sau khi người phụ trách xác nhận **tên cột chính xác, ý nghĩa và phiên bản tệp xuất**; không nhận dạng theo vị trí, tên gần giống hoặc tên tệp.

| Nhóm | Cột đích theo thứ tự của bộ nạp v2 | Căn cứ điền/đối chiếu |
| --- | --- | --- |
| ICD | `code,name,parent` | Mã, tên và mã cha từ cột nguồn đã xác nhận. Chỉ để trống `parent` cho mục gốc thực sự; không suy diễn quan hệ từ tiền tố mã. |
| Xét nghiệm | `service_code,code,name,unit,value_type,decimals,display_order,active,sex,min_age_days,max_age_days,low,high,critical_low,critical_high` | Mã dịch vụ liên kết danh mục CLS, mã/tên chỉ số, đơn vị, kiểu, số lẻ, thứ tự và trạng thái; giới tính/tuổi tính theo ngày, cận tham chiếu/nguy kịch chỉ lấy từ nguồn được duyệt. Không tự quy đổi năm tuổi sang ngày, chọn đơn vị, làm tròn kết quả hay gán khoảng tham chiếu. |
| CĐHA | `service_code,modality,code,name,sections` | Mã dịch vụ CLS, phương thức thuộc tập v2 (`imaging`, `ultrasound`, `ecg`) và mã/tên/cấu trúc mẫu được chuyên môn duyệt. `sections` là JSON theo hợp đồng K20; mẫu báo cáo đầy đủ phải có phần `conclusion`. Nếu chỉ phân loại dịch vụ theo hợp đồng KN1, ba trường mẫu `code,name,sections` cùng trống; không coi đây là mẫu báo cáo đã sẵn sàng. |

### Các cột v1 đã đối chiếu và phần cần người phụ trách bổ sung

Căn cứ mã xử lý định dạng v1 tại commit `cece936776f1e17e31d5eb5ae66dce14c47ee66e` đã được K17 ghim, không đọc hoặc sao chép bản ghi thật:

| Nhóm / nguồn v1 | Ánh xạ có căn cứ | Cần xác minh trước khi xuất CSV cho KD1 |
| --- | --- | --- |
| ICD · [`app/d0_sources.py`](https://github.com/illiousd-web/phong-kham-minh-duc/blob/cece936776f1e17e31d5eb5ae66dce14c47ee66e/app/d0_sources.py) | `ma_benh → code`, `ten_benh_vi → name`. | Tệp gốc có mã chương, khối, tiểu khối và nhóm, không có cột cha trực tiếp phù hợp hợp đồng v2. Phải duyệt cách biểu diễn cây, bổ sung mã cha và bản ghi cha cần thiết trước khi xuất; không tự lấy mã nhóm hoặc coi mọi bệnh là gốc. Các cột hướng dẫn, tên tiếng Anh và hạn chế mã hóa không có đích KD1. |
| XN · [`app/m5_import.py`](https://github.com/illiousd-web/phong-kham-minh-duc/blob/cece936776f1e17e31d5eb5ae66dce14c47ee66e/app/m5_import.py), workbook `DANH_MUC_CHI_SO.xlsx` | Sheet `ChiSo`: `Mã chỉ số → code`, `Tên chỉ số → name`, `Đơn vị → unit`, `Kiểu kết quả → value_type`, `Số thập phân → decimals`, `Thứ tự in → display_order`, `Đang dùng → active`. Sheet `ThamChieu` nối theo mã chỉ số đã duyệt: `Giới → sex`, `Cận dưới/Cận trên → low/high`. | XLSX không phải đầu vào trực tiếp. Xuất CSV đã duyệt, quy đổi biểu diễn kiểu/trạng thái sang đúng tập v2, duyệt cách hợp nhất chỉ số với khoảng tham chiếu. Không có mã dịch vụ CLS trong hai sheet; xác nhận và bổ sung `service_code`. Tuổi nguồn là tháng, đích là ngày; không tự đổi. Không có ngưỡng nguy kịch; không lấy cận bình thường làm ngưỡng. Biểu diễn v1 `Số`/`Chữ` và cờ 0/1 phải được chuẩn hóa có duyệt thành `number`/`text` và `false`/`true` trước khi chuyển; `Định tính` có ràng buộc lựa chọn, không tự coi là chữ tự do. Cột viết tắt, nhóm, danh sách lựa chọn và giá trị bình thường dạng chữ không có đích trong hợp đồng này. |
| CĐHA · `app/s2d_migration.py:27–31`, `app/imaging.py:139–145`, `docs/S2D_SIEU_AM_XQUANG.md:4` | Nguồn đã thấy là JSON danh mục từ `GET /api/imaging/templates`, không phải CSV. Trường `code` (ID mẫu S2D) và `name` lần lượt đối chiếu với `code` và `name` v2. `category` có `xray`/`ultrasound`; chỉ sau khi duyệt mới ghi tương ứng `imaging`/`ultrasound` vào `modality`. | Chỉ xuất danh mục mẫu ở chế độ đọc; không xuất phiếu/kết quả hoặc ảnh. Nguồn không có `service_code`: người phụ trách phải đối chiếu mã QĐ1227. `content` gồm tên, các hàng biểu mẫu và nội dung yêu cầu (`n`, `rows`, `yc`), không phải `sections` v2. Duyệt ánh xạ từng phần, xuất CSV trung gian đã phê duyệt; không suy diễn phần kết luận từ nhãn hàng, không suy ra điện tim từ tên mẫu. |

Các trường không có đích phải được người duyệt đồng ý **trước khi** tạo bản xuất rút gọn; giữ tệp nguồn gốc và biên bản so sánh ngoài repo. Không cho công cụ im lặng bỏ cột. Riêng ICD, khi ánh xạ đúng `ma_benh → code` và `ten_benh_vi → name`, có thể khai rõ danh sách tiêu đề ICD v1 đã xác minh nhưng không có đích trong `acknowledge_no_target`; công cụ ghi cảnh báo và vẫn từ chối cột lạ. Không dùng tùy chọn đó với XN/CĐHA. Công cụ kiểm chính bản xuất đã phê duyệt, không đọc XLSX hay tự nối hai sheet, không gọi API v1 hoặc đọc thẳng JSON mẫu CĐHA.

Tệp ánh xạ JSON ghi **cột đích → tiêu đề nguồn nguyên văn** trong `columns`; `blank` liệt kê cột đích được phép để trống vì thực sự không áp dụng. Ví dụ cấu trúc **GIẢ**, không khẳng định tên cột v1 thật:

```json
{
  "columns": {
    "code": "Mã nguồn GIẢ",
    "name": "Tên nguồn GIẢ",
    "parent": "Mã cha nguồn GIẢ"
  },
  "blank": []
}
```

Không dùng `blank` để lấp trường bắt buộc hoặc giả định dữ liệu không áp dụng. Cột v1 không có hoặc không rõ nghĩa phải được ghi vào sổ đối chiếu; người sở hữu nguồn bổ sung tệp xuất đã duyệt ở ngoài repo. Không bỏ qua cột lạ; không ghép nhiều tệp nguồn bằng suy đoán. Kiểm tuyến cha/con ICD; với XN đối chiếu theo dịch vụ + chỉ số và kiểm phạm vi áp dụng, không tự coi nhiều khoảng hợp lệ cho cùng chỉ số là nhiều chỉ số khác nhau. Mã dịch vụ XN/CĐHA phải đối chiếu với mã đang dùng ở v2, không tự sinh mã. Không suy ra giá, chẩn đoán hoặc phương thức CĐHA từ tên/nhãn tự do.

## 2. Quy trình vận hành (chỉ thực hiện khi được phê duyệt riêng)

1. **Chốt dữ liệu và phân công.** Người phụ trách v1 xuất đúng ba danh mục tại mốc chốt (ghi thời gian/múi giờ, bản xuất, phiên bản hệ thống, người xuất, tổng dòng). Người phụ trách chuyên môn duyệt mã/cha ICD, mã dịch vụ, đơn vị/kiểu và các khoảng XN, phương thức/cấu trúc mẫu CĐHA; quản lý duyệt ánh xạ và xác nhận bảng giá không thuộc KD1. Chỉ người vận hành được phân quyền mới được nạp: ICD dùng phiên quản trị, XN/CĐHA dùng phiên quản lý theo hợp đồng từng lệnh. Người xác nhận go/no-go ghi rõ phạm vi và thời điểm.
2. **Bảo quản ngoài repo.** Tính SHA-256 cho tệp nguồn và ánh xạ; ghi vào sổ nội bộ cùng phiên bản. Lưu nguồn, ánh xạ, bản đã chuyển và báo cáo tại thư mục vận hành có ACL hạn chế, mã hóa và sao lưu theo quy định nội bộ. Không dùng dữ liệu thật để tái hiện lỗi trên môi trường phát triển/CI. Nếu tệp xuất có dữ liệu cá nhân/y tế hoặc cột không thuộc danh mục, cách ly, dừng và yêu cầu xuất lại đúng phạm vi; không chuyển hay sao chép dữ liệu đó vào báo cáo. Người có quyền xử lý lưu hoặc xóa tệp tạm theo thời hạn nội bộ sau khi đối soát.
3. **Sao lưu và diễn tập.** Dùng bản máy chủ đúng phiên bản schema. Trước cửa sổ nạp, tạo bản sao lưu K10, chạy `backup-verify` và diễn tập khôi phục vào PostgreSQL trống tách biệt, theo [SAO_LUU.md](SAO_LUU.md). Ghi mã bản sao, SHA-256 và kết quả diễn tập vào sổ nội bộ; giữ khóa tách khỏi bản sao. Chặn thay đổi cùng kỳ trong cửa sổ nạp/hoàn tác. Không chạy migration tự động.
4. **Chuyển ngoại tuyến rồi kiểm bằng bộ nạp.** Chạy công cụ tại nơi lưu tệp được phép; kiểm báo cáo/exit code. Đối chiếu số dòng vào, xuất, lỗi/bị loại, mã trùng và cảnh báo; đối với lần thất bại không coi bất kỳ đầu ra cũ nào là bản đã chuyển của lần đó. Sửa dữ liệu ở nguồn, ghi phiên bản/băm mới rồi chạy lại toàn bộ; không cắt dòng chỉ để qua kiểm tra. Chạy dry-run chính bộ nạp v2 trên DB diễn tập cùng schema/danh mục phụ thuộc. ICD độc lập với hai nhóm CLS; với XN/CĐHA phải tra đúng danh mục dịch vụ CLS/mã QĐ1227 đã được nạp theo K17 trước khi duyệt. Nếu chưa khớp mã, dừng nhóm liên quan. XN/CĐHA nạp phiên bản **đầy đủ**, không dùng CSV chỉ gồm dòng thay đổi; kiểm cả những mục cần tiếp tục có hiệu lực.
5. **Go/no-go.** Người có thẩm quyền duyệt chính xác bộ tệp đã băm, báo cáo đối soát, kết quả dry-run, mã mẫu và kết quả diễn tập khôi phục. Thiếu cột bắt buộc, lỗi dòng, lệch tổng, chưa duyệt dữ liệu chuyên môn hoặc chưa có đường rollback là **no-go**. Lần nạp thật là công việc riêng cần phê duyệt; các lệnh bên dưới chỉ minh họa quy trình.
6. **Đối soát sau nạp.** Đối chiếu tổng dòng nguồn/đích đã duyệt, số mã duy nhất, số mã thêm/đổi/không đổi theo phản hồi bộ nạp; nơi có phiên bản ghi phiên bản và ngày hiệu lực. Với XN tách số chỉ số và số khoảng tham chiếu, vì một chỉ số có thể có nhiều dòng. Kiểm mẫu mã-cha ICD; liên kết dịch vụ, tên, đơn vị, kiểu, phạm vi và ngưỡng của XN; phương thức, phiên bản, cấu trúc phần kết luận CĐHA. Ghi người làm/duyệt, thời điểm, tệp và SHA-256, DB đích, bản sao K10, bản danh mục, tổng kiểm tra và kết luận vào sổ vận hành hạn chế quyền. Không đưa giá trị thật/mật khẩu/token lên PR, log chia sẻ hoặc CI.

### Lệnh minh họa

Tên tệp, nguồn, ngày dưới đây là placeholder; thay bằng giá trị được duyệt trong môi trường vận hành. Dùng cú pháp chuyển hướng của `cmd.exe` trên Windows cho các lệnh có `<`. Không đưa token/mật khẩu vào tham số hoặc script; dùng cơ chế nhập bí mật của bộ nạp. Kiểm báo cáo JSON và mã thoát sau **từng** lệnh; chỉ dùng tệp đầu ra được xác nhận trong lần chuyển thành công.

```text
api convert-v1 icd --input "<ICD-NGUON.csv>" --mapping "<ICD-MAP.json>" --validate-only
api convert-v1 icd --input "<ICD-NGUON.csv>" --mapping "<ICD-MAP.json>" --output "<ICD-V2.csv>"
api convert-v1 lab --input "<XN-NGUON.csv>" --mapping "<XN-MAP.json>" --output "<XN-V2.csv>"
api convert-v1 imaging --input "<CDHA-NGUON.csv>" --mapping "<CDHA-MAP.json>" --output "<CDHA-V2.csv>"

api convert-v1 icd --input "<ICD-V2.csv>" --validate-only

api import-icd "<ICD-V2.csv>" --dry-run
api import-lab --source-doc "<NGUON-XN>" --effective-from "YYYY-MM-DD" --dry-run < "<XN-V2.csv>"
api import-imaging --source-doc "<NGUON-CDHA>" --effective-from "YYYY-MM-DD" --dry-run < "<CDHA-V2.csv>"
```

`convert-v1 --validate-only` không cấp tệp và không truy cập DB và không thay thế dry-run của bộ nạp (đặc biệt kiểm phụ thuộc ở DB). CSV nguồn phải là UTF-8, có thể có BOM, dùng ngoặc kép đúng cú pháp với dấu phẩy hoặc xuống dòng LF/CRLF. Convert, kiểm ngoại tuyến và dry-run của cả ba bộ nạp từ chối toàn bộ lô nếu thấy CR đơn (kể cả cuối tệp hoặc trong ô), chỉ báo dòng vật lý chứa CR đầu tiên; không đếm tiếp, không tạo hoặc sửa CSV kết quả. Xuất lại từ nguồn với LF/CRLF và đối soát số dòng; không tự thay ký tự trong nội dung ô. Giới hạn 12 MiB / 20.000 dòng dữ liệu và 256 cột nguồn. Công cụ giữ nguyên thứ tự dòng, đối chiếu tiêu đề chính xác, cắt khoảng trắng ở hai đầu ô dữ liệu, giữ các số 0 đầu mã/dấu tiếng Việt và không tự sửa mã sai. Với CĐHA, JSON nhiều dòng hợp lệ được ghi gọn vào một dòng; xuống dòng trong nhãn của mẫu không được chấp nhận. Riêng tên ICD dùng đúng chuẩn bộ nạp: chuẩn hóa Unicode NFC và gộp khoảng trắng, kể cả xuống dòng được trích dẫn đúng. Các trường đích khác không nhận ký tự điều khiển bên trong. Nếu đếm đủ (`count_complete=true`), `accepted_rows + rejected_rows = input_rows`. `output_rows` là số dòng trong đầu ra đã ghi hoặc đã có giống hệt, bằng 0 khi chỉ kiểm; `output` có thể là `written`, `identical_exists` hoặc `none`. Khi lỗi, cả lô bị từ chối. Không ghi đè tệp khác nội dung; dùng lại cùng đường dẫn chỉ thành công nếu byte trùng hệt. Báo lỗi chỉ dùng vị trí cột nguồn, trường đích chuẩn (nếu có) và loại lỗi cần để sửa; khi không phân tích được hết CSV, `count_complete=false` nghĩa là số đếm chỉ là phần đã đọc; kiểm báo cáo ở nơi lưu tệp, không đăng báo cáo vận hành lên GitHub. Kiểm riêng CSV đã chuyển bằng `--validate-only` không kèm `--mapping`, với tiêu đề đúng thứ tự v2; không cho phần mềm bảng tính tự mở/công thức hóa dữ liệu nguồn hoặc kết quả chưa duyệt.

**Chỉ sau khi có phê duyệt nạp thật riêng** và đã kiểm lại SHA-256, DB đích, bản sao K10, chạy các bộ nạp v2 tương ứng bỏ đúng cờ `--dry-run`, còn lại giữ tệp/metadata đã duyệt. Không nạp lại chỉ vì chưa đọc được kết quả lần trước: tra phiên bản/sổ vận hành trước.

## 3. Dừng, chạy lại và khôi phục

- **Lỗi trước nạp:** giữ nguyên DB, sửa ở nguồn đã kiểm soát, băm/đối soát/duyệt lại. Không sửa tay vào PostgreSQL hoặc bỏ qua dòng lỗi. Chuyển lại cùng nguồn và ánh xạ cho đầu ra giống nhau; không ghép kết quả vào tệp cũ.
- **Lỗi trong hoặc sau nạp:** dừng nhóm tiếp theo; xác minh riêng nhóm đã commit. Ba bộ nạp là ba lệnh, không phải một giao dịch chung. XN/CĐHA tra lô đã nạp trước khi chạy lại (nạp lại cùng dữ liệu theo cơ chế idempotency của bộ nạp); ICD dùng cơ chế cập nhật theo mã, không coi việc chạy lặp là không có nhật ký. Nếu cần phục hồi cả kỳ, dùng đúng bản K10 đã kiểm trước cửa sổ nạp, theo [SAO_LUU.md](SAO_LUU.md), sau phê duyệt riêng. Không ghi đè DB đang vận hành nếu chưa dừng dịch vụ và thu xếp dữ liệu phát sinh sau thời điểm sao lưu. Kiểm lại phiên bản schema, số lượng/mã mẫu và tính toàn vẹn sau phục hồi trước khi mở dịch vụ.
- **Checklist đi vào vận hành:** [ ] Chốt phiên bản nguồn/ánh xạ và băm; [ ] Chuyên môn xác nhận mã/cha ICD; [ ] XN xác nhận dịch vụ, đơn vị, kiểu, tuổi/giới, cận và ngưỡng; [ ] CĐHA xác nhận dịch vụ, phương thức và mẫu đủ phần kết luận; [ ] Dry-run tất cả, xác nhận số lượng/kiểm mẫu; [ ] Diễn tập restore và xác nhận go/no-go; [ ] Ghi nhật ký và đối soát sau nạp. Thiếu thông tin nào đánh dấu chưa sẵn sàng cho nhóm đó, không gán mặc định lâm sàng.
