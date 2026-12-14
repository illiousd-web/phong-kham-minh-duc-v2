# K12 — Triển khai Phòng khám Minh Đức trên Windows

**Bản thử, dùng dữ liệu giả để nghiệm thu.** K12 tạo hai ZIP x64 kèm bộ cài PowerShell: máy chủ cài vào Windows Service; máy trạm WinUI cài cho từng người dùng. Gói K12 **chưa ký mã** vì chưa có chứng chỉ ký được cấp cho dự án. Không tự tạo chứng chỉ ký, không hạ Execution Policy hoặc SmartScreen toàn máy. Chỉ chạy gói từ CI/release được duyệt; đối chiếu SHA-256 từ nguồn tin cậy trước khi giải nén. SHA-256 không thay cho chữ ký nếu kẻ khác có thể thay cả gói và mã băm.

## 1. Chuẩn bị

- Windows 11 x64, NTFS cục bộ, PowerShell 7.4 trở lên. Cài máy chủ bằng tài khoản quản trị; cài máy trạm bằng tài khoản người dùng sẽ vận hành WinUI. Gói máy trạm kèm .NET và Windows App SDK x64 đã publish, không kèm CA, khóa TLS, khóa sao lưu, cấu hình DB hay tài khoản thật.
- PostgreSQL 14 trở lên trên **cùng máy chủ** (CI dùng bản PostgreSQL của runner). Dùng DB riêng `minhduc_v2` và đăng nhập qua loopback. Dùng tài khoản PostgreSQL chuyên dụng không quyền superuser, không quyền quản trị cụm; không dùng vai trò PostgreSQL `postgres` làm tài khoản dịch vụ. Không mở cổng PostgreSQL ra LAN. Đồng bộ giờ, chuẩn bị IP LAN cố định và DNS `.internal` theo [K2](HTTPS_NOI_BO.md).
- Tách tài khoản Windows `NT SERVICE\MinhDucApi` khỏi vai PostgreSQL. Dùng owner CSDL/schema không phải superuser cho migration và K10; dùng login app riêng cho dịch vụ. K10 chỉ hỗ trợ ACL chuẩn KN2, không âm thầm bỏ GRANT tùy chỉnh. Chuẩn bị hai vai và cấp quyền theo [hướng dẫn KN2](ROLES_KN2.md).
- Artifact CI gồm `MinhDuc-Server-<phiên-bản>-win-x64.zip`, `MinhDuc-Workstation-<phiên-bản>-win-x64.zip`, tệp `.sha256` và danh sách nội dung `.contents.json` tương ứng. Manifest trong ZIP ghi phiên bản, schema, trạng thái chưa ký, danh sách và băm từng tệp. Đối chiếu **cả hai** ZIP trước khi dùng, chẳng hạn:

```powershell
Get-FileHash -Algorithm SHA256 .\MinhDuc-Server-<phien-ban>-win-x64.zip
Get-Content .\MinhDuc-Server-<phien-ban>-win-x64.zip.sha256
```

Giải nén từng ZIP vào một thư mục mới. Với gói máy chủ, thư mục staging và các thư mục cha phải do quản trị viên kiểm soát, không dùng tài khoản thường hoặc nơi dùng chung có thể ghi đè script rồi chạy nâng quyền. Làm theo quy trình phê duyệt phần mềm của đơn vị nếu chính sách chặn gói chưa ký.

## 2. Cài máy chủ chưa khởi động

Từ thư mục đã giải nén gói máy chủ, chạy PowerShell nâng quyền; thay cổng ví dụ bằng cổng HTTPS thực tế:

```powershell
.\Install-Server.ps1 -HttpsPort 8443
```

- Dịch vụ `MinhDucApi` chạy `api.exe windows-service`, danh tính ảo `NT SERVICE\MinhDucApi`, không mật khẩu Windows và không dùng để đăng nhập tương tác. Không dùng LocalSystem, Local Service, Network Service hay nhóm Admin. Cài đặt/nâng cấp không chạy dịch vụ và không gọi migration. Cài mới để chế độ Manual; nâng cấp giữ chế độ khởi động SCM cũ, nhưng trả lại trạng thái Stopped. SCM thử lại tối đa hai lần, sau 1 và 5 phút, rồi ngừng thử (đặt lại bộ đếm sau một ngày không lỗi).
- `%ProgramFiles%\MinhDuc\Server`: chương trình, manifest; tài khoản dịch vụ chỉ đọc/chạy. `%ProgramData%\MinhDuc\Server\config`: chỉ đọc cấu hình và tệp TLS đã cấp. `logs` và `data` là thư mục ghi riêng. Admin và SYSTEM quản lý tài sản; không cấp quyền ghi chương trình/cấu hình cho tài khoản dịch vụ.
- Quy tắc `MinhDucApi-Https` chỉ cho phép inbound TCP trên đúng cổng đã chọn và đúng đường dẫn `api.exe`, chỉ hai hồ sơ **Private, Domain**, nguồn LocalSubnet. Không mở trên Public; không đổi hồ sơ mạng hoặc tạo ngoại lệ rộng để chữa lỗi. Máy trạm không tạo quy tắc inbound. Rà các quy tắc cũ/xung đột riêng nếu lần đầu chuyển từ bản chạy tay.
- `logs` có ACL hạn chế; `service.log` và một tệp luân chuyển, tối đa 1 MiB mỗi tệp. Log dịch vụ chỉ nhận mã sự kiện cho phép (cấu hình, TLS, kết nối, schema, khởi động/dừng), không chép lỗi gốc, chuỗi kết nối, khóa, thân HTTP hay hồ sơ. Client không tạo tệp log nghiệp vụ và không bền hóa mật khẩu/token. Không cấu hình chuyển stdout/stderr của lệnh quản trị vào kho log chia sẻ.

### Cấu hình bí mật và chứng chỉ

1. Sao chép `service.env.example` ngoài repo thành `%ProgramData%\MinhDuc\Server\config\service.env`. Soạn trực tiếp trong thư mục được bảo vệ, UTF-8, mỗi dòng `TÊN=giá_trị`. Đặt `V2_DATABASE_URL` cho vai app riêng và `V2_INTEGRITY_KEY` từ kho bí mật và `V2_BIND` là địa chỉ IP cụ thể kèm cổng tường lửa. Đặt `V2_TLS_NAME` theo SAN và `V2_TLS_DIR` là đường dẫn tuyệt đối đến `%ProgramData%\MinhDuc\Server\config\tls`. Không đưa giá trị thật lên lệnh, log, ảnh chụp hay lịch sử shell.
2. Theo [K2](HTTPS_NOI_BO.md), tạo CSR/khóa trong thư mục quản trị riêng và ký ngoại tuyến. Đối chiếu vân tay ngoài băng. Đưa **chỉ** `server.key`, `server.cer`, `ca.cer` vào đúng thư mục TLS. Không đưa `ca.key` lên máy chủ; không chép khóa TLS/backup vào máy trạm.
3. Chạy `.\Protect-ServerConfig.ps1` từ gói đã xác minh để đặt và kiểm ACL, đối chiếu cổng. Hồ sơ ACL K12 dành riêng cho tài khoản dịch vụ ảo có admin/SYSTEM sở hữu; quy tắc K2 cho tiến trình chạy tay vẫn giữ nguyên. Khi đổi chứng chỉ hoặc cấu hình, dừng dịch vụ, bảo vệ lại ACL trước khi bật.
4. Khóa `V2_BACKUP_KEY` chỉ nạp cho CLI sao lưu. Kho chính và kho cứu hộ K10 nằm **ngoài thư mục chương trình**, trên ổ NTFS cục bộ, do tài khoản vận hành sao lưu sở hữu với DACL riêng theo [SAO_LUU.md](SAO_LUU.md). Không nạp khóa vào service.env hoặc cấp quyền mở kho của người vận hành cho Windows Service. Nếu cần cho script nghiệm thu đọc manifest/băm bản mã, chạy bằng tài khoản có quyền kho; không mở rộng DACL để cho script thành công.

## 3. Migration thủ công và bật dịch vụ

1. Dừng dịch vụ và kiểm xác nhận trạng thái `Stopped`. Trên DB đang có dữ liệu, dùng **api.exe phiên bản đang vận hành**, nạp bí mật bảo trì vào riêng tiến trình rồi chạy `backup` và `backup-verify` theo [SAO_LUU.md](SAO_LUU.md). Ghi phiên bản của binary/bản sao; không nâng cấp khi chưa xác nhận bản sao cũ đọc được. DB mới trống chưa có gì để sao lưu; kiểm đúng DB trước khi tạo schema lần đầu.
2. Giữ gói cũ. Cài gói mới, kiểm manifest. Với [K16](QUYET_TOAN_K16.md), gói 0.5.0 yêu cầu schema 15. Với [K17](DANH_MUC_K17.md), gói 0.6.0 yêu cầu schema 16 và không tự nạp danh mục. Với [K18](CHI_DINH_CLS_K18.md), gói 0.7.0 yêu cầu schema 18; bảng giá và mã CLS được cấu hình thủ công. Với [K19](XET_NGHIEM_K19.md), gói 0.8.0 yêu cầu schema 19; nạp danh mục xét nghiệm bằng lệnh máy chủ sau migration, không tự nạp. Với [K20](CHAN_DOAN_HINH_ANH_K20.md), gói 0.9.0 yêu cầu schema 20; nạp mẫu CĐHA bằng lệnh máy chủ sau migration. Với [K21](IN_AN_K21.md), gói 0.10.0 yêu cầu schema 23 và không cần dịch vụ PDF bên ngoài. Migration 023 chỉ đổi khổ A5 mặc định cũ của đơn thuốc và phiếu chỉ định sang A4 khi chưa có lịch sử quản lý đổi khổ của loại đó; giữ cấu hình đã đặt. Với [KN1](KN1.md), gói 0.11.0 yêu cầu schema 24, vẫn migrate thủ công và sao lưu trước khi nâng cấp. Với [K22](LICH_HEN_K22.md), gói 0.12.0 yêu cầu schema 25; lịch hẹn là nội bộ, không có SMS/Zalo. Với [K25](KSK_DOAN_K25.md), gói 0.13.0 yêu cầu schema 26. Với [K24](THUOC_KIEM_SOAT_K24.md), gói 0.14.0 yêu cầu schema 27 và không có giới hạn thuốc kiểm soát cài sẵn. Với [K26](MAU_03_K26.md), gói 0.15.0 yêu cầu schema 28; Mẫu 03 A4 chỉ là bản tạm chưa duyệt. Với [K27](QUYET_TOAN_KSK_K27.md), gói 0.16.0 yêu cầu schema 29. Với [KN2](KN2.md), gói 0.17.0 yêu cầu schema 30 và tách vai PostgreSQL owner/app. Sao lưu bằng binary tương thích với schema hiện tại trước khi chạy migration thủ công. Không mở vận hành thuốc kiểm soát trước khi người có thẩm quyền rà phân loại, tồn đầu, căn cứ và hạn mức. Không nhập danh sách thử vào cơ sở vận hành; sao lưu và kiểm tra khôi phục trước khi nâng cấp. Trong một phiên bảo trì quản trị riêng, nạp `V2_OWNER_DATABASE_URL` và `V2_INTEGRITY_KEY` từ kho bí mật, tạo vai app theo [bước chuẩn bị KN2](ROLES_KN2.md), chạy binary đã cài:

```powershell
& "$env:ProgramFiles\MinhDuc\Server\api.exe" deployment-info
& "$env:ProgramFiles\MinhDuc\Server\api.exe" migrate
if ($LASTEXITCODE) { throw 'Migration thất bại; chưa khởi động dịch vụ.' }
```

Không gõ bí mật trực tiếp vào lịch sử. Nếu là DB trống mới khởi tạo, dùng `bootstrap-admin <tên-đăng-nhập>` với prompt ẩn theo [K1](XAC_THUC.md). Không chạy lại bootstrap trên DB đã có tài khoản. Xóa biến bí mật khỏi phiên bảo trì khi dùng xong.
3. Dịch vụ Windows và máy chủ chạy tay cùng kiểm chuỗi migration và cấu trúc K24/K26/K27/KN2, khóa toàn vẹn và vai app **trước khi mở cổng**. Không tự migrate, không mở cổng khi đang bảo trì schema, không fallback HTTP cho Windows Service. Dừng cả dịch vụ Windows, máy chủ chạy tay và lệnh nhập danh mục trước khi migrate: tiến trình đang phục vụ giữ khóa chia sẻ PostgreSQL cùng khóa mà CLI migrate cần lấy độc quyền. Kiểm xong mới báo `Running` với SCM. Nếu sai schema, tiến trình dừng lỗi; xem mã trạng thái SCM và `service.log`: 1213 = chưa tới 030, 1214 = DB mới hơn, 1215 = đang migrate/bảo trì, 1216 = có số 027 nhưng sai cấu trúc, 1217 = lịch sử sai, 1218 = có số 028 nhưng sai cấu trúc K26, 1219 = có số 029 nhưng sai cấu trúc quyết toán hợp đồng K27, 1220 = sai cấu trúc KN2, 1221 = kiểm toàn vẹn KN2 không đạt, 1222 = sai vai runtime PostgreSQL. Không bỏ qua lỗi bằng cách ghi tay số migration. Bản nháp 027 đã được nhận diện có thể nâng theo lệnh migrate thủ công sau sao lưu; layout khác thì đối chiếu/khôi phục bản sao hợp lệ trước khi thử lại. Sau khi các kiểm tra ngoại tuyến đạt, chạy:

```powershell
Start-Service MinhDucApi
Get-Service MinhDucApi
```

Có thể đặt Automatic bằng chính sách vận hành sau khi nghiệm thu. Kiểm tra ngay chứng chỉ/cổng/DB. Không khởi động lại liên tục nếu gặp lỗi cấu hình hoặc schema. Nếu bộ cài dừng sau khi tạo dịch vụ nhưng trước khi chép chương trình, dịch vụ còn ở Disabled: dùng bộ gỡ đã kiểm chứng, khắc phục lỗi rồi cài lại; không bỏ qua kiểm tra xung đột tên.

## 4. Cài và thử máy trạm

1. Cài **CA công khai** đã đối chiếu vân tay vào kho tin cậy của đúng người dùng theo [K2](HTTPS_NOI_BO.md). Không tin cậy chứng chỉ máy chủ như CA; không dùng tùy chọn bỏ kiểm SSL.
2. Từ gói Workstation đã xác minh, dùng tài khoản người dùng thường:

```powershell
.\Install-Workstation.ps1 -ServerUrl 'https://clinic.internal:8443'
& "$env:LOCALAPPDATA\MinhDuc\Workstation\app\Shell.exe"
```

Địa chỉ HTTPS gốc được ghi vào `Workstation\server-url.txt` (không có mật khẩu, đường dẫn, truy vấn hoặc fragment). WinUI đọc để điền sẵn, vẫn kiểm tên máy/chuỗi CA mặc định. Nâng cấp giữ nguyên địa chỉ; muốn chuyển máy chủ, người dùng chỉnh tệp này và kiểm lại SAN/CA. API xác thực và phân quyền; Windows Service không cấp quyền trong ứng dụng.

## 5. Kiểm tra chỉ đọc

```powershell
.\Test-Deployment.ps1 -Mode Server -ServerUrl 'https://clinic.internal:8443' -BackupRoot 'D:\MinhDucBackup'
.\Test-Deployment.ps1 -Mode Workstation
```

Server kiểm danh tính/trạng thái SCM, quy tắc và cổng đang nghe, phiên bản schema yêu cầu/hiện tại (HTTPS health xác minh tính sẵn sàng của DB/schema, không migrate), HTTPS/chứng chỉ còn hạn, manifest/băm/tuổi bản sao mới nhất và dung lượng ổ đĩa. Workstation kiểm bản đã cài, địa chỉ cấu hình và kết nối HTTPS với xác minh chứng chỉ. Mặc định bản sao không quá 36 giờ và còn 5 GiB trống; tùy chỉnh bằng `-MaxAgeHours` và `-MinFreeGB`. Mã 0: các mục đạt; mã 1: có mục không đạt/không xác minh được. Checker không bật/tắt service, sửa tường lửa hoặc cấu hình, ghi CSDL hay đọc khóa. Nếu dịch vụ đã dừng (ví dụ sai schema), trên chính máy chủ có thể thêm `-SchemaViaCli` sau khi nạp riêng `V2_DATABASE_URL` và `V2_INTEGRITY_KEY` từ kho bí mật. Checker dùng `api.exe schema-version` đã kiểm băm để kiểm phiên bản, cấu trúc và toàn vẹn PostgreSQL cục bộ; mục HTTPS vẫn báo không đạt nếu không kết nối được. Băm khớp không chứng minh giải mã được; dùng riêng `backup-verify` và diễn tập phục hồi đúng K10.

## 6. Nâng cấp, quay lại, gỡ

- **Nâng cấp:** giữ lại gói và cấu hình cũ; dừng dịch vụ; sao lưu + kiểm bản sao bằng binary cũ; cài gói mới, kiểm cấu hình/ACL; quản trị viên chạy migration riêng nếu cần; bật và chạy hậu kiểm. Máy trạm nâng cấp bằng bộ cài mới, giữ địa chỉ. Không dọn kho hay đổi chứng chỉ ngầm.
- **Quay lại:** nếu schema vẫn tương thích, dừng dịch vụ và cài lại gói cũ đã kiểm chứng. Nếu đã migrate và binary cũ không tương thích, không tự hạ schema, không ép chạy binary cũ. Khôi phục bản trước nâng cấp bằng binary cùng chuỗi migration với bản đó, ưu tiên diễn tập trên DB trống, giữ DB mới để đối soát. Nếu cần ghi đè thì tuân thủ [điều kiện và cờ K10](SAO_LUU.md#ghi-đè-có-kiểm-soát), gồm sao lưu cứu hộ và kiểm không còn kết nối.
- **Gỡ:** chạy `.\Uninstall-Server.ps1` (quản trị) hoặc `.\Uninstall-Workstation.ps1` (người dùng cài). Gỡ server dừng/xóa service, gỡ quy tắc chính nó tạo và gỡ chương trình. Giữ DB, dữ liệu, cấu hình, chứng chỉ, log, kho sao lưu. Gỡ máy trạm chỉ gỡ chương trình cục bộ, không đụng server và giữ endpoint. Muốn xóa dữ liệu thật phải là thao tác thủ công riêng có duyệt, xác minh sở hữu, hạn lưu và khả năng phục hồi; gỡ mặc định không làm việc đó.

## 7. Xử lý lỗi

| Triệu chứng | Kiểm tra an toàn |
|---|---|
| Service không chạy hoặc không mở cổng (1201–1209) | Xem mã lỗi trong log và SCM; kiểm đúng tài khoản ảo, ACL config, IP/cổng và tên biến bắt buộc. Không in nội dung service.env. |
| Sai phiên bản schema (1207) | Kiểm đúng DB, dùng runbook sao lưu và migration thủ công; không bật phục vụ hoặc nới kiểm tra. |
| Chỉ truy cập được trên server | Kiểm DNS/SAN và hồ sơ mạng ở Private/Domain; chạy checker từ máy trạm, không mở Public. |
| Chứng chỉ sai/hết hạn | Đối chiếu giờ, SAN và vân tay CA; gia hạn theo K2. Không chấp nhận chứng chỉ không tin cậy. |
| Bản sao quá cũ, manifest/băm sai hoặc hết đĩa | Không nhận bản dở, không sửa checksum để ép dùng. Tìm bản đã kiểm chứng, xử lý dung lượng theo quy trình K10. |

CI build và kiểm gói, cú pháp, ranh giới cấu hình, test log và checker trên dữ liệu giả. CI không cài/gỡ dịch vụ với quyền quản trị hoặc nghiệm thu ACL, TLS, firewall và WinUI trên máy sử dụng thực tế.

## KE1: Nghiệm thu Windows 11 cô lập

Đây là **UAT chỉ dùng dữ liệu giả**, không phải hướng dẫn cài vào hệ đang
vận hành. Dùng VM Windows 11 x64 mới có checkpoint, một tài khoản Windows
kiểm thử cho máy trạm, không namespace/cấu hình/cụm PostgreSQL/nơi sao lưu
dùng chung với production. Ngắt đường mạng tới production và dịch vụ thông
báo; có thể chép gói qua phương tiện đã kiểm băm trước khi cô lập VM. Máy
chủ HTTPS, PostgreSQL và máy trạm UAT cùng VM; không mở UAT ra LAN.
Dùng các tài khoản ứng dụng và mọi khóa/mật khẩu riêng cho UAT, không chép
tệp cấu hình, bản sao lưu hoặc hồ sơ thật. Gói vẫn chưa ký mã; kiểm SHA-256
từ nguồn phát hành đáng tin, không tắt kiểm tra TLS hoặc chính sách máy.

1. Trong phiên nâng quyền trên VM trắng, tạo **cụm PostgreSQL mới** bằng
   `initdb` (người chạy cụm có quyền riêng với thư mục dữ liệu). Dùng
   `--auth=scram-sha-256 --username=postgres --pwprompt`, khởi động cụm
   với `listen_addresses=127.0.0.1`, cổng `55445`. Không dùng `trust`,
   preload extension kiểm toán hoặc cấu hình từ cụm khác. Không phục vụ
   các CSDL khác trên cụm này. Người giữ mật khẩu bootstrap chỉ dùng nó
   tại VM UAT. Ví dụ lệnh từ phiên quản trị PostgreSQL riêng:

   ```powershell
   $pgBin = '<THU_MUC_BIN_POSTGRESQL_TUYET_DOI>'
   $uatCluster = '<THU_MUC_DU_LIEU_CUM_UAT_TUYET_DOI>'
   & (Join-Path $pgBin 'initdb.exe') -D $uatCluster -U postgres -A scram-sha-256 -W -E UTF8 --locale=C
   # Chỉ khi initdb thành công. Dùng đường dẫn log UAT mới ngoài kho mã.
   & (Join-Path $pgBin 'pg_ctl.exe') -D $uatCluster -l '<LOG_CUM_UAT>' -o '-h 127.0.0.1 -p 55445' -w start
   ```

2. Từ thư mục gói Server đã kiểm manifest:

   ```powershell
   .\Install-Server.ps1 -Uat -HttpsPort 8443 -PgBin $pgBin -UatClusterDir $uatCluster
   ```

   Bộ cài chỉ nhận cụm UAT đúng thư mục, cổng 55445, loopback và SCRAM.
   Dành riêng cụm cho phiên cài đặt; không chạy đồng thời DDL hay ứng dụng
   khác. Trước khi tạo DB/vai, cấp quyền hoặc phục hồi mật khẩu, bộ cài
   kiểm riêng catalog của `postgres` và `template1` bằng kết nối chỉ đọc.
   Hai DB này phải kết nối được và không có đối tượng người dùng, kể cả
   đối tượng đặt trong `pg_catalog`. Bộ cài từ chối OID từ 16384 trong các
   catalog collation, toán tử/họ/lớp toán tử và ánh xạ truy cập, phép ép
   kiểu, chuyển mã, tìm kiếm văn bản, thống kê mở rộng, policy, trigger
   và rule. Riêng `pg_ts_config_map` không có OID riêng nên kiểm OID của
   cấu hình và từ điển được tham chiếu. `template0` phải giữ nguyên trạng
   thái cấm kết nối của `initdb`. Không kiểm được hoặc gặp đối tượng lạ thì dừng,
   không xóa chúng để cài tiếp. Xác minh lại cụm hoặc dùng cụm UAT mới.
   Quy tắc trống này không áp vào dữ liệu thử đã có trong `minhduc_uat`.
   Cài mới: dùng mật khẩu bootstrap của cụm mới; chuẩn bị riêng mật khẩu
   owner, app và khóa toàn vẹn UAT (mỗi giá trị 64 ký tự hex sinh ngẫu
   nhiên) trong kho bí mật. Bộ cài hỏi ẩn, tạo CSDL `minhduc_uat` và
   hai vai `minhduc_uat_owner` / `minhduc_uat_app`; chỉ ghi cấu hình app
   vào `service.env` có ACL. Không migrate, không bật dịch vụ, không
   cấp quyền owner cho app và không ghi DSN owner vào cấu hình.

   Chạy lại: dừng dịch vụ, dùng cùng thư mục cụm, cổng HTTPS và bí mật
   UAT. Bộ cài kiểm quyền/vai, đăng nhập, và dấu định danh cụm đã ghi
   dưới thư mục trạng thái; cụm lạ, role thừa/sai, nhầm thư mục hoặc
   sai cấu hình đều phải dừng. Cấu hình UAT hiện có được đọc để kiểm
   và **giữ nguyên từng byte**; DB, vai, mật khẩu, khóa và dữ liệu có
   sẵn không bị thay. Bản UAT đầu tiên chưa có dấu cụm được ghi dấu
   một lần sau khi kiểm cấu hình, thư mục, vai và đăng nhập thành công.

   Nếu chỉ mới tạo đúng cặp vai mà chưa tạo DB/cấp quyền, chạy lại
   với mật khẩu đã có trong kho UAT. Nếu bộ cài cũ đã để lại dịch vụ
   Disabled/thư mục cài nhưng **chưa có** `service.env` hoặc dấu cụm, thêm
   `-ResumeIncompleteUat` sau khi xác nhận đây đúng là VM UAT đang
   cài dở, không phải máy vận hành. Có dấu cụm thì bộ cài tự tiếp tục
   sau khi khớp dấu; có dấu vết đã vận hành mà không có dấu cụm thì dừng. Bản cũ có thể sinh mật khẩu app
   rồi dừng trước khi ghi tệp; chỉ khi đã xác nhận mật khẩu thất lạc,
   không có cấu hình, không có kết nối đang dùng DB và có đúng khóa
   tích hợp cũ từ kho UAT, mới dùng thêm `-RecoverOrphanedAppCredential`
   để đặt lại riêng mật khẩu app. Không đổi mật khẩu owner, khóa
   toàn vẹn hay dữ liệu. Không cấp lại dấu KN2, không xóa DB để thử.

3. Trong phiên bảo trì riêng, dùng kho bí mật UAT để nạp
   `V2_OWNER_DATABASE_URL` của `minhduc_uat_owner` và
   `V2_INTEGRITY_KEY` tương ứng. DSN trỏ **đúng**
   `postgresql://minhduc_uat_owner:<MAT_KHAU_UAT>@127.0.0.1:55445/minhduc_uat`.
   Chạy `api.exe migrate` **thủ công** theo mục 3 để áp dụng schema 030
   và đúng ma trận quyền KN2. Đóng phiên owner sau migration. Trong
   phiên CLI đã bảo vệ của UAT, nạp **chỉ** `V2_DATABASE_URL` và
   `V2_INTEGRITY_KEY` từ hai dòng tương ứng trong `service.env` đã
   bảo vệ ACL (đọc vào biến môi trường tiến trình, không in giá trị,
   không dot-source/Invoke-Expression). Dùng DSN app để chạy
   `api.exe runtime-readiness` và tạo quản trị giả với `bootstrap-admin`
   theo K1; nạp danh mục/giá giả sau khi có phiên quản trị riêng.
   Không cắm DSN owner vào Windows Service. Mọi lệnh ghi chỉ trên
   cụm và DB UAT. Xóa biến bí mật khỏi phiên sau khi dùng. Bản sao/khôi
   phục chỉ qua [K10](SAO_LUU.md), kho riêng có tên thư mục
   `UAT-Backups` trên NTFS, khóa K10 riêng (không đưa khóa vào runtime).
   Tạo và kiểm một bản sao dữ liệu giả trước khi lấy kết quả Test-Deployment.

4. Gán `minhduc-uat.internal` vào `127.0.0.1` tại VM. Cấp chứng chỉ UAT
   theo [K2](HTTPS_NOI_BO.md), SAN DNS `minhduc-uat.internal` và SAN IP
   `127.0.0.1`. Tin cậy đúng CA UAT tại VM, không dùng CA production
   và không tắt kiểm tra chứng chỉ. Chép đúng tệp TLS, chạy
   `Protect-ServerConfig.ps1`, xác nhận schema/ACL trước khi tự tay
   bật `MinhDucApi`. Chạy gói Workstation trong phiên không nâng quyền
   của tài khoản thử với `-ServerUrl https://minhduc-uat.internal:8443`.

5. Chạy kiểm tra **chỉ đọc** từ các gói tương ứng. Không lấy nội dung
   của `service.env` hay mật khẩu và khóa làm bằng chứng:

   ```powershell
   .\Test-Deployment.ps1 -Mode Server -Uat -ServerUrl https://minhduc-uat.internal:8443 -BackupRoot '<DUONG_DAN_NTFS>\UAT-Backups'
   .\Test-Deployment.ps1 -Mode Workstation -Uat -ServerUrl https://minhduc-uat.internal:8443
   ```

   Chế độ `-Uat` trên máy chủ chỉ đọc cấu hình app đã bảo vệ, kiểm
   đúng endpoint UAT và gọi `runtime-readiness --challenge` bằng
   vai app trong tiến trình con. Checker đối chiếu phản hồi gắn với
   thử thách ngẫu nhiên qua HTTPS với kết nối DB **thực tế của dịch vụ
   đang chạy**, không suy ra từ riêng `service.env`. Nếu sửa file
   sang DB/khóa khác nhưng dịch vụ vẫn đang chạy cấu hình cũ, chỉ thấy
   health 200 hoặc probe tệp đúng cũng **không đạt**. Không in DSN,
   khóa, thử thách hoặc định danh cụm; bản cũ chưa có bằng chứng này
   không thể đạt chế độ checker UAT KE1. Máy trạm không đọc DB.
   Dừng nếu có mục FAIL/mã thoát khác 0. Kiểm tra gói CI dùng PostgreSQL
   thật trên runner Windows với dữ liệu tổng hợp, không thay cho kiểm
   SCM, firewall, ACL, TLS, bàn phím/máy in và đối chiếu nghiệp vụ trên
   máy Windows 11 đích. Chạy đủ [bảy kịch bản nghiệm thu E](NGHIEM_THU_E.md)
   và lưu bằng chứng đã loại bí mật. Diễn tập cả hai chiều KN2 → KE1 → KN2
   theo [quy trình K10 trên VM dự phòng](NGHIEM_THU_E.md#quay-lại-gói-kn2-khi-thử-ke1);
   không thay riêng EXE trên cấu hình KE1. Khi xong, cô lập/tắt VM, xử lý bản
   sao và thông tin đăng nhập thử theo quy trình nội bộ; không chuyển
   CSDL/CA/DSN UAT sang production.
