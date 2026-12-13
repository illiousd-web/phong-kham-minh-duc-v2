using System.Text.Json;
using System.Text.Json.Serialization;

namespace MinhDuc.Core;

[JsonNumberHandling(JsonNumberHandling.Strict)]
public sealed record ClsAdjustment(long Id, string Kind, string Reason,
    [property: JsonRequired] Money Before, [property: JsonRequired] Money After,
    string? Method, DateTimeOffset RequestedAt, long RequesterId, string? Decision = null,
    DateTimeOffset? DecidedAt = null, long? DeciderId = null, string? DecisionReason = null)
{
    public static string KindLabel(string kind) => kind switch
    {
        "cancel" => "Hủy chỉ định", "no_charge" => "Không thu", "discount" => "Giảm giá",
        "refund" => "Hoàn tiền", _ => throw new JsonException()
    };

    public string Label => KindLabel(Kind);
    public string Details => $"#{Id} · {Label} · {Before} → {After}" +
        (Kind is "discount" or "refund" ? $" (chênh {new Money(Before.Dong - After.Dong)})" : "") +
        (Method is null ? "" : $" · {BillingRules.Method(Method)}") +
        $"\nĐề nghị: TK #{RequesterId} · {BillingRules.Time(RequestedAt)} · {Reason}" +
        (Decision is null ? "\nChờ duyệt" : $"\n{(Decision == "approve" ? "Đã duyệt" : "Đã từ chối")}: TK #{DeciderId} · {BillingRules.Time(DecidedAt)}" +
        (DecisionReason is null ? "" : $" · {DecisionReason}"));
    public override string ToString() => nameof(ClsAdjustment);

    internal bool Valid() =>
        Id > 0 && RequesterId > 0 && RequestedAt != default && !string.IsNullOrWhiteSpace(Reason) &&
        Before.Dong > After.Dong && (Kind switch
        {
            "cancel" or "no_charge" => After.Dong == 0 && Method is null,
            "discount" => After.Dong > 0 && Method is null,
            "refund" => Method is "cash" or "transfer",
            _ => false
        }) && (Decision switch
        {
            null => DecidedAt is null && DeciderId is null && DecisionReason is null,
            "approve" or "reject" => DecidedAt.HasValue && DeciderId > 0 &&
                (Decision == "approve" || !string.IsNullOrWhiteSpace(DecisionReason)),
            _ => false
        });
}

internal sealed record ClsAdjustmentHistory(ClsAdjustment[] Items);
internal sealed record ClsDecisionAck(long Id, string Decision);

public sealed partial class ClsDesk
{
    public async Task<ClsAdjustment[]> HistoryAsync(ClsOrder row, CancellationToken ct)
    {
        if (!Current(row)) throw Denied();
        Begin();
        try
        {
            var data = await api.ClsGetAsync<ClsAdjustmentHistory>(
                FormattableString.Invariant($"adjustments?order_id={row.Id}"), ct);
            if (data.Items is null || data.Items.Any(x => x is null || !x.Valid())) throw new JsonException();
            return data.Items;
        }
        finally { Volatile.Write(ref busy, 0); }
    }

    private static bool Applicable(ClsOrder row, string kind) => kind switch
    {
        "cancel" => row.Status == "open" && !row.Performed,
        "no_charge" => row.Status == "open",
        "discount" => row.Status == "open" && row.VisitStatus != "cancelled" && row.Total == row.Due && row.Due.Dong > 1,
        "refund" => row.Status == "paid",
        _ => false
    };

    public bool CanRequest(ClsOrder row, string kind) => Current(row) && row.PendingAdjustment is null &&
        (CanListAll || Doctor && ownedVisit == row.VisitId) && Applicable(row, kind);

    // A pending request is not an approval. A concurrent payment or clinical
    // action may make it stale; management can still reject it with a reason.
    public bool CanDecide(ClsOrder row, bool approve) => Manager && Current(row) &&
        row.PendingAdjustment is { } pending && (!approve || Applicable(row, pending.Kind) &&
            pending.Before == (pending.Kind == "refund" ? row.Paid : row.Due));

    private static string? Transaction(string method, string reference)
    {
        try { return BillingRules.Transaction(method, reference); }
        catch (BillingError error) { throw new ClsError(error.Message, "transaction_code"); }
    }

    private static string Reason(string text)
    {
        try { return BillingRules.Reason(text); }
        catch (BillingError error) { throw new ClsError(error.Message, "reason"); }
    }

    public Task<string?> RequestAsync(ClsOrder row, string kind, string input, string text,
        string method, string reference, CancellationToken ct)
    {
        if (!CanRequest(row, kind)) throw Denied();
        var reason = Reason(text);
        Money? amount = null;
        var before = kind == "refund" ? row.Paid : row.Due;
        if (kind is "discount" or "refund")
        {
            try { amount = Money.Parse(input); }
            catch (BillingError error) { throw new ClsError(error.Message, "amount"); }
            if (amount.Value.Dong == 0 || amount.Value.Dong > before.Dong || kind == "discount" && amount == before)
                throw new ClsError(kind == "discount" ? $"Giảm trên 0 và dưới {before}. Nếu miễn toàn bộ, chọn Không thu."
                    : $"Hoàn trên 0 và không quá {before}.", "amount");
        }
        var bankCode = kind == "refund" ? Transaction(method, reference) : null;
        var after = amount is null ? new Money(0) : new Money(before.Dong - amount.Value.Dong);
        var details = $"{row.Summary}\n{ClsAdjustment.KindLabel(kind)}: {before} → {after}" +
            (amount.HasValue ? $" · Số tiền {amount}" : "") +
            (kind == "refund" ? $"\n{BillingRules.Method(method)}. Chỉ được hoàn một lần, kể cả khi hoàn một phần." : "") +
            (bankCode is null ? "" : $"\nMã chuyển khoản hoàn: {bankCode}") +
            $"\nLý do: {reason}\nChưa thay đổi số tiền cho đến khi quản lý duyệt.";
        return SubmitAsync("Gửi đề nghị điều chỉnh?", details, "Gửi quản lý duyệt", async () =>
        {
            var ack = await api.ClsPostAsync<ClsAck>("adjustments", new
            {
                order_id = row.Id, kind, reason, amount, method = kind == "refund" ? method : null,
                transaction_code = bankCode
            }, ct);
            if (ack.Id <= 0) throw new JsonException();
            return $"Đã gửi đề nghị #{ack.Id} · Chờ quản lý duyệt.";
        });
    }

    public Task<string?> DecideAsync(ClsOrder row, bool approve, string text, CancellationToken ct)
    {
        if (!CanDecide(row, approve) || row.PendingAdjustment is not { } pending) throw Denied();
        var reason = approve && string.IsNullOrWhiteSpace(text) ? null : Reason(text);
        var decision = approve ? "approve" : "reject";
        var details = $"{row.Summary}\n{row.Balance}\n{pending.Details}" +
            (approve && pending.Kind == "refund" ? "\nĐây là lần hoàn duy nhất, không thể hoàn bổ sung." : "") +
            (reason is null ? "" : $"\nLý do quyết định: {reason}");
        return SubmitAsync(approve ? "Duyệt điều chỉnh?" : "Từ chối đề nghị?", details,
            approve ? "Xác nhận duyệt" : "Xác nhận từ chối", async () =>
        {
            var ack = await api.ClsPostAsync<ClsDecisionAck>("adjustments/decide",
                new { request_id = pending.Id, decision, reason }, ct);
            if (ack.Id != pending.Id || ack.Decision != decision) throw new JsonException();
            return $"Đã {(approve ? "duyệt" : "từ chối")} đề nghị #{ack.Id}.";
        });
    }
}
