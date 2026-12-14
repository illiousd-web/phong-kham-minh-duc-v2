# K10 — Sao lưu và khôi phục PostgreSQL trên máy chủ

**Chỉ khôi phục bằng CLI K10 trên máy chủ.** Cấm phục hồi trực tiếp bằng `psql`, `pg_restore` hay chép lược đồ. Không có API sao lưu hoặc khôi phục, WinUI không kích hoạt được và CLI không mở cổng nghe. Dùng PostgreSQL 14 trở lên (test tích hợp trên PostgreSQL 17). Mỗi lần bảo trì dùng đúng một địa chỉ/cổng loopback hoặc một socket Unix cục bộ; khôi phục kết nối thêm CSDL `postgres` của chính cụm đó để đóng/mở quyền kết nối.

## KN2 từ migration 030: tách vai và kiểm tra ràng buộc

- Trong phiên bảo trì K10 riêng, nạp `V2_DATABASE_URL` của **owner** từ kho bí mật. Không dùng lại phiên đó cho dịch vụ. Khi chạy dịch vụ, `V2_DATABASE_URL` phải là tài khoản **app** riêng, không sở hữu đối tượng. `V2_OWNER_DATABASE_URL` dành riêng cho lệnh `migrate`, không đưa vào cấu hình dịch vụ.
- Sao lưu và khôi phục từ 030 cần thêm `V2_INTEGRITY_KEY` đúng với CSDL nguồn, độc lập với `V2_BACKUP_KEY`. Cất bản dự phòng cả hai khóa ngoài kho bản sao và ngoài Git. Không tự tạo khóa mới để khắc phục lỗi xác minh. Giới hạn quyền dùng owner, quyền quản trị cụm và quyền đọc khóa ở mức hệ điều hành; ứng dụng không thể cấm quản trị viên PostgreSQL sử dụng công cụ bên ngoài.
- K10 kiểm tính toàn vẹn trước khi tạo bản sao. `backup-verify` kiểm tệp, xác thực mã hóa và cấu trúc, **không thay thế diễn tập khôi phục**. Khi khôi phục, K10 kiểm chứng dấu xác thực nguồn trong `v2.legacy_binding` với dữ liệu đã nạp, rồi mới gắn lại với định danh cụm PostgreSQL, CSDL và lược đồ đích trong cùng giao dịch. Bản sao logic chép trực tiếp, dù có cùng tên DB và OID, không thể mang dấu nguồn sang cụm độc lập. Dấu này khác với sự kiện lịch sử K24 có lý do `legacy_binding`: các sự kiện gốc phải được giữ nguyên, không tạo bù. Thiếu dấu, sai khóa hoặc sai dữ liệu đã xác thực thì hủy giao dịch.
- Nếu kiểm tra trước khi chạy dịch vụ báo thiếu hoặc sai ràng buộc, **không** sửa sổ migration, tự chèn dòng hay chạy lại migration để ký lại. Cách ly CSDL nghi lỗi, kiểm tra đúng khóa và khôi phục **vào DB trống** từ bản K10 tin cậy. Không ép ghi đè một DB không thể tạo bản cứu hộ. Bản trước 030 phải khôi phục bằng binary đúng phiên bản trong môi trường cô lập, xác minh rồi mới nâng cấp thủ công.

## Chuẩn bị kho và khóa

- Tạo khóa **32 byte ngẫu nhiên bằng nguồn mật mã của hệ điều hành**, lưu dưới dạng 64 ký tự hex trong kho bí mật ngoài repo. Nạp giá trị vào `V2_BACKUP_KEY` chỉ cho tiến trình CLI cần dùng. Không đưa khóa, mật khẩu DB hoặc chuỗi kết nối vào đối số, log, lịch sử lệnh hay file hướng dẫn.
- Giữ bản sao khóa ở nơi được bảo vệ, **tách khỏi nơi giữ các bản sao lưu**. Mất khóa là mất khả năng khôi phục. Khi đổi khóa, giữ khóa cũ đúng thời hạn cho mọi bản cũ còn cần đọc và diễn tập với khóa mới.
- Dùng thư mục tuyệt đối trên ổ cố định cục bộ, không dùng ổ mạng, thiết bị di động, thư mục đồng bộ hoặc đường dẫn qua liên kết. Không dùng tmpfs hay ổ RAM cho kho vận hành. Kho chỉ cho chủ sở hữu truy cập (Unix thư mục 0700, tệp 0600; Windows NTFS DACL riêng cho SID chủ sở hữu). Chuẩn bị kho chính và kho cứu hộ riêng; giữ đường dẫn ngoài repo.
- Tài khoản CLI phải vào được DB ứng dụng và DB `postgres`, có quyền sửa `ALLOW_CONNECTIONS` của DB đích và sở hữu đối tượng v2 cần đọc/thay thế. Tách quyền backup khỏi tài khoản dùng hàng ngày nếu triển khai phù hợp các kiểm tra này. Không chạy cùng công việc DDL/bảo trì tay trong lúc sao lưu/khôi phục.

## Lệnh

Ví dụ PowerShell trên máy thử; thay đường dẫn và nạp cấu hình qua kho bí mật trước khi chạy:

```powershell
.\api.exe backup-init 'D:\MinhDucBackup'
.\api.exe backup-init 'D:\MinhDucRecovery'
.\api.exe backup 'D:\MinhDucBackup'
.\api.exe backup-verify 'D:\MinhDucBackup\<tên-bản-được-thông-báo>'
.\api.exe restore 'D:\MinhDucBackup\<tên-bản-được-thông-báo>'
```

Trên Unix dùng `./api` và đường dẫn tuyệt đối tương ứng. Kiểm tra không cần kết nối DB. Mỗi thư mục bản chính thức chứa `data.enc` và `manifest.json`. Dùng XChaCha20-Poly1305 STREAM BE32 của RustCrypto, nonce ngẫu nhiên riêng mỗi bản và bản ghi kết thúc có xác thực. Manifest ghi thời điểm, phiên bản migration và SHA-256 của **tệp đã mã hóa**; thời điểm/phiên bản/tên bản được ràng buộc vào xác thực mã hóa. Chỉ dùng các bản mà lệnh kiểm tra xác nhận phù hợp.

Tạo lịch cục bộ (Task Scheduler hoặc cron) mỗi đêm sau giờ khám; ưu tiên lần sao lưu trước nâng cấp. Lưu trạng thái thành công/thất bại, không chép đầu ra chứa thông tin riêng tới nơi công khai. Kiểm chứng hoàn tất mới đổi tên nguyên tử từ thư mục tạm cùng kho. Giữ 14 bản chính thức mới nhất mà khóa và phiên bản hiện tại xác thực được trong mỗi kho; bản dùng khóa/phiên bản khác không tự xóa, cần quy trình luân chuyển riêng; không dọn khi chưa công bố được bản hợp lệ và không xóa tệp không phải bản do hệ thống nhận diện. Bản cứu hộ mới được giữ lại; khi khôi phục, công việc dọn kho cứu hộ xảy ra sau khi đã thả bản nguồn đang dùng. Nếu dọn thất bại, kiểm tra cảnh báo và quyền thư mục, không coi bản đã công bố là tệp dở.

## Diễn tập vào CSDL trống

1. Chọn cụm thử cô lập, tạo DB `minhduc_v2` trống (không chạy migrate trước). Chuẩn bị vai app `minhduc_v2_app` để K10 cấp lại đúng quyền; DBA kiểm quyền đọc định danh cụm của owner/app theo [phân quyền KN2](ROLES_KN2.md). Đặt `V2_DATABASE_URL` của owner chỉ đến cụm thử. Không thử bằng dữ liệu bệnh nhân thật. Không chạy dịch vụ trên đích.
2. Chạy `backup-verify`, rồi `restore <bản>` **không** có cờ ghi đè. Nếu có schema/đối tượng người dùng, lệnh từ chối không thay dữ liệu. Bản sai SHA-256, sai khóa, không xác thực được, hỏng hoặc khác phiên bản migration bị từ chối trước khi khôi phục.
3. Kiểm đếm và đối chiếu một số hồ sơ giả, khóa ngoại, số lượt, danh mục và audit. CLI kiểm phiên bản, bảng và số dòng trước khi commit. Đóng phiên owner, dùng phiên app với đúng khóa toàn vẹn chạy `api.exe verify-integrity`. Chỉ khởi động ứng dụng thử và đăng nhập lại nếu kiểm tra đạt. Ghi biên bản diễn tập theo lịch nội bộ; không ghi mật khẩu hoặc thông tin bệnh nhân vào biên bản.

## Ghi đè có kiểm soát

1. Dừng dịch vụ ứng dụng và đóng mọi kết nối khác đến DB đích. K10 giữ một kết nối PostgreSQL riêng kể cả khi HTTP đang nhàn; mất kết nối đó thì dịch vụ dừng. CLI không tự ngắt phiên của người khác.
2. Đọc lại chính xác tên DB trong cấu hình. Kiểm bản nguồn, rồi chạy:

```powershell
.\api.exe restore 'D:\MinhDucBackup\<bản-đã-kiểm>' --replace minhduc_v2 --safety-dir 'D:\MinhDucRecovery'
```

3. CLI khóa bảo trì, kiểm kết nối và giao dịch chuẩn bị, chặn kết nối mới bằng `ALLOW_CONNECTIONS false` rồi kiểm lại trạng thái. CLI tạo bản sao cứu hộ đã mã hóa và kiểm chứng từ DB hiện tại **sau khi** chặn. Bản cứu hộ thất bại thì không ghi đè.
4. Khôi phục trong một giao dịch. Lỗi trước commit thì hoàn tác; nếu chưa xác nhận được commit/hoàn tác thì **không tự chạy lại**. Ghi lại đường dẫn bản cứu hộ mà lệnh báo, kiểm chứng DB rồi quyết định có khôi phục ngược từ bản đó bằng cùng quy trình hay không.
5. Chỉ bật lại dịch vụ sau khi xác nhận kết nối đã được mở và `api.exe verify-integrity` bằng vai app đạt như bước diễn tập. Rà lại tài khoản/vai trò đã khôi phục. Phiên đăng nhập cũ không phục hồi; người dùng đăng nhập lại.

Nếu mất điện/tiến trình bị ngắt lúc đang chặn kết nối, có thể cần quản trị từ DB `postgres`. Kiểm tra `pg_database.datallowconn`, chắc chắn tiến trình khôi phục đã dừng và không còn backend đích trước khi quyết định mở lại. Nếu cần, quản trị viên chạy `ALTER DATABASE "minhduc_v2" WITH ALLOW_CONNECTIONS true;` từ `postgres` rồi kiểm schema, dữ liệu và bản cứu hộ. Không bật ngay dịch vụ nếu trạng thái commit chưa rõ.

## Phạm vi và xử lý lỗi

Giới hạn kỹ thuật mỗi dòng dữ liệu khi mã hóa: 8 MiB. Đây là sao lưu logic của schema **v2 do migration quản lý**, gồm dữ liệu, audit và trạng thái bộ đếm/sequence. Không sao lưu toàn cụm, quyền riêng tùy chỉnh, DB khác, vai trò PostgreSQL toàn cụm, chứng thư/khóa TLS hay cấu hình máy chủ. Không nhận DB chứa schema, extension hoặc bố cục ngoài phạm vi hỗ trợ; không bỏ các đối tượng lạ bằng CASCADE. Phục hồi bằng phiên bản ứng dụng có đúng chuỗi migration của bản sao; chưa hỗ trợ chuyển phiên bản tự động.

**Diễn tập với K18 (schema 18):** kiểm cả chỉ định, lần thực hiện, khoản thu,
yêu cầu điều chỉnh, quyết định duyệt/từ chối và các bộ đếm ID. Đối chiếu
mã chuyển khoản thu và hoàn riêng biệt, cùng ảnh chụp kỳ đã chốt. Khi nạp
lại, máy chủ kiểm số tiền thu với mức giảm được duyệt sau khi đọc đủ các
bảng, trước khi commit. Không tắt kiểm tra để ép nạp dữ liệu cũ. Bản sao
của schema trước phải khôi phục bằng đúng phiên bản tương thích.

**Diễn tập với K19 (schema 19):** đối chiếu các phiên bản danh mục, khoảng tham chiếu, lần nhập/duyệt/điều chỉnh và các bộ đếm ID sau khôi phục. Dùng dữ liệu GIẢ để diễn tập. Khoảng thật trong bản sao lưu mã hóa là dữ liệu vận hành, không đưa vào Git.

**Diễn tập K20 (schema 20):** kiểm mẫu, phiên bản phiếu, hash và byte ảnh đã làm sạch. Nguồn thiếu blob hoặc sai SHA-256 bị từ chối khi sao lưu; khi khôi phục kiểm lại cả byte lẫn danh sách ảnh bản duyệt trước commit. Tệp sao lưu chứa ảnh vận hành phải ở kho mã hóa có quyền hạn chế, không đưa vào Git. Dùng ảnh GIẢ để diễn tập.

**Diễn tập K27 (schema 29):** đối chiếu bản chốt theo hợp đồng KSK, người và giờ xác nhận, phiên bản nguồn, số lượng và số tiền trong ảnh chụp với audit và biên nhận yêu cầu sau khôi phục. Không tính lại ảnh chụp theo số dư mới. Nháp là kết quả truy vấn, không có bản ghi cần khôi phục. Sổ đã chốt vẫn chỉ ghi thêm.

Dữ liệu bản rõ đi qua bộ nhớ vào/ra bộ mã hóa, không tạo dump rõ trên đĩa. Nếu SHA-256 lệch: cách ly tệp nghi lỗi, không sửa checksum để ép dùng; thử bản khác đã kiểm. Nếu SHA đúng nhưng giải mã/xác thực sai: kiểm đúng khóa trong kho tách biệt và đúng bản, không ghi khóa ra log; hủy thao tác nếu không xác nhận được. Tiến trình bị ngắt có thể để lại thư mục tạm **chỉ chứa dữ liệu mã hóa**, không được nhận là bản chính thức.
