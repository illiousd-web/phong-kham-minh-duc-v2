# K24 · Sổ thuốc phải kiểm soát đặc biệt

**Chỉ để rà soát và nghiệm thu nội bộ. Không dùng bản này như sổ/báo cáo pháp lý đã nghiệm thu. Không có giới hạn pháp lý cài sẵn.** [Thông tư 18/2026/TT-BYT chính thức, Công báo số 329](https://congbao.chinhphu.vn/van-ban/thong-tu-so-18-2026-tt-byt-469674/65587.htm). Hiệu lực chung 16/07/2026, có ngoại lệ tại Điều 16; phải kiểm lại hiệu lực và văn bản được dẫn chiếu trước khi đưa vào sử dụng thật.

| Nguồn cần đối chiếu | K24 đã hỗ trợ | Phần phải xác nhận/bổ sung trước vận hành |
| --- | --- | --- |
| Điều 1–2, các danh mục và bảng hàm lượng/nồng độ | Gắn nhóm của thuốc với mã danh mục K8; có lịch sử ai gắn/sửa, thời điểm và lý do. | Người phụ trách chuyên môn xác minh từng mã, hàm lượng, dạng phối hợp, điều kiện cấm/hạn chế và phạm vi được phép tại cơ sở. Không tự phân loại theo tên, không tự chuyển bảng hàm lượng thành định mức số viên. |
| Điều 5–6, cấp phát/hủy/giao nhận | Giữ các quy trình K14/K15. Mỗi biến động kho có bút toán K24 trong cùng giao dịch. Hạn mức tác nghiệp kiểm ở cả xuất kho và cấp phát từ lượt khám. | Không thay thế phê duyệt nghiệp vụ, điều kiện người hành nghề, thủ tục hủy/giao nhận và hồ sơ nhận lại. K15 tiếp tục theo dõi hoàn/trả ngoài tồn kho; không khấu trừ lần hai. |
| Điều 7, 12, 14; Phụ lục VIII, IX, XV, XVI, XVIII, XIX theo loại cơ sở/thuốc | Xem sổ chi tiết theo ngày Việt Nam, thuốc, lô, chứng từ. Có tổng nhập/xuất, tồn đầu/cuối và đối chiếu tồn theo lô. | Chốt cơ sở thuộc phạm vi nào; đối chiếu cột, biểu mẫu, người ký và quy trình nộp/lưu. Báo cáo từ K24 là báo cáo nội bộ, không tự nộp và không thay thế biểu mẫu. |
| Điều 15, sổ điện tử và lưu trữ | Sổ bất biến ghi bổ sung, phân quyền, truy xuất, sao lưu/khôi phục K10. | Đối soát đầy đủ biểu mẫu, kỹ thuật xác nhận điện tử/chữ ký số, quy chế bảo mật, thời hạn lưu, bằng chứng toàn vẹn và nghiệm thu phục hồi. Đăng nhập/audit K24 không đồng nghĩa chữ ký số. |

## Luồng vận hành và quyền

1. Quản lý xem mục **Thuốc kiểm soát** của kho, đối chiếu danh mục và ghi phân loại có lý do. Migration 027 không tự đánh dấu mã nào và không cấp hạn mức. Mã chưa phân loại vẫn theo luồng K8/K14 hiện có để không phá thuốc thường. Tài liệu yêu cầu của repo có phạm vi M6 và bất biến BB-K3 nhưng chưa có định mức hay mẫu K24 đã nghiệm thu. **Không dùng dữ liệu thật trước khi người phụ trách rà danh mục và tồn đầu**.
2. Lúc phân loại lần đầu, hệ thống chốt tồn của từng lô đã có thành dòng `opening`, không sinh nhập hàng giả và không viết lại lịch sử trước mốc đó. Hạn mức ban đầu để trống. Trên danh mục hiện rõ **Chưa cấu hình**.
3. Chỉ **quản lý** đặt hoặc bỏ hạn mức; chỉ nhận số nguyên dương theo ĐVT tồn đã chốt của thuốc. Dùng ngay phiên bản đang xem và nhập lý do có căn cứ; dữ liệu cũ bị từ chối. Gửi cùng khóa và nội dung không tạo bản ghi mới. Trả về trống để dừng xuất/cấp phát. Không hỗ trợ hạ phân loại thành thuốc thường qua luồng này.
4. Hạn mức trong K24 là **tổng số đơn vị của một mã thuốc trên một chứng từ xuất/cấp phát**, tính gộp tất cả lô, không phải liều/chỉ định, hạn mức lũy kế theo người/ngày/toa, hay kết luận tuân thủ Thông tư. Không dùng hạn mức này để vượt qua cấm/hạn chế pháp lý khác. Cần người có thẩm quyền xác nhận phạm vi, đơn vị, trị số và căn cứ trước khi đặt. Khi chưa đặt, hệ thống từ chối xem trước và ghi thực tế xuất K14/cấp phát K15 với `CONTROLLED_UNCONFIGURED`; quá mức trả `CONTROLLED_LIMIT`. Nhập, kiểm kê, xử lý hủy/đảo hợp lệ vẫn phục vụ đối soát.
5. **Thủ kho và quản lý** xem sổ/tồn. **Thủ kho** nhập/xuất và lập yêu cầu điều chỉnh, hủy/hết hạn hoặc đảo chứng từ gốc ở màn Kho K14. **Quản lý khác người lập** duyệt. K24 không tạo đường ghi tay hoặc quyền cấp phát mới. Lễ tân K15 giữ phạm vi cấp phát theo luồng đơn hiện có, nhưng không được xem sổ nội bộ hay đổi hạn mức nếu không có vai phù hợp.

## Sổ và đối chiếu

- `controlled_policies` lưu lịch sử phân loại/hạn mức, lý do, người và thời điểm. `controlled_ledger` ghi nối tiếp theo lô, khóa phiên bản chính sách đã dùng; lấy chứng từ, nguồn nhập, lý do, bút toán gốc và liên kết đơn/cấp phát từ khóa ngoại K14/K15, không chép tên người bệnh. Bút toán đảo tham chiếu dòng gốc; nếu gốc trước phân loại, liên kết qua dòng kho K14 đã tồn tại.
- Giao dịch kho khóa thuốc theo quy ước K14; dữ liệu nguồn và sổ cùng thành công hoặc cùng rollback. Hạn mức kiểm theo cả chứng từ, không thể tách theo lô để qua kiểm. Dòng sổ lưu tồn trước, chênh lệch, tồn sau; tồn đầu khi phân loại được tách khỏi nhập trong thống kê.
- Tổng dòng sổ được đối chiếu với số dư hiện tại của chuỗi K14 trên từng lô, cùng ảnh chụp dữ liệu nhất quán. Sai lệch với **kiểm kê vật lý** xử lý bằng chứng từ điều chỉnh có lý do và duyệt, không tự coi số trên máy là số đã kiểm kê. Báo cáo trước khi phân loại không suy ra lịch sử K24.
- `POST /api/v2/controlled-stock/query`: `catalog` tìm theo mã/tên; `ledger` theo thuốc, lô và kỳ `yyyy-MM-dd` (đầu/cuối ngày theo Asia/Ho_Chi_Minh); `balance` đối chiếu tồn hiện tại. Kết quả phân trang, tổng kỳ không đổi theo trang. `POST /api/v2/controlled-stock/policy`: quản lý gửi `drug_code`, `group_code`, `version`, `max_quantity` (trống nếu chưa đặt) và `reason`; khóa gửi lại như kho K14. Kiểm lại báo cáo nếu có giao dịch mới trong khi xem nhiều trang.

## Migration và nghiệm thu

- Migration duy nhất của K24: `027.sql`, nâng từ schema 026; không sửa migration đã phát hành. Thực hiện sao lưu K10 và kiểm tra khôi phục trên môi trường giả lập trước khi nâng cấp. Lỗi trong migration rollback giao dịch; khôi phục lại phiên bản trước bằng bộ sao lưu schema 026 và phiên bản ứng dụng phù hợp, không hạ schema bằng xóa bảng có dữ liệu.
- Backup/restore K10 bao gồm chính sách, dòng sổ và các tham chiếu; sau khôi phục kiểm số dòng/chuỗi tồn, giới hạn đang đặt và audit. Không có migration, sao lưu hay triển khai nào trên dữ liệu thật trong PR này.
- Trước vận hành: xác nhận người phụ trách, danh mục kiểm soát, mốc tồn đầu/kiểm kê, căn cứ và phạm vi hạn mức; nghiệm thu mẫu pháp lý, quy trình ký, bảo mật/mã hóa, lưu trữ, hồ sơ đi kèm và luồng WinUI trên máy thật.
