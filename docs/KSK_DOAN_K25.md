# K25: Khám sức khỏe đoàn

Gói **0.13.0**, schema **26**. Căn cứ [quy trình và bất biến](YEU_CAU_TOI_THIEU.md): BB-S1 tra đúng thành viên **và** lượt, BB-T1/T4/T7 dùng tiền nguyên và khóa chống trùng, BB-A1/A2 audit chỉ thêm và kiểm quyền ở máy chủ. Không dùng dữ liệu thật trong Git hay CI; không triển khai, SMS hoặc Zalo.

## Hồ sơ và tiếp nhận

1. Nhân viên khám đoàn (`ksk`) hoặc quản lý lập doanh nghiệp theo mã duy nhất, kiểm trùng mã số thuế sau chuẩn hóa. Có thông tin liên hệ, trạng thái đang dùng/ngừng dùng, tìm không dấu và phân trang. Không có lệnh xóa cứng.
2. Lập gói theo mã, tên và danh sách hạng mục gồm mã, tên, đơn giá nguyên đồng. Sửa gói là phiên bản mới. Khi lập hợp đồng, xác nhận đúng phiên bản gói; máy chủ lưu ảnh chụp mã/tên/hạng mục/đơn giá và khóa nội dung đã chốt. Đợt và lượt thành viên tham chiếu ảnh chụp này, không đọc giá hiện hành. Giá trị hợp đồng và điều khoản được lưu riêng; số phải thu lấy từ giá gói chốt của các thành viên đã tiếp nhận, không từ một số tiền tùy nhập ở bước thu.
3. Hợp đồng nháp có thể kích hoạt hoặc hủy. Hợp đồng đang hiệu lực có thể đóng nhận thêm, không mở lại; khóa nội dung đã chốt. Lập đợt trong thời hạn của hợp đồng đang hiệu lực. Ngày nghiệp vụ theo giờ Việt Nam. Khoản phát sinh hợp lệ vẫn có thể đối soát sau khi ngừng tiếp nhận; việc đóng hợp đồng không thay thế chốt ngày K16.
4. CSV UTF-8 tối đa **256 KiB và 500 người**. Dùng đúng đầu cột `member_code,patient_code,full_name,birth_date`; ngày sinh dạng `yyyy-MM-dd`, mã bệnh nhân và ngày sinh có thể để trống. [Tệp mẫu GIẢ](ksk-roster.fake.csv) chỉ để thử. Hỗ trợ LF/CRLF và UTF-8 BOM, không đọc CR đơn hoặc một thành viên trải nhiều dòng. Xem trước xem lỗi từng dòng/cột; nhập lại phải kiểm lại ở máy chủ, không lưu dở dang. Không chứa công thức Excel, dữ liệu thật hoặc bí mật trong fixture. Không tự ghép hồ sơ khi trùng ứng viên; chỉ dùng mã hồ sơ rõ ràng hoặc tạo hồ sơ mới khi đủ điều kiện.
5. Tiếp nhận tạo lượt khám mới trong luồng đăng ký K3. Mỗi thành viên gắn đúng `member_id`, `patient_id` và `visit_id` của mình; danh sách/chi tiết kiểm cặp thành viên–lượt, không mở chỉ theo mã bệnh nhân. Giữ khóa chống tiếp nhận trùng; bàn giao lượt sang hàng chờ theo quyền K3 hiện tại.
6. Nếu một thành viên chờ chưa có mã và sau khi nhập CSV lại xuất hiện hồ sơ K3 có thể trùng, người có quyền khám đoàn/quản lý mở **Đối chiếu hồ sơ K3**. Máy chủ giới hạn ứng viên theo họ tên chuẩn hóa và ngày sinh (nguồn CSV không có điện thoại); thông tin điện thoại chỉ hiện ba số cuối như K3. Có thể hiện hồ sơ thiếu ngày sinh để đối chiếu, nhưng không gắn được nếu CSV có ngày sinh mà hồ sơ K3 chưa xác nhận ngày đó. Đối chiếu mã/ngày sinh với thông tin độc lập trước khi chọn và xác nhận gắn; không tự gắn kể cả khi chỉ có một ứng viên, không tự tiếp nhận. Đã liên kết thì không được đổi bằng luồng này. Không nới điều kiện chống trùng khi nhập CSV hay tạo mới hồ sơ.

## Thu và chứng từ

- Thu ngân hoặc quản lý ghi thu tiền mặt/chuyển khoản. Vai lễ tân không xem công nợ khám đoàn, kể cả tài khoản kiêm nhiệm. Quản lý mới được ghi hoàn/hủy, kèm lý do. Thay đổi ở máy trạm chỉ để hỗ trợ thao tác; máy chủ quyết định.
- Phải thu = tổng đơn giá chụp của thành viên đã tiếp nhận. Đã thu ròng = thu trừ hoàn và hủy. Còn phải thu = phải thu trừ đã thu ròng. Tất cả đại lượng là số nguyên đồng, kiểm tràn. Thu một phần hoặc đủ, chặn vượt số còn lại. Khi xem số dư, giữ phiên bản do máy chủ cấp; khi nộp dữ liệu cũ, tải lại trước khi gửi lệnh mới. Khóa đợt, mốc chốt ngày và Idempotency-Key bảo vệ các giao dịch đồng thời.
- Sổ thu, hoàn, hủy chỉ ghi thêm; lưu số trước–sau, diễn giải, người và giờ nghiệp vụ. Hoàn/hủy gắn bản thu gốc; không vượt số chưa hoàn. Hủy chứng từ không đồng nghĩa đã chi hoàn tiền. Mã chuyển khoản không tái sử dụng giữa khám đoàn và các sổ khác. Các khoản mới xuất hiện trong quyết toán K16 đúng ngày ghi nhận; không đổi kỳ đã chốt. Không thu lần thứ hai qua K13 cho lượt K25.
- Thu ngân/quản lý xem chi tiết và đối soát theo doanh nghiệp, hợp đồng hoặc đợt. Biên nhận nội bộ K25 do máy chủ tạo PDF A4 tại `printing/preview` / `printing/issue` với `kind=ksk_receipt` và ID chứng từ; F4 mở xem trước, không tự in. Bản cấp bất biến, in lại có dấu; trạng thái hoàn/hủy hiện trên lần cấp mới, không sửa bản đã cấp. Không đổi mười mặc định A4/A5/F4 của K21.

## API và nâng cấp

Các tuyến có tiền tố `/api/v2/`, gọi HTTPS bằng phiên hợp lệ:

| Tuyến | Cách gọi |
| --- | --- |
| POST `group-exam/query` | JSON chứa `action`: `companies`, `contracts`, `packages`, `batches`, `members` (lọc và phân trang); `record` (cặp ID thành viên–lượt); `preview` (CSV), `patient_candidates` (theo ID thành viên chưa liên kết; chỉ tối đa 50 ứng viên, có cờ `truncated`); `balance` (đối soát theo quyền). Không đưa tên người vào URL. |
| POST `group-exam/command` | JSON chứa `action` và các trường theo lệnh; `Idempotency-Key` 32–64 ký tự hex bắt buộc. Các lệnh gồm `company`, `package`, `contract`, `transition`, `batch`, `import`, `admit`, `link_patient` (yêu cầu `member_id`, `patient_id`, `confirmed: true`), `pay`, `adjust`. |
| GET/POST `printing/preview` / `printing/issue` | Dùng hợp đồng in K21; preview không tính lượt, chỉ cấp bản sau thao tác chủ động. |

- `ksk.link_patient` ghi người thực hiện, thời điểm, ID thành viên/đợt và ID/mã bệnh nhân, từ chưa gắn sang đã gắn (vẫn chờ tiếp nhận); không lưu tên, ngày sinh hay điện thoại ứng viên. Từ chối, hủy thao tác và gửi lặp không tạo audit gắn mới.
- 401/403 cho phiên/quyền không phù hợp; 404 nếu không thấy hồ sơ; 409 nếu trùng, cũ hoặc trạng thái không phù hợp; 422 nếu dữ liệu không hợp lệ. Lỗi CSV có số dòng/cột; không bao giờ ghi âm thầm một phần. Trần 2 MiB JSON riêng cho hai tuyến K25, không thay trần các nhóm khác.
- [Triển khai](TRIEN_KHAI.md): sao lưu schema 25 và diễn tập khôi phục trước khi nâng cấp. Migration 026 thêm bảng K25, chỉ mục, khóa ngoại, trigger kiểm sổ và khổ biên nhận trong một giao dịch. Không tự migrate lúc khởi động; repo không có migration down, quay lui bằng binary và bản sao schema cũ thích hợp. K10 bao gồm hồ sơ, ảnh chụp giá, sổ phát sinh và biên nhận; không khôi phục phiên đăng nhập.
- Mẫu 03 là biểu mẫu cần chủ đầu tư xác nhận theo [yêu cầu gốc](YEU_CAU_TOI_THIEU.md). K25 không giả định bố cục pháp lý, con dấu/chữ ký hay tiêu chuẩn nghiệm thu Mẫu 03. Không triển khai kết nối hệ thống thanh toán, gửi tin hay nhập hàng loạt từ Excel trực tiếp.
