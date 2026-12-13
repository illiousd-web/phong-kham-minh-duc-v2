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
        yield return ("K18: manager read only, denied roles, no invented charges", Roles);
        yield return ("K18: pay partial cash, then exact remaining by bank transfer", Payments);
        yield return ("K18: canceled confirmation, validation and single flight", Confirmation);
        yield return ("K18: stale or lost response never replays; refresh invalidates old row", Stale);
        yield return ("K18: inconsistent totals and cancelled visits block payment", Invalid);
        yield return ("K18: K13 reserved codes, K16 labels, no correction of CLS", Integration);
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
        await Reject<ClsError>(() => desk.PayAsync(desk.Orders.Single(), "1", "cash", "", default));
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
    }

    private static async Task Roles()
    {
        using var server = new Server();
        var desk = await server.Open("manager");
        await desk.LoadAsync(null, null, default);
        var row = desk.Orders.Single();
        await Reject<ClsError>(() => desk.PayAsync(row, "1", "cash", "", default));
        await Reject<ClsError>(() => desk.PerformAsync(row, default));
        Check(desk.Available.Count == 0 && !NavigationPolicy.CanPrint(Screen.Cls, ["manager"]), "read only");
        using var lab = new Server();
        await Reject<ClsError>(async () => await (await lab.Open("lab")).LoadAsync(7, null, default));
        using var cashier = new Server();
        var front = await cashier.Open("reception");
        await front.LoadAsync(null, null, default);
        await Reject<ClsError>(() => front.PerformAsync(front.Orders.Single(), default));
        await Reject<ClsError>(() => front.OrderAsync(new("9000011", "Giả", new(1)), default));
        await Reject<ClsError>(() => front.PayAsync(front.Orders.Single() with { Id = 4 }, "1", "cash", "", default));
        Check(server.Writes + cashier.Writes + lab.Writes == 0, "no write");
    }

    private static async Task Payments()
    {
        using var server = new Server();
        var desk = await server.Open("reception");
        await desk.LoadAsync(null, null, default);
        var row = desk.Orders.Single();
        await desk.PayAsync(row, "1.000", "cash", "ignored", default);
        Check(server.Last == "cls/payments" && server.Body.GetProperty("amount").GetInt64() == 1000 &&
            server.Body.GetProperty("expected_remaining").GetInt64() == 1520 &&
            !server.Body.TryGetProperty("transaction_code", out _), "cash portion");
        await desk.LoadAsync(null, null, default);
        var current = desk.Orders.Single();
        Check(current.Remaining == new Money(520), "refreshed");
        await desk.PayAsync(current, "520", "transfer", "FAKE-CLS", default);
        Check(server.Body.GetProperty("transaction_code").GetString() == "FAKE-CLS" &&
            server.Body.GetProperty("expected_remaining").GetInt64() == 520, "bank remainder");
        await desk.LoadAsync(null, null, default);
        Check(!desk.CanPay(desk.Orders.Single()) && server.Writes == 2, "settled once");
    }

    private static async Task Confirmation()
    {
        using var server = new Server();
        var desk = await server.Open("reception");
        await desk.LoadAsync(null, null, default);
        var row = desk.Orders.Single();
        foreach (var bad in new[] { "0", "-10", "1.25", "1521", "9223372036854775808" })
            await Reject<ClsError>(() => desk.PayAsync(row, bad, "cash", "", default));
        await Reject<ClsError>(() => desk.PayAsync(row, "1", "transfer", "  ", default));
        Check(server.Confirms == 0, "validate before confirm");
        server.Accept = false;
        Check(await desk.PayAsync(row, "10", "cash", "", default) is null && server.Writes == 0, "safe back");
        server.Block = new(TaskCreationOptions.RunContinuationsAsynchronously);
        var pending = desk.PayAsync(row, "10", "cash", "", default);
        await Reject<ClsError>(() => desk.PayAsync(row, "10", "cash", "", default));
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
            Task Submit() => desk.PayAsync(old, "50", "cash", "", default);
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
        server.Cancelled = true;
        await desk.LoadAsync(null, null, default);
        Check(!desk.CanPay(desk.Orders.Single()), "cancelled");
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
            code.Describe().Contains("Thu CLS #22 · Chỉ định CLS #11"), "separate payment and order IDs");
        var page = File.ReadAllText("client/Shell/Pages/ClsPage.cs");
        Check(page.Contains("AccountConfirmation.ShowAsync") && page.Contains("SuppressEnter(button)") &&
            File.ReadAllText("client/Shell/Pages/ExamPage.xaml.cs").Contains("openCls(editor.Visit.Id)") &&
            File.ReadAllText("client/Shell/Pages/BillingForms.cs").Contains("Where(BillingRules.IsGeneralService)"), "UI wiring");
    }

    private sealed class Server : HttpMessageHandler
    {
        private readonly HashSet<string> keys = [];
        private long paid;
        private bool performed;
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
                    "cls/orders" or "cls/orders?visit_id=7" => Reply(new { items = new[] { new { id = 11, visit_id = 7,
                        patient_code = "BN-GIA", patient_name = "Tên giả", code = "9000002", name = "Giả",
                        visit_status = Cancelled ? "cancelled" : "in_progress", total = 1520, paid,
                        remaining = WrongBalance ? 0 : 1520 - paid, performed } } }),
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
            Check(Body.GetProperty("order_id").GetInt64() == 11, "server order");
            if (Last == "cls/perform") { performed = true; return Reply(new { id = 11 }); }
            Check(Last == "cls/payments", "payments only");
            paid += Body.GetProperty("amount").GetInt64();
            return Reply(new { id = Writes, order_id = 11, remaining = 1520 - paid });
        }
    }
}
