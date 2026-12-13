using System.Text.Json;
using System.Text.Json.Serialization;

namespace MinhDuc.Core;

public sealed partial class ClinicApi
{
    internal Task<T> ClsGetAsync<T>(string suffix, CancellationToken ct) =>
        session.CallAsync<T>(HttpMethod.Get, "cls/" + suffix, null, null, ct);

    internal Task<T> ClsPostAsync<T>(string suffix, object body, CancellationToken ct) =>
        session.CallAsync<T>(HttpMethod.Post, "cls/" + suffix, body, NewKey(), ct);
}

[JsonNumberHandling(JsonNumberHandling.Strict)]
public sealed record ClsOrder(long Id, long VisitId, string VisitStatus, string PatientCode, string PatientName,
    string Code, string Name, [property: JsonRequired] Money Total, [property: JsonRequired] Money Paid,
    [property: JsonRequired] Money Due, [property: JsonRequired] Money Remaining,
    [property: JsonRequired] Money Refunded, [property: JsonRequired] bool Performed,
    string Status, ClsAdjustment? PendingAdjustment, bool LabApproved = false, bool ImagingApproved = false,
    long? ApprovedRefundId = null)
{
    public string Summary => $"#{Id} · Lượt #{VisitId} · {PatientCode} · {PatientName}\n{Code} · {Name}";
    public string Balance => $"Giá gốc {Total} · Phải thu {Due} · Đã thu {Paid} · Đã hoàn {Refunded} · Còn {Remaining}";
    public string StatusLabel => Status switch
    {
        "open" => "Chưa thu", "paid" => "Đã thu đủ", "cancelled" => "Đã hủy chỉ định",
        "no_charge" => "Không thu", "refunded" => "Đã hoàn tiền", _ => throw new JsonException()
    };

    // No split collections. A refund never re-opens a paid order.
    internal bool ValidBalance() => Total.Dong > 0 && Due.Dong <= Total.Dong && Paid.Dong <= Total.Dong &&
        Refunded.Dong <= Paid.Dong && (Status switch
        {
            "open" => Due.Dong > 0 && Paid.Dong == 0 && Remaining == Due,
            "paid" => Paid.Dong > 0 && Paid == Due && Refunded.Dong == 0 && Remaining.Dong == 0,
            "refunded" => Refunded.Dong > 0 && Paid == Due && Remaining.Dong == 0,
            "cancelled" or "no_charge" => Due.Dong == 0 && Paid.Dong == 0 && Remaining.Dong == 0,
            _ => false
        });

    public override string ToString() => nameof(ClsOrder);
}

internal sealed record ClsPageResult(ClsOrder[] Items, long? Next);
internal sealed record ClsAck(long Id);
internal sealed record ClsPayment(long Id, long OrderId, [property: JsonRequired] Money Remaining);

public sealed class ClsError(string message, string field = "") : Exception(message)
{
    public string Field { get; } = field;
    public static ClsError Explain(Exception e) => e switch
    {
        ClsError input => input,
        ClinicProblem { Status: 401 or 403 } denied => new(denied.UserMessage),
        ClinicProblem { Problem.Code: "STALE_VERSION" } => new("Chỉ định đã thay đổi hoặc đã ghi nhận. Tải lại và kiểm tra số còn phải thu."),
        ClinicProblem { Problem.Code: "BILL_SERVICE_INVALID" } => new("Mã chỉ số hoặc bảng giá không còn hiệu lực. Tải lại danh sách."),
        ClinicProblem { Problem.Code: "BILL_LOCKED" } => new("Trạng thái chỉ định hoặc khoản thu không cho phép thao tác này. Tải lại để kiểm tra."),
        ClinicProblem { Problem.Code: "SETTLEMENT_CLOSED" } => new("Ngày đã chốt. Không thể ghi thêm khoản thu."),
        ClinicProblem { Problem.Code: "TRANSFER_CODE_DUPLICATE" } => new("Mã chuyển khoản đã dùng. Đối chiếu lại giao dịch.", "transaction_code"),
        ClinicProblem { Problem.Code: "BILL_TRANSACTION_REQUIRED" } => new("Kiểm tra mã chuyển khoản.", "transaction_code"),
        ClinicProblem { Problem.Code: "BILL_FULL_AMOUNT_REQUIRED" } => new("Chỉ được thu đủ một lần theo giá đã duyệt."),
        ClinicProblem { Problem.Code: "BILL_REASON_REQUIRED" } => new("Nhập lý do hợp lệ.", "reason"),
        ClinicProblem { Problem.Code: "BILL_AMOUNT_INVALID" } => new("Kiểm tra số tiền theo chỉ định.", "amount"),
        ClinicProblem { Status: 404 } => new("Không tìm thấy lượt hoặc chỉ định. Kiểm tra lại mã."),
        ClinicProblem problem => new($"Máy chủ từ chối yêu cầu (HTTP {problem.Status}). Kiểm tra lại trạng thái."),
        JsonException => new("Dữ liệu chỉ định không đầy đủ hoặc số tiền không khớp. Tải lại để kiểm tra."),
        _ => new("Chưa nhận được kết quả. Kiểm tra kết nối và tải lại trước khi thao tác.")
    };
}

// Each desk is bound to one visit filter and one page returned by the server.
// No POST is retried. An uncertain result or stale balance requires a fresh read.
public sealed partial class ClsDesk(ClinicApi api, Func<string, string, string, Task<bool>> confirm)
{
    private int busy;
    private long? activeVisit, ownedVisit;
    public string? OrderingFor { get; private set; }
    public IReadOnlyList<ClsOrder> Orders { get; private set; } = [];
    public IReadOnlyList<ServicePrice> Available { get; private set; } = [];
    public long? Next { get; private set; }
    public bool NeedsReload { get; private set; } = true;
    public bool Doctor => api.User.Roles.Contains("doctor");
    public bool Reception => api.User.Roles.Contains("reception");
    public bool Manager => api.User.Roles.Contains("manager");
    public bool CanListAll => Reception || Manager;

    public async Task LoadAsync(long? visitId, long? after, CancellationToken ct)
    {
        Begin();
        try
        {
            NeedsReload = true;
            OrderingFor = null;
            ownedVisit = activeVisit = Next = null;
            Orders = [];
            Available = [];
            if (!CanListAll && !Doctor) throw Denied();
            if (visitId is <= 0 || (!CanListAll && visitId is null))
                throw new ClsError("Nhập ID lượt bạn phụ trách.", "visit_id");
            if (after is <= 0) throw new ClsError("Tải lại từ trang đầu.");
            var query = new List<string>();
            if (visitId.HasValue) query.Add(FormattableString.Invariant($"visit_id={visitId}"));
            if (after.HasValue) query.Add(FormattableString.Invariant($"after={after}"));
            var page = await api.ClsGetAsync<ClsPageResult>("orders" +
                (query.Count == 0 ? "" : "?" + string.Join("&", query)), ct);
            if (page.Items is null || page.Next.HasValue && (page.Items.Length == 0 || page.Next != page.Items[^1]?.Id))
                throw new JsonException();
            var previous = after ?? 0;
            foreach (var row in page.Items)
            {
                if (row is null || row.Id <= previous || row.VisitId <= 0 || visitId.HasValue && row.VisitId != visitId ||
                    row.VisitStatus is not ("registered" or "waiting" or "in_progress" or "completed" or "cancelled") ||
                    string.IsNullOrWhiteSpace(row.PatientCode) || string.IsNullOrWhiteSpace(row.PatientName) ||
                    !ValidCode(row.Code) || string.IsNullOrWhiteSpace(row.Name) || !row.ValidBalance() ||
                    row.PendingAdjustment is { } pending && (!pending.Valid() || pending.Decision is not null))
                    throw new JsonException();
                previous = row.Id;
            }
            if (Doctor && visitId is long id)
            {
                var visit = await api.VisitAsync(id, ct);
                if (visit.Id != id || visit.PatientId <= 0) throw new JsonException();
                if (visit.DoctorId == api.User.Id && visit.Status is "registered" or "waiting" or "in_progress")
                    ownedVisit = id;
                if (!CanListAll && ownedVisit is null) throw Denied();
                if (ownedVisit == id && visit.Status == "in_progress")
                {
                    var patient = await api.PatientAsync(visit.PatientId, ct);
                    if (patient.Id != visit.PatientId || string.IsNullOrWhiteSpace(patient.Code) ||
                        string.IsNullOrWhiteSpace(patient.FullName) || page.Items.Any(x => x.PatientCode != patient.Code))
                        throw new JsonException();
                    // One published K13 book holds at most 30 prices.
                    var prices = await api.ClsGetAsync<PageResult<ServicePrice>>("available?limit=100", ct);
                    if (prices.Items is null || prices.Cursor is not null ||
                        prices.Items.Any(x => x is null || !ValidCode(x.Code) || string.IsNullOrWhiteSpace(x.Name) ||
                            x.Price.Dong <= 0) || prices.Items.Select(x => x.Code).Distinct().Count() != prices.Items.Length)
                        throw new JsonException();
                    activeVisit = id;
                    OrderingFor = $"Lượt #{id} · {patient.Code} · {patient.FullName}";
                    Available = Array.AsReadOnly(prices.Items);
                }
            }
            Orders = Array.AsReadOnly(page.Items);
            Next = page.Next;
            NeedsReload = false;
        }
        finally { Volatile.Write(ref busy, 0); }
    }

    private static bool ValidCode(string? code) => code is { Length: 7 } && code.All(char.IsAsciiDigit);
    private bool Current(ClsOrder row) => !NeedsReload && Orders.Any(order => ReferenceEquals(order, row));
    // Reception sees availability, never a draft or the editors. These are
    // menu hints only; both HTTP operations re-check the source and role.
    public IReadOnlyList<PrintChoice> Printable(ClsOrder row)
    {
        if (!Current(row) || row.VisitStatus == "cancelled" || row.Status == "cancelled") return [];
        var choices = new List<PrintChoice>();
        if (Doctor && ownedVisit == row.VisitId && row.VisitStatus == "in_progress")
            choices.Add(new(PrintKind.ClsOrder, row.Id, "Phiếu chỉ định"));
        if (Reception)
        {
            if (row.Paid.Dong > 0 && row.Status is "paid" or "refunded")
                choices.Add(new(PrintKind.ClsReceipt, row.Id, "Biên lai CLS"));
            if (row.Performed && row.LabApproved)
                choices.Add(new(PrintKind.Lab, row.Id, "Kết quả xét nghiệm đã duyệt"));
            if (row.Performed && row.ImagingApproved)
                choices.Add(new(PrintKind.Imaging, row.Id, "Kết quả CĐHA đã duyệt"));
        }
        if (Manager && row.Status == "refunded" && row.ApprovedRefundId is > 0)
            choices.Add(new(PrintKind.Refund, row.ApprovedRefundId.Value, "Phiếu hoàn CLS"));
        return choices;
    }

    public bool CanPay(ClsOrder row) => Reception && Current(row) && row.VisitStatus != "cancelled" &&
        row.Status == "open" && row.Remaining.Dong > 0;
    public bool CanPerform(ClsOrder row) => Doctor && Current(row) && activeVisit == row.VisitId &&
        row.VisitStatus == "in_progress" && row.Status is not ("cancelled" or "refunded") && !row.Performed;

    public Task<string?> OrderAsync(ServicePrice? item, CancellationToken ct)
    {
        if (NeedsReload || !Doctor || activeVisit is not long id) throw Denied();
        if (item is null || !Available.Any(p => ReferenceEquals(p, item)))
            throw new ClsError("Chọn một chỉ số có giá trong danh mục.", "code");
        if (Orders.Any(row => row.Code == item.Code)) throw new ClsError("Lượt đã có chỉ định này.", "code");
        return SubmitAsync("Lập chỉ định cận lâm sàng?", $"{OrderingFor}\n{item.Code} · {item.Name}\nGiá hiện hành: {item.Price}. Kiểm tra giá đã ghi sau khi lập.",
            "Xác nhận chỉ định", async () =>
            {
                var ack = await api.ClsPostAsync<ClsAck>("orders", new { visit_id = id, item.Code }, ct);
                if (ack.Id <= 0) throw new JsonException();
                return $"Đã lập chỉ định #{ack.Id}.";
            });
    }

    public Task<string?> PerformAsync(ClsOrder row, CancellationToken ct)
    {
        if (!CanPerform(row)) throw Denied();
        return SubmitAsync("Ghi nhận đã thực hiện?", $"{row.Summary}\nKhông thay đổi tình trạng thanh toán.",
            "Đã thực hiện", async () =>
            {
                var ack = await api.ClsPostAsync<ClsAck>("perform", new { order_id = row.Id }, ct);
                if (ack.Id != row.Id) throw new JsonException();
                return $"Đã ghi nhận thực hiện chỉ định #{row.Id}.";
            });
    }

    public Task<string?> PayAsync(ClsOrder row, string method, string reference, CancellationToken ct)
    {
        if (!CanPay(row)) throw Denied();
        var amount = row.Remaining;
        var code = Transaction(method, reference);
        var details = $"{row.Summary}\n{row.Balance}\nThu đủ một lần: {amount} · {BillingRules.Method(method)}" +
            (code is null ? "" : $"\nMã giao dịch: {code}") +
            (row.PendingAdjustment is { } pending ? $"\nĐề nghị {pending.Label} #{pending.Id} chưa được duyệt, chưa làm thay đổi số phải thu." : "") +
            "\nChỉ xác nhận sau khi đã nhận đủ tiền.";
        return SubmitAsync("Xác nhận thu cận lâm sàng?", details, "Xác nhận đã thu", async () =>
        {
            var ack = await api.ClsPostAsync<ClsPayment>("payments", new
            {
                order_id = row.Id, expected_remaining = row.Remaining, amount, method, transaction_code = code
            }, ct);
            if (ack.Id <= 0 || ack.OrderId != row.Id || ack.Remaining.Dong != 0)
                throw new JsonException();
            return $"Đã ghi khoản thu #{ack.Id} · Chỉ định #{row.Id} · Còn {ack.Remaining}.";
        });
    }

    private static ClsError Denied() => new("Vai trò hoặc trạng thái chỉ định không cho phép thao tác này.");
    private void Begin()
    {
        if (Interlocked.CompareExchange(ref busy, 1, 0) != 0) throw new ClsError("Đang xử lý yêu cầu.");
    }

    private async Task<string?> SubmitAsync(string title, string text, string action, Func<Task<string>> send)
    {
        Begin();
        try
        {
            if (NeedsReload) throw Denied();
            if (!await confirm(title, text, action)) return null;
            NeedsReload = true;
            try { return await send(); }
            catch (ClinicProblem e) when (e.Status is 400 or 422 || e.Problem?.Code == "TRANSFER_CODE_DUPLICATE")
            {
                NeedsReload = false; // Explicit rejection; keep field errors and allow manual correction.
                throw;
            }
        }
        finally { Volatile.Write(ref busy, 0); }
    }
}
