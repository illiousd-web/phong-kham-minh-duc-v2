using System.Globalization;
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace MinhDuc.Core;

// Amounts never go through a NumberBox, formatting conversion or JSON real.
[JsonConverter(typeof(DongConverter))]
public readonly record struct Money
{
    public long Dong { get; }
    public Money(long dong) => Dong = dong >= 0 ? dong : throw new ArgumentOutOfRangeException(nameof(dong));
    public Money Plus(Money other) => new(checked(Dong + other.Dong));

    public override string ToString() =>
        Dong.ToString("N0", CultureInfo.InvariantCulture).Replace(',', '.') + " đ";

    public static Money Parse(string text)
    {
        var parts = text.Trim().Split('.');
        if (parts[0].Length == 0 || (parts.Length > 1 && (parts[0].Length > 3 ||
                parts.Skip(1).Any(x => x.Length != 3))) ||
            parts.Any(x => !x.All(char.IsAsciiDigit)) ||
            !long.TryParse(string.Concat(parts), NumberStyles.None, CultureInfo.InvariantCulture, out var n))
            throw new BillingError("Nhập đồng nguyên không âm, ví dụ 125000 hoặc 125.000. Kiểm tra giới hạn số tiền.");
        return new Money(n);
    }
}

public sealed class DongConverter : JsonConverter<Money>
{
    public override Money Read(ref Utf8JsonReader reader, Type type, JsonSerializerOptions options) =>
        reader.TokenType == JsonTokenType.Number && reader.TryGetInt64(out var n) && n >= 0
            ? new Money(n) : throw new JsonException();
    public override void Write(Utf8JsonWriter writer, Money value, JsonSerializerOptions options) =>
        writer.WriteNumberValue(value.Dong);
}

public sealed class BillingError(string message) : Exception(message);

public sealed record ServicePrice(string Code, string Name, [property: JsonRequired] Money Price);
public sealed record PriceList([property: JsonRequired] long Version, DateTimeOffset? EffectiveAt,
    long? CreatedBy, ServicePrice[] Items);

public sealed record Bill(long VisitId, long VisitVersion, string VisitStatus, long PatientId, string Code,
    string FullName, string ServiceDate, long? ExamRevision, string Status, [property: JsonRequired] long Version,
    long? ReceiptId, long? PriceVersion, ServicePrice[] Items, Money? Total, Money? Discount,
    Money? Due, Money? Paid, Money? Refund, string? Method, string? TransactionCode,
    string? Collector, DateTimeOffset? PaidAt, [property: JsonRequired] long PrintCount,
    DateTimeOffset? PrintedAt, string? RefundMethod = null, string? RefundTransactionCode = null)
{
    public bool IsCollected => Status is "paid" or "cancelled" or "refunded";
    public bool CanSelect => Status == "pending" && Discount is { Dong: 0 };
    public bool CanPay => Status == "pending" && ReceiptId is > 0 && Items.Length > 0 && Due.HasValue;
    public bool Anomaly => Status == "anomaly";
    public string Label => $"Lượt #{VisitId} · {Code} · {FullName}";
}

public static class BillingRules
{
    public static string Status(string state) => state switch
    {
        "pending" => "Chờ thu tiền", "active" => "Chưa khám xong",
        "paid" => "Đã thu", "cancelled" => "Đã hủy phiếu thu",
        "refunded" => "Đã hoàn tiền", "no_charge" => "Không thu",
        _ => "Cần kiểm tra · CHƯA XÁC ĐỊNH"
    };

    public static string Method(string? method) => method switch
    {
        "cash" => "Tiền mặt", "transfer" => "Chuyển khoản", _ => throw new JsonException()
    };

    public static string Time(DateTimeOffset? time) => time?.ToOffset(TimeSpan.FromHours(7))
        .ToString("dd/MM/yyyy HH:mm:ss", CultureInfo.InvariantCulture) ?? "—";

    // Reject invisible-only input and direction overrides before confirmation.
    internal static bool Visible(string text, int limit)
    {
        var runes = text.EnumerateRunes();
        if (runes.Count() > limit || runes.Any(r => Rune.GetUnicodeCategory(r)
            is UnicodeCategory.Control or UnicodeCategory.Format)) return false;
        return text.Normalize(NormalizationForm.FormKD).EnumerateRunes().Any(r =>
            !Rune.IsWhiteSpace(r) && Rune.GetUnicodeCategory(r) is not
                (UnicodeCategory.NonSpacingMark or UnicodeCategory.SpacingCombiningMark or
                 UnicodeCategory.EnclosingMark or UnicodeCategory.Control or UnicodeCategory.Format) &&
            r.Value is not (0x115f or 0x1160 or 0x2065 or 0x2800 or >= 0xfff0 and <= 0xfff8 or
                >= 0xe0000 and <= 0xe0fff));
    }

    public static string Reason(string value)
    {
        if (!Visible(ClinicRules.Clean(value), 500)) throw new BillingError("Nhập lý do từ 1 đến 500 ký tự.");
        return ClinicRules.Clean(value);
    }

    public static string? Transaction(string method, string value)
    {
        if (method == "cash") return null;
        if (method != "transfer") throw new BillingError("Chọn phương thức thanh toán.");
        // Keep the bank's exact text. Only the server derives a uniqueness key.
        var runes = value.EnumerateRunes();
        if (runes.Count() is < 1 or > 100 || runes.Any(r =>
            Rune.GetUnicodeCategory(r) is UnicodeCategory.Control or UnicodeCategory.LineSeparator
                or UnicodeCategory.ParagraphSeparator ||
            Rune.GetUnicodeCategory(r) == UnicodeCategory.Format &&
                r.Value is not (0x00AD or 0x200B or 0x200C or 0x200D or 0x2060 or 0xFEFF)) ||
            !value.Normalize(NormalizationForm.FormKD).EnumerateRunes().Any(Rune.IsLetterOrDigit))
            throw new BillingError("Nhập mã chuyển khoản có chữ hoặc số, tối đa 100 ký tự, không dùng ký tự điều khiển.");
        return value;
    }

    public static void ValidatePrices(ServicePrice[] items)
    {
        if (items is not { Length: >= 1 and <= 30 } ||
            !items.Any(x => x is { Code: "KHAM", Name: "Khám bệnh" }))
            throw new BillingError("Bảng giá cần 1–30 dịch vụ, gồm KHAM · Khám bệnh.");
        var keys = new HashSet<string>();
        foreach (var item in items)
        {
            if (item.Code.Length is < 1 or > 24 ||
                item.Code.Any(c => !char.IsAsciiLetterUpper(c) && !char.IsAsciiDigit(c) && c is not ('_' or '-')) ||
                !keys.Add(item.Code))
                throw new BillingError("Mã dịch vụ phải duy nhất, 1–24 ký tự A–Z, 0–9, gạch ngang hoặc gạch dưới.");
            if (!Visible(item.Name, 80) || item.Price.Dong == 0)
                throw new BillingError($"Kiểm tra {item.Code}: tên 1–80 ký tự và đơn giá lớn hơn 0 đ.");
        }
    }

    // Reserved price rows remain visible to pricing staff. Only a physician's
    // order creates a payable CLS item; never offer one as a manual K13 line.
    public static bool IsGeneralService(ServicePrice row) =>
        !row.Code.StartsWith("CLS_", StringComparison.Ordinal);

    public static string[] DefaultSelection(Bill bill, PriceList prices) =>
        bill.Items.Length == 0 ? prices.Items.Where(x => x.Code == "KHAM").Select(x => x.Code).ToArray() :
        bill.Items.Select(x => x.Code).Intersect(prices.Items.Where(IsGeneralService).Select(x => x.Code)).ToArray();

    // Selection estimate only. Payment always uses the server's approved due.
    public static Money Estimate(PriceList prices, string[] codes)
    {
        if (codes.Length is < 1 or > 20 || codes.Distinct().Count() != codes.Length)
            throw new BillingError("Chọn từ 1 đến 20 dịch vụ khác nhau.");
        var sum = new Money(0);
        foreach (var code in codes)
        {
            var item = prices.Items.FirstOrDefault(x => IsGeneralService(x) && x.Code == code)
                ?? throw new BillingError("Dịch vụ không thuộc bảng giá đang áp dụng.");
            try { sum = sum.Plus(item.Price); }
            catch (OverflowException) { throw new BillingError("Tổng vượt giới hạn tiền. Không thể lập phiếu."); }
        }
        return sum;
    }

    public static void CheckReceipt(Bill bill)
    {
        if (!bill.IsCollected || bill.ReceiptId is not > 0 || bill.Items.Length == 0 ||
            bill.Paid is null || bill.Total is null || bill.Discount is null || bill.PaidAt is null ||
            string.IsNullOrWhiteSpace(bill.Collector) || bill.Method is not ("cash" or "transfer") ||
            bill.Method == "transfer" && string.IsNullOrWhiteSpace(bill.TransactionCode) ||
            bill.Status == "refunded" && (bill.Refund is not { Dong: > 0 } ||
                bill.RefundMethod is not ("cash" or "transfer") ||
                bill.RefundMethod == "transfer" && string.IsNullOrWhiteSpace(bill.RefundTransactionCode)))
            throw new BillingError("Dữ liệu biên lai chưa đầy đủ. Tải lại phiếu trước khi in.");
    }
}
