# KN2 · Nợ 4 và nợ 5 trước dữ liệu thật

Phạm vi khác K16.1. Nhánh KN2 triển khai hai khoản dưới đây để rà trước dữ liệu
thật. Không coi merge hoặc CI là nghiệm thu hệ vận hành. Cần diễn tập bằng DB
giả trên máy đích, kiểm quyền riêng và xác nhận có thể phục hồi cả khóa sau
khi thất lạc cấu hình. Không thu thập/lưu CCCD, không thay các mẫu giấy, không
deploy và không gửi SMS/Zalo.

## Nợ 4 · Vai owner/app và kiểm toàn vẹn

- Tạo vai app riêng và cấp đúng quyền bằng luồng [phân quyền PostgreSQL](ROLES_KN2.md).
  Dịch vụ Windows/console dùng DSN vai app trong `V2_DATABASE_URL`. DDL chỉ chạy
  bằng CLI `migrate` với `V2_OWNER_DATABASE_URL` trong phiên bảo trì riêng.
  Không ghi hai DSN, mật khẩu hoặc khóa vào Git/lệnh/audit/log. Không cấp vai
  DDL hoặc quyền quản trị PostgreSQL cho tài khoản dùng chạy dịch vụ. Luồng
  giá K13/K15/K18 vẫn dùng khóa chia sẻ/độc quyền trong giao dịch; dùng khóa
  tư vấn PostgreSQL thay khóa mức bảng để không phải cấp UPDATE cho sổ giá.
- Chuẩn bị một khóa ngẫu nhiên 32 byte, biểu diễn 64 ký tự hex
  (`V2_INTEGRITY_KEY`), khác khóa mã hóa K10. Lưu trong kho bí mật, với quyền
  tương đương mật khẩu DB. Cùng một khóa phải được nạp cho migrate, tiến trình
  app và bảo trì K10; không tự đổi khóa, không có giá trị mặc định. Với SCM,
  chỉ nạp khóa và DSN app vào `service.env` đã bảo vệ ACL.
- Migration 030 tạo ràng buộc DB `v2.legacy_binding` và chốt bằng HMAC-SHA-256
  trên định danh cụm PostgreSQL (`pg_control_system().system_identifier`),
  tên/OID DB, OID schema, nonce và tập sự kiện `legacy_binding` K24 theo
  thứ tự ổn định (kể cả tập rỗng). Không chốt lại DB đã ghi 030 nếu thiếu
  hoặc sai ràng buộc. Trình xác minh đồng thời kiểm cấu trúc K24/KN2 và đối
  soát sổ thuốc kiểm soát với biến động kho.
- Kiểm trước listener/worker, rồi mỗi 5 phút và trong giao dịch ghi liên
  quan thuốc kiểm soát. K15 kiểm các đường yêu cầu, duyệt, từ chối hoàn,
  hủy và **xác nhận tiêu hủy thuốc trả** trước tra biên nhận và trước
  commit. Nếu không đạt thì không ghi khoản tiền, mã chuyển, sổ, trạng
  thái, audit hay biên nhận gửi lại. Sai khóa/hỏng toàn vẹn khiến tiến
  trình không mở cổng lúc khởi động.
- Khi đang chạy, monitor/health có thời hạn probe riêng, không chờ các
  khóa nghiệp vụ của request. Sau khi phát hiện lỗi, monitor đóng cổng
  và vô hiệu hóa lượt cho phép của các request đã vào. Giao dịch đã
  chờ khóa không được gửi COMMIT khi cổng đóng **hoặc đã đóng rồi mở
  lại**; phải hoàn tác và không báo thành công. Sau khi các thao tác
  có thể chờ khóa hoàn tất (kể cả kiểm ràng buộc hoãn), máy chủ xét
  lượt cho phép và gửi lệnh COMMIT dưới cùng khóa ngắn mà monitor
  dùng để đóng cổng. Không giữ khóa cổng trong lúc chờ
  PostgreSQL trả lời. COMMIT đã gửi hợp lệ trước khi đóng cổng vẫn
  có thể hoàn tất; không báo ngược thành thất bại. Không ghi giá trị
  khóa/DSN vào thông báo hoặc log.
- `api verify-integrity` (và kiểm triển khai `schema-version`) chỉ đọc,
  cần DSN cục bộ và khóa. Mã khác 0 hoặc health 503: dừng ghi, kiểm các
  bí mật từ kho, đối chiếu bản sao K10. Không sửa tay sổ/thẻ xác thực.

## Nợ 5 · Chỉ phục hồi qua K10

Không hỗ trợ restore bằng psql/pg_restore. Dừng dịch vụ, bảo toàn bản sao,
kiểm manifest, dùng `api restore` theo [SAO_LUU.md](SAO_LUU.md). Bản sao
schema 030 chứa ràng buộc nguồn bên trong dữ liệu đã mã hóa/xác thực;
K10 kiểm ràng buộc theo nguồn, phát hành lại cho đích trong giao dịch phục
hồi, rồi mới cho kết nối lại. DB có số 030 nhưng thiếu/hỏng ràng buộc hoặc
mang ràng buộc từ DB/cụm độc lập khác phải bị từ chối, kể cả khi tên DB
và OID trùng nhau. Không tự khôi phục lúc khởi động hay chạy migrate để
ghi đè dấu. Bản sao vật lý/replica giữ cùng system identifier được xem là
cùng định danh cụm; yêu cầu hai cụm độc lập cần hai lần khởi tạo riêng.
DB/bản sao 030 từ head thử nghiệm trước thay đổi này không tương thích:
dựng lại từ dữ liệu giả hoặc phục hồi bản 029 bằng binary tương ứng rồi
migrate thủ công. Không ghi tay tăng số hoặc đổi dấu cho qua.

Quyền app không ngăn được DBA/superuser PostgreSQL có quyền hệ điều hành
và bí mật vận hành. Phải giữ riêng quyền owner và cả hai khóa; không dùng
quyền đó để đưa dữ liệu trực tiếp vào DB phục vụ. Đây không phải quy trình
đổi khóa hay phục hồi mất khóa. Bản sao trước 030 cần quy trình phục hồi
ngoại tuyến bằng binary tương thích, rồi mới nâng 029 → 030 qua migrate
thủ công có sao lưu trước.

## Dấu hiệu nghiệm thu

Kiểm thử chỉ dùng dữ liệu giả: schema 029/030 và schema ghi 030 sai,
role app không thể disable trigger/drop bảng, thao tác hợp lệ chạy được,
khóa sai khi khởi động/định kỳ/giao dịch không để lại ghi dở, K10 phục hồi
ra DB có ràng buộc đúng, dấu chéo giữa hai cụm khởi tạo độc lập bị từ
chối. Xác nhận tiêu hủy sai toàn vẹn không thay dữ liệu kể cả khi gửi
lại cùng khóa. Test giữ khóa PostgreSQL chứng minh giao dịch bị chặn
sau một lần đóng cổng (kể cả đã mở lại), trong khi monitor/health vẫn
hoạt động; giao dịch giữ nguyên lượt cho phép hợp lệ được commit.
Trước dữ liệu thật: nghiệm thu DBA/app ACL và khóa
trên máy cài Windows, backup/restore thực hành trên DB giả, và kiểm lượng dữ
liệu sổ trong thời gian cho phép của probe.
