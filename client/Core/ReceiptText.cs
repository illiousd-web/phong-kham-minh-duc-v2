namespace MinhDuc.Core;

// F4 shows only a watermarked preview. A printable document requires a fresh,
// numbered server issuance and uses its immutable payment snapshot throughout.
public sealed partial class ReceiptText
{
    public string Heading { get; }
    public string Stamp { get; }
    public IReadOnlyList<string> Lines { get; }
    public bool IsPreview { get; }

    public static ReceiptText Preview(Bill bill) => new(bill, true);
    public static ReceiptText Issued(Bill bill) => new(bill, false);

    private ReceiptText(Bill bill, bool preview)
    {
        BillingRules.CheckReceipt(bill);
        if (!preview && (bill.PrintCount < 1 || bill.PrintedAt is null))
            throw new BillingError("Chưa có lượt in do máy chủ cấp.");
        IsPreview = preview;
        Heading = $"PHÒNG KHÁM MINH ĐỨC   ·   BIÊN LAI THU TIỀN   ·   Số {bill.ReceiptId}";
        var reprint = bill.PrintCount > (preview ? 0 : 1) || bill.Status != "paid";
        var mark = reprint ? "IN LẠI" : "BẢN GỐC";
        Stamp = (preview ? "XEM TRƯỚC · " + (reprint ? "IN LẠI" : "CHƯA IN") :
            $"{mark} · Lần {bill.PrintCount} · {BillingRules.Time(bill.PrintedAt)}") +
            " · " + BillingRules.Status(bill.Status).ToUpperInvariant();
        var lines = new List<string>
        {
            $"Bệnh nhân: {bill.FullName} · Mã {bill.Code}",
            $"Lượt #{bill.VisitId} · Ngày khám {bill.ServiceDate} · Bảng giá v{bill.PriceVersion}",
            "DỊCH VỤ   /   ĐƠN GIÁ (đồng)"
        };
        lines.AddRange(bill.Items.Select((x, i) => $"{i + 1}. {x.Name} ({x.Code})   ·   {x.Price}"));
        lines.Add($"Cộng dịch vụ: {bill.Total}   ·   Giảm giá: {bill.Discount}");
        lines.Add($"TỔNG ĐÃ THU: {bill.Paid}   ·   {BillingRules.Method(bill.Method)}");
        if (bill.Method == "transfer") lines.Add($"Mã giao dịch: {bill.TransactionCode}");
        lines.Add($"Người thu: {bill.Collector}   ·   Thời gian thu: {BillingRules.Time(bill.PaidAt)}");
        if (bill.Status == "refunded")
        {
            lines.Add($"Đã hoàn: {bill.Refund}   ·   {BillingRules.Method(bill.RefundMethod)}");
            if (bill.RefundMethod == "transfer") lines.Add($"Mã giao dịch hoàn: {bill.RefundTransactionCode}");
        }
        lines.Add("Thời gian theo giờ Việt Nam (UTC+7).");
        Lines = lines.AsReadOnly();
    }
}
