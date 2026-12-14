using System.Globalization;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace MinhDuc.Core;

public sealed record DrugPrice(string DrugCode, string Name, long CatalogRevision, [property: JsonRequired] Money? Price);
public sealed record DrugPrices([property: JsonRequired] long Version, DrugPrice[] Items);
public sealed record SalePage<T>(T[] Items, long? Next);
public sealed record SaleOrder(long VisitId, long PatientId, string PatientName, long RxVersion, OrderLine[] Lines,
    string? PatientCode = null);
public sealed record OrderLine(string DrugCode, string Name, string? Unit, long Prescribed,
    [property: JsonRequired] long Sold, [property: JsonRequired] long Available, [property: JsonRequired] Money? Price)
{
    public long Limit => Price is { Dong: > 0 } && !string.IsNullOrWhiteSpace(Unit)
        ? Math.Min(checked(Prescribed - Sold), Available) : 0;
}

public sealed record SaleLot(long LotId, string LotNumber, DateOnly ExpiresOn, long Quantity)
{
    public override string ToString() => $"Lô {LotNumber} · Hạn {ExpiresOn:dd/MM/yyyy} · SL {Quantity}";
}

public sealed record SaleLine(string DrugCode, string Name, string Unit, [property: JsonRequired] Money Price,
    long Quantity, [property: JsonRequired] Money Net, SaleLot[] Lots, long Returned = 0);
public sealed record DrugSale(long SaleId, long VisitId, long PatientId, string PatientName, long RxVersion,
    long PriceVersion, [property: JsonRequired] Money Gross, [property: JsonRequired] Money Discount,
    [property: JsonRequired] Money Total, string Method, string? TransactionCode, string Seller,
    DateTimeOffset PaidAt, [property: JsonRequired] Money Refunded, string Status,
    [property: JsonRequired] long PrintCount, DateTimeOffset? PrintedAt, SaleLine[] Lines, long? PendingId = null, string? PatientCode = null, string? VisitStatus = null);

public sealed record ReturnLine(string DrugCode, string Name, long Quantity, [property: JsonRequired] Money Amount,
    SaleLot[] Lots, string? Unit = null);
public sealed record SaleReturn(long RequestId, long SaleId, ReturnLine[] Lines, [property: JsonRequired] Money Amount,
    string Reason, string Status, long ActorId, string? Method = null, string? TransactionCode = null, long? RefundId = null);
public sealed record ReturnDisposal(long RefundId, long SaleId, string DrugCode, string Name, string Unit,
    long LotId, string LotNumber, DateOnly ExpiresOn, long Quantity, string Reason, DateTimeOffset CreatedAt,
    [property: JsonRequired] bool Acknowledged, DateTimeOffset? AcknowledgedAt, string? AcknowledgedBy,
    string? AcknowledgmentReason);

public sealed class SaleError(string message, string field = "") : Exception(message)
{
    public string Field { get; } = field;
}

public static class SaleRules
{
    public static string Status(string value) => value switch
    {
        "paid" => "Đã thu", "partial_return" => "Đã trả một phần", "returned" => "Đã trả hết",
        "cancelled" => "Đã hủy", "pending" => "Chờ duyệt", "approved" => "Đã duyệt",
        "rejected" => "Đã từ chối", _ => throw new JsonException()
    };

    public static string Row(string code) => "quantity:" + code;

    internal static long Quantity(string code, string value, long limit)
    {
        if (!long.TryParse(value.Trim(), NumberStyles.None, CultureInfo.InvariantCulture, out var count)
            || count < 0 || count > limit)
            throw new SaleError($"Nhập số nguyên từ 0 đến {limit}.", Row(code));
        return count;
    }

    internal static Money Amount(string text, string field)
    {
        try
        {
            var amount = Money.Parse(text);
            if (amount.Dong > 0) return amount;
        }
        catch (BillingError) { }
        throw new SaleError("Nhập số đồng nguyên dương trong giới hạn cho phép.", field);
    }

    internal static string Reason(string value)
    {
        try { return BillingRules.Reason(value); }
        catch (BillingError error) { throw new SaleError(error.Message, "reason"); }
    }

    internal static string? Reference(string method, string value)
    {
        try { return BillingRules.Transaction(method, value); }
        catch (BillingError error) { throw new SaleError(error.Message, "transaction_code"); }
    }

    internal static bool ValidLots(SaleLot[] lots, long quantity) =>
        lots is { Length: > 0 } && lots.All(x => x.LotId > 0 && x.ExpiresOn != default &&
            !string.IsNullOrWhiteSpace(x.LotNumber) && x.Quantity > 0) &&
        lots.Select(x => x.LotId).Distinct().Count() == lots.Length && lots.Sum(x => x.Quantity) == quantity;

    // The server allocates returns in original dispensing order after previously
    // returned units. Show that exact physical lot expectation before requesting.
    internal static IEnumerable<SaleLot> ExpectedReturn(SaleLine line, long quantity)
    {
        var skip = line.Returned;
        foreach (var lot in line.Lots)
        {
            if (skip >= lot.Quantity) { skip -= lot.Quantity; continue; }
            var take = Math.Min(quantity, lot.Quantity - skip);
            yield return lot with { Quantity = take };
            quantity -= take;
            if (quantity == 0) yield break;
            skip = 0;
        }
        throw new SaleError("Không đủ số lượng theo lô gốc.", Row(line.DrugCode));
    }

    internal static void CheckLines(SaleLine[] lines, Money gross, Money discount, Money total)
    {
        if (lines is not { Length: > 0 } || lines.Select(x => x.DrugCode).Distinct().Count() != lines.Length ||
            lines.Any(x => string.IsNullOrWhiteSpace(x.DrugCode) || string.IsNullOrWhiteSpace(x.Name) ||
                string.IsNullOrWhiteSpace(x.Unit) || x.Quantity <= 0 || x.Price.Dong <= 0 ||
                x.Net.Dong > checked(x.Price.Dong * x.Quantity) || x.Returned < 0 || x.Returned > x.Quantity ||
                !ValidLots(x.Lots, x.Quantity)) ||
            lines.Sum(x => checked(x.Price.Dong * x.Quantity)) != gross.Dong ||
            lines.Sum(x => x.Net.Dong) != total.Dong || total.Plus(discount) != gross)
            throw new SaleError("Dòng thuốc, tổng tiền hoặc phân bổ lô không khớp. Tải lại để đối chiếu.");
    }

    internal static void CheckReceipt(DrugSale sale)
    {
        CheckLines(sale.Lines, sale.Gross, sale.Discount, sale.Total);
        if (sale.SaleId <= 0 || sale.VisitId <= 0 || sale.PatientId <= 0 || sale.PriceVersion <= 0 ||
            sale.RxVersion <= 0 || string.IsNullOrWhiteSpace(sale.PatientName) || sale.PaidAt == default ||
            string.IsNullOrWhiteSpace(sale.Seller) || sale.Method is not ("cash" or "transfer") ||
            sale.Method == "transfer" && string.IsNullOrWhiteSpace(sale.TransactionCode) ||
            sale.Refunded.Dong > sale.Total.Dong || sale.PrintCount < 0 ||
            sale.Status is not ("paid" or "partial_return" or "returned" or "cancelled") ||
            sale.Status is "paid" or "cancelled" && (sale.Refunded.Dong != 0 || sale.Lines.Any(x => x.Returned != 0)) ||
            sale.Status == "returned" && (sale.Refunded != sale.Total || sale.Lines.Any(x => x.Returned != x.Quantity)))
            throw new SaleError("Biên lai thuốc không hợp lệ. Kiểm tra lại phiếu bán.");
    }

    internal static IEnumerable<string> Describe(SaleLine[] lines)
    {
        foreach (var row in lines)
        {
            yield return $"{row.DrugCode} · {row.Name} · {row.Quantity} {row.Unit} × {row.Price} · Sau giảm: {row.Net}";
            foreach (var lot in row.Lots) yield return "   " + lot;
            if (row.Returned > 0) yield return $"   Đã trả {row.Returned} {row.Unit}";
        }
    }

    public static SaleError Explain(Exception error)
    {
        if (error is SaleError local) return local;
        if (error is OverflowException) return new("Số lượng hoặc số tiền vượt giới hạn.");
        if (error is not ClinicProblem p) return new(BillingDesk.Message(error));
        var field = p.Problem?.Field ?? "";
        if (p.Problem?.DrugCode is string code) field = Row(code);
        return p.Problem?.Code switch
        {
            "TRANSFER_CODE_DUPLICATE" or "BILL_TRANSACTION_REQUIRED" =>
                new(BillingDesk.Message(error), "transaction_code"),
            "BILL_REASON_REQUIRED" => new("Nhập lý do hợp lệ.", "reason"),
            "STOCK_UNVERIFIED" => new("Danh mục thuốc chưa được xác minh. Không thể cấp thuốc.", field),
            "SALE_PRICE_MISSING" => new("Thuốc chưa có giá. Liên hệ quản lý.", field),
            "SALE_RX_LOCKED" => new("Chỉ bán đơn của lượt đã hoàn tất. Tải lại danh sách.", field),
            "SALE_QUANTITY" => new("Số lượng vượt phần còn được mua hoặc được trả.", field),
            "SALE_LINE_INVALID" => new("Thuốc không thuộc phiếu hoặc chọn trùng dòng.", field),
            "SALE_PRICE_INVALID" => new("Kiểm tra đơn giá thuốc nguyên dương và giới hạn thành tiền.", field),
            "STOCK_SHORTAGE" => new("Thiếu tồn khả dụng cho số lượng đã chọn.", field),
            "CONTROLLED_RECONFIRM" or "CONTROLLED_IDENTITY_IN_STOCK" or "CONTROLLED_UNCONFIGURED" or "CONTROLLED_LIMIT" =>
                new(ControlledDrug.Blocked(p.Problem.Code), field),
            "STOCK_STALE" or "STALE_VERSION" => new("Đơn, giá hoặc phân bổ lô đã đổi. Tải lại và xác nhận lại.", field),
            "IDEMPOTENCY_CONFLICT" => new("Thao tác đã được xử lý. Đối chiếu phiếu gốc trước khi tiếp tục."),
            _ => new(BillingDesk.Message(error), field)
        };
    }
}
