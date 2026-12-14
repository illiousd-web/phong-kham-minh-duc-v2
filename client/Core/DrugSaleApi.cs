using System.Text.Json;
using System.Text.Json.Serialization;

namespace MinhDuc.Core;

public sealed partial class ClinicApi
{
    internal Task<T> SaleGetAsync<T>(string path, CancellationToken ct) =>
        session.CallAsync<T>(HttpMethod.Get, "drug-sales/" + path, null, null, ct);

    internal Task<T> SalePostAsync<T>(string path, object body, CancellationToken ct) =>
        session.CallAsync<T>(HttpMethod.Post, "drug-sales/" + path, body, path == "preview" ? null : NewKey(), ct);
}

// One preview per explicit action. A quote and its token never leave this operation.
// A committed or indeterminate result requires a fresh read, never a replay.
public sealed class DrugSaleDesk(ClinicApi api, Func<string, string, string, Task<bool>> confirm)
{
    private sealed record Ack(long SaleId, long RequestId, long DiscountId, long RefundId, long Version,
        Money? Amount, bool Acknowledged);
    private sealed record Pick(string DrugCode, long Quantity, long? Returned = null);
    private sealed record Quote(long VisitId, long PatientId, string PatientName, long RxVersion, long PriceVersion,
        string PreviewToken, [property: JsonRequired] Money Gross, [property: JsonRequired] Money Discount,
        [property: JsonRequired] Money Total, SaleLine[] Lines);
    private int working;
    public bool NeedsReload { get; private set; }
    public bool Reception => api.User.Roles.Contains("reception");
    public bool Manager => api.User.Roles.Contains("manager");
    public bool Keeper => api.User.Roles.Contains("stockkeeper");

    private static SaleError Denied() => new("Vai trò hoặc trạng thái hiện tại không cho phép thao tác.");

    public IReadOnlyList<PrintChoice> Printable(DrugSale sale) =>
        !NeedsReload && Reception && (sale.VisitStatus != "cancelled" || sale.Status != "cancelled") &&
            (sale.Status == "paid" || sale.PrintCount > 0)
            ? [new(PrintKind.DrugReceipt, sale.SaleId, "Biên lai bán thuốc")] : [];

    public IReadOnlyList<PrintChoice> Printable(SaleReturn row) =>
        !NeedsReload && Manager && row is { Status: "approved", RefundId: > 0 }
            ? [new(PrintKind.DrugRefund, row.RefundId.Value, "Phiếu hoàn thuốc")] : [];

    public async Task<DrugPrices> PricesAsync(CancellationToken ct)
    {
        if (!NavigationPolicy.Allows(Screen.DrugSales, api.User.Roles)) throw Denied();
        var prices = await api.SaleGetAsync<DrugPrices>("prices", ct);
        if (prices.Version < 0 || prices.Items is null || prices.Items.Any(x => x.CatalogRevision <= 0 || string.IsNullOrWhiteSpace(x.DrugCode)
            || string.IsNullOrWhiteSpace(x.Name) || x.Price is { Dong: 0 }) ||
            prices.Items.Select(x => x.DrugCode).Distinct().Count() != prices.Items.Length) throw new JsonException();
        return prices;
    }

    private async Task<SalePage<T>> ReadAsync<T>(string path, long? before, CancellationToken ct)
    {
        if (!Manager && !(path == "disposals" ? Keeper : Reception)) throw Denied();
        if (before.HasValue) path += FormattableString.Invariant($"?before={before}");
        var page = await api.SaleGetAsync<SalePage<T>>(path, ct);
        if (page.Items is null || page.Items.Any(x => x is null) || page.Next <= 0 || page.Next >= before)
            throw new JsonException();
        return page;
    }

    public async Task<SalePage<SaleOrder>> OrdersAsync(long? before, CancellationToken ct)
    {
        var page = await ReadAsync<SaleOrder>("orders", before, ct);
        foreach (var order in page.Items)
            if (order.VisitId <= 0 || order.PatientId <= 0 || order.RxVersion <= 0 ||
                string.IsNullOrWhiteSpace(order.PatientName) || order.Lines is not { Length: > 0 } ||
                order.Lines.Any(x => string.IsNullOrWhiteSpace(x.DrugCode) || string.IsNullOrWhiteSpace(x.Name) ||
                    x.Prescribed <= 0 || x.Sold < 0 || x.Sold > x.Prescribed || x.Available < 0) ||
                order.Lines.Select(x => x.DrugCode).Distinct().Count() != order.Lines.Length) throw new JsonException();
        return page;
    }

    public async Task<SalePage<DrugSale>> ReceiptsAsync(long? before, CancellationToken ct)
    {
        var page = await ReadAsync<DrugSale>("receipts", before, ct);
        foreach (var sale in page.Items) SaleRules.CheckReceipt(sale);
        return page;
    }

    public async Task<SalePage<SaleReturn>> ReturnsAsync(long? before, CancellationToken ct)
    {
        var page = await ReadAsync<SaleReturn>("returns", before, ct);
        foreach (var row in page.Items)
            if (row.RequestId <= 0 || row.SaleId <= 0 || row.ActorId <= 0 || row.Status is not ("pending" or "approved" or "rejected") ||
                string.IsNullOrWhiteSpace(row.Reason) || row.Lines is not { Length: > 0 } ||
                row.Lines.Any(l => string.IsNullOrWhiteSpace(l.Name) || string.IsNullOrWhiteSpace(l.DrugCode) ||
                    l.Quantity <= 0 || !SaleRules.ValidLots(l.Lots, l.Quantity)) ||
                row.Lines.Sum(l => l.Amount.Dong) != row.Amount.Dong) throw new JsonException();
        return page;
    }

    public async Task<ReturnDisposal[]> DisposalsAsync(CancellationToken ct)
    {
        var page = await ReadAsync<ReturnDisposal>("disposals", null, ct);
        if (page.Next.HasValue || page.Items.Any(x => x.RefundId <= 0 || x.SaleId <= 0 || x.Quantity <= 0 ||
            x.LotId <= 0 || string.IsNullOrWhiteSpace(x.LotNumber) || x.ExpiresOn == default)) throw new JsonException();
        return page.Items;
    }

    public Task<long?> PublishAsync(DrugPrices book, DrugPrice item, string price, CancellationToken ct) =>
        RunAsync<long?>(async () =>
        {
            if (!Manager || !book.Items.Contains(item)) throw Denied();
            var amount = SaleRules.Amount(price, "price");
            if (item.Price == amount) throw new SaleError("Giá không thay đổi.", "price");
            var body = new { book.Version, items = new[] { new { item.DrugCode, item.CatalogRevision, price = amount } } };
            var details = $"{item.Name} ({item.DrugCode})\nGiá cũ: {item.Price?.ToString() ?? "Chưa có"} → {amount}" +
                "\nCó hiệu lực ngay. Không thay đổi đơn giá trên phiếu đã bán.";
            return await WriteAsync("prices", body, "Công bố giá thuốc", details,
                a => a.Version > book.Version ? a.Version : 0, ct);
        });

    private static Pick[] Select(IEnumerable<(string Code, long Limit, long? Returned)> rows,
        IReadOnlyDictionary<string, string> quantities)
    {
        var allowed = rows.ToDictionary(x => x.Code);
        var items = new List<Pick>();
        foreach (var (code, input) in quantities)
        {
            if (!allowed.TryGetValue(code, out var row)) throw new SaleError("Thuốc ngoài phiếu.", SaleRules.Row(code));
            var amount = SaleRules.Quantity(code, input, row.Limit);
            if (amount > 0) items.Add(new(code, amount, row.Returned));
        }
        if (items.Count == 0) throw new SaleError("Chọn ít nhất một dòng có số lượng dương.", "quantity");
        return items.ToArray();
    }

    private async Task<(Quote Plan, Pick[] Items, string Details)> PreviewAsync(SaleOrder order,
        IReadOnlyDictionary<string, string> quantities, CancellationToken ct)
    {
        var items = Select(order.Lines.Select(x => (x.DrugCode, x.Limit, (long?)null)), quantities);
        var plan = await api.SalePostAsync<Quote>("preview", new { order.VisitId, items }, ct);
        SaleRules.CheckLines(plan.Lines, plan.Gross, plan.Discount, plan.Total);
        if (plan.VisitId != order.VisitId || plan.PatientId != order.PatientId || plan.RxVersion != order.RxVersion ||
            plan.PatientName != order.PatientName || plan.PriceVersion <= 0 ||
            plan.PreviewToken is not { Length: 64 } || !plan.PreviewToken.All(Uri.IsHexDigit)
            || plan.Lines.Length != items.Length) throw new SaleError("Đơn đã thay đổi. Tải lại đơn.");
        foreach (var item in items)
        {
            var line = plan.Lines.SingleOrDefault(l => l.DrugCode == item.DrugCode);
            var selected = order.Lines.Single(l => l.DrugCode == item.DrugCode);
            if (line is null || line.Quantity != item.Quantity || line.Price != selected.Price ||
                line.Unit != selected.Unit || line.Name != selected.Name || line.Returned != 0 ||
                !line.Lots.SequenceEqual(line.Lots.OrderBy(l => l.ExpiresOn)))
                throw new SaleError("Kiểm tra lại thuốc, giá hoặc phân bổ lô. Cần tải lại đơn.", SaleRules.Row(item.DrugCode));
        }
        var details = $"Đơn #{order.VisitId} · {order.PatientName} ({order.PatientCode ?? $"#{order.PatientId}"})\nBảng giá thuốc v{plan.PriceVersion} · Lô FEFO\n" +
            string.Join("\n", SaleRules.Describe(plan.Lines)) +
            $"\nTổng: {plan.Gross} · Đã duyệt giảm: {plan.Discount}\nPhải thu: {plan.Total}";
        return (plan, items, details);
    }

    public Task<long?> PayAsync(SaleOrder order, IReadOnlyDictionary<string, string> quantities, string method,
        string reference, CancellationToken ct) => RunAsync<long?>(async () =>
    {
        if (!Reception) throw Denied();
        var code = SaleRules.Reference(method, reference);
        var (plan, items, details) = await PreviewAsync(order, quantities, ct);
        if (plan.Total.Dong == 0 && method != "cash") throw new SaleError("Với tổng 0 đ, chọn tiền mặt.", "method");
        var body = new { order.VisitId, items, plan.PreviewToken, amount = plan.Total, method, transaction_code = code };
        return await WriteAsync("pay", body, "Thu đủ và xuất thuốc", details + Payment(method, code) +
            "\nKiểm tra đã nhận đủ tiền trước khi xác nhận.", a => a.SaleId, ct);
    });

    public Task<long?> DiscountAsync(SaleOrder order, IReadOnlyDictionary<string, string> quantities, string discount,
        string reason, CancellationToken ct) => RunAsync<long?>(async () =>
    {
        if (!Manager) throw Denied();
        reason = SaleRules.Reason(reason);
        Money amount;
        try { amount = Money.Parse(discount); }
        catch (BillingError error) { throw new SaleError(error.Message, "amount"); }
        var (plan, items, details) = await PreviewAsync(order, quantities, ct);
        if (amount == plan.Discount || amount.Dong > plan.Gross.Dong)
            throw new SaleError("Mức giảm phải thay đổi và không vượt tổng tiền thuốc.", "amount");
        var body = new { order.VisitId, items, plan.PreviewToken, amount, reason };
        return await WriteAsync("discount", body, "Duyệt mức giảm", details +
            $"\nMức giảm mới: {amount} · Còn thu: {new Money(plan.Gross.Dong - amount.Dong)}\nLý do: {reason}" +
            "\nChỉ áp dụng khi lễ tân chọn đúng các thuốc và số lượng này.", a => a.DiscountId, ct);
    });

    public Task<long?> RequestAsync(DrugSale sale, IReadOnlyDictionary<string, string> quantities, string reason,
        CancellationToken ct) => RunAsync<long?>(async () =>
    {
        if (!Reception || sale.PendingId.HasValue || sale.Status is not ("paid" or "partial_return")) throw Denied();
        SaleRules.CheckReceipt(sale);
        reason = SaleRules.Reason(reason);
        var items = Select(sale.Lines.Select(x => (x.DrugCode, x.Quantity - x.Returned, (long?)x.Returned)), quantities);
        var details = $"Phiếu #{sale.SaleId} · {sale.PatientName}\n" + string.Join("\n", items.Select(x =>
        {
            var original = sale.Lines.Single(l => l.DrugCode == x.DrugCode);
            return $"{original.Name} ({x.DrugCode}) · Trả {x.Quantity} {original.Unit} · Giá gốc {original.Price}\n" +
                string.Join("\n", SaleRules.ExpectedReturn(original, x.Quantity));
        }));
        return await WriteAsync("request", new { sale.SaleId, items, reason }, "Gửi đề nghị trả thuốc",
            details + $"\nLý do: {reason}\nĐối chiếu đúng lô nhận lại. Nếu khác lô, quay lại, không gửi. Chờ quản lý duyệt, chưa hoàn tiền.",
            a => a.Amount is Money value && value.Plus(sale.Refunded).Dong <= sale.Total.Dong ? a.RequestId : 0, ct);
    });

    public Task<long?> CancelAsync(DrugSale sale, string reason, CancellationToken ct) => RunAsync<long?>(async () =>
    {
        if (!Manager || sale.PendingId.HasValue || sale.Status != "paid") throw Denied();
        SaleRules.CheckReceipt(sale);
        reason = SaleRules.Reason(reason);
        return await WriteAsync("cancel", new { sale.SaleId, reason }, "Hủy phiếu bán",
            $"Phiếu #{sale.SaleId} · {sale.PatientName} · Đã thu {sale.Total}\nLý do: {reason}\n" +
            "Không hoàn tiền, không cộng lại tồn. Nếu nhận lại thuốc, dùng quy trình trả thuốc thay vì hủy.",
            a => a.SaleId == sale.SaleId ? a.SaleId : 0, ct);
    });

    public static string ReturnDetails(SaleReturn row) =>
        $"Đề nghị #{row.RequestId} · Phiếu bán #{row.SaleId}\n" + string.Join("\n", row.Lines.Select(x =>
            $"{x.DrugCode} · {x.Name} × {x.Quantity} {x.Unit} · {x.Amount}\n" + string.Join("\n", x.Lots.Select(l => l.ToString())))) +
        $"\nTổng hoàn: {row.Amount}\nLý do đề nghị: {row.Reason}";

    public bool CanDecide(SaleReturn row) =>
        Manager && row.Status == "pending" && row.ActorId > 0 && row.ActorId != api.User.Id;

    public Task<long?> DecideAsync(SaleReturn row, bool approve, string reason, string method, string reference,
        CancellationToken ct) => RunAsync<long?>(async () =>
    {
        if (!CanDecide(row)) throw Denied();
        reason = SaleRules.Reason(reason);
        var description = ReturnDetails(row) + $"\nLý do xử lý: {reason}";
        if (!approve) return await WriteAsync("reject", new { row.RequestId, reason }, "Từ chối trả thuốc",
            description, a => a.RequestId == row.RequestId ? a.RequestId : 0, ct);
        if (row.Amount.Dong == 0 && method != "cash") throw new SaleError("Với tổng 0 đ, chọn tiền mặt.", "method");
        var code = SaleRules.Reference(method, reference);
        return await WriteAsync("approve", new { row.RequestId, reason, method, transaction_code = code },
            "Duyệt trả và hoàn tiền", description + Payment(method, code) +
            "\nNếu thuốc thực nhận khác lô, quay lại để từ chối. Kiểm tra tiền hoàn. Ghi hủy, không cộng tồn khả dụng.",
            a => a.Amount == row.Amount ? a.RefundId : 0, ct);
    });

    public static string DisposalDetails(ReturnDisposal[] rows) =>
        $"Hoàn #{rows[0].RefundId} · Phiếu bán #{rows[0].SaleId}\n" +
        string.Join("\n", rows.Select(x => $"{x.Name} ({x.DrugCode}) · Lô {x.LotNumber} · Hạn {x.ExpiresOn:dd/MM/yyyy} · {x.Quantity} {x.Unit}")) +
        $"\nLý do: {rows[0].Reason} · {BillingRules.Time(rows[0].CreatedAt)}";

    public Task<long?> DisposeReturnAsync(ReturnDisposal[] rows, string reason, CancellationToken ct) =>
        RunAsync<long?>(async () =>
        {
            if (!Keeper || rows.Length == 0 || rows.Any(x => x.Acknowledged || x.RefundId != rows[0].RefundId))
                throw Denied();
            reason = SaleRules.Reason(reason);
            return await WriteAsync("dispose", new { rows[0].RefundId, reason }, "Xác nhận đã tiêu hủy",
                DisposalDetails(rows) + $"\nGhi nhận tiêu hủy tất cả các lô trên. Không thay đổi tồn.\nLý do: {reason}",
                a => a.Acknowledged && a.RefundId == rows[0].RefundId ? a.RefundId : 0, ct);
        });

    private static string Payment(string method, string? code) =>
        $"\n{BillingRules.Method(method)}" + (code is null ? "" : $" · Mã giao dịch: {code}");

    public Task<ReceiptText?> PreviewAndIssueAsync(DrugSale sale, CancellationToken ct) =>
        RunAsync<ReceiptText?>(async () =>
        {
            if (!Reception) throw Denied();
            // Read the latest immutable rows and mutable status before even presenting F4.
            var current = (await ReceiptsAsync(checked(sale.SaleId + 1), ct)).Items
                .SingleOrDefault(x => x.SaleId == sale.SaleId) ?? throw new SaleError("Không thấy phiếu. Hãy tải lại.");
            var preview = ReceiptText.Preview(current);
            var text = preview.Heading + "\n" + preview.Stamp + "\n\n" + string.Join("\n", preview.Lines) +
                "\n\nNếu hủy hộp in sau khi đã cấp bản, lần tiếp theo vẫn là IN LẠI.";
            if (!await confirm("Xem trước biên lai thuốc A4", text, "Cấp bản và mở cửa sổ in")) return null;
            var issued = await PostAsync<DrugSale>("print", new { current.SaleId, current.PrintCount, current.Status,
                current.Refunded }, ct);
            var paper = ReceiptText.Issued(issued);
            if (issued.PrintCount != checked(current.PrintCount + 1) || issued.Status != current.Status ||
                paper.Heading != preview.Heading || !paper.Lines.SequenceEqual(preview.Lines)) throw new JsonException();
            return paper;
        });

    private async Task<long?> WriteAsync(string path, object body, string action, string details, Func<Ack, long> verify,
        CancellationToken ct)
    {
        ct.ThrowIfCancellationRequested();
        if (!await confirm(action + "?", details, action)) return null;
        var id = verify(await PostAsync<Ack>(path, body, ct));
        return id > 0 ? id : throw new JsonException();
    }

    private async Task<T> PostAsync<T>(string path, object body, CancellationToken ct)
    {
        ct.ThrowIfCancellationRequested();
        NeedsReload = true;
        try { return await api.SalePostAsync<T>(path, body, ct); }
        catch (ClinicProblem error) when (error.Status is 400 or 422 || error.Problem?.Code == "TRANSFER_CODE_DUPLICATE")
        {
            NeedsReload = false; // Definitive field rejection. Never replay, require another deliberate confirmation.
            throw;
        }
    }

    private async Task<T> RunAsync<T>(Func<Task<T>> work)
    {
        if (NeedsReload || Interlocked.CompareExchange(ref working, 1, 0) != 0)
            throw new SaleError("Đang xử lý hoặc chưa đối chiếu kết quả. Tải lại trước khi thao tác tiếp.");
        try { return await work(); }
        finally { Volatile.Write(ref working, 0); }
    }
}
