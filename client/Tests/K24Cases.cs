using System.Net;
using System.Text.Json;
using MinhDuc.Core;

// Synthetic-only medicines, policies and stock entries. No regulatory defaults.
internal static class K24Cases
{
    private static readonly ControlledDrug Drug = new("FAKE-K24", "Thuốc giả", "đv giả", null, null, 0, "ordinary");
    private static readonly ControlledDrug Pending = Drug with { Version = 1, GroupCode = "restricted", Status = "unconfigured" };
    private static readonly ControlledEntry Opening = new(2, Drug.DrugCode, 7, "LÔ-GIẢ", new(2035, 1, 2),
        "đv giả", 1, "opening", 0, 17, 17, 1, "Quản lý giả", DateTimeOffset.UnixEpoch,
        null, null, "Phân loại", "Thử nghiệm", null, null, null, null, null);

    public static IEnumerable<(string, Func<Task>)> All()
    {
        yield return ("K24: only manager / stockkeeper read; no write from stockkeeper or reception", Roles);
        yield return ("K24: ledger by lot and local period; source attribution, totals and missing reconciliation", Report);
        yield return ("K24: manager explicit unset without unit; Back, version, idempotency key and no replay", Classify);
        yield return ("K24: require valid group, unit, positive integer and reason; guarded update", Configure);
        yield return ("K24: stale ack and conflicts cannot be replayed, issue/sale warnings are distinct", Conflict);
        yield return ("K24: WinUI controls and K14 confirmation / adjustment path", Structure);
    }

    private static void Need(bool ok, string reason)
    {
        if (!ok) throw new Exception(reason);
    }

    private static async Task Reject(Func<Task> act, string field = "")
    {
        try { await act(); }
        catch (StockError e) when (e.Field == field) { return; }
        throw new Exception("Expected local stock rejection: " + field);
    }

    private static async Task Roles()
    {
        foreach (var role in new[] { "reception", "doctor", "admin", "pharmacy", "cashier", "stockkeeper" })
        {
            using var server = new Server();
            var desk = await server.Open(role);
            await Reject(() => desk.ConfigureControlledAsync(Drug, "restricted", "", "Giả", default));
            if (role != "stockkeeper")
            {
                await Reject(() => desk.ControlledCatalogAsync("", 0, default));
                await Reject(() => desk.ControlledBalancesAsync(Drug.DrugCode, 0, default));
                await Reject(() => desk.ControlledLedgerAsync(Drug.DrugCode, null, "", "", 0, default));
            }
            Need(server.Calls == 0 && server.Confirmations == 0, "denied locally");
        }
    }

    private static async Task Report()
    {
        using var server = new Server();
        var desk = await server.Open("stockkeeper");
        var catalog = await desk.ControlledCatalogAsync("  Giả  ", 25, default);
        Need(server.Body.GetProperty("q").GetString() == "Giả" && server.Body.GetProperty("offset").GetInt64() == 25 &&
            catalog.NextOffset == 27 && catalog.Items[0].Group.Contains("Chưa đánh dấu") &&
            catalog.Items[1].Limit == "Chưa cấu hình", "classifications and pagination");
        var balance = await desk.ControlledBalancesAsync(Drug.DrugCode, 0, default);
        Need(!server.Body.TryGetProperty("from", out _) && balance.Items[0].Summary.Contains("Khớp") &&
            balance.Items[1].Summary.Contains("thiếu") && !balance.Items[1].Matches, "missing not counted as zero");
        await Reject(() => desk.ControlledLedgerAsync(Drug.DrugCode, null, "01/01/0001", "", 0, default), "from");
        await Reject(() => desk.ControlledLedgerAsync(Drug.DrugCode, null, "01/02/2030", "31/01/2030", 0, default), "to");
        var journal = await desk.ControlledLedgerAsync(Drug.DrugCode, 7, "31/01/2030", "01/02/2030", 0, default);
        var row = journal.Items.First().Details;
        Need(new ControlledSummary("9223372036854775808", "17", "0", "4", "9223372036854775821").Valid &&
            !new ControlledSummary("0", "17", "0", "4", "17").Valid &&
            !new ControlledSummary("0", "17", "0", "4", "13.0").Valid, "exact integral reconciliation");
        Need(server.Body.GetProperty("from").GetString() == "2030-01-31" &&
            server.Body.GetProperty("to").GetString() == "2030-02-01" &&
            server.Body.GetProperty("lot_id").GetInt64() == 7 &&
            server.Body.GetProperty("drug_code").GetString() == Drug.DrugCode &&
            journal.Summary!.Details.Contains("17") && journal.Items.Last().Details.Contains("Tồn đầu") &&
            row.Contains("17 → 13") && row.Contains("Phiếu bán #3") && row.Contains("Đơn #5 v2") &&
            row.Contains("Quản lý giả") && row.Contains("PX-GIẢ") && server.Calls == 3, "ledger scope, quantities and trace");
    }

    private static async Task Classify()
    {
        using var server = new Server { Accept = false };
        var desk = await server.Open("manager");
        var first = Drug with { Unit = null };
        Task<bool> Save() => desk.ConfigureControlledAsync(first, "restricted", "", "  Phân loại giả  ", default);
        Need(!await Save() && server.Calls == 0 && !desk.NeedsReload && server.Details.Contains("Chưa cấu hình"), "cancel");
        server.Accept = true;
        Need(await Save() && desk.NeedsReload && server.Body.GetProperty("max_quantity").ValueKind == JsonValueKind.Null &&
            server.Body.GetProperty("version").GetInt64() == 0 &&
            server.Body.GetProperty("reason").GetString() == "Phân loại giả", "explicit null");
        await Reject(Save);
        Need(server.Calls == 1, "not submitted twice");
    }

    private static async Task Configure()
    {
        using var server = new Server();
        var desk = await server.Open("manager");
        Task<bool> Save(string n) => desk.ConfigureControlledAsync(Pending, "restricted", n, "Giả", default);
        await Reject(() => desk.ConfigureControlledAsync(Drug, "other", "", "Giả", default), "group_code");
        await Reject(() => desk.ConfigureControlledAsync(Drug with { Unit = null }, "restricted", "7", "Giả", default), "max_quantity");
        await Reject(() => desk.ConfigureControlledAsync(Drug, "restricted", "7", " ", default), "reason");
        foreach (var bad in new[] { "-1", "0", "7.5", "7,5", "9223372036854775808" })
            await Reject(() => Save(bad), "max_quantity");
        await Reject(() => Save(""));
        Need(server.Calls == 0 && server.Confirmations == 0, "invalid data never submitted");
        Need(await Save("7") && server.Body.GetProperty("max_quantity").GetInt64() == 7 &&
            server.Body.GetProperty("version").GetInt64() == 1 && server.Details.Contains("7 đv giả/chứng từ"), "limit display and wire");
    }

    private static async Task Conflict()
    {
        foreach (var stale in new[] { true, false })
        {
            using var server = new Server { Conflict = stale, WrongAck = !stale };
            var desk = await server.Open("manager");
            Task<bool> Save() => desk.ConfigureControlledAsync(Pending, "restricted", "7", "Giả", default);
            try { await Save(); throw new Exception("stale result accepted"); }
            catch (ClinicProblem ex) when (stale && ex.Status == 409) { }
            catch (JsonException) when (!stale) { }
            await Reject(Save);
            Need(desk.NeedsReload && server.Calls == 1, "no replay");
        }
        foreach (var (code, text) in new[] { ("CONTROLLED_UNCONFIGURED", "Chưa cấu hình"), ("CONTROLLED_LIMIT", "vượt giới hạn") })
        {
            var rejection = new ClinicProblem(409, new ApiProblem { Code = code });
            Need(StockRules.Explain(rejection).Message.Contains(text) && SaleRules.Explain(rejection).Message.Contains(text),
                "stock and sale block");
        }
    }

    private static Task Structure()
    {
        var page = File.ReadAllText("client/Shell/Pages/StockPage.cs");
        var ui = File.ReadAllText("client/Shell/Pages/StockPage.Controlled.cs");
        Need(page.Contains("if (desk.Detailed)") && page.Contains("Thuốc kiểm soát") &&
            page.Contains("AccountConfirmation.ShowAsync") && page.Contains("SuppressEnter(button)") &&
            ui.Contains("if (desk.Manager)") && ui.Contains("Submit(") && ui.Contains("Chưa cấu hình") &&
            ui.Contains("Đề nghị đảo dòng") && ui.Contains("ControlledBalancesAsync") && ui.Contains("ControlledLedgerAsync") &&
            ui.Contains("summary.Details") && !ui.Contains("NumberBox"), "restricted configuration, integer-only, safe Back");
        return Task.CompletedTask;
    }

    private sealed class Server : HttpMessageHandler
    {
        private string role = "";
        private readonly string bearer = new('a', 64);
        public bool Accept = true, Conflict, WrongAck;
        public int Calls, Confirmations;
        public string Details = "";
        public JsonElement Body;

        public async Task<StockDesk> Open(string asRole)
        {
            role = asRole;
            var session = new ClinicSession(new Uri("https://clinic.internal"), this);
            await session.SignInAsync("test", "synthetic-only", default);
            return new StockDesk(new ClinicApi(session), (_, details, _) =>
            {
                Confirmations++;
                Details = details;
                return Task.FromResult(Accept);
            });
        }

        private static HttpResponseMessage Reply(object value, int status = 200) =>
            new((HttpStatusCode)status) { Content = new StringContent(JsonSerializer.Serialize(value, ClinicApi.Json)) };

        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken ct)
        {
            var path = request.RequestUri!.AbsolutePath;
            if (path == "/api/v2/login") return Reply(new { token = bearer });
            Need(request.RequestUri.Scheme == "https" && request.Headers.Authorization?.Parameter == bearer, "session");
            if (path == "/api/v2/session") return Reply(new { id = 1, display_name = "Giả", roles = new[] { role }, locked = false });
            Calls++;
            Need(request.Method == HttpMethod.Post, "POST");
            using var json = JsonDocument.Parse(await request.Content!.ReadAsByteArrayAsync(ct));
            Body = json.RootElement.Clone();
            if (path == "/api/v2/controlled-stock/policy")
            {
                Need(request.Headers.GetValues("Idempotency-Key").Single().Length == 32 && Confirmations > 0, "key after confirmation");
                if (Conflict) return Reply(new { code = "STOCK_STALE" }, 409);
                var cap = Body.GetProperty("max_quantity");
                return Reply(new { drug_code = Drug.DrugCode, group_code = Body.GetProperty("group_code"), max_quantity = cap,
                    version = Body.GetProperty("version").GetInt64() + (WrongAck ? 0 : 1),
                    status = cap.ValueKind == JsonValueKind.Null ? "unconfigured" : "configured" });
            }
            Need(path == "/api/v2/controlled-stock/query" && !request.Headers.Contains("Idempotency-Key"), "read-only query");
            return Body.GetProperty("action").GetString() switch
            {
                "catalog" => Reply(new { items = new[] { Drug, Pending }, next_offset = 27 }),
                "balance" => Reply(new { items = new[] {
                    new ControlledBalance(7, Opening.LotNumber, Opening.ExpiresOn, "đv giả", 13, 13, true),
                    new ControlledBalance(8, "LÔ-GIẢ-2", Opening.ExpiresOn, "đv giả", 0, null, false) } }),
                "ledger" => Reply(new { items = new[] {
                    Opening with { Id = 3, PriorBalance = 17, Delta = -4, Balance = 13, Document = "PX-GIẢ", DocumentId = 3,
                        Kind = "issue", SaleId = 3, PrescriptionId = 5, PrescriptionVersion = 2 }, Opening },
                    summary = new ControlledSummary("0", "17", "0", "4", "13") }),
                _ => throw new Exception("unknown query")
            };
        }
    }
}
