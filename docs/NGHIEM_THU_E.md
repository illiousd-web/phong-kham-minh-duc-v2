# KE1 · Nghiệm thu E trên Windows 11

**Kế hoạch chạy thử, chưa phải biên bản đạt.** Chỉ dùng dữ liệu **GIẢ** tạo từ đầu.
Không kết nối, sao chép hay khôi phục dữ liệu vận hành. Không thu thập CCCD;
không dùng tài khoản, chứng thư hoặc khóa thật, máy in mạng, SMS/Zalo hay
giao dịch ngân hàng. Các số dưới đây chỉ để đối chiếu phép tính trong UAT.

## Điều kiện mở đợt

1. Người phụ trách ghi mã đợt, SHA commit, phiên bản và SHA-256 hai gói,
   phiên bản Windows 11 x64/PostgreSQL, ngày giờ Việt Nam. Dùng **máy ảo sạch
   riêng** cho cả server và máy trạm, không có đường tới mạng vận hành;
   kiểm tra thủ công trước khi chạy bất kỳ lệnh nào. Không dùng lại dịch vụ,
   cụm DB, thư mục cấu hình, nơi lưu bản sao hoặc kho bí mật của hệ thật.
2. Theo nhánh UAT trong [hướng dẫn triển khai](TRIEN_KHAI.md): cài bằng
   `Install-Server.ps1 -Uat`, dùng cụm PostgreSQL cục bộ riêng. Đối chiếu
   DB `minhduc_uat` tại `127.0.0.1:55445`, hai vai
   `minhduc_uat_owner` (bảo trì) và `minhduc_uat_app` (dịch vụ).
   DBA chạy `api.exe migrate` **thủ công** bằng owner; cấu hình dịch vụ
   chỉ nhận kết nối app, không nhận quyền owner hay khóa sao lưu.
   Xác nhận schema 030 và `api.exe verify-integrity` đạt với app.
   Không cấp thêm quyền để bỏ qua lỗi. Xem [KN2](KN2.md) và [ma trận quyền DB](ROLES_KN2.md).
3. Dùng CA thử riêng, kiểm vân tay và SAN [theo K2](HTTPS_NOI_BO.md).
   Tên `minhduc-uat.internal` chỉ phân giải về `127.0.0.1` trên VM.
   Cài máy trạm cho người dùng Windows thường; không bỏ xác thực TLS.
   Tạo bản sao UAT mới, kiểm bằng `backup-verify` [theo K10](SAO_LUU.md)
   với khóa UAT riêng. Dừng nếu phát hiện nhầm đích hoặc bí mật thật.
4. Chạy kiểm tra chỉ đọc bằng PowerShell 7.4+ từ gói đã kiểm băm tương ứng.
   Ví dụ cho cổng 8443, thay đường dẫn kho bằng đường dẫn UAT đã tạo khi cài.
   Chạy lệnh Server bằng tài khoản vận hành được phép, lệnh Workstation
   bằng đúng tài khoản cài máy trạm. Kiểm `$LASTEXITCODE` ngay sau **từng** lệnh:

   ```powershell
   .\Test-Deployment.ps1 -Uat -Mode Server -ServerUrl 'https://minhduc-uat.internal:8443' -BackupRoot 'C:\ProgramData\MinhDuc\UAT-Backups'
   $LASTEXITCODE
   .\Test-Deployment.ps1 -Uat -Mode Workstation -ServerUrl 'https://minhduc-uat.internal:8443'
   $LASTEXITCODE
   ```

   Cả hai phải trả **0**, từng mục `[PASS]`. Mã khác 0, thiếu dòng cần kiểm,
   `[FAIL]` hoặc không xác minh được thì dừng, ghi mục lỗi và kiểm tra lại
   sau khi xử lý. Không bỏ `-Uat` để lấy kết quả đạt. Script không chứng minh
   nguồn dữ liệu là giả, không thay cho thử phục hồi hay thao tác WinUI.

## Dữ liệu và thứ tự chạy

- Dùng các phiên riêng, mỗi tài khoản chỉ mang **một** vai. Đây là bảy luồng
  thử theo [quyền màn hình](../client/Core/NavigationPolicy.cs), không phải
  danh sách toàn bộ vai. Quyền cuối cùng thuộc máy chủ. Đăng xuất khi đổi vai.
- Chạy **E01** trước. Sau đó chuẩn bị bộ dữ liệu bên dưới; chạy **E02 → E03**
  đến bước lập chỉ định; chạy **E04, E05**, trở lại **E03** để duyệt. Chạy
  **E06** trước **E07**. Khi chạy lại dùng đợt mới, chứng từ mới và tồn ban đầu
  đã đối chiếu, không sửa/xóa sổ hoặc dùng lại phiên của đợt trước.
- Trên DB UAT trống đã migrate, quản trị nạp [drugs.fake.csv](drugs.fake.csv)
  bằng [import-drugs](KE_DON_K8.md). Quản lý chuẩn bị **bản sao tạm ngoài Git**
  của [qd1227.fake.csv](qd1227.fake.csv): giữ dòng mã `0000001` cho xét nghiệm,
  thêm dòng GIẢ thứ hai cùng cấu trúc với STT 2, mã `0000002`, tên
  `CĐHA GIẢ E`. Trong bản sao [imaging.fake.csv](imaging.fake.csv), đổi
  `service_code` thành `0000002`, giữ loại `imaging`. Dùng [lab.fake.csv](lab.fake.csv)
  nguyên bản. Giữ số 0 đầu mã. Tạo một PNG chỉ vẽ ô màu, không dùng ảnh người.
- Theo [K17](DANH_MUC_K17.md), [K19](XET_NGHIEM_K19.md) và
  [K20](CHAN_DOAN_HINH_ANH_K20.md), quản lý nạp lần lượt `import-qd1227`,
  `import-lab`, `import-imaging`. Dùng ngày hiệu lực hôm nay, nguồn “GIẢ KE1”;
  mỗi bước kiểm `--dry-run` rồi mới nạp đúng tệp đã kiểm. Không truyền token
  trong dòng lệnh. Quản lý công bố [bảng giá thử](THU_TIEN_K13.md):
  `KHAM` · Khám bệnh, `CLS_0000001` · XN GIẢ E, `CLS_0000002` · CĐHA GIẢ E,
  mỗi dịch vụ **100 đồng GIẢ**. Không thay bảng giá trong đợt.

## E01 · Quản trị (`admin`)

**Mục tiêu:** Tạo tài khoản tách vai và kiểm thu hồi phiên.
**Tiền điều kiện:** Trên DB ban đầu trống, đã khởi tạo quản trị UAT một lần
bằng [bootstrap-admin](XAC_THUC.md) trước khi đăng nhập.

**Các bước:**
1. Mở [Quản trị tài khoản](WINUI_K11.md), tạo từng tài khoản E02–E07
   và một lễ tân phụ để thử khóa. Mật khẩu dùng riêng cho UAT.
2. Đăng nhập lễ tân phụ ở cửa sổ khác. Mở xác nhận khóa, nhấn Enter;
   kiểm trạng thái rồi mở lại và chọn nút khóa rõ ràng.
3. Tải lại hàng chờ bằng phiên cũ. Mở khóa, thử dùng lại phiên cũ rồi
   đăng nhập mới. Kiểm tra quản trị không được cấp màn Báo cáo quyết toán.

**Kỳ vọng:** Enter không khóa; xác nhận khóa thu hồi phiên; mở khóa
không phục hồi phiên cũ; tài khoản mới thấy đúng màn theo vai.
**Bằng chứng:** Danh sách vai thử, trạng thái trước/sau và kết quả tải lại,
không chụp ô đăng nhập.
**Đạt/không đạt:** Đạt khi đủ tài khoản đúng vai và chỉ phiên mới dùng được
sau mở khóa; không đạt nếu còn phiên cũ hoặc có quyền thừa.

## E02 · Lễ tân (`reception`)

**Mục tiêu:** Kiểm tra hồ sơ trùng và bảo đảm chỉ có một lượt chờ.
**Tiền điều kiện:** Bộ dữ liệu thử đã sẵn sàng; chưa có hồ sơ của đợt này.

**Các bước:**
1. Nhấn F2, tra tên “Người thử GIẢ E” kèm mã đợt. Tạo hồ sơ với ngày sinh
   giả hợp lệ; không nhập số điện thoại hoặc thông tin định danh thật.
2. Thử tạo lại đúng tên và ngày sinh đó. Khi có cảnh báo trùng, quay lại,
   tìm hồ sơ ban đầu; không xác nhận tạo thêm.
3. Chọn **Đưa vào hàng chờ**, tải lại và đối chiếu mã bệnh nhân, ID lượt.
   Kiểm tra lễ tân không thấy nội dung dị ứng hay thao tác bắt đầu khám.

**Kỳ vọng:** Một hồ sơ và một lượt chờ, không tự gộp, không lộ thông tin lâm sàng.
**Bằng chứng:** Cảnh báo trùng, mã hồ sơ và ID lượt thử trên [hàng chờ](WINUI_K6.md).
**Đạt/không đạt:** Đạt nếu đúng một lượt gắn đúng hồ sơ và quyền hiển thị đúng;
không đạt nếu trùng, gắn nhầm hoặc đọc được dị ứng.

## E03 · Bác sĩ (`doctor`)

**Mục tiêu:** Kiểm liên kết lượt, chỉ định và duyệt kết quả độc lập.
**Tiền điều kiện:** Có lượt chờ E02 chưa có chủ; bảng giá GIẢ và mẫu đã hiệu lực.

**Các bước:**
1. Bắt đầu lượt, mở [Phiếu khám](WINUI_K7.md). Kiểm mã hồ sơ, ID lượt,
   nhãn dị ứng chưa xác minh; lưu nháp nội dung thử rồi mở lại.
2. Vào [Cận lâm sàng](CHI_DINH_CLS_K18.md) đúng lượt, chỉ định lần lượt
   `0000001`, `0000002`; chọn **Ghi nhận đã thực hiện** cho từng mã
   khi chưa thu. Ghi hai ID chỉ định để chuyển cho E04 và E05.
3. Sau E04 và E05, kiểm đúng người, chỉ định, bản và cờ; xem ảnh đã kiểm
   băm. Bác sĩ không tham gia soạn duyệt từng chỉ số đã gửi và phiếu CĐHA.
   Mở lại để kiểm bản chính thức. Không cần hoàn tất lượt hoặc thu tiền.

**Kỳ vọng:** Nháp giữ nội dung, không nhầm “chưa xác minh” thành “không”;
hai chỉ định tách biệt, cho thực hiện trước thu; đúng bản đã duyệt được giữ.
**Bằng chứng:** ID lượt, hai ID chỉ định, giá chụp và ID bản đã duyệt.
**Đạt/không đạt:** Đạt khi đúng liên kết và đúng kết quả cả hai nhánh;
không đạt nếu lẫn lượt, sai trạng thái hoặc tiền làm chặn thực hiện.

## E04 · Kỹ thuật viên xét nghiệm (`lab_tech`)

**Mục tiêu:** Kiểm kiểu dữ liệu, cờ do máy chủ tính và tách vai duyệt.
**Tiền điều kiện:** Có chỉ định XN đã thực hiện từ E03, chưa thu; dùng đúng
[danh mục GIẢ K19](XET_NGHIEM_K19.md). Không dùng vai cũ `lab`.

**Các bước:**
1. Mở **Kết quả xét nghiệm → Nhập và tra cứu**, chọn ID chỉ định `0000001`.
   Với `FAKE_A`, thử nhập thừa một chữ số thập phân so với mẫu; kiểm tra
   không ghi. Nhập lại bằng đúng ngưỡng nguy kịch trên của khoảng GIẢ đang
   áp dụng cho hồ sơ, gửi và tải lại.
2. Nhập số nguyên giả cho `FAKE_C` (không có khoảng). Kiểm cờ từng dòng.
   Chuyển ID bản chờ cho E03; kiểm kỹ thuật viên không có nút duyệt.

**Kỳ vọng:** Bản hợp lệ chờ bác sĩ; `FAKE_A` có chữ “NGUY KỊCH” và cờ đỏ,
`FAKE_C` ghi “Chưa có khoảng tham chiếu”, không phải “Bình thường”.
**Bằng chứng:** Lỗi độ chính xác, ID bản chờ và hai cờ sau tải lại.
**Đạt/không đạt:** Đạt khi ca sai không ghi, cờ đúng, không tự duyệt;
không đạt nếu làm tròn ngầm, thiếu cờ hoặc có thể duyệt bằng vai này.

## E05 · Kỹ thuật viên chẩn đoán hình ảnh (`imaging_tech`)

**Mục tiêu:** Xác minh mẫu, ảnh, kết luận và quyền chuyển duyệt.
**Tiền điều kiện:** Chỉ định CĐHA `0000002` đã thực hiện từ E03; có mẫu
[GIẢ K20](CHAN_DOAN_HINH_ANH_K20.md) và tệp PNG ô màu.

**Các bước:**
1. Mở **Chẩn đoán hình ảnh**, chọn đúng chỉ định, tải ảnh thử lên. Chọn
   mẫu `FAKE_A`, gắn ảnh vào phiếu, lưu nháp rồi mở lại.
2. Thử gửi khi thiếu kết luận. Bổ sung “Kết luận GIẢ E”, gửi duyệt,
   mở **Xem ảnh và kiểm SHA-256**. Chuyển ID bản chờ cho E03.

**Kỳ vọng:** Không thể gửi thiếu kết luận; nháp khác bản chính thức.
Ảnh đọc lại kiểm băm đạt; bản gửi đúng mẫu, đúng ảnh, kỹ thuật viên không duyệt được.
**Bằng chứng:** ID chỉ định, lịch sử nháp/bản gửi, thông báo thiếu mục và kết quả kiểm băm.
**Đạt/không đạt:** Đạt khi chỉ bản đủ điều kiện được gửi chờ duyệt;
không đạt nếu sai ảnh, lệch băm, mất nháp hoặc được tự duyệt.

## E06 · Thủ kho (`stockkeeper`)

**Mục tiêu:** Đối chiếu tồn theo lô, xuất FEFO và đề nghị hủy có kiểm soát.
**Tiền điều kiện:** `FAKE01` là thuốc GIẢ thông thường, chưa có tồn,
đã xác minh hoạt chất. Không phân loại kiểm soát hoặc đặt giới hạn pháp lý.

**Các bước:**
1. Vào **Kho thuốc**, nhập lẻ đơn vị “viên”, hệ số 1. Nhập lô XA 5 viên
   hạn sau 120 ngày, rồi lô GẦN 3 viên hạn sau 30 ngày, ngày nhập hôm nay.
   Dùng chứng từ riêng cho mỗi thao tác, nguồn “GIẢ E”.
2. Kiểm cảnh báo, xem phân bổ xuất 4 viên. Chọn Quay lại, kiểm vẫn còn 8.
   Xem lại, xác nhận xuất, đối chiếu [sổ kho K14](KHO_K14.md). Thử xuất
   thêm 5 viên; tải lại sổ.
3. Lập đề nghị hủy 1 viên lô XA, lý do “Hỏng bao bì GIẢ E”. Tải lại tồn
   trước khi E07 duyệt. Thử xem quyền duyệt yêu cầu vừa lập.

**Kỳ vọng:** Chỉ lô GẦN cảnh báo trong hai lô. Xuất 3 GẦN + 1 XA;
còn 4 XA, không ghi lần xuất vượt. Đề nghị chờ duyệt chưa trừ tồn.
**Bằng chứng:** Mã chứng từ, phân bổ, tồn sau xuất, lỗi vượt tồn và ID đề nghị.
**Đạt/không đạt:** Đạt khi khớp cả hai lô và không tự duyệt được;
không đạt nếu sai thứ tự, âm tồn, ghi trùng hay trừ trước duyệt.

## E07 · Quản lý (`manager`)

**Mục tiêu:** Kiểm phê duyệt độc lập và đối chiếu chứng từ với sổ.
**Tiền điều kiện:** Đề nghị E06 đang chờ, lô XA còn 4 viên, không có
biến động khác. Tài khoản quản lý khác người lập, không kiêm thủ kho.

**Các bước:**
1. Mở **Kho thuốc → Chờ quản lý duyệt**. Đối chiếu ID, nguồn, lô, số lượng,
   lý do và người lập. Chọn **Kiểm tra và duyệt**, nhấn Enter khi nút an toàn
   đang nhận tiêu điểm; kiểm đề nghị còn chờ và tồn không đổi.
2. Mở lại và chủ động xác nhận duyệt. Tải lại danh sách và sổ theo mã/lô;
   đăng nhập lại bằng E06 để đối chiếu độc lập. Kiểm quản lý không có
   quyền nhập/xuất trực tiếp như thủ kho.

**Kỳ vọng:** Đúng một dòng hủy liên kết chứng từ, có người duyệt; giữ dòng
cũ, còn 3 XA và 0 GẦN. Không còn đề nghị đó trong danh sách chờ.
**Bằng chứng:** ID đề nghị, người lập/duyệt GIẢ, thời điểm, dòng sổ và số dư hai vai đọc.
**Đạt/không đạt:** Đạt khi chỉ xác nhận chủ động mới đổi tồn đúng một lần;
không đạt nếu Enter tự duyệt, mất lịch sử, sai người hoặc hai vai thấy số dư khác nhau.

## Diễn tập đầy đủ KN2 → KE1 → KN2

Đây là **một đường riêng**, không nâng cấp tại chỗ và không khởi tạo lại
dữ liệu ở mỗi chặng. Dùng ba VM Win11 cách ly: KN2 ban đầu (**G**), KE1
(**A**) và KN2 dự phòng (**B**). Cả ba dùng schema **030**, mỗi máy có
cụm PostgreSQL mới, cặp mật khẩu owner/app, thư mục cài, CA/TLS và kho
K10 riêng. Chỉ chia sẻ đúng hai khóa UAT để K10 xác thực dữ liệu. Giữ lại
gói Server và Workstation đã kiểm SHA-256 của từng bản. **Không suy ra
cùng binary từ số phiên bản:** hai bản có thể cùng ghi 0.17.0.

1. **KN2 ban đầu trên G:** dùng gói KN2 tại commit `85fa275` nêu dưới,
   chuẩn bị như bước 2 và 4 phần quay lại nhưng dùng cổng DB **55447**.
   Đây là **máy nguồn duy nhất** cần `migrate` thủ công và `bootstrap-admin`
   khi dựng từ trống. Kiểm đúng dịch vụ, TLS, health 030, đăng nhập, tạo
   lễ tân và hồ sơ GIẢ thứ nhất. Lưu ID/mã để đối chiếu. Dừng mọi ghi và
   dịch vụ, tạo và xác thực bản sao cuối theo bước 1 bên dưới **bằng KN2**.
2. **KN2 → KE1:** trên A chạy `Install-Server.ps1 -Uat` theo bước 1–2
   [hướng dẫn UAT](TRIEN_KHAI.md#ke1-nghiệm-thu-windows-11-cô-lập),
   chọn đúng khóa toàn vẹn của G. Đích `minhduc_uat` tại cổng **55445**
   phải trống. **Không migrate, không bootstrap-admin.** Dịch vụ vẫn dừng.
   Theo bước 3 dưới, chuyển ngoại tuyến bản sao từ G sang kho nhận riêng
   của A, dùng **binary KE1** và owner A cho K10. Đối soát trước đăng nhập.
   Nếu lỗi thì giữ G nguyên, không ép ghi đè hoặc bật A. Nếu đạt, đóng
   phiên bảo trì, dùng app A để kiểm `runtime-readiness`, chuẩn bị TLS,
   dịch vụ và máy trạm theo bước 4–5 hướng dẫn UAT; chạy cả hai checker
   với `-Uat`. Đọc lại hồ sơ thứ nhất, tạo hồ sơ GIẢ thứ hai **chỉ tại A**.
3. **KE1 → KN2:** chốt bản sao **mới của A** sau khi tạo hồ sơ thứ hai,
   theo đủ quy trình A → B dưới đây. Dùng lại đúng ZIP KN2 ban đầu
   trên B, không tái sử dụng DB G. Xác nhận băm binary B khớp G và
   **cả hai** hồ sơ khớp ID/mã/tên. Nếu chỉ thấy hồ sơ ban đầu, đánh trượt,
   không chuyển máy. Không bật lại G thay B vì sẽ mất thay đổi tại A.

**Bằng chứng ở mỗi lần chuyển:** ghi trạng thái dịch vụ, phiên bản/schema,
kết quả đăng nhập và đối chiếu nghiệp vụ. Trước và sau chuyển, đối chiếu
tại chỗ SHA-256 của chương trình, `service.env`, cây TLS và toàn bộ tệp
kho nguồn đã chốt. Không đưa khóa, cấu hình, giá trị băm bí mật hay dữ
liệu vào biên bản; chỉ ghi khớp/không khớp. Hai nguồn G và A phải còn
nguyên. Đối chiếu từng bảng nghiệp vụ, sổ/audit và bộ đếm **trước khi
đăng nhập** vào đích: chỉ phiên bị bỏ và dấu ràng buộc cấp lại theo cụm.
Sai khác bất kỳ mục nào thì dừng ở nguồn gần nhất còn đúng, không ghi
song song hoặc quay lui qua những thay đổi chưa được bảo toàn.

## Quay lại gói KN2 khi thử KE1

**Không thay riêng `api.exe`.** KN2 tại
`85fa2758247dd1b00fd94e1c21fb8130fa3a66dc` cũng dùng schema 030 nhưng
[`local.rs` của bản cũ](https://github.com/illiousd-web/phong-kham-minh-duc-v2/blob/85fa2758247dd1b00fd94e1c21fb8130fa3a66dc/store/src/local.rs)
không nhận DB `minhduc_uat`. Chỉ đổi tên DB cũng làm sai dấu KN2. Dùng
**hai VM Win11 cô lập**: A giữ nguyên KE1; B sạch, chỉ chạy KN2 và dữ liệu
GIẢ đã chốt. Không nối hai VM vào mạng vận hành, không cho ghi hai nơi.

1. **Chốt nguồn A.** Lưu riêng hai ZIP của từng bản, đối chiếu SHA-256
   theo đúng commit (không chỉ nhìn số phiên bản). Lưu cấu hình, chứng thư
   và khóa của A trong kho UAT có kiểm soát, tách khỏi bản sao. Dừng nhập,
   đăng xuất, đóng WinUI và mọi tác vụ ghi, chạy `Stop-Service MinhDucApi`,
   kiểm `Get-Service MinhDucApi` báo `Stopped`. Ghi mốc giờ, số hồ sơ,
   mã hồ sơ GIẢ, lượt, tồn hai lô và số dòng audit. Trong phiên bảo trì
   K10 nạp riêng `V2_DATABASE_URL` của **owner A**, `V2_BACKUP_KEY` và
   `V2_INTEGRITY_KEY` của UAT từ kho bí mật. Bằng binary KE1:

   ```powershell
   $api = "$env:ProgramFiles\MinhDuc\Server\api.exe"
   & $api backup '<KHO_A>\UAT-Backups'
   if ($LASTEXITCODE) { throw 'Dừng: chưa có bản sao cuối.' }
   & $api backup-verify '<KHO_A>\UAT-Backups\<TEN_BAN_VUA_TAO>'
   if ($LASTEXITCODE) { throw 'Dừng: bản sao không hợp lệ.' }
   ```

   Đóng phiên bảo trì, giữ A ngoại tuyến. Không lấy checkpoint trước đợt
   thử thay cho bản sao cuối. Nếu A không thể xác thực bản sao thì dừng,
   không xóa hay dựng lại A.

2. **Chuẩn bị B.** Từ ZIP Server **KN2** chạy
   `.\Install-Server.ps1 -HttpsPort 8443` (bản này không có `-Uat`),
   giữ dịch vụ dừng. Dùng cụm mới chỉ nghe `127.0.0.1:55446`, SCRAM, song
   song về cấu hình chứ không dùng chung ổ hoặc dữ liệu với A. DBA tạo DB
   **trống** `minhduc_v2` của `minhduc_v2_owner`, vai `minhduc_v2_app`
   riêng, mật khẩu mới, đúng [quyền KN2](ROLES_KN2.md) gồm quyền đọc định
   danh cụm; owner kết nối được DB bảo trì `postgres`. Không tạo vai
   `minhduc_uat_*`, không mang dấu cụm, biến môi trường hay `service.env`
   của A sang B. **Không chạy migrate, bootstrap-admin hoặc cấp quyền
   bổ sung cho qua lỗi.**

3. **Phục hồi bằng KN2.** Tại B, trong phiên bảo trì riêng chỉ tới owner B,
   dùng lại **đúng hai khóa** K10 và toàn vẹn UAT của A. Tạo kho mới bằng
   `api.exe backup-init '<KHO_B>\UAT-Backups'`. Chuyển nguyên thư mục bản
   sao đã xác thực (`manifest.json`, `data.enc`, không đổi tên) bằng phương
   tiện ngoại tuyến mã hóa. Bảo vệ ACL thư mục và từng tệp chỉ cho SID chủ
   kho B theo [K10](SAO_LUU.md). Đối chiếu băm sau chuyển. Chạy:

   ```powershell
   $api = "$env:ProgramFiles\MinhDuc\Server\api.exe"
   $ban = '<KHO_B>\UAT-Backups\<TEN_BAN_VUA_TAO>'
   & $api backup-verify $ban
   if ($LASTEXITCODE) { throw 'Dừng: KN2 không xác thực được bản sao.' }
   & $api restore $ban
   if ($LASTEXITCODE) { throw 'Dừng: chưa xác nhận phục hồi.' }
   ```

   Không ghi đè, không phục hồi trực tiếp bằng công cụ SQL. K10 xác thực
   dấu nguồn, gắn lại `legacy_binding` cho B và cấp lại quyền app trong
   giao dịch. Trước đăng nhập, đối chiếu với số liệu đã chốt, bản ghi và
   bộ đếm trên A. Phiên đăng nhập không chuyển. Đóng phiên owner.

4. **Khởi động và kiểm.** Tạo mới `service.env` theo mẫu **KN2** trên B:
   `V2_DATABASE_URL` chỉ của app B vào `minhduc_v2` tại cổng 55446,
   `V2_INTEGRITY_KEY` đúng khóa UAT, `V2_BIND=127.0.0.1:8443`,
   `V2_TLS_NAME=minhduc-uat.internal` chỉ trỏ loopback, `V2_TLS_DIR` theo
   [mục 2 của hướng dẫn](TRIEN_KHAI.md). Cấp TLS UAT riêng cho B, kiểm
   SAN, CA và ACL. Từ gói KN2 chạy `.\Protect-ServerConfig.ps1`. Trong phiên
   app B chạy `api.exe verify-integrity`; chỉ khi trả 0 mới
   `Start-Service MinhDucApi`. Xác minh SCM và HTTPS health trả 200,
   `database_ok=true`, `migration_version=30`. Dùng gói **Workstation KN2**
   trên B với `.\Install-Workstation.ps1 -ServerUrl https://minhduc-uat.internal:8443`.
   Chạy hai lệnh Test-Deployment ở đầu tài liệu bằng **script của KN2**,
   bỏ `-Uat` vì không có trong bản này và chỉ đúng kho B. Yêu cầu mã 0;
   đăng nhập mới, đọc lại hồ sơ và sổ đúng vai. Không bỏ qua TLS hay ACL.

5. **Chọn một bên.** Chỉ chuyển buổi thử sang B khi mọi phép đối chiếu
   đạt và người phụ trách ký nhận. Nếu thất bại trước khi B nhận ghi
   nghiệp vụ, dừng B, giữ bằng chứng, mở lại A với nguyên cấu hình và gói
   KE1, chạy `runtime-readiness` bằng app A, bật dịch vụ khi đạt và kiểm
   lại hai lệnh `-Uat`. Nếu B đã nhận ghi mới, dừng cả hai; phải bảo toàn
   bản sao cuối của B và đối soát trước khi quyết định, không âm thầm quay
   về dữ liệu cũ của A. Không coi việc chạy được KN2 là KE1 đạt nghiệm thu.

**Bằng chứng tự động:** [diễn tập qua ZIP Server](../deploy/windows/tests/test_kn2_rollback.py)
dùng đúng ZIP KN2 của commit nêu trên và ZIP KE1 của head đang kiểm, kèm
`.zip.sha256` do `Build-Packages.ps1` tạo. Chỉ dùng gói từ hai checkout
đã kiểm; file băm cạnh ZIP không thay xác thực nguồn. Chạy trên runner
sạch, ngoài mọi cụm đang sử dụng, cổng 55445–55447 còn trống, Python
3.10+, PowerShell 7.4+ và PostgreSQL:

```sh
python deploy/windows/tests/test_kn2_rollback.py --ke1-package '<ZIP_SERVER_KE1>' --kn2-package '<ZIP_SERVER_KN2>' --pg-bin '<PG_BIN>'
```

Mỗi chặng giải nén riêng, chạy `Read-Package`, `Install-Payload` của chính
gói, kiểm từng binary đã cài, nạp năm biến từ `service.env` thử và chạy
console HTTPS. Bước KE1 dùng hàm tạo DB và cấu hình của bộ cài, kiểm
bằng chứng kết nối dịch vụ. Hai lần chuyển đều kiểm cả lỗi sai khóa,
bản sao K10 đã chuyển, quyền app, băm từng bảng/bộ đếm, phiên và dấu
cụm. Sau chuyển, kiểm lại chương trình, TLS, cấu hình, kho và dữ liệu
nguồn, đúng binary KN2 và đọc được cả hai hồ sơ. Job Windows chạy EXE
Windows; bản dựng Linux chỉ là fixture CLI cùng quy trình đóng gói.
**Chưa thay thế nghiệm thu Win11 thật** cho SCM, ACL dịch vụ, tường lửa,
kho CA Windows, Workstation/WinUI và chuyển VM thủ công.

## Biên bản và điều kiện kết thúc

Mỗi ca ghi một dòng: **mã đợt · SHA · ca/vai · thời điểm · thao tác/lỗi ·
kỳ vọng · thực tế · vị trí bằng chứng · đạt/không đạt/chưa chạy · người kiểm**.
Lưu nội bộ trong vùng UAT, không đưa ảnh/log vào Git, CI hay PR. Không chụp
mật khẩu, token, khóa, chuỗi kết nối, cấu hình hoặc đường dẫn nhạy cảm.
Nếu nghi có dữ liệu thật, dừng và xử lý theo [quy tắc an toàn](AN_TOAN_REPO_PUBLIC.md).

Chạy lại cả hai lệnh kiểm tra sau buổi thử. Chỉ đề nghị ký đạt E khi đầu
vào và hậu kiểm đều đạt, **đủ 7/7 ca** có bằng chứng, không còn lỗi chặn.
Ca thiếu điều kiện ghi “chưa chạy”, không quy thành đạt. Khi sửa lỗi phải
ghi SHA và kết quả chạy lại. CI không thay nghiệm thu tay quyền Windows,
ACL cấu hình/khóa, TLS, tường lửa, thao tác WinUI và khôi phục K10 vào
DB UAT trống trên cụm riêng. Đợt E này không cấp phép chạy dữ liệu thật.
