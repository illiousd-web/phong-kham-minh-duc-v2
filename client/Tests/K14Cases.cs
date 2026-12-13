using System.Net;
using System.Text.Json;
using MinhDuc.Core;

// All lots, products, counts, actors and documents below are synthetic.
internal static class K14Cases
{
    private static readonly StockDrug Drug = new("FAKE01", "Thuốc giả", "Mức thử", "viên", 21, 4);
    private static readonly StockLot Lot = new(6, "FAKE01", "Thuốc giả", "viên", "GIẢ-A",
        new(2030, 4, 1), new(2030, 1, 1), 15, 90, 51);
    private static readonly StockReceipt Receipt = new("FAKE01", 4, "viên", "GIẢ-A", Lot.ExpiresOn, Lot.ReceivedOn,
        "vỉ", 3, 5, "PN   01", "Nguồn giả");
    private static readonly StockRequest Pending = new(44, 6, "FAKE01", "Thuốc giả", "viên", "GIẢ-A", Lot.ExpiresOn,
        "dispose", -2, 15, "PH-01", 8, "Thủ kho giả", DateTimeOffset.UnixEpoch, "Hỏng", null);
    private static readonly StockEntry Entry = new(51, 6, "FAKE01", "Thuốc giả", "viên", "GIẢ-A", Lot.ExpiresOn,
        "receive", 15, 15, "PN 01", 8, "Thủ kho giả", DateTimeOffset.UnixEpoch,
        "Nguồn giả", "vỉ", 3, 5, null, null, null, Lot.ReceivedOn);

    public static IEnumerable<(string, Func<Task>)> All()
    {
        yield return ("K14: stockkeeper separate; reception and doctor can read availability only", Permissions);
        yield return ("K14: integer pack conversion, unit/catalogue binding, normalized document and explicit receipt", Receive);
        yield return ("K14: preview exact FEFO allocations before one issue; Back does not submit", Issue);
        yield return ("K14: malformed preview or stale confirmation cannot issue or retry", Stale);
        yield return ("K14: lots, expiry today, 90/91 and expired stock separated", Alerts);
        yield return ("K14: ledger filters, paging and reversal tied to original entry", Ledger);
        yield return ("K14: counted balance, disposal reason and independent manager approval", Approval);
        yield return ("K14: no duplicate, replay or implicit confirmation after ambiguous failure", Uncertain);
        yield return ("K14: field rejections and duplicate documents, no silent retry", Errors);
        yield return ("K14: WinUI stock, shared Back/Enter guard, 36 DIP and integer-only quantities", Structure);
    }

    private static void Need(bool value, string why)
    {
        if (!value) throw new Exception(why);
    }

    private static async Task Reject(Func<Task> work, string field = "")
    {
        try { await work(); }
        catch (Exception e) when (e is StockError or ClinicProblem or JsonException or HttpRequestException)
        {
            Need(StockRules.Explain(e).Field == field, "wrong field: " + field);
            return;
        }
        throw new Exception("unexpected success");
    }

    private static async Task Permissions()
    {
        foreach (var role in new[] { "doctor", "reception", "nurse", "admin", "pharmacy", "cashier" })
        {
            using var server = new Server();
            var desk = await server.Open(role);
            var allowed = role is "doctor" or "reception";
            Need(NavigationPolicy.Allows(Screen.Stock, [role]) == allowed && !desk.Detailed, "availability policy");
            if (allowed) Need((await desk.AvailableAsync("gIA", default)).Single() == Drug, "summary");
            else await Reject(() => desk.AvailableAsync("", default));
            await Reject(() => desk.LotsAsync("FAKE01", default));
            await Reject(() => desk.LotsAsync(null, default));
            await Reject(() => desk.LedgerAsync(new(), null, default));
            await Reject(() => desk.RequestsAsync(null, default));
            await Reject(() => desk.ReceiveAsync(Drug, Receipt, default));
            await Reject(() => desk.IssueAsync(Drug, 1, "PX", default));
            await Reject(() => desk.RequestAsync(Lot, "dispose", 1, null, "PH", "Hỏng", default));
            await Reject(() => desk.ApproveAsync(Pending, default));
            Need(server.Paths.Count == (allowed ? 1 : 0) && server.Confirmations == 0, "no detail requests or writes");
        }
    }

    private static async Task Receive()
    {
        using var server = new Server();
        var desk = await server.Open("stockkeeper");
        foreach (var bad in new[] { "0", "-1", "1.5", "1,5", "1e4", "9223372036854775808", "" })
            await Reject(() => Task.FromResult(StockRules.Count(bad)), "quantity");
        Need(StockRules.Count("0", allowZero: true) == 0 && StockRules.Date("01/04/2030", "expires_on") == Lot.ExpiresOn, "count and date");
        await Reject(() => Task.FromResult(StockRules.Date("31/02/2030", "expires_on")), "expires_on");
        await Reject(() => desk.ReceiveAsync(Drug, Receipt with { PackCount = long.MaxValue }, default), "pack_count");
        await Reject(() => desk.ReceiveAsync(Drug, Receipt with { Unit = "ống" }, default), "unit");
        await Reject(() => desk.ReceiveAsync(Drug, Receipt with { CatalogRevision = 3 }, default), "drug_code");
        await Reject(() => desk.ReceiveAsync(Drug, Receipt with { PackUnit = "viên" }, default), "units_per_pack");
        await Reject(() => desk.ReceiveAsync(Drug, Receipt with { Source = "\u200B" }, default), "source");
        Need(server.Confirmations == 0 && server.Paths.Count == 0, "local rejection before network");
        var receipt = Receipt with { Source = Receipt.Source.Normalize(System.Text.NormalizationForm.FormD) };
        Need(await desk.ReceiveAsync(Drug with { Unit = null }, receipt, default), "first receipt");
        var body = server.Body;
        Need(body.GetProperty("pack_count").GetInt64() == 3 && body.GetProperty("units_per_pack").GetInt64() == 5 &&
            body.GetProperty("catalog_revision").GetInt64() == 4 && body.GetProperty("source").GetString() == Receipt.Source &&
            body.GetProperty("document").GetString() == "PN 01" && body.GetProperty("expires_on").GetString() == "2030-04-01" &&
            server.Details.Contains("15 viên") && server.Details.Contains("cố định") && server.Paths.Single() == "receive",
            "checked display, NFC and wire fields");
    }

    private static async Task Issue()
    {
        using var server = new Server { Accept = false };
        var desk = await server.Open("stockkeeper");
        await Reject(() => desk.IssueAsync(Drug, 22, "PX", default), "quantity");
        Need(!await desk.IssueAsync(Drug, 17, "PX", default) && server.Paths.SequenceEqual(["preview"]), "Back");
        Need(server.Details.Contains("GIẢ-A") && server.Details.Contains("15 viên") && server.Details.Contains("GIẢ-B") &&
            server.Details.Contains("2 viên") && server.Details.IndexOf("GIẢ-A") < server.Details.IndexOf("GIẢ-B") &&
            !server.Details.Contains(server.Token), "every server allocation displayed, not token");
        server.Accept = true;
        Need(await desk.IssueAsync(Drug, 17, "PX", default) && server.Paths.SequenceEqual(["preview", "preview", "issue"]),
            "fresh preview before explicit commit");
        Need(server.Body.GetProperty("preview_token").GetString() == server.Token &&
            server.Body.GetProperty("quantity").GetInt64() == 17 && server.Body.EnumerateObject().Count() == 4 &&
            !server.Body.TryGetProperty("lot_id", out _), "no free choice of lot");
    }

    private static async Task Stale()
    {
        using var server = new Server { LastCount = 3 };
        var desk = await server.Open("stockkeeper");
        await Reject(() => desk.IssueAsync(Drug, 17, "PX", default), "quantity");
        Need(server.Confirmations == 0 && server.Writes == 0, "inconsistent total cannot be confirmed");
        server.LastCount = 2;
        server.Error = Reply(new { code = "STOCK_STALE", field = "version" }, 409);
        await Reject(() => desk.IssueAsync(Drug, 17, "PX", default), "version");
        await Reject(() => desk.IssueAsync(Drug, 17, "PX", default));
        Need(server.Writes == 1 && server.Confirmations == 1 && desk.NeedsReload, "stale preview not reused");
    }

    private static async Task Alerts()
    {
        using var server = new Server();
        var desk = await server.Open("manager");
        var lots = await desk.LotsAsync("FAKE01", default);
        var alerts = await desk.LotsAsync(null, default);
        Need(lots.Select(l => l.DaysLeft).SequenceEqual([-1, 0, 90, 91]) &&
            alerts.Select(l => l.DaysLeft).SequenceEqual([-1, 0, 90]) && alerts[0].Expired &&
            alerts[0].Expiry.Contains("Khóa xuất") && !alerts[1].Expired && alerts[1].Expiry.Contains("hôm nay"),
            "server clinic-day boundaries");
        await Reject(() => desk.IssueAsync(Drug, 17, "PX", default));
        await Reject(() => desk.ReceiveAsync(Drug, Receipt, default));
        Need(server.Writes == 0 && server.Confirmations == 0, "manager read only outside approvals");
    }

    private static async Task Ledger()
    {
        using var server = new Server();
        var desk = await server.Open("stockkeeper");
        var filter = new StockFilter("FAKE01", "GIẢ-A", "01/01/2030", "2030-04-01", "receive");
        var page = await desk.LedgerAsync(filter, 52, default);
        Need(server.Paths.Single() == "ledger?drug_code=FAKE01&lot_number=GI%E1%BA%A2-A&from=2030-01-01&to=2030-04-01&kind=receive&before=52"
            && page.Next == 51 && page.Items.Single() == Entry, "journal filter encoding");
        await Reject(() => desk.LedgerAsync(filter with { To = "2029-12-01" }, null, default), "to");
        await Reject(() => desk.RequestAsync(Lot with { Balance = 14 }, "reverse", null, Entry, "D", "Sai", default), "original_id");
        Need(await desk.RequestAsync(Lot, "reverse", null, Entry, "D", "Sai", default), "linked reversal");
        Need(server.Body.GetProperty("original_id").GetInt64() == 51 && !server.Body.TryGetProperty("quantity", out _) &&
            server.Body.GetProperty("version").GetInt64() == 51 && server.Paths.Last() == "request", "no update or delete");
    }

    private static async Task Approval()
    {
        foreach (var kind in new[] { "dispose", "adjust" })
        {
            using var server = new Server();
            var keeper = await server.Open("stockkeeper");
            await Reject(() => keeper.RequestAsync(Lot, kind, 1, null, "D", " ", default), "reason");
            await Reject(() => keeper.RequestAsync(Lot, kind, kind == "adjust" ? 15 : 16, null, "D", "Lý do", default), "quantity");
            Need(await keeper.RequestAsync(Lot, kind, kind == "adjust" ? 0 : 15, null, "D", "Lý do", default) &&
                server.Details.Contains("15 → 0") && server.Writes == 1, "counted balance or destruction proposal");
        }
        using var manager = new Server();
        var desk = await manager.Open("manager", "stockkeeper");
        var request = (await desk.RequestsAsync(50, default)).Items.Single();
        await Reject(() => desk.ApproveAsync(request with { ActorId = 7 }, default));
        Need(!desk.CanApprove(request with { ActorId = 7 }) && await desk.ApproveAsync(request, default), "independent approval");
        Need(manager.Paths.SequenceEqual(["requests?before=50", "approve"]) &&
            manager.Body.GetProperty("request_id").GetInt64() == 44 && manager.Body.EnumerateObject().Count() == 1 &&
            manager.Details.Contains("15 → 13") && manager.Details.Contains("Hỏng"), "approval by immutable request id");
    }

    private static async Task Uncertain()
    {
        using var server = new Server { PendingReply = new() };
        var desk = await server.Open("stockkeeper");
        var first = desk.ReceiveAsync(Drug, Receipt, default);
        await server.Writing.Task.WaitAsync(TimeSpan.FromSeconds(5));
        await Reject(() => desk.ReceiveAsync(Drug, Receipt, default));
        server.PendingReply.SetException(new HttpRequestException("lost"));
        await Reject(() => first);
        await Reject(() => desk.ReceiveAsync(Drug, Receipt, default));
        Need(server.Confirmations == 1 && server.Writes == 1 && desk.NeedsReload, "no second POST");
    }

    private static async Task Errors()
    {
        using var server = new Server();
        var desk = await server.Open("stockkeeper");
        server.Error = Reply(new { code = "STOCK_INVALID", field = "expires_on" }, 422);
        await Reject(() => desk.ReceiveAsync(Drug, Receipt, default), "expires_on");
        Need(!desk.NeedsReload && server.Writes == 1, "confirmed field rejection, no automatic replay");
        server.Error = Reply(new { code = "STOCK_DUPLICATE", field = "document" }, 409);
        await Reject(() => desk.ReceiveAsync(Drug, Receipt, default), "document");
        Need(server.Writes == 2 && desk.NeedsReload, "two deliberate attempts only");
    }

    private static Task Structure()
    {
        var page = File.ReadAllText("client/Shell/Pages/StockPage.cs");
        var form = File.ReadAllText("client/Shell/Pages/StockForms.cs");
        var shell = File.ReadAllText("client/Shell/MainWindow.xaml.cs");
        Need(shell.Contains("Screen.Stock => stockPage = new StockPage(") && shell.Contains("stockPage?.Dispose()") &&
            page.Contains("AccountConfirmation.ShowAsync") && page.Contains("SuppressEnter(button)") &&
            page.Contains("IsWorking || scope.IsCancellationRequested") && page.Contains("SetIsDataValidForForm") &&
            form.Contains("QueueRowHeight") && !NavigationPolicy.CanPrint(Screen.Stock, ["stockkeeper"]), "guarded screen");
        var paths = form + File.ReadAllText("client/Core/StockRules.cs") + File.ReadAllText("client/Core/StockApi.cs");
        Need(!new[] { "NumberBox", "float ", "decimal ", "double.Parse", "double.TryParse", "Task.Delay" }.Any(paths.Contains),
            "no floating quantity path or retry timer");
        return Task.CompletedTask;
    }

    private static HttpResponseMessage Reply(object value, int status = 200) =>
        new((HttpStatusCode)status) { Content = new StringContent(JsonSerializer.Serialize(value, ClinicApi.Json)) };

    private sealed class Server : HttpMessageHandler
    {
        private ClinicSession session = null!;
        private readonly string bearer = new('d', 64);
        private string[] roles = [];
        private readonly HashSet<string> keys = [];
        public readonly List<string> Paths = [];
        public readonly string Token = new('a', 64);
        public int Confirmations, LastCount = 2;
        public int Writes => keys.Count;
        public bool Accept = true;
        public string Details = "";
        public JsonElement Body;
        public HttpResponseMessage? Error;
        public TaskCompletionSource? PendingReply;
        public readonly TaskCompletionSource Writing = new(TaskCreationOptions.RunContinuationsAsynchronously);

        public async Task<StockDesk> Open(params string[] roleCodes)
        {
            roles = roleCodes;
            session = new ClinicSession(new Uri("https://clinic.internal"), this);
            await session.SignInAsync("test", "synthetic-only", default);
            return new StockDesk(new ClinicApi(session), (_, description, _) =>
            {
                Confirmations++;
                Details = description;
                return Task.FromResult(Accept);
            });
        }

        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage req, CancellationToken ct)
        {
            var uri = req.RequestUri!;
            Need(uri.Scheme == "https" && uri.AbsolutePath.StartsWith("/api/v2/"), "secure session");
            var route = uri.AbsolutePath["/api/v2/".Length..];
            if (route == "login") return Reply(new { token = bearer });
            Need(req.Headers.Authorization?.Parameter == bearer, "bearer");
            if (route == "session") return Reply(new { id = 7, display_name = "Giả", roles, locked = false });
            Need(route.StartsWith("stock/"), "only stock endpoints");
            var path = route["stock/".Length..];
            Paths.Add(path + uri.Query);
            if (req.Method == HttpMethod.Get)
            {
                var lots = new[] { -1, 0, 90, 91 }.Select(n => Lot with
                    { DaysLeft = n, LotId = n + 5, ExpiresOn = Lot.ReceivedOn.AddDays(n) });
                return path switch
                {
                    "available" => Reply(new { items = new[] { Drug } }),
                    "lots" => Reply(new { items = lots }),
                    "alerts" => Reply(new { items = lots.Where(l => l.DaysLeft <= 90) }),
                    "ledger" => Reply(new { items = new[] { Entry }, next = 51 }),
                    "requests" => Reply(new { items = new[] { Pending }, next = 44 }),
                    _ => throw new Exception("unexpected read")
                };
            }
            Need(req.Method == HttpMethod.Post, "no silent edit");
            using var raw = JsonDocument.Parse(await req.Content!.ReadAsByteArrayAsync(ct));
            Body = raw.RootElement.Clone();
            if (path == "preview")
            {
                Need(!req.Headers.Contains("Idempotency-Key") && Body.GetProperty("quantity").GetInt64() == 17,
                    "nonmutating FEFO preview");
                return Reply(new { preview_token = Token, allocations = new[] {
                    new { lot_id = 6, lot_number = "GIẢ-A", expires_on = "2030-04-01", quantity = 15 },
                    new { lot_id = 7, lot_number = "GIẢ-B", expires_on = "2030-05-01", quantity = LastCount }
                } });
            }
            var key = req.Headers.GetValues("Idempotency-Key").Single();
            Need(key.Length == 32 && key.All(Uri.IsHexDigit) && keys.Add(key), "unique mutation key");
            Writing.TrySetResult();
            if (PendingReply is not null) await PendingReply.Task.WaitAsync(ct);
            return Error ?? Reply(new { document = path == "approve" ? Pending.Document : Body.GetProperty("document").GetString() });
        }
    }
}
