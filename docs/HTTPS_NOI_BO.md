# K2 — HTTPS nội bộ trên Windows 11

API chỉ dùng TLS 1.2 hoặc 1.3 trong LAN. Đăng nhập và kiểm quyền theo [K1](XAC_THUC.md). Chưa có chứng chỉ máy khách hay TLS cho PostgreSQL. Chỉ thử với dữ liệu giả.

**Khi chuyển từ bản K2 trước rà soát, cần cấp CA và chứng chỉ mới.** CA cũ không có giới hạn tên bắt buộc. Thay tên miền cũ bằng tên nội bộ, gỡ CA cũ khỏi các kho tin cậy theo mục 4.

## 1. Chính sách và cấp chứng chỉ ngoại tuyến

| Mục | Phạm vi cho phép |
|---|---|
| DNS | Tên ASCII dưới `.internal`, ví dụ `clinic.internal`. Tối đa 253 ký tự, mỗi nhãn 1–63 chữ, số hoặc gạch nối, không bắt đầu hay kết thúc bằng gạch nối. Không wildcard, URL, cổng hoặc tên trần. |
| IPv4 | LAN `10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16` và loopback `127.0.0.0/8`. Loại octet cuối 0 hoặc 255. Địa chỉ LAN phải được gán trên máy và không phải địa chỉ mạng hay broadcast của giao diện. |
| IPv6 | ULA tự cấp `fd00::/8` với 64 bit cuối không toàn 0 hoặc toàn 1, hoặc loopback `::1`. Không chấp nhận IPv4 ánh xạ qua IPv6. |
| CA | X.509 DER tự ký, ECDSA P-256 và SHA-256. Name Constraints **critical** có đúng DNS subtree `internal` và sáu dải IP trên, tính `::1/128` là một dải. Không có CA trung gian. |
| Thời hạn | CA 730 ngày, chứng chỉ máy chủ 90 ngày. Tính từ 5 phút trước lúc cấp để dung sai đồng hồ. Lệnh ký từ chối nếu ngày hết hạn mới vượt hạn CA. |

Hai năm hạn chế thời gian tin cậy CA mà vẫn cho phép nhiều đợt gia hạn. Chu kỳ 90 ngày giảm thời gian khóa máy chủ bị lộ còn hữu dụng khi chưa có CRL/OCSP. Cả công cụ cấp và máy chủ kiểm tra tất cả SAN. Một SAN ngoài phạm vi cũng làm chứng chỉ bị từ chối. Một số kho tin cậy có thể không áp dụng Name Constraints cho chính CA gốc. Không dùng CA này cho dịch vụ khác.

### Chuẩn bị

Đồng bộ giờ các máy. Dựng bằng `cargo build --locked -p api` với Rust, bộ công cụ C/C++ và CMake cho AWS-LC. Windows cần Visual Studio Build Tools với Desktop development with C++. Dùng bản api.exe đã kiểm chứng trên máy ký ngoại tuyến và máy chủ. Các ví dụ PowerShell dùng đường dẫn cha cục bộ ngoài Git, đã tồn tại và chỉ tài khoản vận hành có quyền ghi. Mọi thư mục đầu ra phải mới, không qua liên kết.

**Không đưa ca.key lên máy chủ, máy trạm, repo, email, chat, log, artifact, ổ đồng bộ hay bản sao lưu máy chủ.** Giữ riêng bản sao CA ngoại tuyến có mã hóa và kiểm soát truy cập. Khóa PKCS#8 DER không có mật khẩu. Bật mã hóa ổ đĩa và bảo vệ mọi phương tiện chuyển giao.

### Bước A — Máy ký ngoại tuyến

Tạo CA một lần. Lưu vân tay SHA-256 ngoài băng.

```powershell
$ca = Join-Path $env:LOCALAPPDATA 'MinhDuc-CA-02'
.\api.exe tls-ca $ca
```

### Bước B — Máy chủ

Dùng đúng tài khoản chạy API. Thay IP và tên minh họa bằng địa chỉ thực. Dùng IP tĩnh hoặc DHCP đặt trước. Lệnh tạo khóa mới và yêu cầu ký CSR, không cần khóa CA.

```powershell
$server = Join-Path $env:LOCALAPPDATA 'MinhDuc-Server-02'
.\api.exe tls-csr $server clinic.internal 192.168.1.10
```

Chuyển riêng server.csr ra khỏi thư mục TLS để gửi sang máy ký. Giữ server.key trên máy chủ. Lưu vân tay CSR để đối chiếu qua kênh độc lập.

### Bước C — Máy ký ngoại tuyến

Đối chiếu vân tay CSR bằng `Get-FileHash -Algorithm SHA256 .\server.csr`. Nếu sai, dừng cấp. Xác nhận danh sách SAN độc lập rồi nhập đúng thứ tự, từ 1 đến 32 mục. Công cụ kiểm chữ ký CSR, P-256 và danh sách SAN, tự xây lại thuộc tính chứng chỉ đầu cuối.

```powershell
$out = Join-Path $env:LOCALAPPDATA 'MinhDuc-Signed-02'
.\api.exe tls-sign $ca .\server.csr $out clinic.internal 192.168.1.10
```

Chuyển **chỉ** ca.cer và server.cer từ thư mục đầu ra về máy chủ. Đối chiếu cả hai vân tay trước khi chép vào thư mục chứa server.key. Lệnh cũ `tls-issue <thư-mục-CA> <thư-mục-mới> <SAN...>` chỉ dùng ngoại tuyến khi cần tạo cả khóa máy chủ tại máy cấp. Khi đó phải chuyển bộ ba bằng phương tiện mã hóa, thiết lập lại quyền tại đích và xử lý bản sao khóa máy chủ an toàn. Ưu tiên CSR để tránh di chuyển khóa riêng.

### Kiểm tra quyền trước khi chạy

- Unix yêu cầu UID hiệu dụng hiện tại sở hữu thư mục 0700 và khóa 0600. Không dùng liên kết tượng trưng hoặc liên kết cứng. Windows yêu cầu NTFS cục bộ và Windows PowerShell. Chủ sở hữu thư mục và khóa phải là SID đang chạy. DACL được bảo vệ, chỉ một ACE Allow trực tiếp cho SID đó. Thư mục cần truyền quyền cho tệp mới, nhưng bản thân khóa phải có DACL riêng, không kế thừa. Không thêm SYSTEM, nhóm hoặc tài khoản khác. Kiểm tra bằng `Get-Acl`. Không dùng junction, reparse point hoặc symlink.
- Máy chủ chỉ chấp nhận ba tệp ca.cer, server.cer và server.key trong V2_TLS_DIR. Không để CSR hay bản sao cũ tại đây. Máy chủ kiểm tra ca.key cả ở các thư mục cha và chặn cấu hình dẫn tới khóa CA. Kiểm tra này không thể phát hiện mọi bản sao trên toàn máy hoặc trong bản sao lưu.

## 2. Đối chiếu và cài CA trên từng máy trạm

Lệnh cấp hiển thị vân tay SHA-256 trên DER. Lưu riêng vân tay CA và máy chủ. Chuyển duy nhất ca.cer cho máy trạm. Qua kênh độc lập, thí dụ đọc trực tiếp từ máy cấp cho người cài, so đủ 64 chữ số hex của CA. Dừng nếu không khớp. Có thể kiểm tra server.cer bằng cùng cách trước khi đưa lên máy chủ.

```powershell
$file = (Resolve-Path .\ca.cer).Path
$expected = (Read-Host 'Nhập SHA-256 của CA từ kênh độc lập').Trim()
if ($expected -notmatch '^[A-Fa-f0-9]{64}$' -or (Get-FileHash -Algorithm SHA256 $file).Hash -ne $expected) {
    throw 'Sai vân tay CA. Dừng cài đặt.'
}
Import-Certificate -FilePath $file -CertStoreLocation Cert:\CurrentUser\Root
```

Cài cho đúng người dùng WinUI. Chỉ khi cần cho mọi tài khoản, quản trị viên mới dùng PowerShell nâng quyền và kho `Cert:\LocalMachine\Root`. Kiểm tra trong Trusted Root Certification Authorities bằng certmgr.msc hoặc certlm.msc. Không nhập server.cer vào kho gốc.

## 3. Chạy và kiểm tra

V2_DATABASE_URL chỉ được trỏ tới PostgreSQL cục bộ. Dùng `localhost` (ghim 127.0.0.1 khi không có hostaddr), IP thuộc 127.0.0.0/8, ::1 hoặc một đường dẫn Unix socket tuyệt đối trên Unix. Không kết hợp socket với hostaddr. Máy chủ kiểm toàn bộ host và hostaddr, gồm danh sách nhiều đích và tham số URL. Một đích từ xa làm hỏng cả cấu hình, kể cả khi yêu cầu SSL. Không đặt sslmode. Bảo vệ quyền thư mục socket và xác thực PostgreSQL. Không đưa chuỗi kết nối vào log.

Đặt `V2_DATABASE_URL` cho vai app và `V2_INTEGRITY_KEY` an toàn. Chạy migrate riêng bằng `V2_OWNER_DATABASE_URL` theo [quy trình KN2](KN2.md). Cấu hình DNS nội bộ để tên máy phân giải tới IP LAN. Giới hạn tường lửa Windows cho cổng đã chọn trên mạng riêng và đúng các máy trạm.

```powershell
$env:V2_BIND = '192.168.1.10:8443'
$env:V2_TLS_DIR = Join-Path $env:LOCALAPPDATA 'MinhDuc-Server-02'
$env:V2_TLS_NAME = 'clinic.internal'
cargo run --locked -p api
```

- V2_BIND phải là một IP cụ thể. Cấm tuyệt đối `0.0.0.0`, `::`, IP công cộng, multicast và broadcast, kể cả khi có TLS. Trên LAN, **SAN IP phải khớp đúng IP bind**. V2_TLS_NAME nếu là DNS phải đồng thời khớp SAN DNS. Tên không thay thế IP. Nếu bỏ V2_TLS_NAME trên LAN, máy chủ dùng IP bind. HTTPS loopback cần V2_TLS_NAME.
- V2_TLS_DIR phải là đường dẫn tuyệt đối tới bộ máy chủ. Không khai báo đường dẫn khóa CA trong môi trường máy chủ.
- Sai cấu hình, chuỗi ký, thời hạn, SAN hoặc khóa làm máy chủ dừng trước khi mở cổng. Không tự chuyển sang HTTP. Khi **cả hai biến TLS đều vắng mặt**, chỉ cho HTTP trên loopback, mặc định 127.0.0.1:8082.

Trên máy trạm đã tin cậy CA, chạy các lệnh sau với đúng SAN đã cấp. Không bỏ qua xác minh chứng chỉ.

```powershell
Resolve-DnsName clinic.internal
Invoke-RestMethod https://clinic.internal:8443/api/v2/health
Invoke-RestMethod https://192.168.1.10:8443/api/v2/health
```

Kiểm tra HTTP 200, `database_ok` bằng true và `migration_version` bằng `schema` do binary này báo trong `deployment-info` (K26: 28). `/api/v2/health` kiểm tính sẵn sàng, không chỉ xem tiến trình còn sống. Nó trả 503 khi DB không đọc được, sai phiên bản/cấu trúc hoặc đang migrate. Khi sai schema ngay từ lúc khởi động, không có cổng nghe để gọi health. Việc kiểm tra chỉ đọc, không tự migrate. HTTPS trả tls.days_remaining tính từ đồng hồ máy chủ, làm tròn lên theo ngày 24 giờ. tls.warning có thông báo khi còn tối đa 30 ngày, kể cả đúng 30 ngày. HTTP loopback trả `"tls": null`. Kiểm tra định kỳ trước khi hết hạn vì máy khách có thể từ chối kết nối sau hạn.

## 4. Gia hạn và sự cố lộ khóa

1. Lên lịch cấp lại khi còn **45 ngày**, hoàn tất trước mốc cảnh báo 30 ngày. Lặp bước B và C với thư mục mới, khóa mới và toàn bộ SAN cần dùng. Theo dõi CA riêng, chuẩn bị luân chuyển khi còn 120 ngày. Nếu không đủ hạn cho chứng chỉ 90 ngày, tạo CA mới và cài tin cậy sau đối chiếu ngoài băng.
2. Đối chiếu vân tay máy chủ mới, kiểm tra ACL, dừng dịch vụ, đổi V2_TLS_DIR và khởi động lại. Không tự nạp lại tệp. Kiểm tra từ từng loại máy trạm, thu dọn khóa cũ an toàn. Chỉ quay lại bộ cũ nếu còn hạn và chắc chắn chưa lộ.
3. **Nếu lộ khóa máy chủ, lộ CA hoặc phát hiện ca.key từng nằm trên máy chủ (kể cả bản sao lưu)**, cô lập máy bị ảnh hưởng, dừng dịch vụ, báo người phụ trách và ghi nhận khoảng thời gian rủi ro. Coi CA từng có mặt trên máy chủ là đã bị lộ. Cách ly mọi bản sao liên quan, không khôi phục khóa đó, xử lý theo quy trình sự cố và thay cả CA. Chưa có CRL/OCSP. Cấp lại riêng chứng chỉ máy chủ không làm chứng chỉ bị lộ mất hiệu lực.
4. Gỡ CA cũ trên **mọi** máy trạm và kho đã cài. Trong certmgr.msc hoặc certlm.msc, xuất bản DER của CA nghi vấn, so SHA-256 với hồ sơ đã lưu rồi xóa đúng CA trong Trusted Root Certification Authorities. Không chỉ dựa vào tên hiển thị. Kiểm tra cả kho riêng của ứng dụng, máy ngoại tuyến và chính sách có thể cài lại CA cũ.
5. Trên máy sạch tạo CA, khóa và chứng chỉ máy chủ hoàn toàn mới. Đối chiếu ngoài băng, cài lại tin cậy và thay bộ máy chủ. Thu hồi các phiên có nguy cơ, đổi thông tin đăng nhập có thể đã lộ, xem nhật ký kiểm toán. Xác minh chuỗi cũ bị từ chối và chuỗi mới hoạt động trước khi mở lại.
