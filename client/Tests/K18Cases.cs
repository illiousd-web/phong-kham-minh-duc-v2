using System.Net;
using System.Text.Json;
using MinhDuc.Core;

// All identities, codes and prices in this fixture are synthetic.
internal static class K18Cases
{
    public static IEnumerable<(string, Func<Task>)> All()
    {
        yield return ("K18: active owner selects only the server's priced CLS codes", Doctor);
        yield return ("K18: performed and paid are independent", Perform);
        yield return ("K18: manager cannot collect, denied roles, no invented charges", Roles);
        yield return ("K18: one full cash or transfer receipt, after approved discount", Payments);
        yield return ("K18: proposal only, one pending, reason and integer reduction", Requests);
        yield return ("K18: explicit approval of cancellation, no charge or discount; history", Management);
        yield return ("K18: performed while pending blocks cancellation; manager rejects with reason", Rejection);
        yield return ("K18: one final refund by cash or bank transfer, no over-refund", Refund);
        yield return ("K18: canceled confirmation, validation and single flight", Confirmation);
        yield return ("K18: stale or lost response never replays; refresh invalidates old row", Stale);
        yield return ("K18: inconsistent totals and cancelled visits block payment", Invalid);
        yield return ("K18: K13 reserved codes, K16 labels, no correction of CLS", Integration);
        yield return ("K21: reception prints approved CLS results only, no editor access", ApprovedResults);
        yield return ("K21: CLS print picker scopes order, payment and approved refund separately", Documents);
    }

    private static void Check(bool condition, string why)
    {
        if (!condition) throw new Exception(why);
    }

    private static async Task Reject<T>(Func<Task> run) where T : Exception
    {
        try { await run(); }
        catch (T) { return; }
        throw new Exception("Expected " + typeof(T).Name);
    }

    private static async Task Doctor()
    {
        using var server = new Server();
        var desk = await server.Open("doctor");
        await Reject<ClsError>(() => desk.LoadAsync(null, null, default));
        await desk.LoadAsync(7, null, default);
        Check(desk.OrderingFor!.Contains("BN-GIA") && desk.Available.Count == 1, "owner");
        var test = desk.Available.Single();
        await Reject<ClsError>(() => desk.OrderAsync(test with { Code = "9000099" }, default));
        await Reject<ClsError>(() => desk.PayAsync(desk.Orders.Single(), "cash", "", default));
        await desk.OrderAsync(test, default);
        Check(server.Writes == 1 && server.Last == "cls/orders" && server.Body.GetProperty("visit_id").GetInt64() == 7 &&
            server.Body.GetProperty("code").GetString() == "9000001" && server.Body.EnumerateObject().Count() == 2,
            "server controls price, no ad-hoc rows");
        server.Owner = false;
        await Reject<ClsError>(() => desk.LoadAsync(7, null, default));
        Check(desk.Available.Count == 0 && desk.Orders.Count == 0, "clear stale patient");
    }

    private static async Task Perform()
    {
        using var server = new Server();
        var desk = await server.Open("doctor");
        await desk.LoadAsync(7, null, default);
        var row = desk.Orders.Single();
        Check(row.Paid.Dong == 0 && desk.CanPerform(row), "no payment gate");
        await desk.PerformAsync(row, default);
        Check(server.Last == "cls/perform" && server.Body.GetProperty("order_id").GetInt64() == 11, "mark once");
        await desk.LoadAsync(7, null, default);
        Check(!desk.CanPerform(desk.Orders.Single()) && server.Writes == 1, "performed already");
        server.Performed = false;
        foreach (var status in new[] { "paid", "no_charge", "cancelled", "refunded" })
        {
            server.State = status;
            server.Due = server.Paid = status is "paid" or "refunded" ? 1520 : 0;
            server.Refunded = status == "refunded" ? 10 : 0;
            await desk.LoadAsync(7, null, default);
            Check(desk.CanPerform(desk.Orders.Single()) == (status is "paid" or "no_charge"), status);
        }
    }

    private static async Task Roles()
    {
        using var server = new Server();
        var desk = await server.Open("manager");
        await desk.LoadAsync(null, null, default);
        var row = desk.Orders.Single();
        await Reject<ClsError>(() => desk.PayAsync(row, "cash", "", default));
        await Reject<ClsError>(() => desk.PerformAsync(row, default));
        Check(desk.Available.Count == 0 && desk.Printable(row).Count == 0, "no manager collection");
        using var lab = new Server();
        await Reject<ClsError>(async () => await (await lab.Open("lab")).LoadAsync(7, null, default));
        using var cashier = new Server();
        var front = await cashier.Open("reception");
        await front.LoadAsync(null, null, default);
        await Reject<ClsError>(() => front.PerformAsync(front.Orders.Single(), default));
        await Reject<ClsError>(() => front.OrderAsync(new("9000011", "Giả", new(1)), default));
        await Reject<ClsError>(() => front.PayAsync(front.Orders.Single() with { Id = 4 }, "cash", "", default));
        Check(server.Writes + cashier.Writes + lab.Writes == 0, "no write");
    }

    private static async Task Payments()
    {
        foreach (var method in new[] { "cash", "transfer" })
        {
            using var server = new Server { Due = method == "cash" ? 1520 : 1220 };
            var desk = await server.Open("reception");
            await desk.LoadAsync(null, null, default);
            var row = desk.Orders.Single();
            Check(desk.CanPay(row) && row.Remaining == row.Due, "effective payable");
            await desk.PayAsync(row, method, "FAKE-CLS", default);
            Check(server.Last == "cls/payments" && server.Body.GetProperty("amount").GetInt64() == server.Due &&
                server.Body.GetProperty("expected_remaining").GetInt64() == server.Due &&
                (method == "cash" ? !server.Body.TryGetProperty("transaction_code", out _) :
                    server.Body.GetProperty("transaction_code").GetString() == "FAKE-CLS"), "only full effective amount");
            await desk.LoadAsync(null, null, default);
            var paid = desk.Orders.Single();
            await Reject<ClsError>(() => desk.PayAsync(paid, "cash", "", default));
            Check(paid.Status == "paid" && paid.Remaining.Dong == 0 && paid.Total.Dong == 1520 &&
                !desk.CanPay(paid) && server.Writes == 1, "single payment");
        }
    }

    private static async Task Requests()
    {
        foreach (var kind in new[] { "cancel", "no_charge", "discount" })
        {
            using var server = new Server();
            var desk = await server.Open(kind == "cancel" ? "doctor" : "reception");
            await desk.LoadAsync(7, null, default);
            var row = desk.Orders.Single();
            Task Submit(string text, string amount = "10") => desk.RequestAsync(row, kind, amount, text, "", "", default);
            await Reject<ClsError>(() => Submit("  "));
            if (kind == "discount")
                foreach (var value in new[] { "0", "-10", "1.25", "1520", "1521", "9223372036854775808" })
                    await Reject<ClsError>(() => Submit("Giả", value));
            Check(server.Writes == 0, "reject before write");
            await Submit("Giả");
            Check(server.Last == "cls/adjustments" && server.Body.GetProperty("kind").GetString() == kind &&
                server.Body.GetProperty("reason").GetString() == "Giả" &&
                server.Body.TryGetProperty("amount", out _) == (kind == "discount") &&
                !server.Body.TryGetProperty("method", out _) && !server.Body.TryGetProperty("transaction_code", out _),
                "reason, no payment fields");
            await desk.LoadAsync(7, null, default);
            row = desk.Orders.Single();
            Check(row.PendingAdjustment?.Kind == kind && row.Total == row.Remaining && !desk.CanRequest(row, "no_charge") &&
                !desk.CanDecide(row, true) && server.Writes == 1, "request does not alter balance or approve");
            await Reject<ClsError>(() => desk.DecideAsync(row, true, "", default));
            await Reject<ClsError>(() => Submit("Giả"));
            if (desk.Reception) Check(desk.CanPay(row), "pending does not block collection");
        }
    }

    private static async Task Management()
    {
        foreach (var kind in new[] { "cancel", "no_charge", "discount" })
        {
            using var server = new Server();
            var desk = await server.Open("manager");
            await desk.LoadAsync(null, null, default);
            await desk.RequestAsync(desk.Orders.Single(), kind, "300", "Giả lập", "", "", default);
            await desk.LoadAsync(null, null, default);
            var row = desk.Orders.Single();
            Check(desk.CanDecide(row, true) && !desk.CanPay(row), "separate decision");
            server.Accept = false;
            await desk.DecideAsync(row, true, "", default);
            Check(server.Writes == 1, "canceling confirmation never approves");
            server.Accept = true;
            await desk.DecideAsync(row, true, "", default);
            Check(server.Last == "cls/adjustments/decide" && server.Body.GetProperty("decision").GetString() == "approve" &&
                server.Body.GetProperty("request_id").GetInt64() == 88 && server.Writes == 2, "manager decision");
            await desk.LoadAsync(null, null, default);
            var result = desk.Orders.Single();
            var history = await desk.HistoryAsync(result, default);
            Check(history.Single() is { Decision: "approve", DeciderId: 1, RequesterId: 1 } &&
                history[0].Details.Contains("Đã duyệt") && server.Last == "cls/adjustments?order_id=11", "history");
            Check(result.PendingAdjustment is null && result.Total.Dong == 1520 &&
                result.Remaining.Dong == (kind == "discount" ? 1220 : 0) &&
                result.Status == (kind == "cancel" ? "cancelled" : kind == "discount" ? "open" : "no_charge") &&
                !desk.CanRequest(result, "discount"), "approved once, base price unchanged");
        }
    }

    private static async Task Rejection()
    {
        using var server = new Server();
        var desk = await server.Open("manager");
        await desk.LoadAsync(null, null, default);
        await desk.RequestAsync(desk.Orders.Single(), "cancel", "", "Giả", "", "", default);
        server.Performed = true;
        await desk.LoadAsync(null, null, default);
        var row = desk.Orders.Single();
        Check(!desk.CanDecide(row, true) && desk.CanDecide(row, false), "performed during pending cancellation");
        await Reject<ClsError>(() => desk.DecideAsync(row, true, "", default));
        await Reject<ClsError>(() => desk.DecideAsync(row, false, "  ", default));
        await desk.DecideAsync(row, false, "Đã làm giả lập", default);
        await desk.LoadAsync(null, null, default);
        row = desk.Orders.Single();
        Check(row.Due == row.Remaining && row.Paid.Dong == 0 && !desk.CanRequest(row, "cancel") &&
            desk.CanRequest(row, "no_charge") && desk.CanRequest(row, "discount") &&
            (await desk.HistoryAsync(row, default)).Single().DecisionReason == "Đã làm giả lập", "reject reason, no charge changed");
    }

    private static async Task Refund()
    {
        foreach (var method in new[] { "transfer", "cash" })
        {
            using var server = new Server { Due = 1020, Paid = 1020, State = "paid" };
            var desk = await server.Open("manager");
            await desk.LoadAsync(null, null, default);
            var row = desk.Orders.Single();
            Task Request(string amount, string code) => desk.RequestAsync(row, "refund", amount, "Giả", method, code, default);
            await Reject<ClsError>(() => Request("1021", "FAKE"));
            if (method == "transfer") await Reject<ClsError>(() => Request("100", "  "));
            await Request("100", "FAKE-REFUND");
            Check(server.Body.GetProperty("method").GetString() == method &&
                server.Body.TryGetProperty("transaction_code", out _) == (method == "transfer"), "refund method");
            await desk.LoadAsync(null, null, default);
            row = desk.Orders.Single();
            Check(row.Refunded.Dong == 0 && row.Paid.Dong == 1020, "no financial change yet");
            await desk.DecideAsync(row, true, "", default);
            await desk.LoadAsync(null, null, default);
            row = desk.Orders.Single();
            Check(row.Status == "refunded" && row.Refunded.Dong == 100 && row.Paid.Dong == 1020 &&
                row.Remaining.Dong == 0 && !desk.CanRequest(row, "refund"), "refund final even if partial");
        }
    }

    private static async Task Confirmation()
    {
        using var server = new Server();
        var desk = await server.Open("reception");
        await desk.LoadAsync(null, null, default);
        var row = desk.Orders.Single();
        await Reject<ClsError>(() => desk.PayAsync(row, "transfer", "  ", default));
        Check(server.Confirms == 0, "validate before confirm");
        server.Accept = false;
        Check(await desk.PayAsync(row, "cash", "", default) is null && server.Writes == 0, "safe back");
        server.Block = new(TaskCreationOptions.RunContinuationsAsynchronously);
        var pending = desk.PayAsync(row, "cash", "", default);
        await Reject<ClsError>(() => desk.PayAsync(row, "cash", "", default));
        server.Block.SetResult(true);
        await pending;
        Check(server.Writes == 1 && server.Confirms == 2, "single flight");
    }

    private static async Task Stale()
    {
        foreach (var status in new[] { 409, 503 })
        {
            using var server = new Server { Fail = status };
            var desk = await server.Open("reception");
            await desk.LoadAsync(null, null, default);
            var old = desk.Orders.Single();
            Task Submit() => desk.PayAsync(old, "cash", "", default);
            if (status == 409) await Reject<ClinicProblem>(Submit);
            else await Reject<HttpRequestException>(Submit);
            Check(desk.NeedsReload, "uncertain");
            await Reject<ClsError>(Submit);
            await desk.LoadAsync(null, null, default);
            await Reject<ClsError>(Submit);
            Check(server.Writes == 1 && server.Confirms == 1, "GET only on refresh");
        }
    }

    private static async Task Invalid()
    {
        using var server = new Server { WrongBalance = true };
        var desk = await server.Open("reception");
        await Reject<JsonException>(() => desk.LoadAsync(null, null, default));
        server.WrongBalance = false;
        server.Paid = 100;
        await Reject<JsonException>(() => desk.LoadAsync(null, null, default));
        server.Paid = 0;
        server.Cancelled = true;
        await desk.LoadAsync(null, null, default);
        Check(!desk.CanPay(desk.Orders.Single()), "cancelled");
    }

    private static async Task ApprovedResults()
    {
        using var server = new Server { Performed = true };
        var desk = await server.Open("reception");
        Check(!NavigationPolicy.Allows(Screen.Lab, ["reception"]) &&
            !NavigationPolicy.Allows(Screen.Imaging, ["reception"]) &&
            NavigationPolicy.Resolve(true, ["reception"], Screen.Cls, 4) == Shortcut.PrintPreview,
            "reception stays on the CLS desk");
        async Task<IReadOnlyList<PrintChoice>> Load()
        {
            await desk.LoadAsync(null, null, default);
            return desk.Printable(desk.Orders.Single());
        }
        Check((await Load()).Count == 0, "no draft results");
        var before = desk.Orders.Single();
        server.LabApproved = true;
        Check((await Load()).Single() is { Kind: PrintKind.Lab, Id: 11 } && desk.Printable(before).Count == 0,
            "approved unpaid lab, no stale rows");
        server.ImagingApproved = true;
        server.LabApproved = false;
        Check((await Load()).Single() is { Kind: PrintKind.Imaging, Id: 11 }, "approved unpaid imaging");
        server.LabApproved = true;
        server.Performed = false;
        Check((await Load()).Count == 0, "no unperformed order");
        server.Performed = server.Cancelled = true;
        server.LabApproved = server.ImagingApproved = false;
        Check((await Load()).Count == 0, "server does not offer a first clinical print after visit cancellation");
        server.LabApproved = true;
        var historicalChoices = await Load();
        var historical = desk.Orders.Single();
        Check(historicalChoices.SingleOrDefault() is { Kind: PrintKind.Lab, Id: 11 },
            $"server allows a previously issued result: performed={historical.Performed}, lab={historical.LabApproved}, status={historical.Status}, canceled={historical.VisitStatus}, count={historicalChoices.Count}");
        server.LabApproved = false;
        server.State = "paid";
        server.Paid = server.Due = 1520;
        Check((await Load()).Single() is { Kind: PrintKind.ClsReceipt, Id: 11 } &&
            !desk.CanPay(desk.Orders.Single()), "paid receipt remains printable, not collectible");
        server.Cancelled = false;
        server.State = "cancelled";
        server.Paid = server.Due = 0;
        Check((await Load()).Count == 0 && server.Writes == 0, "cancelled order and no automatic issue");
    }

    private static async Task Documents()
    {
        using var server = new Server { State = "paid", Paid = 1520 };
        var owner = await server.Open("doctor");
        await owner.LoadAsync(7, null, default);
        Check(owner.Printable(owner.Orders.Single()).Single() is { Kind: PrintKind.ClsOrder, Id: 11 }, "owner order only");
        var reception = await server.Open("reception");
        await reception.LoadAsync(null, null, default);
        Check(reception.Printable(reception.Orders.Single()).Single() is { Kind: PrintKind.ClsReceipt, Id: 11 },
            "payment by order foreign key, no order form");
        server.State = "refunded";
        server.Refunded = 80;
        var manager = await server.Open("manager");
        await manager.LoadAsync(null, null, default);
        Check(manager.Printable(manager.Orders.Single()).Count == 0, "no invented refund ID");
        server.ApprovedRefundId = 77;
        await manager.LoadAsync(null, null, default);
        Check(manager.Printable(manager.Orders.Single()).Single() is { Kind: PrintKind.Refund, Id: 77 },
            "manager, by approved adjustment ID only");
        await reception.LoadAsync(null, null, default);
        Check(reception.Printable(reception.Orders.Single()).Single().Kind == PrintKind.ClsReceipt, "no refund at reception");
    }

    private static async Task Integration()
    {
        var prices = new PriceList(1, null, null, [new("KHAM", "Khám bệnh", new(1)), new("CLS_9000001", "Giả", new(10))]);
        BillingRules.ValidatePrices(prices.Items);
        Check(prices.Items.Where(BillingRules.IsGeneralService).Single().Code == "KHAM", "K13 picker");
        await Reject<BillingError>(() => Task.FromResult(BillingRules.Estimate(prices, ["CLS_9000001"])));
        var row = new SettlementEntry("cls", 11, 7, "payment", 50, "transfer", DateTimeOffset.UnixEpoch, 1, null, null, 22, 0);
        var code = new TransferCheck("cls_payment", 22, "FAKE-CLS", "fakecls", 50, false, false, false, null, null, 11);
        Check(row.Describe().Contains("Chỉ định CLS #11") && !row.CanCorrect &&
            (row with { Kind = "pending" }).Describe().Contains("Chờ thu") &&
            code.Describe().Contains("Thu CLS #22 · Chỉ định CLS #11") &&
            (code with { Source = "cls_refund" }).Describe().Contains("Hoàn CLS #22 · Chỉ định CLS #11"), "separate payment and order IDs");
        var page = File.ReadAllText("client/Shell/Pages/ClsPage.cs");
        Check(!page.Contains("Thu lần này") && page.Contains("desk.DecideAsync") && page.Contains("desk.RequestAsync") &&
            page.Contains("AccountConfirmation.ShowAsync") && page.Contains("SuppressEnter(button)") &&
            File.ReadAllText("client/Shell/Pages/ExamPage.xaml.cs").Contains("openCls(editor.Visit.Id)") &&
            File.ReadAllText("client/Shell/Pages/BillingForms.cs").Contains("Where(BillingRules.IsGeneralService)"), "UI wiring");
    }

    private sealed class Server : HttpMessageHandler
    {
        private readonly HashSet<string> keys = [];
        public long Paid, Due = 1520, Refunded;
        public string State = "open";
        public bool Performed, LabApproved, ImagingApproved;
        public long? ApprovedRefundId;
        private ClsAdjustment? pending, decided;
        public int Writes, Confirms, Fail;
        public bool Accept = true, Owner = true, Cancelled, WrongBalance;
        public TaskCompletionSource<bool>? Block;
        public JsonElement Body;
        public string Last = "";
        private string role = "";

        public async Task<ClsDesk> Open(string role)
        {
            this.role = role;
            var session = new ClinicSession(new Uri("https://clinic.invalid"), this);
            await session.SignInAsync("synthetic", "synthetic-only", default);
            return new ClsDesk(new ClinicApi(session), (_, _, _) =>
            {
                Confirms++;
                return Block?.Task ?? Task.FromResult(Accept);
            });
        }

        private static HttpResponseMessage Reply(object data, int status = 200) => new((HttpStatusCode)status)
            { Content = new StringContent(JsonSerializer.Serialize(data, ClinicApi.Json)) };

        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage req, CancellationToken ct)
        {
            Last = req.RequestUri!.PathAndQuery["/api/v2/".Length..];
            var token = new string('a', 64);
            if (Last == "login") return Reply(new { token });
            Check(req.RequestUri.Scheme == "https" && req.Headers.Authorization?.Parameter == token, "HTTPS session");
            if (Last == "session") return Reply(new { id = 1, display_name = "Giả", roles = new[] { role }, locked = false });
            if (req.Method == HttpMethod.Get)
            {
                return Last switch
                {
                    "visits?id=7" => Reply(new { id = 7, patient_id = 3, doctor_id = Owner ? 1 : 2, status = "in_progress" }),
                    "patients?id=3" => Reply(new { id = 3, code = "BN-GIA", full_name = "Tên giả" }),
                    "cls/available?limit=100" => Reply(new { items = new[] { new { code = "9000001", name = "Giả", price = 40 } } }),
                    "cls/adjustments?order_id=11" => Reply(new { items = new[] { pending ?? decided } }),
                    "cls/orders" or "cls/orders?visit_id=7" => Reply(new { items = new[] { new { id = 11, visit_id = 7,
                        patient_code = "BN-GIA", patient_name = "Tên giả", code = "9000002", name = "Giả",
                        visit_status = Cancelled ? "cancelled" : "in_progress", total = 1520, Paid, Due,
                        status = State, pending_adjustment = pending, Refunded, LabApproved, ImagingApproved, ApprovedRefundId,
                        remaining = WrongBalance ? 0 : State == "open" ? Due : 0, Performed } } }),
                    _ => throw new Exception("unexpected GET")
                };
            }
            var key = req.Headers.GetValues("Idempotency-Key").Single();
            Check(req.Method == HttpMethod.Post && keys.Add(key) && key.Length == 32 && key.All(Uri.IsHexDigit), "key");
            Writes++;
            using var doc = JsonDocument.Parse(await req.Content!.ReadAsByteArrayAsync(ct));
            Body = doc.RootElement.Clone();
            if (Fail == 503) throw new HttpRequestException();
            if (Fail == 409) return Reply(new { code = "STALE_VERSION" }, 409);
            if (Last == "cls/orders") return Reply(new { id = 12 });
            if (Last == "cls/adjustments/decide")
            {
                Check(pending is not null && Body.GetProperty("request_id").GetInt64() == pending.Id, "request target");
                var decision = Body.GetProperty("decision").GetString();
                decided = pending! with { Decision = decision, DeciderId = 1, DecidedAt = DateTimeOffset.UnixEpoch.AddMinutes(1),
                    DecisionReason = Body.TryGetProperty("reason", out var reason) ? reason.GetString() : null };
                pending = null;
                if (decision == "approve")
                {
                    if (decided.Kind == "refund") { Refunded = Paid - decided.After.Dong; State = "refunded"; }
                    else
                    {
                        Due = decided.After.Dong;
                        State = decided.Kind switch { "cancel" => "cancelled", "no_charge" => "no_charge", _ => "open" };
                    }
                }
                return Reply(new { id = 88, decision });
            }
            Check(Body.GetProperty("order_id").GetInt64() == 11, "server order");
            if (Last == "cls/adjustments")
            {
                var kind = Body.GetProperty("kind").GetString()!;
                var before = kind == "refund" ? Paid : Due;
                var after = Body.TryGetProperty("amount", out var amt) ? before - amt.GetInt64() : 0;
                pending = new(88, kind, Body.GetProperty("reason").GetString()!, new(before), new(after),
                    Body.TryGetProperty("method", out var method) ? method.GetString() : null, DateTimeOffset.UnixEpoch, 1);
                return Reply(new { id = 88 });
            }
            if (Last == "cls/perform") { Performed = true; return Reply(new { id = 11 }); }
            Check(Last == "cls/payments", "payments only");
            Paid = Body.GetProperty("amount").GetInt64();
            Check(Paid == Due, "never partial");
            State = "paid";
            return Reply(new { id = Writes, order_id = 11, remaining = 0 });
        }
    }
}
