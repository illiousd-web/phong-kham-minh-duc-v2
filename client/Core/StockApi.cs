using System.Globalization;
using System.Text.Json;

namespace MinhDuc.Core;

public sealed partial class ClinicApi
{
    internal Task<T> StockGetAsync<T>(string path, CancellationToken ct) =>
        session.CallAsync<T>(HttpMethod.Get, "stock/" + path, null, null, ct);

    internal Task<T> StockPostAsync<T>(string action, object body, CancellationToken ct) =>
        session.CallAsync<T>(HttpMethod.Post, "stock/" + action, body, action == "preview" ? null : NewKey(), ct);
}

public sealed record StockPageResult<T>(T[] Items, long? Next);
public delegate Task<bool> StockConfirm(string title, string details, string action);

// One screen, one outstanding operation. Confirmation gets a read-only description,
// never the FEFO token. Nothing from the preview is retained for a later attempt.
public sealed partial class StockDesk(ClinicApi api, StockConfirm confirm)
{
    private sealed record Allocation(long LotId, string LotNumber, DateOnly ExpiresOn, long Quantity);
    private sealed class Preview
    {
        public required Allocation[] Allocations { get; init; }
        public required string PreviewToken { get; init; }
    }
    private sealed record Ack(string Document);
    private int writing;
    public bool NeedsReload { get; private set; }
    public bool Keeper => api.User.Roles.Contains("stockkeeper");
    public bool Manager => api.User.Roles.Contains("manager");
    public bool Detailed => Keeper || Manager;
    public bool CanApprove(StockRequest row) => Manager && row.ActorId > 0 && row.ActorId != api.User.Id;

    private static StockError Denied() => new("Vai trò hiện tại không được thực hiện thao tác này.");

    private async Task<StockPageResult<T>> ReadAsync<T>(string path, CancellationToken ct)
    {
        if (!Detailed && !(path.StartsWith("available?", StringComparison.Ordinal) &&
            NavigationPolicy.Allows(Screen.Stock, api.User.Roles))) throw Denied();
        var result = await api.StockGetAsync<StockPageResult<T>>(path, ct);
        if (result.Items is null || result.Items.Any(x => x is null) || result.Next <= 0) throw new JsonException();
        return result;
    }

    public async Task<StockDrug[]> AvailableAsync(string search, CancellationToken ct)
    {
        var items = (await ReadAsync<StockDrug>("available?q=" + Uri.EscapeDataString(search.Trim()), ct)).Items;
        if (items.Any(x => string.IsNullOrWhiteSpace(x.DrugCode) || string.IsNullOrWhiteSpace(x.Name) ||
            x.CatalogRevision <= 0 || x.Available < 0 || x.Available > 0 && string.IsNullOrWhiteSpace(x.Unit))) throw new JsonException();
        return items;
    }

    public async Task<StockLot[]> LotsAsync(string? drugCode, CancellationToken ct)
    {
        var path = drugCode is null ? "alerts" : "lots?drug_code=" + Uri.EscapeDataString(drugCode);
        var items = (await ReadAsync<StockLot>(path, ct)).Items;
        if (items.Any(x => x.LotId <= 0 || x.Balance < 0 || x.Version < 0 || x.ExpiresOn == default ||
            string.IsNullOrWhiteSpace(x.Unit) || string.IsNullOrWhiteSpace(x.LotNumber) ||
            (drugCode is null ? x.DaysLeft > 90 || x.Balance == 0 : x.DrugCode != drugCode))) throw new JsonException();
        return items.OrderBy(x => x.ExpiresOn).ThenBy(x => x.ReceivedOn).ThenBy(x => x.LotId).ToArray();
    }

    private static string Query(params (string Name, string? Value)[] args)
    {
        var parameters = args.Where(x => !string.IsNullOrWhiteSpace(x.Value))
            .Select(x => x.Name + "=" + Uri.EscapeDataString(x.Value!.Trim())).ToArray();
        return parameters.Length == 0 ? "" : "?" + string.Join("&", parameters);
    }

    public async Task<StockPageResult<StockEntry>> LedgerAsync(StockFilter filter, long? before, CancellationToken ct)
    {
        DateOnly? from = string.IsNullOrWhiteSpace(filter.From) ? null : StockRules.Date(filter.From, "from");
        DateOnly? to = string.IsNullOrWhiteSpace(filter.To) ? null : StockRules.Date(filter.To, "to");
        if (from > to) throw new StockError("Ngày kết thúc phải từ ngày bắt đầu trở đi.", "to");
        if (filter.Kind != "") StockRules.Kind(filter.Kind);
        var path = "ledger" + Query(("drug_code", filter.DrugCode), ("lot_number", filter.LotNumber),
            ("from", from?.ToString("O", CultureInfo.InvariantCulture)), ("to", to?.ToString("O", CultureInfo.InvariantCulture)),
            ("kind", filter.Kind), ("before", before?.ToString(CultureInfo.InvariantCulture)));
        var result = await ReadAsync<StockEntry>(path, ct);
        if (result.Items.Any(x => x.Id <= 0 || x.LotId <= 0 || x.Balance < 0 || x.Delta == 0)) throw new JsonException();
        return result;
    }

    public async Task<StockPageResult<StockRequest>> RequestsAsync(long? before, CancellationToken ct)
    {
        var page = await ReadAsync<StockRequest>("requests" +
            Query(("before", before?.ToString(CultureInfo.InvariantCulture))), ct);
        if (page.Items.Any(x => x.Kind is not ("dispose" or "adjust" or "reverse") || x.RequestId <= 0 ||
            x.ActorId <= 0 || x.LotId <= 0 || x.Balance < 0 || x.Delta == 0 || checked(x.Balance + x.Delta) < 0 ||
            string.IsNullOrWhiteSpace(x.Document) || string.IsNullOrWhiteSpace(x.Reason))) throw new JsonException();
        return page;
    }

    public Task<bool> ReceiveAsync(StockDrug item, StockReceipt input, CancellationToken ct) => RunAsync(async () =>
    {
        if (!Keeper) throw Denied();
        var row = StockRules.Validate(item, input);
        var details = $"{item.Name} ({row.DrugCode}) · {item.Strength}\nLô {row.LotNumber} · Hạn {row.ExpiresOn:dd/MM/yyyy}" +
            $"\nNgày nhập {row.ReceivedOn:dd/MM/yyyy} · Nguồn: {row.Source}\nChứng từ: {row.Document}\n" +
            $"{row.PackCount} {row.PackUnit} × {row.UnitsPerPack} = {StockRules.Units(row.PackCount, row.UnitsPerPack)} {row.Unit}" +
            (item.Unit is null ? $"\nĐơn vị nhỏ nhất sẽ được cố định là “{row.Unit}”." : "");
        return await SubmitAsync("receive", row, row.Document, details, "Nhập kho", ct);
    });

    public Task<bool> IssueAsync(StockDrug item, long quantity, string document, CancellationToken ct) => RunAsync(async () =>
    {
        if (!Keeper) throw Denied();
        document = StockRules.Required(document, "document", 100);
        if (quantity <= 0 || quantity > item.Available || string.IsNullOrWhiteSpace(item.Unit))
            throw new StockError("Nhập số lượng dương không vượt quá tồn khả dụng.", "quantity");
        var plan = await api.StockPostAsync<Preview>("preview", new { item.DrugCode, quantity }, ct);
        var rows = plan.Allocations;
        if (plan.PreviewToken is not { Length: 64 } || !plan.PreviewToken.All(Uri.IsHexDigit) || rows is not { Length: > 0 } ||
            rows.Any(x => x is null || x.LotId <= 0 || string.IsNullOrWhiteSpace(x.LotNumber) ||
                x.ExpiresOn == default || x.Quantity <= 0) ||
            rows.Select(x => x.LotId).Distinct().Count() != rows.Length ||
            !rows.SequenceEqual(rows.OrderBy(x => x.ExpiresOn)) || rows.Sum(x => x.Quantity) != quantity)
            throw new StockError("Phân bổ lô chưa hợp lệ. Không xuất kho.", "quantity");
        var details = $"{item.Name} ({item.DrugCode}) · {item.Strength}\nChứng từ: {document}" +
            $"\nXuất {quantity} {item.Unit} theo FEFO, lấy đúng các lô sau:\n" +
            string.Join("\n", rows.Select(x => $"Lô {x.LotNumber} · Hạn {x.ExpiresOn:dd/MM/yyyy} · {x.Quantity} {item.Unit}"));
        return await SubmitAsync("issue", new { item.DrugCode, quantity, plan.PreviewToken, document },
            document, details, "Xuất theo FEFO", ct);
    });

    public Task<bool> RequestAsync(StockLot lot, string kind, long? quantity, StockEntry? original,
        string document, string reason, CancellationToken ct) => RunAsync(async () =>
    {
        if (!Keeper) throw Denied();
        document = StockRules.Required(document, "document", 100);
        reason = StockRules.Required(reason, "reason", 500);
        var after = kind switch
        {
            "dispose" when original is null && quantity is > 0 && quantity <= lot.Balance => lot.Balance - quantity.Value,
            "adjust" when original is null && quantity is >= 0 && quantity != lot.Balance => quantity.Value,
            "reverse" when quantity is null && original is { SaleId: null } && original.Kind != "reverse" &&
                original.LotId == lot.LotId && original.DrugCode == lot.DrugCode && original.Delta != 0
                => checked(lot.Balance - original.Delta),
            _ => throw new StockError("Kiểm tra số lượng, tồn lô và loại đề nghị.", "quantity")
        };
        if (after < 0) throw new StockError("Không thể đảo dòng vì tồn lô sẽ âm.", "original_id");
        var details = $"{StockRules.Kind(kind)} · {document}\n{lot.Label}\nTồn dự kiến: {lot.Balance} → {after} {lot.Unit}" +
            (original is null ? "" : $"\nĐảo dòng #{original.Id} · Chứng từ gốc: {original.Document}") +
            $"\nLý do: {reason}\nChưa thay đổi tồn. Cần quản lý khác người lập duyệt.";
        return await SubmitAsync("request", new { kind, lot.LotId, lot.Version, quantity, original_id = original?.Id,
            document, reason }, document, details, "Gửi đề nghị", ct);
    });

    public Task<bool> ApproveAsync(StockRequest request, CancellationToken ct) => RunAsync(async () =>
    {
        if (!CanApprove(request)) throw Denied();
        return await SubmitAsync("approve", new { request.RequestId }, request.Document, request.Details +
            "\nKhi duyệt, hệ thống sẽ ghi biến động vào sổ kho.", "Duyệt và ghi sổ", ct);
    });

    private async Task<bool> SubmitAsync(string path, object body, string document, string details, string action,
        CancellationToken ct)
    {
        ct.ThrowIfCancellationRequested();
        if (!await confirm(action + "?", details, action)) return false;
        ct.ThrowIfCancellationRequested();
        // An interrupted response might already have committed. Never replay the POST.
        NeedsReload = true;
        try
        {
            var ack = await api.StockPostAsync<Ack>(path, body, ct);
            if (ack.Document != document) throw new JsonException();
            return true;
        }
        catch (ClinicProblem ex) when (ex.Status is 400 or 422)
        {
            NeedsReload = false; // A definite field rejection. Keep the editable form.
            throw;
        }
    }

    private async Task<bool> RunAsync(Func<Task<bool>> work)
    {
        if (NeedsReload || Interlocked.CompareExchange(ref writing, 1, 0) != 0)
            throw new StockError("Đang xử lý hoặc chưa tải lại tồn kho. Không gửi thêm yêu cầu.");
        try { return await work(); }
        finally { Volatile.Write(ref writing, 0); }
    }
}
