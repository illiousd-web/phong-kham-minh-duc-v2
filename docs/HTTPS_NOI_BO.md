# K2 — HTTPS nội bộ trên Windows 11

API dùng TLS 1.2 hoặc 1.3 và xác thực máy chủ bằng CA riêng. Đăng nhập và kiểm quyền vẫn theo [K1](XAC_THUC.md). K2 không cấp chứng chỉ máy khách và không thay đổi kết nối PostgreSQL cục bộ. Chỉ thử với dữ liệu giả.

## 1. Tạo CA và cấp chứng chỉ

Đồng bộ giờ máy cấp, máy chủ và máy trạm. Dành riêng CA cho phòng khám. Tin cậy một CA gốc cho phép nó xác thực cả các tên miền khác trên máy trạm. Bảo quản khóa CA ngoại tuyến, tách khỏi tài khoản chạy API.

Ví dụ PowerShell chạy từ gốc dự án. Khi dựng cần Rust, bộ công cụ C/C++ và CMake cho AWS-LC. Trên Windows dùng Visual Studio Build Tools với Desktop development with C++. Có thể mang riêng api.exe đã dựng tin cậy sang máy cấp ngoại tuyến và chạy cùng các tham số sau dấu `--`.

Dùng thư mục cha NTFS cục bộ đã có, chỉ tài khoản vận hành được ghi, ngoài Git và ngoài thư mục đồng bộ đám mây. Các thư mục đầu ra phải **chưa tồn tại**. Thay DNS và IP minh họa bằng định danh thực tế mà máy trạm sử dụng.

```powershell
$ca = Join-Path $env:LOCALAPPDATA 'MinhDuc-CA-01'
$server = Join-Path $env:LOCALAPPDATA 'MinhDuc-Server-01'
cargo run --locked -p api -- tls-ca $ca
cargo run --locked -p api -- tls-issue $ca $server clinic.lan 192.168.1.10
```

- `tls-ca <thư-mục-mới>` tạo ca.cer tự ký và ca.key. CA chỉ ký chứng chỉ đầu cuối, hết hạn sau 3.650 ngày.
- `tls-issue <thư-mục-CA> <thư-mục-mới> <SAN...>` sinh khóa mới và ghi server.key, server.cer cùng bản sao ca.cer. Chứng chỉ máy chủ hết hạn sau 365 ngày. Cả hai có hiệu lực từ 5 phút trước lúc cấp. Chữ ký ECDSA P-256 (khóa 256 bit) với SHA-256. Chứng chỉ X.509 DER, khóa PKCS#8 DER không có mật khẩu.
- Cần 1–32 SAN, có thể chỉ ghi tên hoặc chỉ ghi IP. Dùng tên DNS ASCII tối đa 253 ký tự, từng nhãn 1–63 chữ, số hoặc gạch nối, không bắt đầu hay kết thúc bằng gạch nối. Không dùng wildcard, URL, cổng hoặc localhost. IP chỉ thuộc dải IPv4 riêng RFC 1918 hoặc IPv6 ULA. Dùng IP tĩnh hoặc đặt trước DHCP.
- Trên Unix, thư mục 0700, tệp 0600. Trên Windows, CLI dùng Windows PowerShell đặt ACL riêng cho tài khoản hiện tại trước khi ghi. Nếu cấp ở máy riêng, chuyển **chỉ bộ máy chủ** bằng phương tiện mã hóa có kiểm soát. Tại đích, đặt ACL trên thư mục mới trước khi đưa khóa vào, tắt kế thừa và chỉ cho tài khoản dịch vụ đọc. Kiểm tra bằng `icacls.exe $server` và `icacls.exe (Join-Path $server 'server.key')`. Bật mã hóa ổ đĩa và giới hạn quyền sao lưu.
- **Không đưa khóa riêng vào repo, email, chat, log, artifact hoặc kênh truyền không an toàn.** Không chép ca.key sang máy chủ hoặc trạm. Nếu cấp lỗi, cách ly phần đã ghi, kiểm tra nguyên nhân và dùng thư mục mới.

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

Đặt V2_DATABASE_URL an toàn, chạy migrate theo [hướng dẫn môi trường](MOI_TRUONG_CODEX.md). Cấu hình DNS nội bộ để tên máy phân giải tới IP LAN. Giới hạn tường lửa Windows cho cổng đã chọn trên mạng riêng và đúng các máy trạm.

```powershell
$env:V2_BIND = '192.168.1.10:8443'
$env:V2_TLS_DIR = Join-Path $env:LOCALAPPDATA 'MinhDuc-Server-01'
$env:V2_TLS_NAME = 'clinic.lan'
cargo run --locked -p api
```

- V2_TLS_DIR là đường dẫn tuyệt đối tới bộ máy chủ. V2_TLS_NAME là tên DNS hoặc IP dùng khi kết nối, phải khớp SAN. Nếu bỏ tên với bind IP LAN cụ thể, máy chủ kiểm SAN theo IP đó. Khi chỉ dùng tên DNS, bên vận hành phải kiểm tra DNS trỏ đúng máy.
- Ưu tiên bind đúng IP. `0.0.0.0:8443` hoặc `[::]:8443` có thể mở trên mọi giao diện, chỉ dùng với TLS, V2_TLS_NAME cụ thể và tường lửa giới hạn LAN. Không dùng địa chỉ đại diện làm SAN. HTTPS loopback cũng cần V2_TLS_NAME là tên DNS hợp lệ.
- Sai cấu hình, chuỗi ký, thời hạn, SAN hoặc khóa làm máy chủ dừng trước khi mở cổng. Không tự chuyển sang HTTP. Khi **cả hai biến TLS đều vắng mặt**, chỉ cho HTTP trên loopback, mặc định 127.0.0.1:8082.

Trên máy trạm đã tin cậy CA, chạy các lệnh sau với đúng SAN đã cấp. Không bỏ qua xác minh chứng chỉ.

```powershell
Resolve-DnsName clinic.lan
Invoke-RestMethod https://clinic.lan:8443/api/v2/health
Invoke-RestMethod https://192.168.1.10:8443/api/v2/health
```

Kiểm tra HTTP 200, database_ok bằng true và migration_version bằng 2. HTTPS trả tls.days_remaining tính từ đồng hồ máy chủ, làm tròn lên theo ngày 24 giờ. tls.warning có thông báo khi còn tối đa 30 ngày, kể cả đúng 30 ngày. HTTP loopback trả `"tls": null`. Kiểm tra định kỳ trước khi hết hạn vì máy khách có thể từ chối kết nối sau hạn.

## 4. Gia hạn và sự cố lộ khóa

1. Khi còn 30 ngày hoặc sớm hơn, chạy lại `tls-issue` với CA hiện tại, thư mục mới và toàn bộ SAN cần dùng. Nếu CA không đủ 365 ngày, tạo CA mới, đối chiếu và cài tin cậy trước khi chuyển. Theo dõi cả hạn CA.
2. Đối chiếu vân tay máy chủ mới, kiểm tra ACL, dừng dịch vụ, đổi V2_TLS_DIR và khởi động lại. Không tự nạp lại tệp. Kiểm tra từ từng loại máy trạm, thu dọn khóa cũ an toàn. Chỉ quay lại bộ cũ nếu còn hạn và chắc chắn chưa lộ.
3. **Nếu lộ khóa máy chủ hoặc CA**, cô lập máy bị ảnh hưởng, dừng dịch vụ, báo người phụ trách và ghi nhận khoảng thời gian rủi ro. Chưa có CRL/OCSP. Cấp lại riêng chứng chỉ máy chủ không làm chứng chỉ bị lộ mất hiệu lực.
4. Gỡ CA cũ trên **mọi** máy trạm và kho đã cài. Trong certmgr.msc hoặc certlm.msc, xuất bản DER của CA nghi vấn, so SHA-256 với hồ sơ đã lưu rồi xóa đúng CA trong Trusted Root Certification Authorities. Không chỉ dựa vào tên hiển thị. Kiểm tra cả kho riêng của ứng dụng, máy ngoại tuyến và chính sách có thể cài lại CA cũ.
5. Trên máy sạch tạo CA, khóa và chứng chỉ máy chủ hoàn toàn mới. Đối chiếu ngoài băng, cài lại tin cậy và thay bộ máy chủ. Thu hồi các phiên có nguy cơ, đổi thông tin đăng nhập có thể đã lộ, xem nhật ký kiểm toán. Xác minh chuỗi cũ bị từ chối và chuỗi mới hoạt động trước khi mở lại.
