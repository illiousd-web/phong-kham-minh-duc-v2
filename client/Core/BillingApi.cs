using System.Text.Json;
using System.Text.Json.Serialization;

namespace MinhDuc.Core;

public sealed partial class ClinicApi
{
    internal Task<T> BillingGetAsync<T>(string path, CancellationToken ct) =>
        session.CallAsync<T>(HttpMethod.Get, "billing" + path, null, null, ct);

    internal Task<T> BillingPostAsync<T>(string action, object body, CancellationToken ct) =>
        session.CallAsync<T>(HttpMethod.Post, "billing/" + action, body, NewKey(), ct);
}

public sealed record BillList(Bill[] Items, long? Next);
internal sealed record BillAck([property: JsonRequired] long Version, long? VisitId);

public enum BillAction { Select, Pay, Discount, Cancel, Refund, NoCharge, Print }

// A short-lived, single-flight desk. No job queue or replay on a timeout. A
// caller must fetch current state before it can submit another mutation.
public sealed class BillingDesk(ClinicApi api)
{
    private int writing;
    public bool NeedsReload { get; private set; }
    public bool Manager => api.User.Roles.Contains("manager");
    public bool Reception => api.User.Roles.Contains("reception");
    public bool Busy => Volatile.Read(ref writing) != 0;

    public async Task<PriceList> PricesAsync(CancellationToken ct)
    {
        if (!Manager && !Reception && !api.User.Roles.Contains("doctor")) throw Denied();
        var prices = await api.BillingGetAsync<PriceList>("/prices", ct);
        if (prices.Items is null || prices.Version < 0 || (prices.Version == 0) != (prices.Items.Length == 0))
            throw new JsonException();
        if (prices.Version != 0) BillingRules.ValidatePrices(prices.Items);
        return prices;
    }

    public async Task<BillList> ListAsync(string status, long after, CancellationToken ct)
    {
        if ((!Manager && !Reception) || status == "active" && !Manager ||
            status is not ("pending" or "active" or "paid" or "cancelled" or "refunded" or "no_charge"))
            throw Denied();
        var list = await api.BillingGetAsync<BillList>(
            FormattableString.Invariant($"?status={status}&after={after}"), ct);
        if (list.Items is null || list.Items.Any(b => b is null || b.VisitId <= 0 ||
            b.Status != status && !b.Anomaly)) throw new JsonException();
        return list;
    }

    public async Task<Bill> ReadAsync(long id, CancellationToken ct)
    {
        if ((!Manager && !Reception) || id <= 0) throw Denied();
        var bill = await api.BillingGetAsync<Bill>(FormattableString.Invariant($"?visit_id={id}"), ct);
        if (bill.VisitId != id || bill.Items is null || bill.PatientId <= 0 ||
            string.IsNullOrWhiteSpace(bill.Code) || string.IsNullOrWhiteSpace(bill.FullName) ||
            bill.PrintCount < 0 || bill.Version < 0 || bill.Status == "active" && !Manager)
            throw new JsonException();
        if (!bill.Anomaly && bill.Items.Length != 0)
        {
            // Never display or act on an inconsistent monetary snapshot.
            try
            {
                var sum = bill.Items.Aggregate(new Money(0), (total, item) => total.Plus(item.Price));
                if (bill.Total != sum || bill.Discount is not Money discount || discount.Dong > sum.Dong ||
                    bill.Status == "pending" && (bill.Due is not Money due || due.Plus(discount) != sum) ||
                    bill.IsCollected && (bill.Paid is not Money paid || paid.Plus(discount) != sum ||
                        bill.Refund?.Dong > paid.Dong))
                    return AsAnomaly(bill);
            }
            catch (OverflowException) { return AsAnomaly(bill); }
        }
        return bill;
    }

    private static Bill AsAnomaly(Bill bill) => bill with { Status = "anomaly", Items = [],
        Total = null, Discount = null, Due = null, Paid = null, Refund = null };

    public IReadOnlyList<PrintChoice> Printable(Bill bill)
    {
        if (NeedsReload || bill.Anomaly) return [];
        var choices = new List<PrintChoice>();
        if (Allows(bill, BillAction.Print) && (bill.VisitStatus != "cancelled" || bill.Status != "cancelled") &&
            (bill.Status == "paid" || bill.PrintCount > 0))
            choices.Add(new(PrintKind.ServiceReceipt, bill.VisitId, "Biên lai dịch vụ"));
        if (Manager && bill.Status == "refunded" && bill.ReceiptId is > 0 && bill.Refund is { Dong: > 0 })
            choices.Add(new(PrintKind.ServiceRefund, bill.ReceiptId.Value, "Phiếu hoàn dịch vụ"));
        return choices;
    }

    public bool Allows(Bill bill, BillAction action) => !bill.Anomaly &&
        (bill.VisitStatus != "cancelled" || action == BillAction.Print) && action switch
    {
        BillAction.Select => Reception && bill.CanSelect,
        BillAction.Pay => Reception && bill.CanPay,
        BillAction.Print => Reception && bill.IsCollected,
        BillAction.Discount => Manager && bill.CanPay && bill.Discount is { Dong: 0 },
        BillAction.Cancel => Manager && bill.Status == "paid",
        BillAction.Refund => Manager && bill.Status == "paid" && bill.Paid is { Dong: > 0 },
        BillAction.NoCharge => Manager && bill.Status is "active" or "pending",
        _ => false
    };

    public Task<PriceList> PublishAsync(PriceList current, ServicePrice[] items, CancellationToken ct)
    {
        if (!Manager) throw Denied();
        BillingRules.ValidatePrices(items);
        return WriteAsync(async () =>
        {
            var ack = await api.BillingPostAsync<BillAck>("prices", new { current.Version, items }, ct);
            if (ack.Version <= current.Version) throw new JsonException();
            return await PricesAsync(ct);
        });
    }

    public Task<Bill> SelectAsync(Bill bill, PriceList prices, string[] codes, CancellationToken ct)
    {
        BillingRules.Estimate(prices, codes);
        return ChangeAsync(bill, BillAction.Select, "select",
            new { bill.VisitId, bill.VisitVersion, bill.Version, price_version = prices.Version, codes }, ct);
    }

    public Task<Bill> PayAsync(Bill bill, string method, string transaction, CancellationToken ct)
    {
        if (!bill.CanPay || bill.Due is not Money amount) throw Denied();
        if (amount.Dong == 0 && method != "cash") throw new BillingError("Phiếu giảm toàn bộ chỉ ghi nhận bằng tiền mặt.");
        var code = BillingRules.Transaction(method, transaction);
        return ChangeAsync(bill, BillAction.Pay, "pay",
            new { bill.VisitId, bill.VisitVersion, bill.Version, amount, method, transaction_code = code }, ct);
    }

    public Task<Bill> AdjustAsync(Bill bill, BillAction action, string reason, Money? amount,
        string method, string transaction, CancellationToken ct)
    {
        if (!Allows(bill, action)) throw Denied();
        reason = BillingRules.Reason(reason);
        var limit = action == BillAction.Discount ? bill.Due : bill.Paid;
        if (action is BillAction.Discount or BillAction.Refund &&
            (amount is not { Dong: > 0 } || limit is null || amount.Value.Dong > limit.Value.Dong))
            throw new BillingError("Số tiền phải lớn hơn 0 đ và không vượt quá " + limit + ".");
        var change = new { bill.VisitId, bill.VisitVersion, bill.Version, reason };
        return action switch
        {
            BillAction.NoCharge => ChangeAsync(bill, action, "no-charge", change, ct),
            BillAction.Cancel => ChangeAsync(bill, action, "cancel", change, ct),
            BillAction.Discount => ChangeAsync(bill, action, "discount",
                new { bill.VisitId, bill.VisitVersion, bill.Version, amount, reason }, ct),
            BillAction.Refund => ChangeAsync(bill, action, "refund",
                new { bill.VisitId, bill.VisitVersion, bill.Version, amount, reason, method,
                    transaction_code = BillingRules.Transaction(method, transaction) }, ct),
            _ => throw Denied()
        };
    }

    private Task<Bill> ChangeAsync(Bill bill, BillAction action, string path, object body, CancellationToken ct)
    {
        if (!Allows(bill, action)) throw Denied();
        return WriteAsync(async () =>
        {
            var ack = await api.BillingPostAsync<BillAck>(path, body, ct);
            if (ack.VisitId != bill.VisitId || ack.Version <= bill.Version) throw new JsonException();
            var current = await ReadAsync(bill.VisitId, ct);
            if (current.Version < ack.Version) throw new JsonException();
            return current;
        });
    }

    public Task<Bill> IssueAsync(Bill preview, CancellationToken ct)
    {
        if (!Allows(preview, BillAction.Print)) throw Denied();
        BillingRules.CheckReceipt(preview);
        return WriteAsync(async () =>
        {
            var bill = await api.BillingPostAsync<Bill>("print",
                new { preview.VisitId, preview.VisitVersion, preview.Version }, ct);
            BillingRules.CheckReceipt(bill);
            if (bill.VisitId != preview.VisitId || bill.ReceiptId != preview.ReceiptId ||
                bill.Status != preview.Status || bill.PatientId != preview.PatientId ||
                bill.PrintCount <= preview.PrintCount || bill.PrintedAt is null ||
                bill.Paid != preview.Paid || bill.Discount != preview.Discount ||
                !bill.Items.SequenceEqual(preview.Items)) throw new JsonException();
            return bill;
        });
    }

    private async Task<T> WriteAsync<T>(Func<Task<T>> send)
    {
        if (NeedsReload || Interlocked.CompareExchange(ref writing, 1, 0) != 0)
            throw new BillingError("Yêu cầu đang xử lý hoặc trạng thái chưa rõ. Tải lại trước khi thao tác.");
        try { return await send(); }
        catch
        {
            // The page creates a new desk only on a deliberate reload. No retry of
            // an old receipt, even after a successful write followed by a failed GET.
            NeedsReload = true;
            throw;
        }
        finally { Volatile.Write(ref writing, 0); }
    }

    private static BillingError Denied() => new("Vai trò hoặc trạng thái phiếu không cho phép thao tác này.");

    public static string Message(Exception error) => error switch
    {
        BillingError local => local.Message,
        ClinicProblem { Status: 401 or 403 } problem => problem.UserMessage,
        ClinicProblem problem => problem.Problem?.Code switch
        {
            "BILL_REASON_REQUIRED" => "Cần nhập lý do.",
            "BILL_TRANSACTION_REQUIRED" => "Kiểm tra mã chuyển khoản (1–100 ký tự, phải có chữ hoặc số).",
            "TRANSFER_CODE_DUPLICATE" => "Mã giao dịch đã được sử dụng. Hãy kiểm tra lại.",
            "BILL_AMOUNT_INVALID" => "Số tiền không hợp lệ.",
            "BILL_FULL_AMOUNT_REQUIRED" => "Chỉ được thu đủ một lần theo tổng phải thu.",
            "BILL_SERVICE_INVALID" => "Kiểm tra mã dịch vụ và bảng giá hiện hành.",
            "BILL_LOCKED" => "Phiếu đã khóa hoặc giao dịch đã được xử lý.",
            "BILL_CHECK_REQUIRED" => "Cần kiểm tra · CHƯA XÁC ĐỊNH. Không thể ghi tiền.",
            "BILL_PRINT_REPLAY" => "Lần in đã được cấp. Tải lại phiếu để in lại.",
            "STALE_VERSION" => "Lượt, phiếu hoặc bảng giá đã thay đổi. Tải lại trước khi xác nhận.",
            _ => $"Máy chủ từ chối yêu cầu (HTTP {problem.Status}). Kiểm tra lại trạng thái."
        },
        _ => "Không xác nhận được kết quả. Kiểm tra kết nối rồi tải lại, không gửi lại thao tác."
    };
}
