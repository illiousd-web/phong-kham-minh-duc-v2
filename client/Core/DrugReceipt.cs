namespace MinhDuc.Core;

public sealed partial class ReceiptText
{
    public static ReceiptText Preview(DrugSale receipt) => new(receipt, true);
    internal static ReceiptText Issued(DrugSale receipt) => new(receipt, false);

    private ReceiptText(DrugSale receipt, bool preview)
    {
        SaleRules.CheckReceipt(receipt);
        if (!preview && (receipt.PrintCount < 1 || receipt.PrintedAt is null))
            throw new SaleError("Chưa được cấp bản in.");
        IsPreview = preview;
        Heading = $"PHÒNG KHÁM MINH ĐỨC   ·   BIÊN LAI BÁN THUỐC   ·   Số {receipt.SaleId}";
        var reprint = receipt.PrintCount > (preview ? 0 : 1) || receipt.Status != "paid";
        var mark = reprint ? "IN LẠI" : "BẢN GỐC";
        Stamp = (preview ? "XEM TRƯỚC · " + (reprint ? "IN LẠI" : "CHƯA IN") :
            $"{mark} · Lần {receipt.PrintCount} · {BillingRules.Time(receipt.PrintedAt)}") +
            " · " + SaleRules.Status(receipt.Status).ToUpperInvariant();
        var rows = new List<string>
        {
            $"Bệnh nhân: {receipt.PatientName} · {receipt.PatientCode ?? $"#{receipt.PatientId}"}",
            $"Đơn / lượt #{receipt.VisitId} v{receipt.RxVersion} · Bảng giá thuốc v{receipt.PriceVersion}"
        };
        rows.AddRange(SaleRules.Describe(receipt.Lines));
        rows.Add($"Tiền thuốc: {receipt.Gross} · Giảm giá: {receipt.Discount}");
        rows.Add($"TỔNG ĐÃ THU: {receipt.Total} · {BillingRules.Method(receipt.Method)}");
        if (receipt.Method == "transfer") rows.Add($"Mã giao dịch: {receipt.TransactionCode}");
        rows.Add($"Người bán: {receipt.Seller} · {BillingRules.Time(receipt.PaidAt)} (UTC+7)");
        if (receipt.Status is "returned" or "partial_return") rows.Add($"Đã hoàn: {receipt.Refunded}");
        Lines = rows.AsReadOnly();
    }
}
