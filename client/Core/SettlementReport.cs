using System.Globalization;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace MinhDuc.Core;

// Financial projections are server-day snapshots. Rows and counts are never
// regrouped using the workstation calendar. Net revenue and cash may be negative.
[JsonNumberHandling(JsonNumberHandling.Strict)]
public sealed record SettlementEntry(string Source, long? RecordId, long? VisitId, string Kind,
    long? Amount, string? Method, DateTimeOffset At, long? ActorId, string? Reason,
    DateOnly? OriginalDay, long? EventId, long? AppliedDiscount)
{
    public string Label => (Source switch
    {
        "ksk" => "Khám đoàn", "service" => "Dịch vụ", "cls" => "Chỉ định CLS", "drug" => "Thuốc", _ => throw new JsonException()
    }) + (RecordId.HasValue ? $" #{RecordId}" : "") + (VisitId.HasValue ? $" · Lượt #{VisitId}" : "");

    [JsonIgnore]
    public bool CanCorrect => (Source is "service" or "drug") && Kind == "payment" && RecordId > 0 && Amount > 0;

    public string Describe()
    {
        var action = Kind switch
        {
            "payment" => "Thu", "discount" => "Duyệt giảm", "cancel" => "Hủy",
            "refund" => "Hoàn", "no_charge" => "Không thu", "pending" => "Chờ thu",
            "correction" => "Điều chỉnh", _ => throw new JsonException()
        };
        return $"{Label} · {action}" + (EventId.HasValue ? $" #{EventId}" : "") +
            (OriginalDay.HasValue ? $" · Kỳ gốc {OriginalDay:dd/MM/yyyy}" : "") +
            (Amount is long amount ? $" · {SettlementReport.Dong(amount)}" : " · Chưa có giá") +
            (AppliedDiscount is > 0 ? $" · Giảm khi thu {SettlementReport.Dong(AppliedDiscount)}" : "") +
            (Method is not null ? $" · {BillingRules.Method(Method)}" : "") +
            $" · {BillingRules.Time(At)}" + (ActorId.HasValue ? $" · TK #{ActorId}" : "") +
            (Reason is null ? "" : $" · {Reason}");
    }
}

[JsonNumberHandling(JsonNumberHandling.Strict)]
public sealed record TransferCheck(string Source, long RecordId, string TransactionCode, string CodeKey,
    [property: JsonRequired] long Amount, [property: JsonRequired] bool Matched,
    [property: JsonRequired] bool Duplicate, [property: JsonRequired] bool Cancelled,
    long? ActorId, DateTimeOffset? MatchedAt, long? ReceiptId = null)
{
    public string Describe()
    {
        var kind = Source switch
        {
            "ksk_payment" => "Thu khám đoàn", "ksk_refund" => "Hoàn khám đoàn",
            "service_payment" => "Thu dịch vụ", "service_refund" => "Hoàn dịch vụ",
            "cls_payment" => "Thu CLS", "cls_refund" => "Hoàn CLS",
            "drug_sale" => "Bán thuốc", "drug_refund" => "Hoàn thuốc", _ => throw new JsonException()
        };
        return $"{TransactionCode} · {kind} #{RecordId}" +
            (Source == "drug_refund" ? $" · Phiếu bán #{ReceiptId}" : "") +
            (Source is "cls_payment" or "cls_refund" ? $" · Chỉ định CLS #{ReceiptId}" : "") +
            $" · {SettlementReport.Dong(Amount)} · " +
            (Matched ? "Đã khớp" : ActorId.HasValue ? "Chưa khớp" : "Chưa đối chiếu") +
            (Cancelled ? " · PHIẾU ĐÃ HỦY" : "") + (Duplicate ? " · TRÙNG MÃ" : "") +
            (ActorId.HasValue ? $" · TK #{ActorId} · {BillingRules.Time(MatchedAt)}" : "");
    }
}

[JsonNumberHandling(JsonNumberHandling.Strict)]
public sealed record SettlementLot(string Kind, long? SaleId, long? RefundId, long? DocumentId,
    long LotId, string DrugCode, string Name, string LotNumber, DateOnly ExpiresOn, long Quantity,
    string Unit, DateTimeOffset At)
{
    public string Describe()
    {
        var kind = Kind switch
        {
            "sale" => "Bán", "return" => "Trả", "disposal" => "Hủy thuốc trả",
            "stock_disposal" => "Hủy kho", "stock_disposal_reversal" => "Đảo hủy kho",
            "cancel" => "Hủy phiếu bán (không nhập lại)", _ => throw new JsonException()
        };
        return kind + (SaleId.HasValue ? $" · Phiếu bán #{SaleId}" : "") +
            (RefundId.HasValue ? $" · Hoàn #{RefundId}" : "") + (DocumentId.HasValue ? $" · CT #{DocumentId}" : "") +
            $" · {DrugCode} · {Name} · Lô {LotNumber} (#{LotId}) · Hạn {ExpiresOn:dd/MM/yyyy}" +
            $" · {Quantity} {Unit} · {BillingRules.Time(At)}";
    }
}

public sealed record SettlementCashier(long Id, string DisplayName);

[JsonNumberHandling(JsonNumberHandling.Strict)]
public sealed record SettlementDay
{
    public required DateOnly Day { get; init; }
    public required DateOnly ServerToday { get; init; }
    public required string Status { get; init; }
    public required string Version { get; init; }
    public required bool Stale { get; init; }
    public long? AssignedTo { get; init; }
    public long? PreviousReceptionistId { get; init; }
    public long? ResponsibleId { get; init; }
    public long? AssignedBy { get; init; }
    public DateTimeOffset? AssignedAt { get; init; }
    public string? AssignmentReason { get; init; }
    public SettlementCashier[]? EligibleReceptionists { get; init; }
    public long? HandoverId { get; init; }
    public long? HandoverBy { get; init; }
    public DateTimeOffset? HandedAt { get; init; }
    public long? ReturnedBy { get; init; }
    public DateTimeOffset? ReturnedAt { get; init; }
    public long? ClosedBy { get; init; }
    public DateTimeOffset? ClosedAt { get; init; }
    public string? Reason { get; init; }
    public long? SubmittedCash { get; init; }
    public long? CountedCash { get; init; }
    public long? CashDifference { get; init; }
    public required long Unmatched { get; init; }
    public required long Cash { get; init; }
    public required long Transfer { get; init; }
    public long? ServiceRevenue { get; init; }
    public long? DrugRevenue { get; init; }
    public long? Discount { get; init; }
    public long? Cancel { get; init; }
    public long? Refund { get; init; }
    public long? NoCharge { get; init; }
    public long? NoChargeCount { get; init; }
    public required long Pending { get; init; }
    public required long PendingCount { get; init; }
    public required long PendingUnpricedCount { get; init; }
    public long? Correction { get; init; }
    public required SettlementEntry[] Rows { get; init; }
    public required TransferCheck[] Transfers { get; init; }
    public required SettlementLot[] Lots { get; init; }

    [JsonIgnore]
    public string State => Status switch
    {
        "open" => "Chưa bàn giao", "submitted" => Stale ? "Sổ đã thay đổi · Cần trả lại" : "Chờ quản lý chốt",
        "returned" => "Yêu cầu bàn giao lại", "closed" => "Đã chốt · Khóa vĩnh viễn",
        _ => throw new JsonException()
    };

    internal void Validate(DateOnly expected, bool full = false)
    {
        if (Day == default || Day != expected || ServerToday < Day || string.IsNullOrWhiteSpace(Version) ||
            full && (ServiceRevenue is null || DrugRevenue is null || Discount is null || Cancel is null ||
                Refund is null || NoCharge is null || NoChargeCount is null || Correction is null) ||
            Rows is null || Lots is null || Transfers is null || Unmatched != Transfers.LongCount(t => !t.Matched) ||
            Transfers.Any(t => string.IsNullOrWhiteSpace(t.TransactionCode) || string.IsNullOrWhiteSpace(t.CodeKey) ||
                t.RecordId <= 0 || t.Matched && (t.ActorId is not > 0 || t.MatchedAt is null)) ||
            CountedCash is < 0 || PendingCount < 0 || PendingUnpricedCount < 0 || PendingUnpricedCount > PendingCount ||
            Status is "submitted" or "closed" or "returned" && (HandoverId is not > 0 || HandoverBy is not > 0 ||
                CountedCash is null || SubmittedCash is null || CashDifference is null ||
                CashDifference != checked(CountedCash - SubmittedCash) ||
                Status != "returned" && !Stale && SubmittedCash != Cash))
            throw new JsonException();
        _ = State;
    }

    public IEnumerable<string> Handover()
    {
        if (AssignedTo.HasValue)
        {
            yield return PreviousReceptionistId.HasValue
                ? $"Lễ tân phụ trách: TK #{PreviousReceptionistId} → TK #{AssignedTo}"
                : $"Lễ tân phụ trách: TK #{AssignedTo}";
            if (AssignedBy.HasValue) yield return $"Phân công: TK #{AssignedBy} · {BillingRules.Time(AssignedAt)} · {AssignmentReason}";
        }
        if (HandoverId.HasValue)
            yield return $"Bàn giao #{HandoverId} · TK #{HandoverBy} · {BillingRules.Time(HandedAt)}";
        if (ReturnedBy.HasValue) yield return $"Trả lại · TK #{ReturnedBy} · {BillingRules.Time(ReturnedAt)}";
        if (ClosedBy.HasValue) yield return $"Chốt · TK #{ClosedBy} · {BillingRules.Time(ClosedAt)}";
        yield return $"Tiền mặt theo sổ hiện tại {SettlementReport.Dong(Cash)}";
        if (SubmittedCash.HasValue)
            yield return $"Sổ lúc bàn giao {SettlementReport.Dong(SubmittedCash)} · Đếm thực tế {SettlementReport.Dong(CountedCash)}" +
                $" · Lệch {SettlementReport.Dong(CashDifference)}";
        yield return $"Chuyển khoản {SettlementReport.Dong(Transfer)} · Chưa khớp {Unmatched}/{Transfers.Length} mã";
        yield return SettlementReport.Pending(this);
        if (!string.IsNullOrWhiteSpace(Reason)) yield return $"Lý do: {Reason}";
    }
}

public sealed record SettlementReport(SettlementDay[] Days)
{
    // Signed Int64, including long.MinValue. Never round through floating point.
    public static string Dong(long? value) => value is long n
        ? n.ToString("N0", CultureInfo.InvariantCulture).Replace(',', '.') + " đ" : "—";

    public string Period => $"{Days[0].Day:dd/MM/yyyy} – {Days[^1].Day:dd/MM/yyyy} · Giờ Việt Nam (UTC+7)";

    internal static string Pending(SettlementDay d) =>
        $"Chờ thu cuối ngày: {d.PendingCount} khoản · Đã có giá {Dong(d.Pending)} · Chưa có giá {d.PendingUnpricedCount} lượt";

    public IEnumerable<string> Totals()
    {
        // An unpaid visit can carry forward. Only the closing balance of the
        // last day belongs on the headline; each day retains its own details.
        var services = Days.Sum(d => d.ServiceRevenue);
        var sales = Days.Sum(d => d.DrugRevenue);
        yield return $"DOANH THU THUẦN {Dong(checked(services + sales))} · Dịch vụ (gồm CLS, khám đoàn) {Dong(services)} · Thuốc {Dong(sales)}";
        yield return $"Giảm khi thu {Dong(Days.Sum(d => d.Discount))} · Hủy {Dong(Days.Sum(d => d.Cancel))}" +
            $" · Hoàn {Dong(Days.Sum(d => d.Refund))} · Điều chỉnh {Dong(Days.Sum(d => d.Correction))}";
        yield return $"Không thu {Days.Sum(d => d.NoChargeCount)} khoản · {Dong(Days.Sum(d => d.NoCharge))} · {Pending(Days[^1])}";
        yield return $"Tiền mặt {Dong(Days.Sum(d => d.Cash))} · Chuyển khoản {Dong(Days.Sum(d => d.Transfer))}" +
            $" · Chưa khớp {Days.Sum(d => d.Unmatched)} mã";
        yield return $"Đã chốt {Days.Count(d => d.Status == "closed")}/{Days.Length} ngày · Xem lệch từng ngày, không bù trừ.";
    }

    public static IEnumerable<string> Detail(SettlementDay d)
    {
        yield return $"NGÀY {d.Day:dd/MM/yyyy} · {d.State}";
        yield return $"Dịch vụ (gồm CLS, khám đoàn) {Dong(d.ServiceRevenue)} · Thuốc {Dong(d.DrugRevenue)} · Giảm khi thu {Dong(d.Discount)}";
        yield return $"Hủy {Dong(d.Cancel)} · Hoàn {Dong(d.Refund)} · Điều chỉnh {Dong(d.Correction)}" +
            $" · Không thu {d.NoChargeCount} khoản ({Dong(d.NoCharge)})";
        foreach (var line in d.Handover()) yield return line;
        yield return $"CHI TIẾT CHỨNG TỪ ({d.Rows.Length})";
        foreach (var row in d.Rows) yield return row.Describe();
        yield return $"ĐỐI CHIẾU CHUYỂN KHOẢN ({d.Transfers.Length})";
        foreach (var code in d.Transfers) yield return code.Describe();
        yield return $"THUỐC THEO LÔ ({d.Lots.Length})";
        foreach (var lot in d.Lots) yield return lot.Describe();
    }
}

public sealed record CorrectionHistory(CorrectionEvent[] Entries, [property: JsonRequired] bool More);

[JsonNumberHandling(JsonNumberHandling.Strict)]
public sealed record CorrectionEvent(long Id, DateOnly Day, DateOnly OriginalDay, long ActorId,
    DateTimeOffset At, string Reason, long Amount, [property: JsonRequired] long AmountBefore,
    [property: JsonRequired] long AmountAfter)
{
    public string Describe() => $"#{Id} · {BillingRules.Time(At)} · TK #{ActorId} · " +
        $"{SettlementReport.Dong(AmountBefore)} → {SettlementReport.Dong(AmountAfter)} " +
        $"({SettlementReport.Dong(Amount)}) · {Reason}";
}
