using System.Globalization;
using System.Text.Json;

namespace MinhDuc.Core;

public sealed partial class ClinicApi
{
    internal Task<T> SettlementGetAsync<T>(string suffix, CancellationToken ct) =>
        session.CallAsync<T>(HttpMethod.Get, "settlement" + suffix, null, null, ct);

    internal Task<SettlementAck> SettlementWriteAsync(string action, object body, CancellationToken ct) =>
        session.CallAsync<SettlementAck>(HttpMethod.Post, "settlement/" + action, body, NewKey(), ct);
}

internal sealed record SettlementAck(long Id);

public sealed class SettlementError(string message, string field = "") : Exception(message)
{
    public string Field { get; } = field;

    public static SettlementError Explain(Exception error)
    {
        if (error is SettlementError local) return local;
        if (error is JsonException) return new("Dữ liệu quyết toán chưa đầy đủ hoặc không khớp. Kiểm tra lại trên máy chủ.");
        if (error is OverflowException) return new("Tổng tiền vượt giới hạn. Không thể hiển thị báo cáo này.");
        if (error is not ClinicProblem problem) return new(BillingDesk.Message(error));
        return problem.Problem?.Code switch
        {
            "SETTLEMENT_CLOSED" => new("Ngày đã khóa. Không thể sửa ngược kỳ đã chốt."),
            "SETTLEMENT_NOT_ENDED" => new("Chỉ chốt sau 00:00 ngày kế tiếp theo giờ Việt Nam."),
            "SETTLEMENT_STATE" => new("Trạng thái bàn giao đã thay đổi hoặc không cho phép thao tác này."),
            "SETTLEMENT_SNAPSHOT_LIMIT" => new("Dữ liệu vượt giới hạn ảnh chụp ngày hoặc báo cáo 32 MiB. Kiểm tra từng ngày, không cắt số liệu."),
            "SETTLEMENT_CHECK" => new("Chưa đối chiếu được chứng từ gốc. Kiểm tra sổ và điều chỉnh đã ghi."),
            "SETTLEMENT_REASON_REQUIRED" => new("Cần lý do hợp lệ để tiếp tục.", "reason"),
            "SETTLEMENT_DAY" => new("Kiểm tra ngày theo giờ Việt Nam, không chọn ngày tương lai.", "day"),
            "SETTLEMENT_AMOUNT" => new("Kiểm tra số tiền, dấu và hạn mức theo phiếu gốc.",
                problem.Problem.Field ?? "amount"),
            "SETTLEMENT_REFERENCE" when problem.Problem.Field == "receptionist_id" =>
                new("Chọn lễ tân còn hoạt động trong danh sách máy chủ.", "receptionist_id"),
            "SETTLEMENT_REFERENCE" => new("Không tìm thấy chứng từ hoặc mã hợp lệ trong kỳ.", problem.Problem.Field ?? "record_id"),
            "STALE_VERSION" => new("Sổ hoặc bàn giao đã thay đổi. Tải lại trước khi xác nhận."),
            "IDEMPOTENCY_CONFLICT" => new("Thao tác đã được xử lý. Kiểm tra kết quả trên máy chủ."),
            _ => new(BillingDesk.Message(error))
        };
    }
}

public sealed class SettlementDesk(ClinicApi api, Func<string, string, string, Task<bool>> confirm)
{
    public bool Reception => api.User.Roles.Contains("reception");
    public bool Manager => api.User.Roles.Contains("manager");
    public bool NeedsReload { get; private set; }
    private int working;
    private SettlementDay? current;
    private SettlementReport? report;

    private static SettlementError Denied() => new("Vai trò hoặc trạng thái bàn giao không cho phép thao tác.");
    public IReadOnlyList<PrintChoice> Printable(SettlementDay day) =>
        Manager && !NeedsReload && day is { Status: "closed", HandoverId: > 0 } &&
        (ReferenceEquals(day, current) || report?.Days.Any(d => ReferenceEquals(day, d)) == true)
            ? [new(PrintKind.Settlement, day.HandoverId.Value, $"Quyết toán {Date(day.Day)}")] : [];

    public bool CanDecide(SettlementDay day) => Manager && day.Status == "submitted" && day.HandoverBy != api.User.Id;
    public static string Date(DateOnly day) => day.ToString("dd/MM/yyyy", CultureInfo.InvariantCulture);

    public static DateOnly ParseDate(string value, string field)
    {
        if (!DateOnly.TryParseExact(value.Trim(), "dd/MM/yyyy", CultureInfo.InvariantCulture,
            DateTimeStyles.None, out var day)) throw new SettlementError("Nhập ngày theo dạng dd/mm/yyyy.", field);
        return day;
    }

    private async Task<SettlementDay> ReadAsync(DateOnly? day, CancellationToken ct)
    {
        if (!Reception && !Manager) throw Denied();
        var data = await api.SettlementGetAsync<SettlementDay>(day.HasValue
            ? FormattableString.Invariant($"?day={day:yyyy-MM-dd}") : "", ct);
        data.Validate(day ?? data.ServerToday);
        return data;
    }

    public async Task<SettlementDay> DayAsync(DateOnly? day, CancellationToken ct)
    {
        current = null;
        current = await ReadAsync(day, ct);
        return current;
    }

    public async Task<SettlementReport> ReportAsync(DateOnly from, DateOnly to, CancellationToken ct)
    {
        report = null;
        if (!Manager) throw Denied();
        var length = to.DayNumber - from.DayNumber + 1;
        if (length is < 1 or > 31) throw new SettlementError("Chọn từ 1 đến 31 ngày liên tiếp.", "to");
        var data = await api.SettlementGetAsync<SettlementReport>(
            FormattableString.Invariant($"/reports?from={from:yyyy-MM-dd}&to={to:yyyy-MM-dd}"), ct);
        if (data.Days is null || data.Days.Length != length) throw new JsonException();
        for (var i = 0; i < length; i++) data.Days[i].Validate(from.AddDays(i), full: true);
        _ = data.Totals().ToArray(); // Checked totals, never show a truncated range.
        report = data;
        return data;
    }

    private static string Reason(string text)
    {
        try { return BillingRules.Reason(text); }
        catch (BillingError e) { throw new SettlementError(e.Message, "reason"); }
    }

    private static long Count(string text, string field)
    {
        try { return Money.Parse(text).Dong; }
        catch (BillingError e) { throw new SettlementError(e.Message, field); }
    }

    public bool CanHandOver(SettlementDay d) => Reception && d.Status is "open" or "returned" &&
        ((d.AssignedTo ?? d.HandoverBy) is not long owner || owner == api.User.Id);

    public bool CanAssign(SettlementDay d) => Manager && d.Status is "open" or "returned";

    public Task<bool> AssignAsync(SettlementDay d, SettlementCashier? cashier, string input, CancellationToken ct) =>
        RunAsync(d, async () =>
        {
            if (!CanAssign(d)) throw Denied();
            var prior = d.ResponsibleId ?? d.AssignedTo ?? d.HandoverBy;
            if (cashier is null || cashier.Id <= 0 || cashier.Id == api.User.Id || cashier.Id == prior || d.EligibleReceptionists?.Contains(cashier) != true)
                throw new SettlementError("Chọn lễ tân phụ trách.", "receptionist_id");
            var reason = Reason(input);
            return await WriteAsync("assign", new { d.Day, d.Version, receptionist_id = cashier.Id, reason },
                prior.HasValue ? "Đổi người phụ trách" : "Phân công lễ tân", d,
                (prior.HasValue ? $"TK #{prior} → " : "") +
                $"{cashier.DisplayName} (#{cashier.Id})\nLý do: {reason}\nChỉ người mới được bàn giao. Giữ nguyên lịch sử cũ.", ct);
        });

    public Task<bool> HandoverAsync(SettlementDay d, string counted, CancellationToken ct) => RunAsync(d, async () =>
    {
        if (!CanHandOver(d)) throw Denied();
        var countedCash = Count(counted, "counted_cash");
        var details = $"Theo sổ {SettlementReport.Dong(d.Cash)} · Đếm thực tế {SettlementReport.Dong(countedCash)}" +
            $" · Lệch {SettlementReport.Dong(checked(countedCash - d.Cash))}\n" +
            $"Chưa khớp {d.Unmatched}/{d.Transfers.Length} mã · {SettlementReport.Pending(d)}\n" +
            string.Join("\n", d.Transfers.Select(t => t.Describe()).Concat(d.Rows.Where(x => x.Kind == "pending").Select(x => x.Describe())));
        return await WriteAsync("handover", new { d.Day, d.Version, countedCash }, "Gửi bàn giao", d, details, ct);
    });

    public Task<bool> MatchAsync(SettlementDay d, TransferCheck transfer, bool matched, CancellationToken ct) =>
        RunAsync(d, async () =>
        {
            if ((!Reception && !Manager) || d.Status == "closed" || !d.Transfers.Contains(transfer) ||
                transfer.Duplicate || matched == transfer.Matched && transfer.ActorId.HasValue) throw Denied();
            return await WriteAsync("match", new { d.Day, d.Version, transfer.CodeKey, matched },
                matched ? "Xác nhận khớp sao kê" : "Đánh dấu chưa khớp", d, transfer.Describe(), ct);
        });

    public Task<bool> DecideAsync(SettlementDay d, bool close, string input, CancellationToken ct) =>
        RunAsync(d, async () =>
        {
            if (!CanDecide(d) || close && (d.Stale || d.Day >= d.ServerToday)) throw Denied();
            var required = !close || d.CashDifference != 0 || d.Unmatched != 0;
            var reason = required || !string.IsNullOrWhiteSpace(input) ? Reason(input) : null;
            var text = string.Join("\n", d.Handover()) + (reason is null ? "" : $"\nLý do: {reason}") +
                (close ? "\nKhóa vĩnh viễn ngày này. Mọi điều chỉnh sau chốt sẽ thuộc kỳ hiện tại." :
                    "\nKhông sửa số đếm. Lễ tân cần gửi một lần bàn giao mới.");
            return await WriteAsync(close ? "close" : "return", new { d.Day, d.Version, d.HandoverId, reason },
                close ? "Chốt và khóa ngày" : "Trả lại bàn giao", d, text, ct);
        });

    public async Task<CorrectionHistory> HistoryAsync(SettlementDay original, SettlementEntry? row,
        long afterId, CancellationToken ct)
    {
        if (!Manager || !ReferenceEquals(current, original) || original.Status != "closed" || NeedsReload) throw Denied();
        if (row is not { CanCorrect: true } || !original.Rows.Contains(row) || afterId < 0)
            throw new SettlementError("Chọn phiếu thu gốc.", "record_id");
        var result = await api.SettlementGetAsync<CorrectionHistory>(
            FormattableString.Invariant($"/corrections?source={row.Source}&record_id={row.RecordId}&after_id={afterId}"), ct);
        if (result.Entries is null || result.Entries.Length > 100 || result.More && result.Entries.Length != 100)
            throw new JsonException();
        long? prior = afterId == 0 ? row.Amount : null;
        foreach (var e in result.Entries)
        {
            if (e.Id <= afterId || e.ActorId <= 0 || e.At == default || e.OriginalDay != original.Day ||
                e.Day <= e.OriginalDay || string.IsNullOrWhiteSpace(e.Reason) || e.Amount == 0 ||
                e.AmountBefore < 0 || e.AmountAfter < 0 || e.AmountBefore > row.Amount || e.AmountAfter > row.Amount ||
                prior.HasValue && prior != e.AmountBefore || checked(e.AmountBefore + e.Amount) != e.AmountAfter)
                throw new JsonException();
            prior = e.AmountAfter;
            afterId = e.Id;
        }
        return result;
    }

    public Task<bool> CorrectAsync(SettlementDay original, SettlementEntry? row, string value, string input, CancellationToken ct) =>
        RunAsync(original, async () =>
        {
            if (!Manager || original.Status != "closed") throw Denied();
            if (row is not { CanCorrect: true } || !original.Rows.Contains(row))
                throw new SettlementError("Chọn phiếu thu gốc của ngày đã chốt.", "record_id");
            var text = value.Trim();
            var negative = text.StartsWith('-');
            var magnitude = Count(negative || text.StartsWith('+') ? text[1..] : text, "amount");
            if (magnitude == 0 || magnitude > row.Amount)
                throw new SettlementError("Nhập mức điều chỉnh khác 0, không vượt số thu gốc.", "amount");
            var amount = negative ? -magnitude : magnitude;
            var reason = Reason(input);
            var today = await ReadAsync(null, ct); // A second, server-chosen day; never post a backdated correction.
            if (today.Status == "closed") throw new SettlementError("Ngày hiện tại đã khóa, không thể điều chỉnh.");
            return await WriteAsync("correct", new { today.Day, today.Version, original_day = original.Day,
                row.Source, row.RecordId, amount, reason }, "Duyệt điều chỉnh", today,
                $"Kỳ gốc {Date(original.Day)} · {row.Describe()}\nĐiều chỉnh doanh thu {SettlementReport.Dong(amount)}" +
                $"\nLý do: {reason}\nKhông thu hoặc hoàn tiền, không sửa phiếu hay kỳ gốc.", ct);
        });

    private async Task<bool> RunAsync(SettlementDay day, Func<Task<bool>> work)
    {
        if (!ReferenceEquals(current, day) || NeedsReload || Interlocked.CompareExchange(ref working, 1, 0) != 0)
            throw new SettlementError("Đang xử lý hoặc cần tải lại số liệu trước khi thao tác.");
        try { return await work(); }
        finally { Volatile.Write(ref working, 0); }
    }

    private async Task<bool> WriteAsync(string path, object body, string action, SettlementDay d,
        string details, CancellationToken ct)
    {
        ct.ThrowIfCancellationRequested();
        if (!await confirm(action + "?", $"Ngày {Date(d.Day)} · Giờ Việt Nam\n{details}", action)) return false;
        ct.ThrowIfCancellationRequested();
        NeedsReload = true;
        try
        {
            var ack = await api.SettlementWriteAsync(path, body, ct);
            return ack.Id > 0 ? true : throw new JsonException();
        }
        catch (ClinicProblem e) when (e.Status is 400 or 422)
        {
            NeedsReload = false; // A field rejection permits a fresh explicit confirmation only.
            throw;
        }
    }
}
