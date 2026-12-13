using System.Net;
using System.Text.Json;
using MinhDuc.Core;

// Synthetic clinic only. No production tariffs or transaction references.
internal static class K13Cases
{
    private static readonly ServicePrice Exam = new("KHAM", "Khám bệnh", new(123));
    private static readonly ServicePrice Other = new("THU", "Dịch vụ giả", new(77));
    private static readonly DateTimeOffset Now = DateTimeOffset.Parse("2026-12-12T19:30:34.123456Z");
    private static readonly PriceList Book = new(1, Now, 8, [Exam, Other]);
    private static readonly Bill Pending = new(7, 4, "completed", 9, "FAKE9", "Bệnh nhân giả", "2026-12-13",
        1, "pending", 1, 12, 1, [Exam, Other], new(200), new(0), new(200), new(0), new(0), null, null,
        null, null, 0, null);
    private static readonly Bill Paid = Pending with { Status = "paid", Due = new(0), Paid = new(200),
        Version = 2, Method = "cash", Collector = "Lễ tân giả", PaidAt = Now };

    internal static IEnumerable<(string, Func<Task>)> All()
    {
        yield return ("K13: whole VND input, checked totals and strict 64-bit JSON", Amounts);
        yield return ("K13: manager publishes version, doctor read-only, old snapshot fixed", Prices);
        yield return ("K13: pending list, default KHAM, save chosen services and reload", Select);
        yield return ("K13: one full payment cash or referenced transfer, discounted and zero totals", Pay);
        yield return ("K13: manager-only adjustments, required reason, refund reference and maximum", Adjust);
        yield return ("K13: anomaly hidden, no charge only for manager, paid locked", States);
        yield return ("K13: F4 preview, numbered issuance, watermark cancelled and refunded", Receipt);
        yield return ("K13: no retry or overlapping write after timeout, stale or lost reply", Network);
        yield return ("K13: Windows A4, pagination, Enter safe and explicit print only", Structure);
    }

    private static void Need(bool ok, string message)
    {
        if (!ok) throw new Exception(message);
    }

    private static void Reject<T>(Action action) where T : Exception
    {
        try { action(); }
        catch (T) { return; }
        throw new Exception("Expected " + typeof(T).Name);
    }

    private static async Task RejectAsync<T>(Func<Task> action) where T : Exception
    {
        try { await action(); }
        catch (T) { return; }
        throw new Exception("Expected " + typeof(T).Name);
    }

    private static Task Amounts()
    {
        var max = Money.Parse("9.223.372.036.854.775.807");
        Need(max.Dong == long.MaxValue && max.ToString() == "9.223.372.036.854.775.807 đ", "VND format");
        Need(JsonSerializer.Serialize(max, ClinicApi.Json) == "9223372036854775807" &&
            JsonSerializer.Deserialize<Money>("9223372036854775807", ClinicApi.Json) == max, "exact integer JSON");
        foreach (var bad in new[] { "-1", "1.20", "1,5", "1e3", "9223372036854775808", "", "1.2.3", "1..000" })
            Reject<BillingError>(() => Money.Parse(bad));
        foreach (var bad in new[] { "-1", "1.0", "1e3", "\"100\"", "9223372036854775808", "null" })
            Reject<JsonException>(() => JsonSerializer.Deserialize<Money>(bad, ClinicApi.Json));
        Reject<BillingError>(() => BillingRules.Estimate(Book with { Items = [Exam, Other with { Price = max }] }, ["KHAM", "THU"]));
        Reject<BillingError>(() => BillingRules.ValidatePrices([Exam, Exam]));
        Reject<BillingError>(() => BillingRules.ValidatePrices([Exam with { Price = new(0) }]));
        Reject<BillingError>(() => BillingRules.ValidatePrices([Other]));
        return Task.CompletedTask;
    }

    private static async Task Prices()
    {
        using var server = new Server();
        var desk = await server.Open("manager");
        var current = await desk.PricesAsync(default);
        var changed = new[] { Exam with { Price = new(222) } };
        server.Write = (path, body) =>
        {
            Need(path == "billing/prices" && body.GetProperty("version").GetInt64() == 1 &&
                body.GetProperty("items")[0].GetProperty("price").GetInt64() == 222, "version and integer");
            server.Prices = Book with { Version = 2, Items = changed };
            return Reply(new { version = 2 });
        };
        var next = await desk.PublishAsync(current, changed, default);
        var previous = await desk.ReadAsync(7, default);
        Need(next.Version == 2 && previous.PriceVersion == 1 && previous.Items[0].Price == Exam.Price, "price snapshot");
        using var other = new Server();
        var doctor = await other.Open("doctor");
        Need((await doctor.PricesAsync(default)).Version == 1, "doctor view");
        await RejectAsync<BillingError>(() => doctor.PublishAsync(Book, changed, default));
        await RejectAsync<BillingError>(() => doctor.ReadAsync(7, default));
        Need(other.Keys.Count == 0 && server.Keys.Count == 1, "no out-of-role POST");
    }

    private static async Task Select()
    {
        using var server = new Server { Row = Pending with { Items = [], ReceiptId = null, Version = 0,
            Total = new(0), Due = new(0), PriceVersion = null } };
        var desk = await server.Open("reception");
        var page = await desk.ListAsync("pending", 0, default);
        var before = page.Items.Single();
        Need(page.Next == 7 && BillingRules.DefaultSelection(before, Book).SequenceEqual(["KHAM"]), "default");
        Need(!desk.Allows(before, BillAction.Pay) && desk.Allows(before, BillAction.Select), "must select first");
        await RejectAsync<BillingError>(() => desk.SelectAsync(before, Book, ["THU", "THU"], default));
        server.Write = (path, body) =>
        {
            Need(path == "billing/select" && body.GetProperty("codes").GetArrayLength() == 2 &&
                body.GetProperty("price_version").GetInt64() == 1 &&
                !body.TryGetProperty("amount", out _), "selection uses server's book");
            return server.Ack(Pending);
        };
        var bill = await desk.SelectAsync(before, Book, ["KHAM", "THU"], default);
        Need(server.Details == 1 && bill.CanPay && bill.Due == new Money(200), "read after selection");
    }

    private static async Task Pay()
    {
        foreach (var kind in new[] { "cash", "transfer", "zero" })
        {
            var before = Pending with { Version = 2, Discount = new(kind == "zero" ? 200 : 50),
                Due = new(kind == "zero" ? 0 : 150) };
            using var server = new Server { Row = before };
            var desk = await server.Open("reception");
            foreach (var value in new[] { "", "  ", "\u2060", "\u200E", "\u034F", "\u2800", "1\u202E2" })
                await RejectAsync<BillingError>(() => desk.PayAsync(before, "transfer", value, default));
            if (kind == "zero") await RejectAsync<BillingError>(() => desk.PayAsync(before, "transfer", "FAKE", default));
            var method = kind == "zero" ? "cash" : kind;
            server.Write = (path, body) =>
            {
                Need(path == "billing/pay" && body.GetProperty("amount").GetInt64() == before.Due!.Value.Dong &&
                    body.GetProperty("method").GetString() == method, "exact approved total");
                Need(body.TryGetProperty("transaction_code", out var code) == (method == "transfer") &&
                    (method == "cash" || code.GetString() == "FAKE"), "reference only on transfer");
                return server.Ack(Paid with { Version = 3, Paid = before.Due, Discount = before.Discount, Method = method,
                    TransactionCode = method == "cash" ? null : "FAKE" });
            };
            var result = await desk.PayAsync(before, method, "FAKE", default);
            Need(result.IsCollected && !desk.Allows(result, BillAction.Pay) && !desk.Allows(before, BillAction.Select),
                "no second payment, no editing discounted items");
            await RejectAsync<BillingError>(() => desk.PayAsync(result, "cash", "", default));
            Need(server.Keys.Count == 1 && server.Details == 1, "single mutation and refresh");
        }
    }

    private static async Task Adjust()
    {
        foreach (var kind in new[] { BillAction.Cancel, BillAction.Refund, BillAction.Discount, BillAction.NoCharge })
        {
            var before = kind is BillAction.Cancel or BillAction.Refund ? Paid : Pending;
            using var server = new Server { Row = before };
            var desk = await server.Open("manager");
            var expected = kind switch
            {
                BillAction.Cancel => "cancel", BillAction.Refund => "refund",
                BillAction.Discount => "discount", _ => "no-charge"
            };
            foreach (var reason in new[] { " ", "\u200b", "\u2060", "\u034F" })
                await RejectAsync<BillingError>(() => desk.AdjustAsync(before, kind, reason, new(5), "cash", "", default));
            if (kind is BillAction.Refund or BillAction.Discount)
                foreach (var invalid in new[] { 0, 201 })
                    await RejectAsync<BillingError>(() => desk.AdjustAsync(before, kind, "Giả", new(invalid), "cash", "", default));
            if (kind == BillAction.Refund)
                await RejectAsync<BillingError>(() => desk.AdjustAsync(before, kind, "Giả", new(1), "transfer", " ", default));
            server.Write = (path, body) =>
            {
                Need(path == "billing/" + expected && body.GetProperty("reason").GetString() == "Giả", "reason/path");
                if (kind == BillAction.Refund)
                    Need(body.GetProperty("transaction_code").GetString() == "HOAN-GIA", "refund code");
                var after = kind switch
                {
                    BillAction.Cancel => before with { Status = "cancelled" },
                    BillAction.Refund => before with { Status = "refunded", Refund = new(5),
                        RefundMethod = "transfer", RefundTransactionCode = "HOAN-GIA" },
                    BillAction.Discount => before with { Discount = new(5), Due = new(195) },
                    _ => before with { Status = "no_charge", Due = new(0) }
                };
                return server.Ack(after with { Version = before.Version + 1 });
            };
            var saved = await desk.AdjustAsync(before, kind, "Giả", new(5), "transfer", "HOAN-GIA", default);
            Need(!desk.Allows(saved, kind) && server.Keys.Count == 1 && server.Details == 1, "no second adjustment");
        }
    }

    private static async Task States()
    {
        using var server = new Server();
        var desk = await server.Open("reception");
        var active = Pending with { Status = "active", VisitStatus = "waiting" };
        foreach (var action in new[] { BillAction.NoCharge, BillAction.Refund, BillAction.Cancel, BillAction.Discount })
            foreach (var bill in new[] { active, Paid, Pending })
                Need(!desk.Allows(bill, action), "reception must not adjust");
        Need(!desk.Allows(active, BillAction.Pay), "no prepayment");
        using var manager = new Server();
        var admin = await manager.Open("manager");
        Need(admin.Allows(active, BillAction.NoCharge) && !admin.Allows(Paid, BillAction.NoCharge), "no charge");
        Need(!admin.Allows(Paid, BillAction.Print) && !admin.Allows(Pending, BillAction.Pay), "manager scope");
        var refunded = Paid with { Status = "refunded", Refund = new(5), PrintCount = 1 };
        Need(admin.Printable(Paid).Count == 0 && desk.Printable(Pending).Count == 0 &&
            admin.Printable(refunded).Single() is { Kind: PrintKind.ServiceRefund, Id: 12 } &&
            desk.Printable(refunded).Single() is { Kind: PrintKind.ServiceReceipt, Id: 7 }, "separate manager refund and reception receipt");
        server.Row = Pending with { Discount = new(201) };
        var anomaly = await desk.ReadAsync(7, default);
        Need(anomaly.Anomaly && anomaly.Due is null && anomaly.Items.Length == 0 &&
            BillingRules.Status(anomaly.Status).Contains("CHƯA XÁC ĐỊNH") &&
            Enum.GetValues<BillAction>().All(a => !desk.Allows(anomaly, a)), "BB-T3");
    }

    private static async Task Receipt()
    {
        using var server = new Server { Row = Paid with { Method = "transfer", TransactionCode = "GD-GIA" } };
        var desk = await server.Open("reception");
        var before = await desk.ReadAsync(7, default);
        var preview = ReceiptText.Preview(before);
        Need(preview.IsPreview && preview.Stamp.Contains("XEM TRƯỚC") && server.Keys.Count == 0, "preview read only");
        Reject<BillingError>(() => ReceiptText.Issued(before));
        server.Write = (path, body) =>
        {
            Need(path == "billing/print", "explicit issue only");
            server.Row = server.Row with { Version = server.Row.Version + 1, PrintCount = server.Row.PrintCount + 1,
                PrintedAt = Now };
            return Reply(server.Row);
        };
        var original = await desk.IssueAsync(before, default);
        var paper = ReceiptText.Issued(original);
        var lines = string.Join("\n", paper.Lines.Prepend(paper.Heading));
        foreach (var value in new[] { "PHÒNG KHÁM MINH ĐỨC", "Số 12", "FAKE9", "Bệnh nhân giả", "Lượt #7",
            "Khám bệnh", "Dịch vụ giả", "123 đ", "77 đ", "Giảm giá", "200 đ", "Chuyển khoản",
            "GD-GIA", "Lễ tân giả", "13/12/2026 02:30:34" }) Need(lines.Contains(value), value);
        Need(paper.Stamp.Contains("BẢN GỐC"), "original");
        var second = ReceiptText.Issued(await desk.IssueAsync(original, default));
        Need(second.Stamp.Contains("IN LẠI") && second.Stamp.Contains("Lần 2") &&
            second.Stamp.Contains("13/12/2026 02:30:34") && server.Keys.Count == 2, "numbered reprint");
        Need(ReceiptText.Issued(original with { Status = "cancelled" }).Stamp.Contains("ĐÃ HỦY"), "void marked");
        var refund = ReceiptText.Issued(original with { Status = "refunded", Refund = new(5),
            RefundMethod = "transfer", RefundTransactionCode = "HOAN-GIA" });
        Need(refund.Stamp.Contains("IN LẠI") && refund.Stamp.Contains("ĐÃ HOÀN") &&
            refund.Lines.Any(x => x.Contains("HOAN-GIA")), "refund marked");
    }

    private static async Task Network()
    {
        using var server = new Server();
        var desk = await server.Open("reception");
        server.Delay = new(TaskCreationOptions.RunContinuationsAsynchronously);
        server.Write = (_, _) => throw new HttpRequestException();
        var first = desk.PayAsync(Pending, "cash", "", default);
        await RejectAsync<BillingError>(() => desk.PayAsync(Pending, "cash", "", default));
        server.Delay.SetResult();
        await RejectAsync<HttpRequestException>(() => first);
        await RejectAsync<BillingError>(() => desk.PayAsync(Pending, "cash", "", default));
        Need(server.Keys.Count == 1 && desk.NeedsReload && !desk.Busy, "no retries or duplicate submission");
        using var stale = new Server { Row = Paid };
        var print = await stale.Open("reception");
        stale.Write = (_, _) => Reply(new { code = "STALE_VERSION", message = "SECRET" }, 409);
        await RejectAsync<ClinicProblem>(() => print.IssueAsync(Paid, default));
        Need(stale.Keys.Count == 1 && print.NeedsReload, "stale print not retried");
    }

    private static Task Structure()
    {
        var print = File.ReadAllText("client/Shell/DocumentPdfPrint.cs");
        var ui = File.ReadAllText("client/Shell/Pages/BillingPage.cs");
        var shell = File.ReadAllText("client/Shell/MainWindow.xaml.cs");
        Need(print.Contains("PrintMediaSize.IsoA4") && print.Contains("NumberOfCopies == 1") &&
            print.Contains("output.AddPage(page)") && print.Contains("foreach (var bitmap in bitmaps)") &&
            print.Contains("manager.PrintTaskRequested -= Request") && print.Contains("ReadPagesAsync(issued, ct)"),
            "single PDF print task, cleanup, pagination");
        Need(shell.Contains("DocumentPdfPreview.ShowAsync") && ui.Contains("showDocuments(desk.Printable(bill))") &&
            NavigationPolicy.Resolve(true, ["reception"], Screen.Billing, 4) == Shortcut.PrintPreview &&
            NavigationPolicy.Resolve(true, ["manager"], Screen.Billing, 4) == Shortcut.PrintPreview &&
            NavigationPolicy.Resolve(true, ["reception"], Screen.Prices, 4) == Shortcut.None, "F4 scoped");
        Need(ui.Contains("AccountConfirmation.ShowAsync") && ui.Contains("SuppressEnter(button)") &&
            !ui.Contains("new ReceiptPrint("), "receipts now use the server PDF route");
        var logic = File.ReadAllText("client/Core/BillingRules.cs") + File.ReadAllText("client/Core/BillingApi.cs") +
            File.ReadAllText("client/Core/ReceiptText.cs") + File.ReadAllText("client/Shell/Pages/BillingForms.cs");
        Need(!new[] { "decimal", "float", "double", "NumberBox {" }.Any(logic.Contains), "no real-valued money");
        return Task.CompletedTask;
    }

    private static HttpResponseMessage Reply(object value, int status = 200) => new((HttpStatusCode)status)
    {
        Content = new StringContent(JsonSerializer.Serialize(value, ClinicApi.Json))
    };

    private sealed class Server : HttpMessageHandler
    {
        private readonly string token = new('d', 64);
        private ClinicSession session = null!;
        public PriceList Prices = Book;
        public Bill Row = Pending;
        public int Details;
        public HashSet<string> Keys = [];
        public Func<string, JsonElement, HttpResponseMessage>? Write;
        public TaskCompletionSource? Delay;

        public async Task<BillingDesk> Open(string role)
        {
            Role = role;
            session = new ClinicSession(new Uri("https://clinic.internal"), this);
            await session.SignInAsync("test", "synthetic-only", default);
            return new BillingDesk(new ClinicApi(session));
        }

        public string Role { get; set; } = "";
        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage req, CancellationToken ct)
        {
            var uri = req.RequestUri!;
            Need(uri.Scheme == "https" && uri.AbsolutePath.StartsWith("/api/v2/"), "secure session");
            var path = uri.AbsolutePath["/api/v2/".Length..];
            if (path == "login") return Reply(new { token });
            Need(req.Headers.Authorization?.Parameter == token, "bearer");
            if (path == "session") return Reply(new { id = 5, display_name = "Giả", roles = new[] { Role }, locked = false });
            if (req.Method == HttpMethod.Get)
            {
                if (path == "billing/prices") return Reply(Prices);
                if (path == "billing" && uri.Query == "?visit_id=7") { Details++; return Reply(Row); }
                Need(path == "billing" && uri.Query == "?status=pending&after=0", "pending filter");
                return Reply(new { items = new[] { Row }, next = 7 });
            }
            Need(req.Method == HttpMethod.Post, "POST only");
            var key = req.Headers.GetValues("Idempotency-Key").Single();
            Need(key.Length == 32 && key.All(Uri.IsHexDigit) && Keys.Add(key), "unique write key");
            using var json = JsonDocument.Parse(await req.Content!.ReadAsByteArrayAsync(ct));
            var body = json.RootElement;
            if (path != "billing/prices")
                Need(body.GetProperty("visit_id").GetInt64() == 7 && body.GetProperty("visit_version").GetInt64() == 4 &&
                    body.GetProperty("version").GetInt64() == Row.Version, "visit and financial guards");
            if (Delay is not null) await Delay.Task.WaitAsync(ct);
            return Write?.Invoke(path, body) ?? throw new Exception("unexpected write");
        }

        public HttpResponseMessage Ack(Bill row)
        {
            Row = row;
            return Reply(new { row.VisitId, row.Version });
        }
    }
}
