using System.Net;
using System.Text.Json;
using MinhDuc.Core;

// Synthetic API data only. Exercise the actual bearer transport, JSON contracts,
// action confirmations and closed-day print selection without a real clinic or printer.
internal static class K16Cases
{
    private static readonly DateOnly Day = new(2030, 1, 1);
    private static readonly DateOnly Today = Day.AddDays(1);
    private static readonly DateTimeOffset Midnight = DateTimeOffset.Parse("2029-12-31T17:00:00Z");
    private static readonly TransferCheck Code = new("drug_sale", 31, "FAKE-0001", "fake0001",
        350, false, false, false, null, null, 31);
    private static readonly SettlementEntry Payment = new("drug", 31, 42, "payment", 350, "transfer",
        Midnight, 8, null, null, null, 50);
    private static readonly SettlementEntry Pending = new("service", null, 55, "pending", null, null,
        Midnight.AddDays(-1), 8, null, null, null, null);
    private static readonly SettlementDay Open = new()
    {
        Day = Day, ServerToday = Today, Status = "open", Stale = false, Version = "fake-v1",
        Cash = 1000, Transfer = 350, ServiceRevenue = 1000, DrugRevenue = 350,
        Discount = 50, Refund = 0, NoCharge = 0, NoChargeCount = 0, Cancel = 0, Correction = 0,
        Unmatched = 1, Transfers = [Code], Pending = 0, PendingCount = 1, PendingUnpricedCount = 1,
        Lots = [new("sale", 31, null, 83, 3, "FAKE", "Thuốc giả", "LÔ-GIẢ", new(2031, 1, 1), 1, "viên", Midnight)],
        Rows = [Payment, Pending, new("service", 11, 40, "payment", 1000, "cash",
            Midnight.AddDays(1).AddSeconds(-1), 8, null, null, null, 0)]
    };
    private static readonly SettlementDay Submitted = Open with
    {
        HandoverId = 77, HandoverBy = 8, HandedAt = Midnight.AddDays(1), Status = "submitted",
        SubmittedCash = 1000, CountedCash = 990, CashDifference = -10
    };
    private static readonly SettlementDay Closed = Submitted with
    {
        ClosedBy = 9, ClosedAt = Midnight.AddDays(1), Status = "closed", Reason = "Đếm thiếu giả lập"
    };

    public static IEnumerable<(string, Func<Task>)> All()
    {
        yield return ("K16: server calendar and Vietnam midnight boundaries", Dates);
        yield return ("K16: role gates on daily handover, range and report F4", Roles);
        yield return ("K16: explicit cashier assignment only from server roster", Assign);
        yield return ("KN1: manager reassignment after return, manager-only correction history", Followups);
        yield return ("K16: submit counted cash only, pending list and bank evidence from snapshot", Handover);
        yield return ("K16: match only one exact code; distinguish void, duplicate, unmatched and refund", Match);
        yield return ("K16: discrepancy or unmatched requires reason; return cannot edit cash", Decide);
        yield return ("K16: closed, unfinished, stale or own handover cannot be closed", Locked);
        yield return ("K16: signed correction references immutable receipt and fresh server day", Correct);
        yield return ("K16: no automatic replay on double action, timeout, field error or stale data", Network);
        yield return ("K16: traced revenue, pending carry, refunds, lots and closed-day selection", Report);
        yield return ("K16: fail closed on malformed totals, range, change before print or overflow", Invalid);
        yield return ("K16: WinUI safe default, Enter, no disk or implicit write and guarded F4", Structure);
    }

    private static void Check(bool valid, string message)
    {
        if (!valid) throw new Exception(message);
    }

    private static async Task Reject(Func<Task> action, string field = "")
    {
        try { await action(); }
        catch (Exception e) when (e is SettlementError or ClinicProblem or JsonException or HttpRequestException or OverflowException)
        {
            Check(SettlementError.Explain(e).Field == field, "wrong error field: " + field);
            return;
        }
        throw new Exception("unexpected success");
    }

    private static async Task Dates()
    {
        using var s = new Server();
        var desk = await s.OpenDesk("manager");
        Check((await desk.DayAsync(null, default)).Day == Today && s.Paths.Single() == "", "server today");
        var day = await desk.DayAsync(SettlementDesk.ParseDate("01/01/2030", "day"), default);
        var lines = string.Join("\n", SettlementReport.Detail(day));
        Check(s.Paths.Last() == "?day=2030-01-01" && lines.Contains("01/01/2030 00:00:00") &&
            lines.Contains("01/01/2030 23:59:59") && BillingRules.Time(Midnight.AddDays(1)) == "02/01/2030 00:00:00",
            "canonical request, inclusive start and exclusive end");
        await Reject(() => Task.FromResult(SettlementDesk.ParseDate("31/02/2030", "day")), "day");
    }

    private static async Task Roles()
    {
        foreach (var role in new[] { "reception", "manager", "doctor", "stockkeeper", "admin", "nurse", "cashier" })
        {
            using var s = new Server { Data = Submitted };
            var desk = await s.OpenDesk(role);
            Check(NavigationPolicy.Allows(Screen.Settlement, [role]) == (role is "manager" or "reception") &&
                NavigationPolicy.Allows(Screen.Reports, [role]) == (role == "manager") &&
                NavigationPolicy.CanPrint(Screen.Settlement, [role]) == (role == "manager") &&
                NavigationPolicy.CanPrint(Screen.Reports, [role]) == (role == "manager"), "Q7 navigation");
            if (role != "manager") await Reject(() => desk.ReportAsync(Day, Day, default));
            if (role is not ("manager" or "reception"))
            {
                await Reject(() => desk.DayAsync(Day, default));
                Check(s.Paths.Count == 0, "no access to transfers or clinic-wide money");
            }
            if (role == "reception")
            {
                var day = await desk.DayAsync(Day, default);
                s.Data = Closed;
                Check(desk.Printable(await desk.DayAsync(Day, default)).Count == 0, "no manager settlement at reception");
                Check(day.ServiceRevenue is null && day.Lots.Length == 0 && day.Rows.Single().Kind == "pending", "restricted view");
                await Reject(() => desk.DecideAsync(day, true, "Giả", default));
                await Reject(() => desk.DecideAsync(day, false, "Giả", default));
                await Reject(() => desk.CorrectAsync(day, Payment, "-1", "Giả", default));
            }
            if (role == "manager")
            {
                s.Data = Open;
                var d = await desk.DayAsync(Day, default);
                await Reject(() => desk.HandoverAsync(d, "1", default));
            }
            Check(s.Writes == 0 && s.Confirms == 0, "role denial before confirmation");
        }
    }

    private static async Task Assign()
    {
        var target = new SettlementCashier(8, "Lễ tân mẫu");
        using var s = new Server { Data = Open with { EligibleReceptionists = [target] } };
        var desk = await s.OpenDesk("manager");
        var d = await desk.DayAsync(Day, default);
        await Reject(() => desk.AssignAsync(d, target with { Id = 77 }, "Mẫu", default), "receptionist_id");
        await Reject(() => desk.AssignAsync(d, target, "  ", default), "reason");
        Check(await desk.AssignAsync(d, target, "Ca mẫu", default) && s.Paths.Last() == "/assign" &&
            s.Body.GetProperty("receptionist_id").GetInt64() == 8 && s.Details.Contains("Lễ tân mẫu") &&
            s.Details.Contains("Giữ nguyên lịch sử"), "explicit and warned");
    }

    private static async Task Followups()
    {
        var target = new SettlementCashier(9, "Lễ tân giả");
        using var s = new Server { Data = Submitted with { Status = "returned", AssignedTo = 8,
            ResponsibleId = 8, EligibleReceptionists = [target] } };
        var manager = await s.OpenDesk("manager");
        var day = await manager.DayAsync(Day, default);
        Check(manager.CanAssign(day) && !manager.CanAssign(Submitted) && !manager.CanAssign(Closed),
            "return before switching");
        Check(await manager.AssignAsync(day, target, "Đổi ca giả", default) && s.Details.Contains("TK #8 →") &&
            s.Body.GetProperty("receptionist_id").GetInt64() == 9, "change after return");
        s.Data = s.Data with { AssignedTo = 7 };
        var reception = await s.OpenDesk("reception");
        var moved = await reception.DayAsync(Day, default);
        Check(reception.CanHandOver(moved) && !reception.CanHandOver(moved with { AssignedTo = 9 }),
            "new cashier, not old submitter, takes over");
        s.Data = Closed;
        var closed = await reception.DayAsync(Day, default);
        await Reject(() => reception.HistoryAsync(closed, Payment, 0, default));
        manager = await s.OpenDesk("manager");
        closed = await manager.DayAsync(Day, default);
        var history = await manager.HistoryAsync(closed, Payment, 0, default);
        Check(s.Paths.Last() == "/corrections?source=drug&record_id=31&after_id=0" &&
            history.Entries.Single().Describe().Contains("→") && history.Entries.Single().AmountAfter == 300 &&
            history.Entries.Single().Describe().Contains("TK #9") && s.Writes == 1, "immutable history drill-down");
    }

    private static async Task Handover()
    {
        using var s = new Server { Accept = false };
        var desk = await s.OpenDesk("reception");
        var d = await desk.DayAsync(Day, default);
        foreach (var bad in new[] { "", "1.2", "-1", "9223372036854775808" })
            await Reject(() => desk.HandoverAsync(d, bad, default), "counted_cash");
        Check(!await desk.HandoverAsync(d, "1.000", default) && s.Details.Contains("FAKE-0001") &&
            s.Details.Contains("Lượt #55") && s.Details.Contains("Chưa có giá") && s.Writes == 0, "Back never submits");
        s.Accept = true;
        Check(await desk.HandoverAsync(d, "1.000", default) && s.Paths.Last() == "/handover" &&
            s.Body.GetProperty("counted_cash").GetInt64() == 1000 && s.Body.EnumerateObject().Count() == 3 &&
            s.Body.GetProperty("version").GetString() == d.Version, "only count + date + server version");
        await Reject(() => desk.HandoverAsync(d, "1.000", default));
        Check(s.Writes == 1, "loaded snapshot consumed");
    }

    private static async Task Match()
    {
        foreach (var role in new[] { "reception", "manager" })
        {
            var refund = new TransferCheck("drug_refund", 82, "FAKE-02", "fake02", -10, false, false, false, null, null, 31);
            var duplicate = Code with { Duplicate = true, Cancelled = true, CodeKey = "x" };
            using var s = new Server { Data = Open with { Transfers = [Code, refund, duplicate], Unmatched = 3, Transfer = 690 } };
            var desk = await s.OpenDesk(role);
            var d = await desk.DayAsync(Day, default);
            Check(duplicate.Describe().Contains("TRÙNG MÃ") && duplicate.Describe().Contains("ĐÃ HỦY"), "reference warnings");
            await Reject(() => desk.MatchAsync(d, duplicate, true, default));
            await Reject(() => desk.MatchAsync(d, Code with { CodeKey = "other" }, true, default));
            Check(await desk.MatchAsync(d, refund, true, default) && s.Paths.Last() == "/match" && s.Writes == 1 &&
                s.Body.GetProperty("code_key").GetString() == "fake02" && s.Body.GetProperty("matched").GetBoolean() &&
                !s.Details.Contains(Code.TransactionCode) && s.Details.Contains("Phiếu bán #31") && s.Details.Contains("-10 đ"),
                "one exact transfer");
        }
        var marked = Code with { ActorId = 7, MatchedAt = Midnight };
        Check(marked.Describe().Contains("Chưa khớp") && marked.Describe().Contains("TK #7") &&
            (marked with { Matched = true }).Describe().Contains("Đã khớp"), "manual metadata visible");
    }

    private static async Task Decide()
    {
        foreach (var submitted in new[]
        {
            Submitted with { CashDifference = 0, CountedCash = 1000 },
            Submitted with { Unmatched = 0, Transfers = [], Transfer = 0 }
        })
        {
            using var s = new Server { Data = submitted };
            var desk = await s.OpenDesk("manager");
            var d = await desk.DayAsync(Day, default);
            foreach (var reason in new[] { "  ", "\u200B", "\uFEFF" })
                await Reject(() => desk.DecideAsync(d, true, reason, default), "reason");
            Check(await desk.DecideAsync(d, true, "Đã kiểm tra", default) && s.Paths.Last() == "/close" &&
                !s.Body.TryGetProperty("counted_cash", out _) && s.Body.GetProperty("handover_id").GetInt64() == 77 &&
                s.Body.GetProperty("reason").GetString() == "Đã kiểm tra" && s.Details.Contains("Khóa vĩnh viễn") &&
                s.Details.Contains(SettlementReport.Dong(submitted.CashDifference)), "close with separate discrepancy");
        }
        using var test = new Server { Data = Submitted with { Stale = true, Cash = 1200 } };
        var manager = await test.OpenDesk("manager");
        var day = await manager.DayAsync(Day, default);
        var details = string.Join("\n", day.Handover());
        Check(details.Contains("hiện tại 1.200 đ") && details.Contains("lúc bàn giao 1.000 đ") &&
            details.Contains("Lệch -10 đ"), "do not recompute old discrepancy against new ledger");
        await Reject(() => manager.DecideAsync(day, false, "", default), "reason");
        Check(await manager.DecideAsync(day, false, "Đếm lại", default) && test.Paths.Last() == "/return" &&
            !test.Body.TryGetProperty("counted_cash", out _), "only return, cannot edit");
    }

    private static async Task Locked()
    {
        foreach (var invalid in new[] { Closed, Submitted with { Stale = true },
            Submitted with { ServerToday = Day }, Submitted with { HandoverBy = 7 } })
        {
            using var s = new Server { Data = invalid };
            var desk = await s.OpenDesk("manager", "reception");
            var d = await desk.DayAsync(Day, default);
            await Reject(() => desk.DecideAsync(d, true, "Test", default));
            Check(desk.Printable(d).Count == (d.Status == "closed" ? 1 : 0), "only closed handover printable");
            if (d.Status == "closed")
            {
                await Reject(() => desk.MatchAsync(d, Code, true, default));
                await Reject(() => desk.HandoverAsync(d, "123", default));
                await Reject(() => desk.DecideAsync(d, false, "Test", default));
            }
            Check(s.Writes == 0 && s.Confirms == 0, "locked in client");
        }
    }

    private static async Task Correct()
    {
        using var s = new Server { Data = Closed };
        var desk = await s.OpenDesk("manager");
        var d = await desk.DayAsync(Day, default);
        await Reject(() => desk.CorrectAsync(d, Pending, "-1", "Mẫu", default), "record_id");
        await Reject(() => desk.CorrectAsync(d, Payment, "-351", "Mẫu", default), "amount");
        await Reject(() => desk.CorrectAsync(d, Payment, "-1", " ", default), "reason");
        Check(await desk.CorrectAsync(d, Payment, "-20", "Điều chỉnh mẫu", default) &&
            s.Paths.SequenceEqual(["?day=2030-01-01", "", "/correct"]) &&
            s.Body.GetProperty("day").Deserialize<DateOnly>() == Today &&
            s.Body.GetProperty("original_day").Deserialize<DateOnly>() == Day &&
            s.Body.GetProperty("record_id").GetInt64() == 31 && s.Body.GetProperty("source").GetString() == "drug" &&
            s.Body.GetProperty("version").GetString() == "fake-today" &&
            s.Body.GetProperty("amount").GetInt64() == -20 && s.Details.Contains("02/01/2030"), "no backdate");
    }

    private static async Task Network()
    {
        using var s = new Server { Data = Submitted, Delay = new(TaskCreationOptions.RunContinuationsAsynchronously) };
        var desk = await s.OpenDesk("manager");
        var d = await desk.DayAsync(Day, default);
        var request = desk.DecideAsync(d, true, "Test", default);
        await s.Started.Task.WaitAsync(TimeSpan.FromSeconds(3));
        await Reject(() => desk.DecideAsync(d, true, "Test", default));
        s.Delay.SetException(new HttpRequestException());
        await Reject(() => request);
        await Reject(() => desk.DecideAsync(d, true, "Test", default));
        Check(desk.NeedsReload && s.Writes == 1, "unconfirmed write cannot be resubmitted");
        s.Delay = null;
        s.Error = Reply(new { code = "SETTLEMENT_REASON_REQUIRED", field = "reason" }, 422);
        desk = await s.OpenDesk("manager");
        d = await desk.DayAsync(Day, default);
        await Reject(() => desk.DecideAsync(d, true, "Test", default), "reason");
        Check(!desk.NeedsReload && s.Writes == 2, "field rejection, no retry");
        s.Error = Reply(new { code = "STALE_VERSION" }, 409);
        await Reject(() => desk.DecideAsync(d, true, "Test", default));
        Check(desk.NeedsReload && s.Writes == 3, "stale no replay");
    }

    private static async Task Report()
    {
        var extra = new[] { "return", "disposal", "stock_disposal", "stock_disposal_reversal", "cancel" };
        var second = Open with
        {
            Day = Today, Rows = [Pending, Payment with { Kind = "correction", Method = null, OriginalDay = Day,
                Amount = -20, Reason = "Lý do mẫu", AppliedDiscount = null, EventId = 84 }],
            Lots = extra.Select(kind => Open.Lots[0] with { Kind = kind }).ToArray(),
            DrugRevenue = -20, ServiceRevenue = 0, Correction = -20, Discount = 0,
            Transfers = [], Unmatched = 0, Cash = 0, Transfer = 0
        };
        using var s = new Server { Days = [Closed, second], Accept = false };
        var desk = await s.OpenDesk("manager");
        var data = await desk.ReportAsync(Day, Today, default);
        Check(s.Paths.Single() == "/reports?from=2030-01-01&to=2030-01-02", "range");
        Check(desk.Printable(data.Days[0]).Single() is { Kind: PrintKind.Settlement, Id: 77 } &&
            desk.Printable(data.Days[1]).Count == 0, "only selected closed day reaches server PDF");
        var lines = string.Join("\n", data.Totals().Concat(data.Days.SelectMany(SettlementReport.Detail)));
        foreach (var text in new[] { "THUẦN 1.330 đ", "Giảm khi thu 50 đ", "LÔ-GIẢ", "Kỳ gốc 01/01/2030",
            "Đảo hủy kho", "Hủy phiếu bán (không nhập lại)", "Hủy thuốc trả", "FAKE-0001", "Đếm thiếu giả lập",
            "Chờ thu cuối ngày: 1 khoản", "Lệch -10 đ", "Lý do mẫu", "Thuốc 330 đ" })
            Check(lines.Contains(text), text);
        Check(!lines.Contains("Chờ thu cuối ngày: 2 khoản") && s.Writes == 0 && s.Confirms == 0,
            "view and selection do not issue a print");
    }

    private static async Task Invalid()
    {
        using var s = new Server();
        var desk = await s.OpenDesk("manager");
        await Reject(() => desk.ReportAsync(Today, Day, default), "to");
        await Reject(() => desk.ReportAsync(Day, Day.AddDays(31), default), "to");
        Check(s.Paths.Count == 0, "invalid range");
        await Reject(() => desk.ReportAsync(Day, Today, default));
        s.Days = [Open with { ServiceRevenue = null }];
        await Reject(() => desk.ReportAsync(Day, Day, default));
        s.Days = [Open with { Cash = long.MaxValue }, Open with { Day = Today }];
        await Reject(() => desk.ReportAsync(Day, Today, default));
        s.Days = [Closed];
        var data = await desk.ReportAsync(Day, Day, default);
        s.Days = [Closed with { Version = "changed" }];
        await desk.ReportAsync(Day, Day, default);
        Check(desk.Printable(data.Days[0]).Count == 0, "stale day removed from selection");
        Check(s.Confirms == 0 && s.Writes == 0, "no stale print");
        s.Data = Submitted with { CashDifference = 0 };
        await Reject(() => desk.DayAsync(Day, default));
    }

    private static Task Structure()
    {
        var shell = File.ReadAllText("client/Shell/MainWindow.xaml.cs");
        var page = File.ReadAllText("client/Shell/Pages/SettlementPage.cs");
        var dialog = File.ReadAllText("client/Shell/Pages/AccountConfirmation.cs");
        var core = File.ReadAllText("client/Core/SettlementApi.cs") + File.ReadAllText("client/Core/SettlementReport.cs");
        Check(page.Contains("AccountConfirmation.ShowAsync") && page.Contains("SuppressEnter(button)") &&
            dialog.Contains("Quay lại") && dialog.Contains("DefaultButton = ContentDialogButton.Close") &&
            dialog.Contains("SuppressEnter(execute)") && dialog.Contains("safe.Focus(FocusState.Programmatic)") &&
            page.Contains("SetIsDataValidForForm") && shell.Contains("settlementPage?.Dispose()"), "safe UI flow");
        Check(shell.Contains("DocumentPdfPreview.ShowAsync") && page.Contains("showDocuments(desk.Printable(d))") &&
            !page.Contains("new ReceiptPrint(") && !core.Contains("new ReceiptText("), "server PDF only");
        Check(!new[] { "double ", "float ", "decimal ", "NumberBox", "Task.Delay", "Task.Run(", "DateTime.Now",
            "ToLocalTime(", "File." }.Any((core + page).Contains), "strict amounts, server dates and explicit writes");
        return Task.CompletedTask;
    }

    private static HttpResponseMessage Reply(object value, int status = 200) =>
        new((HttpStatusCode)status) { Content = new StringContent(JsonSerializer.Serialize(value, ClinicApi.Json)) };

    private sealed class Server : HttpMessageHandler
    {
        private readonly HashSet<string> keys = [];
        private readonly string token = new('a', 64);
        private string[] roles = [];
        internal readonly List<string> Paths = [];
        internal SettlementDay Data = Open;
        internal SettlementDay[] Days = [Open];
        internal TaskCompletionSource? Delay;
        internal readonly TaskCompletionSource Started = new(TaskCreationOptions.RunContinuationsAsynchronously);
        internal HttpResponseMessage? Error;
        internal int Confirms, Writes;
        internal bool Accept = true;
        internal string Details = "";
        internal JsonElement Body;

        internal async Task<SettlementDesk> OpenDesk(params string[] permissions)
        {
            roles = permissions;
            var session = new ClinicSession(new Uri("https://clinic.internal"), this);
            await session.SignInAsync("sample", "synthetic-only", default);
            return new SettlementDesk(new ClinicApi(session), (_, details, _) =>
            {
                Details = details;
                Confirms++;
                return Task.FromResult(Accept);
            });
        }

        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken ct)
        {
            var uri = request.RequestUri!;
            Check(uri.Scheme == "https", "HTTPS");
            if (uri.AbsolutePath == "/api/v2/login") return Reply(new { token });
            Check(request.Headers.Authorization?.Parameter == token, "session bearer");
            if (uri.AbsolutePath == "/api/v2/session") return Reply(new { id = 7, display_name = "Mẫu", roles, locked = false });
            const string prefix = "/api/v2/settlement";
            Check(uri.AbsolutePath.StartsWith(prefix), "settlement only");
            var path = uri.PathAndQuery[prefix.Length..];
            Paths.Add(path);
            if (request.Method == HttpMethod.Get)
            {
                if (path.StartsWith("/corrections?")) return Reply(new CorrectionHistory(
                    [new(5, Today, Day, 9, Midnight.AddDays(1), "Sửa số giả", -50, 350, 300)], false));
                if (path.StartsWith("/reports?")) return Reply(new { days = Days });
                var day = path == "" ? Open with { Day = Today, Version = "fake-today" } : Data;
                if (!roles.Contains("manager"))
                    day = day with { ServiceRevenue = null, DrugRevenue = null, Lots = [], Rows = [Pending] };
                return Reply(day);
            }
            Check(request.Method == HttpMethod.Post, "append-only actions");
            Writes++;
            var key = request.Headers.GetValues("Idempotency-Key").Single();
            Check(key.Length == 32 && key.All(Uri.IsHexDigit) && keys.Add(key), "fresh idempotency key");
            using var body = JsonDocument.Parse(await request.Content!.ReadAsByteArrayAsync(ct));
            Body = body.RootElement.Clone();
            Started.TrySetResult();
            if (Delay is not null) await Delay.Task.WaitAsync(ct);
            return Error ?? Reply(new { id = 77 });
        }
    }
}
