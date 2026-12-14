# KN2 · Tách tài khoản PostgreSQL của dịch vụ và bảo trì

## Chuẩn bị trước 030

1. Dừng dịch vụ. Sao lưu bằng binary tương thích với DB hiện tại và kiểm
   phục hồi K10 trên cụm riêng. Không chuyển thẳng DB thật sang bản thử.
2. DBA kiểm tra một vai riêng sở hữu DB `minhduc_v2`, schema `v2` và các
   đối tượng của nó. DB mới dùng một chủ sở hữu chuyên dụng, không cần
   superuser. Khi nâng cấp, **không** tái sử dụng tài khoản cũ sở hữu
   bảng để chạy dịch vụ. Nếu các đối tượng đang thuộc nhiều chủ khác nhau,
   dừng để DBA kiểm tra trước. Không tự đổi quyền hoặc chạy ứng dụng bằng
   tài khoản bảo trì cho qua kiểm tra.
3. Trong công cụ quản trị cục bộ, DBA tạo tài khoản đăng nhập riêng cho
   dịch vụ nếu chưa có. Không cấp vai nhóm, quyền sở hữu, quyền tạo schema
   hoặc quyền thay đổi chế độ chạy trigger. Tên vai app là tên DB nối
   với `_app`. Ví dụ khai báo cho DB vận hành (không chứa mật khẩu):

   ```sql
   CREATE ROLE minhduc_v2_app LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE
       NOINHERIT NOREPLICATION NOBYPASSRLS;
   ```

   Cấu hình xác thực cục bộ an toàn riêng cho hai vai; không dùng trust
   ngoài cụm kiểm thử cô lập. Đặt mật khẩu qua giao diện bảo mật, không
   ghi vào SQL, lịch sử lệnh hay Git. Chỉ cho phép kết nối cục bộ. Trên
   các cụm cũ có quyền CREATE trên schema public cho mọi người, DBA
   kiểm tra và thu hồi quyền đó trong **DB riêng của V2** trước khi cấp
   quyền dịch vụ. App chỉ cần CONNECT trên DB, không cần CREATE.
4. Trong đúng DB đích, DBA kiểm hai vai đọc được định danh cụm. Nếu
   cấu hình đã thu hẹp quyền mặc định và hai vai thiếu quyền, chỉ cấp
   EXECUTE trên hàm sau (thay tên ví dụ cho đúng vai owner/app):

   ```sql
   GRANT EXECUTE ON FUNCTION pg_catalog.pg_control_system()
       TO minhduc_v2_owner, minhduc_v2_app;
   ```

   Chỉ cấp quyền trên hàm này, không cấp `pg_monitor`, superuser hay
   quyền cấp tiếp. Xem [tài liệu PostgreSQL](https://www.postgresql.org/docs/17/functions-info.html#FUNCTIONS-CONTROLDATA)
   về trường `system_identifier`. Kiểm bước này cả trên cụm mới chuẩn bị
   nhận bản phục hồi K10. Thiếu quyền thì không khởi động và không đóng dấu.
5. Mở phiên bảo trì riêng. Nạp `V2_OWNER_DATABASE_URL` và
   `V2_INTEGRITY_KEY` từ kho bí mật, chạy `api migrate` thủ công. Đây
   là đường cấp quyền sau migration; chạy lại khi đã đúng quyền không
   thay đổi dữ liệu. Nếu DBA chưa tạo vai app, có thể chuẩn bị schema
   ngoại tuyến nhưng không thể khởi động dịch vụ: tạo vai, chạy lại
   migrate. Không sửa bảng phân quyền bằng tay để né kiểm tra.
6. Đóng phiên bảo trì. Nạp `V2_DATABASE_URL` của **app** cùng khóa toàn
   vẹn vào cấu hình dịch vụ đã bảo vệ ACL. Không đưa DSN owner vào dịch
   vụ. Kiểm tra khởi động và health như [triển khai](TRIEN_KHAI.md).
   [K10](SAO_LUU.md) dùng phiên bảo trì riêng với DSN owner và cấp lại
   quyền app theo cùng danh sách sau khôi phục.

## Quyền được cấp và cách kiểm chứng

- Ma trận trong `store/src/roles.rs` cấp USAGE trên schema, liệt kê đích
  danh từng bảng. Sổ migration, bảng vai và ràng buộc KN2 chỉ SELECT;
  các sổ kiểm toán và thuốc kiểm soát chỉ SELECT/INSERT. Không cấp
  TRIGGER, TRUNCATE, quyền cấp tiếp, quyền sửa sequence hay quyền DDL.
  DELETE chỉ dành cho phiên, bản nháp, liên kết vai và chi tiết hoạt chất.
- [Khóa hàng](https://www.postgresql.org/docs/17/sql-select.html) yêu cầu
  UPDATE trên ít nhất một cột. Bảy bảng dùng khóa hàng mà không sửa
  bản ghi chỉ cấp thêm UPDATE trên cột khóa. Hai bảng phiên bản giá chỉ
  được SELECT, INSERT, không cấp quyền sửa để khóa bảng.
  Bảng bất biến vẫn có trigger cấp câu lệnh từ chối sửa; kiểm tra cả
  trigger trước khi cho phép quyền phục vụ. Không cấp quyền sửa nội dung
  sổ kiểm soát.
- `store/src/roles.sql` đối chiếu quyền trên đối tượng và từng cột, chủ sở
  hữu, thuộc tính và thành viên vai. App không thể dùng SET ROLE để nhận
  quyền owner. K10 từ chối quyền tùy chỉnh không thể dựng lại. Khi sai
  quyền, dừng dịch vụ và nhờ DBA đối chiếu với ma trận, không cấp ALL.
- Test `api/tests/kn2_roles.rs` dùng hai kết nối và hai tài khoản không
  phải superuser trên DB giả. Kiểm đăng nhập, audit và khóa nghiệp vụ,
  từ chối vô hiệu trigger, xóa bảng, ghi đè ràng buộc, đổi vai và nhận
  quyền ngoài ma trận. Cần nghiệm thu lại với tài khoản thật của máy
  đích bằng dữ liệu giả trước khi vận hành.
