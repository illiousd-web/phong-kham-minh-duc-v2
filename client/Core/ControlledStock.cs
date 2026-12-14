using System.Globalization;
using System.Numerics;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace MinhDuc.Core;

public sealed record ControlledPage<T>(T[] Items, long? NextOffset, ControlledSummary? Summary = null);

// Server totals span the entire period, not just the entries on this page.
// Keep exact integer strings even when the sum exceeds an Int64.
public sealed record ControlledSummary(string Opening, string OpeningRecorded, string Inbound, string Outbound, string Closing)
{
    private static bool Read(string text, out BigInteger n) =>
        BigInteger.TryParse(text, NumberStyles.None, CultureInfo.InvariantCulture, out n);
    internal bool Valid => Read(Opening, out var opening) && Read(OpeningRecorded, out var recorded) &&
        Read(Inbound, out var inbound) && Read(Outbound, out var outbound) && Read(Closing, out var closing) &&
        opening + recorded + inbound - outbound == closing;

    public string Details => $"Đầu kỳ: {Opening} · Tồn ghi lúc phân loại trong kỳ: {OpeningRecorded}" +
        $"\nNhập: {Inbound} · Xuất: {Outbound} · Cuối kỳ: {Closing}";
}

public sealed record ControlledIdentity([property: JsonRequired] long Revision, string[] Ingredients,
    string? Strength, string? StockUnit, [property: JsonRequired] bool Verified)
{
    internal bool Valid => Revision > 0 && Ingredients is not null && (!Verified ||
        Ingredients.Length > 0 && !Ingredients.Any(string.IsNullOrWhiteSpace) && !string.IsNullOrWhiteSpace(Strength));

    public string Details => $"Danh mục v{Revision}" + (Verified ? "" : " · Chưa xác minh") +
        $"\nHoạt chất: {(Ingredients.Length == 0 ? "Chưa rõ" : string.Join(" + ", Ingredients))}" +
        $"\nHàm lượng/nồng độ: {(string.IsNullOrWhiteSpace(Strength) ? "Chưa rõ" : Strength)}" +
        $" · Đơn vị kho: {StockUnit ?? "Chưa có"}";
}

public sealed record ControlledDrug(string DrugCode, string Name, string? Unit, string? GroupCode,
    long? MaxQuantity, [property: JsonRequired] long Version, string Status,
    [property: JsonRequired] long CatalogRevision, ControlledIdentity CurrentIdentity, string IdentityToken,
    ControlledIdentity? LockedIdentity = null, string? BlockReason = null)
{
    public static IReadOnlyDictionary<string, string> Groups { get; } = new Dictionary<string, string>
    {
        ["narcotic"] = "Gây nghiện", ["psychotropic"] = "Hướng thần",
        ["precursor"] = "Tiền chất", ["radioactive"] = "Phóng xạ",
        ["combination_narcotic"] = "Phối hợp chứa dược chất gây nghiện",
        ["combination_psychotropic"] = "Phối hợp chứa dược chất hướng thần",
        ["combination_precursor"] = "Phối hợp chứa tiền chất",
        ["toxic"] = "Thuốc độc", ["restricted"] = "Hạn chế sử dụng"
    };

    public bool Controlled => GroupCode is not null;
    public string Group => GroupCode is null ? "Chưa đánh dấu kiểm soát" : Groups[GroupCode];
    public bool NeedsReconfirmation => Status == "reconfirmation_required";
    public string Limit => !Controlled ? Group : NeedsReconfirmation ? "Chờ xác nhận lại" :
        MaxQuantity is null ? "Chưa cấu hình" : $"{MaxQuantity} {Unit}/chứng từ";

    // A changed stock unit must never be attached to the historic quantity.
    public string Comparison => (Controlled ?
        $"Đã khóa · {LockedIdentity?.Details ?? "Chưa có định danh đã xác minh"}\n" : "") +
        $"Hiện tại · {CurrentIdentity.Details}";
    public string Warning => !NeedsReconfirmation ? "" : $"{Limit}: {BlockReason}\nChặn nhập lô mới, xuất và cấp phát. " +
        (MaxQuantity is null ? "Chưa cấu hình giới hạn." :
            $"Giới hạn cũ {MaxQuantity} {LockedIdentity?.StockUnit ?? "(chưa rõ đơn vị)"}/chứng từ không còn hiệu lực.");

    internal bool Valid
    {
        get
        {
            if (string.IsNullOrWhiteSpace(DrugCode) || string.IsNullOrWhiteSpace(Name) ||
                IdentityToken is not { Length: 64 } || !IdentityToken.All(char.IsAsciiHexDigit) ||
                CurrentIdentity is not { Valid: true } || CatalogRevision != CurrentIdentity.Revision ||
                Unit != CurrentIdentity.StockUnit || LockedIdentity is { Valid: false }) return false;
            if (GroupCode is null)
                return Version == 0 && Status == "ordinary" && MaxQuantity is null && LockedIdentity is null;
            if (!Groups.ContainsKey(GroupCode) || Version <= 0 || MaxQuantity is <= 0) return false;
            if (NeedsReconfirmation) return !string.IsNullOrWhiteSpace(BlockReason);
            if (LockedIdentity is null) return false;
            return MaxQuantity is null ? Status == "unconfigured" :
                !string.IsNullOrWhiteSpace(Unit) && Status == "configured";
        }
    }

    internal static string Blocked(string code) => code switch
    {
        "CONTROLLED_RECONFIRM" => "Chế phẩm chờ quản lý xác nhận lại. Không thể nhập lô mới, xuất hoặc cấp phát.",
        "CONTROLLED_IDENTITY_IN_STOCK" => "Mã đã gắn với lô của chế phẩm cũ. Dùng mã riêng và tên riêng cho chế phẩm mới.",
        "CONTROLLED_UNCONFIGURED" => "Chưa cấu hình giới hạn thuốc kiểm soát. Không thể xuất hoặc cấp phát. Liên hệ quản lý.",
        _ => "Số lượng thuốc kiểm soát vượt giới hạn cho một chứng từ. Không thể xuất hoặc cấp phát."
    };
}

public sealed record ControlledBalance(long LotId, string LotNumber, DateOnly ExpiresOn, string Unit,
    long? Balance, long? LedgerBalance, [property: JsonRequired] bool Matches)
{
    public string Summary => $"Lô {LotNumber} · Hạn {ExpiresOn:dd/MM/yyyy} · " +
        $"Kho: {Balance?.ToString() ?? "thiếu"} · Sổ: {LedgerBalance?.ToString() ?? "thiếu"} {Unit} · " +
        (Matches ? "Khớp" : "Chênh lệch, cần kiểm tra");
}

public sealed record ControlledEntry(long Id, string DrugCode, long LotId, string LotNumber, DateOnly ExpiresOn,
    string Unit, long PolicyVersion, string Kind, [property: JsonRequired] long PriorBalance,
    [property: JsonRequired] long Delta, [property: JsonRequired] long Balance, long ActorId, string Actor,
    DateTimeOffset OccurredAt, long? DocumentId, string? Document, string? Source, string? Reason,
    long? OriginalId, long? OriginalLedgerId, long? SaleId, long? PrescriptionId, long? PrescriptionVersion,
    ControlledIdentity? LockedIdentity = null)
{
    public string Details => $"#{Id} · {BillingRules.Time(OccurredAt)} · " +
        (Kind == "opening" ? "Tồn đầu khi phân loại" : StockRules.Kind(Kind)) +
        $"\nLô {LotNumber} · Hạn {ExpiresOn:dd/MM/yyyy} · {PriorBalance} → {Balance} {Unit} ({Delta:+0;-0;0})" +
        $"\n{Actor} (#{ActorId}) · Cấu hình v{PolicyVersion}" +
        (LockedIdentity is null ? "" : $"\n{LockedIdentity.Details}") +
        (DocumentId is null ? "" : $"\nChứng từ #{DocumentId}: {Document}") +
        (Source is null ? "" : $" · Nguồn: {Source}") +
        (Reason is null ? "" : $"\nLý do: {Reason}") +
        (OriginalId is null ? "" : $"\nĐảo dòng kho #{OriginalId}") +
        (OriginalLedgerId is null ? "" : $" · Dòng sổ kiểm soát #{OriginalLedgerId}") +
        (SaleId is null ? "" : $"\nPhiếu bán #{SaleId} · Đơn #{PrescriptionId} v{PrescriptionVersion}");
}

public sealed partial class ClinicApi
{
    internal Task<ControlledPage<T>> ControlledQueryAsync<T>(object filter, CancellationToken ct) =>
        session.CallAsync<ControlledPage<T>>(HttpMethod.Post, "controlled-stock/query", filter, null, ct);

    internal sealed record PolicyAck(string DrugCode, string GroupCode, long? MaxQuantity, long Version,
        string Status, long CatalogRevision);
    internal Task<PolicyAck> SavePolicyAsync(object policy, CancellationToken ct) =>
        session.CallAsync<PolicyAck>(HttpMethod.Post, "controlled-stock/policy", policy, NewKey(), ct);
}

public sealed partial class StockDesk
{
    private const int PageSize = 25;
    private async Task<ControlledPage<T>> ControlledAsync<T>(object filter, long offset,
        Func<T, bool> valid, CancellationToken ct)
    {
        if (!Detailed) throw Denied();
        var page = await api.ControlledQueryAsync<T>(filter, ct);
        if (page.Items is null || page.Summary is { Valid: false } || page.Items.Length > PageSize ||
            page.Items.Any(x => x is null || !valid(x)) ||
            page.NextOffset is long next && (next <= offset || next != checked(offset + page.Items.Length)))
            throw new JsonException();
        return page;
    }

    public Task<ControlledPage<ControlledDrug>> ControlledCatalogAsync(string search, long offset, CancellationToken ct) =>
        ControlledAsync<ControlledDrug>(new { action = "catalog", q = ClinicRules.Clean(search), offset, limit = PageSize },
            offset, row => row.Valid, ct);

    public Task<ControlledPage<ControlledBalance>> ControlledBalancesAsync(string drugCode, long offset, CancellationToken ct) =>
        ControlledAsync<ControlledBalance>(new { action = "balance", drugCode, offset, limit = PageSize },
            offset, row => row.LotId > 0 && !string.IsNullOrWhiteSpace(row.LotNumber) && row.ExpiresOn != default &&
                row.Matches == (row.Balance.HasValue && row.Balance == row.LedgerBalance), ct);

    public Task<ControlledPage<ControlledEntry>> ControlledLedgerAsync(string drugCode, long? lotId,
        string start, string end, long offset, CancellationToken ct)
    {
        static DateOnly? Bound(string text, string field)
        {
            if (string.IsNullOrWhiteSpace(text)) return null;
            var day = StockRules.Date(text, field);
            if (day.Year < 1900) throw new StockError("Chọn ngày từ năm 1900.", field);
            return day;
        }
        var from = Bound(start, "from");
        var to = Bound(end, "to");
        if (from > to) throw new StockError("Ngày kết thúc phải từ ngày bắt đầu trở đi.", "to");
        return ControlledAsync<ControlledEntry>(new { action = "ledger", drugCode, lotId, from, to, offset, limit = PageSize },
            offset, row => row.Id > 0 && row.DrugCode == drugCode && row.LotId > 0 && (lotId is null || lotId == row.LotId) &&
                row.LockedIdentity is not { Valid: false } && row.ActorId > 0 && row.PolicyVersion > 0 &&
                row.ExpiresOn != default && row.OccurredAt != default &&
                row.Kind is ("opening" or "receive" or "issue" or "adjust" or "dispose" or "reverse") &&
                row.PriorBalance >= 0 && row.Balance >= 0 && row.Balance - row.PriorBalance == row.Delta, ct);
    }

    // Null is an explicit decision to leave dispensing blocked, not a missing default.
    private sealed record Policy(string DrugCode, string GroupCode,
        [property: JsonIgnore(Condition = JsonIgnoreCondition.Never)] long? MaxQuantity, long Version, string Reason,
        long CatalogRevision, string IdentityToken, bool ConfirmIdentity);

    public Task<bool> ConfigureControlledAsync(ControlledDrug item, string group, string limit, string reason,
        CancellationToken ct, bool confirmIdentity = false, bool leaveUnconfigured = false) => RunAsync(async () =>
    {
        if (!Manager) throw Denied();
        if (!item.Valid) throw new JsonException();
        if (!item.CurrentIdentity.Verified)
            throw new StockError("Chưa xác minh chế phẩm. Kiểm tra danh mục trước khi phân loại.");
        if (item.NeedsReconfirmation != confirmIdentity)
            throw new StockError("Cần đối chiếu và xác nhận lại đúng chế phẩm.", "confirm_identity");
        if (!ControlledDrug.Groups.TryGetValue(group, out var label))
            throw new StockError("Chọn nhóm thuốc kiểm soát.", "group_code");
        long? quantity = string.IsNullOrWhiteSpace(limit) ? null : StockRules.Count(limit, "max_quantity");
        if (quantity is not null && string.IsNullOrWhiteSpace(item.Unit))
            throw new StockError("Chưa có đơn vị kho. Chỉ phân loại, để trống giới hạn.", "max_quantity");
        if (confirmIdentity && leaveUnconfigured != (quantity is null))
            throw new StockError("Nhập lại giới hạn hoặc chọn rõ để trống và tiếp tục chặn xuất.", "max_quantity");
        if (!confirmIdentity && item.GroupCode == group && item.MaxQuantity == quantity)
            throw new StockError("Cấu hình không thay đổi.");
        reason = StockRules.Required(reason, "reason", 500);
        var change = new Policy(item.DrugCode, group, quantity, item.Version, reason,
            item.CatalogRevision, item.IdentityToken, confirmIdentity);
        var details = $"{item.Name} ({item.DrugCode}) · {item.Group} → {label}\n" +
            $"{item.Comparison}\n" +
            (confirmIdentity ? $"{item.Warning}\nGiới hạn mới: " : $"Giới hạn: {item.Limit} → ") +
            (quantity is null ? "Chưa cấu hình. Chặn xuất và cấp phát." : $"{quantity} {item.Unit}/chứng từ.") +
            $"\nLý do: {reason}\nKhông thể bỏ đánh dấu kiểm soát. Chỉ lưu sau khi xác minh căn cứ và đơn vị.";
        ct.ThrowIfCancellationRequested();
        var title = confirmIdentity ? "Xác nhận lại chế phẩm và giới hạn?" : "Lưu cấu hình thuốc kiểm soát?";
        if (!await confirm(title, details, confirmIdentity ? "Xác nhận lại chế phẩm" : "Lưu cấu hình")) return false;
        ct.ThrowIfCancellationRequested();
        NeedsReload = true;
        try
        {
            var ack = await api.SavePolicyAsync(change, ct);
            if (ack.DrugCode != item.DrugCode || ack.GroupCode != group || ack.MaxQuantity != quantity ||
                ack.CatalogRevision != item.CatalogRevision ||
                ack.Version != checked(item.Version + 1) || ack.Status != (quantity is null ? "unconfigured" : "configured"))
                throw new JsonException();
            return true;
        }
        catch (ClinicProblem ex) when (ex.Status is 400 or 422)
        {
            NeedsReload = false;
            throw;
        }
    });
}
