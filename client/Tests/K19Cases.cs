using System.Net;
using System.Text.Json;
using MinhDuc.Core;

// K19: synthetic identities, indicator, unit, values and bounds. No clinical reference data.
internal static class K19Cases
{
    public static IEnumerable<(string, Func<Task>)> All()
    {
        yield return ("K19: lab_tech and doctor enter; old lab, admin, manager and reception cannot", Roles);
        yield return ("K19: exact numeric input, no flag, no financial gate or local print rendering", Entry);
        yield return ("K19: text untouched; unknown reference warning never normal", TextResult);
        yield return ("K19: critical, low, high and missing references visible before approval", Flags);
        yield return ("K19: no self-approval even through another editor; no technician approval", Own);
        yield return ("K19: official remains until review; reason and both version guards", Adjust);
        yield return ("K19: one submission, default cancellation, stale and lost response never replay", Conflict);
        yield return ("K19: results, flags and history in WinUI, no Enter shortcut", Layout);
    }

    private static void Check(bool condition, string why)
    {
        if (!condition) throw new Exception(why);
    }

    private static async Task Reject<T>(Func<Task> action) where T : Exception
    {
        try { await action(); }
        catch (T) { return; }
        throw new Exception("Expected " + typeof(T).Name);
    }

    private static async Task Roles()
    {
        foreach (var role in AccountRules.Roles.Keys)
        {
            using var server = new Server();
            var desk = await server.Open(role);
            if (role is "lab_tech" or "doctor")
            {
                await server.Select(desk);
                Check(desk.CanEnter(desk.Selected!.Indicators.Single()), role);
                if (role == "lab_tech") await Reject<LabError>(() => desk.LoadAsync(true, null, default));
            }
            else await Reject<LabError>(() => desk.LoadAsync(false, null, default));
            Check(server.Writes == 0 && NavigationPolicy.CanPrint(Screen.Lab, [role]) == (role is "doctor" or "lab_tech"), role);
        }
    }

    private static async Task Entry()
    {
        foreach (var role in new[] { "lab_tech", "doctor" })
        {
            using var server = new Server();
            var desk = await server.Open(role);
            var item = await server.Select(desk);
            foreach (var value in new[] { "", " ", "9,100,423", "NaN", "--28", "9.999", ".00", "43.", "1e2", "1000000000000000000" })
                await Reject<LabError>(() => desk.EnterAsync(item, value, "", default));
            Check(server.Writes == 0, "local input rejection");
            await desk.EnterAsync(item, " 900001,20 ", "ignored", default);
            var body = server.Body;
            Check(server.Writes == 1 && server.Last == "lab/results" && body.EnumerateObject().Count() == 4 &&
                body.GetProperty("value").GetString() == "900001.20" && body.GetProperty("code").GetString() == "FAKE_A" &&
                body.GetProperty("unit").GetString() == "GIẢ-A" && body.GetProperty("order_id").GetInt64() == 3,
                "only order, indicator, unit and exact value");
        }
    }

    private static async Task TextResult()
    {
        using var server = new Server { Text = true };
        var desk = await server.Open("lab_tech");
        await desk.EnterAsync(await server.Select(desk), "GIẢ, không phải số", "", default);
        Check(server.Body.GetProperty("value").GetString() == "GIẢ, không phải số", "text preserved");
        server.Flag = "reference_missing";
        var item = await server.Select(desk);
        Check(item.Pending!.Description.Contains("Chưa có khoảng tham chiếu") && item.Pending.Reference is null, "missing");
        server.Flag = "not_valid";
        await Reject<JsonException>(() => server.Select(desk));
        Check(desk.Selected is null, "invalid reply clears old patient");
    }

    private static async Task Flags()
    {
        foreach (var flag in new[] { "normal", "low", "high", "critical", "reference_missing" })
        {
            using var server = new Server { Flag = flag };
            var desk = await server.Open("doctor");
            var item = await server.Select(desk, true);
            Check(desk.Orders.Single().PendingFlags.Single() == flag && desk.CanApprove(item), "review queue");
            await desk.ApproveAsync(item, default);
            Check(server.Details.Contains(LabVersion.FlagLabel(flag)) && server.Last == "lab/approve" &&
                server.Body.EnumerateObject().Count() == 3 && server.Body.GetProperty("version_id").GetInt64() == 35,
                "explicit approval, no client flag");
        }
    }

    private static async Task Own()
    {
        foreach (var (role, author, prior) in new[] { ("lab_tech", 2, false), ("doctor", 1, false), ("doctor", 2, true) })
        {
            using var server = new Server { Flag = "critical", EnteredBy = author, PriorAuthor = prior, Official = true };
            var desk = await server.Open(role);
            var item = await server.Select(desk);
            Check(!desk.CanApprove(item), "cannot review");
            await Reject<LabError>(() => desk.ApproveAsync(item, default));
            Check(server.Writes == 0 && server.Confirms == 0, "denied before confirm");
        }
    }

    private static async Task Adjust()
    {
        using var server = new Server { Official = true };
        var desk = await server.Open("doctor");
        var item = await server.Select(desk);
        await Reject<LabError>(() => desk.EnterAsync(item, "900000", "   ", default));
        await desk.EnterAsync(item, "900000", " GIẢ thử sửa ", default);
        Check(server.Body.GetProperty("expected_official_id").GetInt64() == 30 &&
            server.Body.GetProperty("expected_version_id").GetInt64() == 30 &&
            server.Body.GetProperty("reason").GetString() == "GIẢ thử sửa", "adjust existing official");
        server.Flag = "high";
        var updated = await server.Select(desk);
        Check(updated.Official!.Id == 30 && updated.Pending!.Id == 35 && updated.History.Length == 2 &&
            updated.Official.Name == "Tên cũ GIẢ" && updated.Official.Unit == "CŨ-GIẢ", "preserve official snapshot");
        await Reject<LabError>(() => desk.EnterAsync(item, "900000", "GIẢ", default));
        await desk.EnterAsync(updated, "900003", "", default);
        Check(server.Body.GetProperty("expected_version_id").GetInt64() == 35 &&
            server.Body.GetProperty("expected_official_id").GetInt64() == 30 && !server.Body.TryGetProperty("reason", out _),
            "editing pending version does not overwrite original reason");
    }

    private static async Task Conflict()
    {
        foreach (var error in new[] { 409, 503 })
        {
            using var server = new Server { Fail = error, Accept = false };
            var desk = await server.Open("doctor");
            var row = await server.Select(desk);
            Check(await desk.EnterAsync(row, "900009", "", default) is null && server.Writes == 0, "cancel");
            server.Block = new TaskCompletionSource<bool>();
            var first = desk.EnterAsync(row, "900009", "", default);
            await Reject<LabError>(() => desk.EnterAsync(row, "900009", "", default));
            server.Block.SetResult(true);
            if (error == 409) await Reject<ClinicProblem>(() => first);
            else await Reject<HttpRequestException>(() => first);
            await Reject<LabError>(() => desk.EnterAsync(row, "900009", "", default));
            Check(server.Writes == 1 && desk.NeedsReload, "no auto-resubmit");
        }
    }

    private static Task Layout()
    {
        var ui = File.ReadAllText("client/Shell/Pages/LabPage.cs");
        Check(ui.Contains("AccountConfirmation.ShowAsync") && ui.Contains("SuppressEnter(button)") &&
            ui.Contains("LabCriticalInk") && ui.Contains("LabCriticalFill") &&
            ui.Contains("FlagBadge(version.Flag)") && ui.Contains("order.PendingFlags") &&
            ui.Contains("item.History") && ui.Contains("desk.CanApprove(item)") &&
            !ui.Contains("ShellPrint") && !ui.Contains("PrintManager"), "safe result page");
        Check(File.ReadAllText("client/Shell/MainWindow.xaml.cs").Contains("new LabPage("), "reachable");
        return Task.CompletedTask;
    }

    private sealed class Server : HttpMessageHandler
    {
        private string role = "";
        public string? Flag;
        public bool Official, Text, PriorAuthor;
        public int EnteredBy = 2, Writes, Confirms, Fail;
        public string Last = "", Details = "";
        public bool Accept = true;
        public JsonElement Body;
        public TaskCompletionSource<bool>? Block;
        private readonly HashSet<string> keys = [];

        public async Task<LabDesk> Open(string role)
        {
            this.role = role;
            var session = new ClinicSession(new Uri("https://clinic.invalid"), this);
            await session.SignInAsync("synthetic", "synthetic-only", default);
            return new LabDesk(new ClinicApi(session), (_, text, _) =>
            {
                Confirms++;
                Details = text;
                return Block?.Task ?? Task.FromResult(Accept);
            });
        }

        public async Task<LabIndicator> Select(LabDesk desk, bool review = false)
        {
            await desk.LoadAsync(review, null, default);
            await desk.OpenAsync(desk.Orders.Single(), default);
            return desk.Selected!.Indicators.Single();
        }

        private static HttpResponseMessage Reply(object value, int status = 200) => new((HttpStatusCode)status)
            { Content = new StringContent(JsonSerializer.Serialize(value, ClinicApi.Json)) };

        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage req, CancellationToken ct)
        {
            Last = req.RequestUri!.PathAndQuery["/api/v2/".Length..];
            var token = new string('a', 64);
            if (Last == "login") return Reply(new { token });
            Check(req.RequestUri.Scheme == "https" && req.Headers.Authorization?.Parameter == token, "HTTPS session");
            if (Last == "session") return Reply(new { id = 1, display_name = "GIẢ", roles = new[] { role }, locked = false });
            if (req.Method == HttpMethod.Get)
            {
                if (Last == "lab/orders?queue=entry&limit=30" || role == "doctor" && Last == "lab/orders?queue=review&limit=30")
                    return Reply(new { items = new[] { new LabOrder(3, 9, "Giả", "0000001", "CLS GIẢ",
                        Flag is null ? 0 : 1, Flag is null ? [] : [Flag]) } });
                Check(Last == "lab/order?order_id=3", "selected order only");
                var range = new LabReference("810000", "820000", "800000", "830000");
                var official = Official ? new LabVersion(30, "Tên cũ GIẢ", "810000", "CŨ-GIẢ", "normal", null,
                    2, 100, 3, 110, range) : null;
                var pending = Flag is null ? null : new LabVersion(35, "Tên GIẢ", "900009", "GIẢ-A", Flag,
                    Official ? "Lý do GIẢ" : null, EnteredBy, 220, null, null, Flag == "reference_missing" ? null : range);
                var history = new List<LabVersion>();
                if (pending is not null) history.Add(pending);
                if (pending is not null && PriorAuthor) history.Add(pending with { Id = 34, EnteredBy = 1 });
                if (official is not null) history.Add(official);
                var item = new LabIndicator("FAKE_A", "Tên GIẢ", "GIẢ-A", Text ? "text" : "number",
                    Text ? null : 2, true, official, pending, history.ToArray());
                return Reply(new LabDetail(3, 9, "Giả", "0000001", "CLS GIẢ", [item]));
            }
            var key = req.Headers.GetValues("Idempotency-Key").Single();
            Check(req.Method == HttpMethod.Post && keys.Add(key) && key.Length == 32 && key.All(Uri.IsHexDigit), "key");
            Writes++;
            using var doc = JsonDocument.Parse(await req.Content!.ReadAsByteArrayAsync(ct));
            Body = doc.RootElement.Clone();
            if (Fail == 409) return Reply(new { code = "STALE_VERSION" }, 409);
            if (Fail == 503) throw new HttpRequestException();
            return Reply(new { id = 35 });
        }
    }
}
