using System.Net;
using System.Text;
using System.Text.Json;
using MinhDuc.Core;

// Only synthetic records. Exercise the same ClinicSession and JSON contracts as WinUI.
internal static class K25Cases
{
    public static IEnumerable<(string, Func<Task>)> All()
    {
        yield return ("K25: role union, reception exclusion, operation and treasury boundaries", Roles);
        yield return ("K25: company, package items, contract snapshot, transition and batch", Contracts);
        yield return ("K25: dates, Vietnamese, integer prices and checked aggregate bounds", Bounds);
        yield return ("K25: scoped paged POST, explicit row selection, member + visit identity", Members);
        yield return ("K25: exact CSV preview, row errors, invalidated or cross-batch import blocked", Roster);
        yield return ("K25: admission pinned to member; no automatic retry or unsafe confirmation", Admission);
        yield return ("K25: choose K3 match, cancel, confirm link then admit separately", Match);
        yield return ("K25: restricted, missing, stale or uncertain K3 match fails closed", MatchSafety);
        yield return ("K25: partial/full payments, bounded refunds, cancellations and stale balances", Money);
        yield return ("K25: K16 labels, aggregate scopes, inconsistent balances fail closed", Totals);
        yield return ("K25: K21 receipt A4 only and guarded F4 through posting id", Print);
        yield return ("K25: two scrollable panes, CSV size fence, links and safe submit wired", Structure);
    }

    private static void Check(bool value, string label)
    { if (!value) throw new Exception(label); }

    private static async Task Reject<T>(Func<Task> call) where T : Exception
    {
        try { await call(); }
        catch (T) { return; }
        throw new Exception("Expected " + typeof(T).Name);
    }

    private static readonly GroupCompany Company = new(11, 5, "GIA", "Doanh nghiệp GIẢ", true, null, null, null, null, null);
    private static readonly GroupPackage Package = new(12, 6, "MAU", "Gói GIẢ", true, new(125),
        [new("GIAX", "Hạng mục GIẢ", new(125))]);
    private static readonly GroupContract Contract = new(13, 1, 11, Company.Name, "GIA1", "2028-01-01",
        "2028-01-01", "2028-12-31", "draft", null, new(250), 12, 6, Package.Name, Package.Amount, Package.Items);
    private static readonly GroupBatch Batch = new(14, 13, "Đợt GIẢ", "2028-02-29", Company.Name, "GIA1", new(125));
    private static readonly GroupMember Person = new(15, "GIA01", "BN00000009", "Thành viên GIẢ", null, "pending", 9, null, 14);
    private static readonly GroupMember Seen = Person with { VisitId = 18, Status = "admitted" };
    private static readonly GroupScope Path = new(BatchId: 14);
    private static readonly GroupPosting Payment = new(23, 14, "pay", null, "cash", new(100), null, null, 9,
        "Thu ngân GIẢ", DateTimeOffset.UnixEpoch, new(100));
    private static readonly GroupBalance Balance = new(new(250), new(100), new(150), new(100), new(0), new(0), 3, 2, [Payment], null);

    private static async Task Roles()
    {
        foreach (string role in AccountRules.Roles.Keys)
        {
            var allowed = role is "ksk" or "cashier" or "manager";
            Check(NavigationPolicy.Allows(Screen.GroupExam, [role]) == allowed, role);
            Check(NavigationPolicy.CanPrint(Screen.GroupExam, [role]) == allowed, "print " + role);
        }
        using var mixed = new Server("manager", "reception", "cashier");
        var dual = await mixed.Open();
        Check(!dual.Finance && !dual.Adjust && dual.Operations, "no debt via role union");
        await Reject<GroupError>(() => dual.BalanceAsync(Path, null, default));
        using var ksk = new Server("ksk");
        await Reject<GroupError>(async () => await (await ksk.Open()).BalanceAsync(Path, null, default));
        using var cash = new Server("cashier");
        var desk = await cash.Open();
        await Reject<GroupError>(() => desk.SearchAsync<GroupMember>(Path, new(), 0, default));
        await Reject<GroupError>(() => desk.CompanyAsync(Company, default));
        Check(cash.Calls + ksk.Calls + mixed.Calls == 0, "no out-of-scope calls");
    }

    private static async Task Contracts()
    {
        using var server = new Server("ksk");
        var desk = await server.Open();
        await desk.CompanyAsync(Company, default);
        Check(server.At("action") == "company" && server.Id("version") == 5, "optimistic edit");
        await desk.PackageAsync(Package, "mau", Package.Name, true, Package.Items, default);
        Check(server.At("code") == "MAU" && server.Body.GetProperty("items")[0].GetProperty("price").GetInt64() == 125,
            "integer item prices");
        await desk.ContractAsync(Company, Package, "GIA1", "01/01/2028", "01/01/2028", "31/12/2028", "250", "", default);
        Check(server.Id("package_id") == 12 && server.Id("package_version") == 6 && server.Id("company_id") == 11 &&
            !server.Body.TryGetProperty("amount", out _), "version not a mutable price");
        await desk.TransitionAsync(Contract, "active", default);
        await Reject<GroupError>(() => desk.TransitionAsync(Contract, "closed", default));
        await desk.BatchAsync(Contract with { Status = "active" }, Batch.Name, "29/02/2028", default);
        Check(server.At("exam_date") == "2028-02-29" && server.Id("contract_id") == 13 &&
            server.Keys.Count == 5 && server.Prompts == 5, "dates and unique write keys");
    }

    private static async Task Bounds()
    {
        using var server = new Server("manager");
        var desk = await server.Open();
        foreach (string day in new[] { "", "01/01/0001", "31/12/1899", "31/11/2029" })
            await Reject<GroupError>(() => desk.BatchAsync(Contract with { Status = "active" }, Batch.Name, day, default));
        foreach (var value in new[] { "1.0", "-1", "0", "1e8", "9223372036854775808", new string('0', 5_000) })
            await Reject<GroupError>(() => Task.FromResult(GroupRules.Amount(value, "amount")));
        await Reject<GroupError>(() => desk.CompanyAsync(Company with { Name = new string('ễ', 181) }, default));
        await Reject<OverflowException>(() => desk.PackageAsync(Package, Package.Code, Package.Name, true,
            [new("A", "GIẢ", new(long.MaxValue)), new("B", "GIẢ", new(1))], default));
        await Reject<GroupError>(() => desk.PackageAsync(Package, Package.Code, Package.Name, true,
            [new("A", "GIẢ", new(1)), new("a", "GIẢ", new(1))], default));
        foreach (var code in new[] { "KSK_FIELD", "GROUP_FIELD", "GROUP_BODY_LIMIT", "GROUP_ROSTER_INVALID", "GROUP_AMOUNT" })
        {
            var problem = new ClinicProblem(422, new ApiProblem { Code = code, Message = "Kiểm tra dữ liệu GIẢ." });
            Check(GroupError.MessageFor(problem) == "Kiểm tra dữ liệu GIẢ.", "specific 422 feedback " + code);
        }
        Check(server.Calls == 0 && GroupRules.Amount("1.230", "amount").Dong == 1230, "invalid forms never posted");
    }

    private static async Task Members()
    {
        using var server = new Server("ksk");
        var desk = await server.Open();
        server.Reply = new { items = new[] { Seen }, next = 25 };
        var page = await desk.SearchAsync<GroupMember>(Path, new("GIẢ", "admitted", "29/02/2028", null), 0, default);
        Check(server.Id("batch_id") == 14 && server.At("from") == "2028-02-29" && page.Next == 25 && server.Calls == 1,
            "search does not open records");
        server.Reply = Seen;
        await desk.RecordAsync(page.Items.Single(), default);
        Check(server.At("action") == "record" && server.Id("member_id") == 15 && server.Id("visit_id") == 18 &&
            !server.Body.TryGetProperty("patient_code", out _), "BB-S1");
        server.Reply = Seen with { VisitId = 31 };
        await Reject<JsonException>(() => desk.RecordAsync(Seen, default));
        await Reject<GroupError>(() => desk.RecordAsync(Person, default));
    }

    private static async Task Roster()
    {
        using var server = new Server("ksk");
        var desk = await server.Open();
        foreach (var bad in new byte[][] { [], [0xff], new byte[GroupRules.MaxBytes + 1] })
            await Reject<GroupError>(() => desk.PreviewAsync(14, bad, default));
        Check(server.Calls == 0, "file bounds and strict UTF-8 before network");
        const string input = "\uFEFFmember_code,patient_code,full_name,birth_date\r\nGIA01,,Thành viên GIẢ,\r\n";
        var bytes = Encoding.UTF8.GetBytes(input);
        server.Reply = new GroupPreview(1, [], [new(2, "member_code", "Trùng mã")]);
        var invalid = await desk.PreviewAsync(14, bytes, default);
        Check(invalid.Errors[0].Row == 2 && !invalid.Valid, "row error");
        await Reject<GroupError>(() => desk.ImportAsync(Batch, invalid, default));
        server.Reply = new GroupPreview(1, [new("GIA01", null, "Thành viên GIẢ", null)], []);
        var ok = await desk.PreviewAsync(14, bytes, default);
        await Reject<GroupError>(() => desk.ImportAsync(Batch with { Id = 90 }, ok, default));
        server.Reply = new { id = 14, count = 1 };
        var saved = await desk.ImportAsync(Batch, ok, default);
        Check(saved?.Count == 1 && server.At("csv") == input && server.At("action") == "import", "exact bytes revalidated");
        await Reject<GroupError>(() => desk.ImportAsync(Batch, ok, default));
        Check(server.Keys.Count == 1, "only one committed preview");
    }

    private static async Task Admission()
    {
        using var server = new Server("ksk") { Confirm = false };
        var desk = await server.Open();
        Check(await desk.AdmitAsync(Person, default) is null && server.Calls == 0, "safe default");
        server.Confirm = true;
        server.Reply = new { id = 15, visit_id = 18, patient_id = 9, batch_id = 14 };
        var response = await desk.AdmitAsync(Person, default);
        Check(response?.VisitId == 18 && server.Id("member_id") == 15, "admit by member only");
        await Reject<GroupError>(() => desk.AdmitAsync(Seen, default));
        server.Fail = true;
        await Reject<HttpRequestException>(() => desk.AdmitAsync(Person, default));
        Check(server.Keys.Count == 2, "never automatically replay a lost response");
    }

    private static async Task Match()
    {
        using var server = new Server("ksk") { Confirm = false };
        var desk = await server.Open();
        var person = Person with { PatientId = null, PatientCode = null };
        server.Reply = new GroupCandidates([
            new(8, "BN00000008", person.FullName, "2000-01-01", "***111", true),
            new(9, "BN00000009", person.FullName, "1999-12-31", "***222", true)], false);
        var matches = await desk.CandidatesAsync(person, default);
        Check(server.At("action") == "patient_candidates" && server.Id("member_id") == person.Id &&
            server.Calls == 1 && server.Keys.Count == 0 && server.Prompts == 0, "query never links or admits");
        var choice = matches.Items[1];
        Check(choice.Label.Contains("***222") && choice.Label.Contains("31/12/1999") &&
            !choice.ToString().Contains(choice.FullName), "distinguish without PII in diagnostic output");
        await Reject<GroupError>(() => desk.AdmitAsync(person, default));
        await Reject<GroupError>(() => desk.LinkPatientAsync(person, null, default));
        Check(await desk.LinkPatientAsync(person, choice, default) is null && server.Prompts == 1 &&
            server.Keys.Count == 0 && server.Calls == 1, "cancel has no side effects");
        server.Confirm = true;
        server.Reply = new { id = 15, batch_id = 14, patient_id = 9, patient_code = "BN00000009" };
        var linked = await desk.LinkPatientAsync(person, choice, default);
        Check(linked?.PatientCode == Person.PatientCode && server.Id("member_id") == 15 &&
            server.At("action") == "link_patient" && server.Id("patient_id") == 9 &&
            server.Body.GetProperty("confirmed").GetBoolean() && server.Body.EnumerateObject().Count() == 4 &&
            server.Keys.Count == 1 && server.Calls == 2, "confirmed selection sends only identifiers; no auto admission");
        await Reject<GroupError>(() => desk.LinkPatientAsync(person, choice, default));
        server.Reply = new { id = 15, batch_id = 14, patient_id = 9, visit_id = 18 };
        var admitted = await desk.AdmitAsync(Person, default);
        Check(admitted?.VisitId == 18 && admitted.PatientId == 9 && server.At("action") == "admit" &&
            server.Keys.Count == 2 && server.Calls == 3, "separate admission linked to correct K3 record");
    }

    private static async Task MatchSafety()
    {
        var person = Person with { PatientId = null, PatientCode = null };
        var candidate = new GroupCandidate(9, "BN00000009", person.FullName, null, null, false);
        using var cashier = new Server("cashier");
        var other = await cashier.Open();
        await Reject<GroupError>(() => other.CandidatesAsync(person, default));
        await Reject<GroupError>(() => other.LinkPatientAsync(person, candidate, default));
        Check(cashier.Calls == 0, "no unauthorized query/write");
        using var server = new Server("manager") { Reply = new GroupCandidates([candidate], false) };
        var desk = await server.Open();
        await Reject<GroupError>(() => desk.CandidatesAsync(Person, default));
        var matches = await desk.CandidatesAsync(person, default);
        await Reject<GroupError>(() => desk.LinkPatientAsync(person, matches.Items.Single(), default));
        await Reject<GroupError>(() => desk.LinkPatientAsync(person, candidate with { Linkable = true }, default));
        await Reject<GroupError>(() => desk.AdmitAsync(person, default));
        server.Reply = new GroupCandidates([candidate with { Linkable = true }], false);
        var only = (await desk.CandidatesAsync(person, default)).Items.Single();
        await Reject<GroupError>(() => desk.LinkPatientAsync(person with { Id = 38 }, only, default));
        desk.Clear();
        await Reject<GroupError>(() => desk.LinkPatientAsync(person, only, default));
        server.Reply = new GroupCandidates([], true);
        await desk.CandidatesAsync(person, default);
        await Reject<GroupError>(() => desk.AdmitAsync(person, default));
        Check(server.Keys.Count == 0 && server.Prompts == 0, "no bypass or silent selection");
        server.Reply = new GroupCandidates([], false);
        await desk.CandidatesAsync(person, default);
        server.Reply = new { id = 15, batch_id = 14, patient_id = 78, visit_id = 19 };
        Check((await desk.AdmitAsync(person, default))?.PatientId == 78, "empty result permits normal registration");
        var changed = new ClinicProblem(409, new ApiProblem { Code = "GROUP_PATIENT_MATCH_REQUIRED" });
        Check(GroupError.MessageFor(changed).Contains("Đối chiếu lại hồ sơ K3"), "race directs operator to reload");
    }

    private static async Task Money()
    {
        foreach (var (kind, amount, method) in new[] { ("pay", 80, "cash"), ("pay", 150, "transfer"),
            ("refund", 30, "transfer"), ("cancel", 100, "cash") })
        {
            using var server = new Server("manager") { Reply = Balance };
            var desk = await server.Open();
            var balance = await desk.BalanceAsync(Path, null, default);
            var original = kind == "pay" ? null : balance.Items.Single();
            await Reject<GroupError>(() => desk.PostAsync(Batch, balance, original, kind, "151", method, "GIA", "GIẢ", default));
            if (kind == "pay") await Reject<BillingError>(() =>
                desk.PostAsync(Batch, balance, original, kind, "50", "transfer", "", "", default));
            else await Reject<GroupError>(() =>
                desk.PostAsync(Batch, balance, original, kind, amount.ToString(), method, "GIA", " ", default));
            server.Reply = new { id = 44, batch_id = 14, kind, amount, remaining = kind == "pay" ? 150 - amount : 150 + amount };
            await desk.PostAsync(Batch, balance, original, kind, amount.ToString(), method, "GIA", "GIẢ", default);
            Check(server.Keys.Count == 1 && server.Id("version") == 3 && server.Id("amount") == amount &&
                server.Body.TryGetProperty("transaction_code", out _) == (method == "transfer") &&
                server.Body.TryGetProperty("original_id", out _) == (kind != "pay") &&
                server.Body.TryGetProperty("method", out _) == (kind != "cancel"), "wire " + kind);
            await Reject<GroupError>(() => desk.PostAsync(Batch, balance, original, kind, "1", method, "GIA", "GIẢ", default));
        }
    }

    private static async Task Totals()
    {
        using var server = new Server("cashier") { Reply = Balance };
        var desk = await server.Open();
        await desk.BalanceAsync(new(CompanyId: 11), null, default);
        Check(server.Id("company_id") == 11, "company roll-up");
        await desk.BalanceAsync(new(ContractId: 13), null, default);
        Check(server.Id("contract_id") == 13, "contract roll-up");
        var report = await desk.BalanceAsync(Path, null, default);
        await Reject<GroupError>(() => desk.PostAsync(Batch, report, report.Items.Single(), "refund", "5", "cash", "", "GIẢ", default));
        server.Reply = Balance with { Remaining = new(151) };
        await Reject<GroupError>(() => desk.BalanceAsync(Path, null, default));
        Check(new SettlementEntry("ksk", 1, null, "payment", 5, "cash", DateTimeOffset.UnixEpoch,
            1, null, null, null, null).Describe().Contains("Khám đoàn"), "K16 record");
        foreach (var source in new[] { "ksk_payment", "ksk_refund" })
            Check(new TransferCheck(source, 1, "GIA", "GIA", 5, false, false, false, null, null)
                .Describe().Contains("khám đoàn"), "K16 transfer");
    }

    private static async Task Print()
    {
        using var server = new Server("cashier");
        _ = await server.Open();
        var api = new ClinicApi(server.Session!);
        await Reject<DocumentPrintError>(() => api.PreviewPrintAsync(PrintKind.KskReceipt, 23, default, PrintPaper.A5));
        using var preview = await api.PreviewPrintAsync(PrintKind.KskReceipt, 23, default);
        using var issued = await api.IssuePrintAsync(preview, default);
        Check(issued.Paper == PrintPaper.A4 && issued.Issued && !issued.Reprint && server.At("kind") == "ksk_receipt" &&
            server.Id("id") == 23 && server.At("paper") == "A4", "F4 server receipt");
    }

    private static Task Structure()
    {
        var page = File.ReadAllText("client/Shell/Pages/GroupExamPage.cs");
        var roster = File.ReadAllText("client/Shell/Pages/GroupExamPage.Roster.cs");
        var payment = File.ReadAllText("client/Shell/Pages/GroupExamPage.Finance.cs");
        var shell = File.ReadAllText("client/Shell/MainWindow.xaml.cs");
        Check(page.Contains("GroupError.MessageFor(p)") && roster.Contains("issue.Row") && roster.Contains("issue.Column") &&
            page.Contains("GridUnitType.Star") && page.Contains("ScrollBarVisibility.Auto") &&
            roster.Contains("desk.CandidatesAsync") && roster.Contains("desk.LinkPatientAsync") &&
            roster.Contains("!candidate.Linkable") && roster.Contains("Đối chiếu lại hồ sơ K3") &&
            page.Contains("AccountConfirmation.ShowAsync") && page.Contains("SuppressEnter(button)") &&
            shell.Contains("Screen.GroupExam => groupExamPage = new GroupExamPage") &&
            shell.Contains("groupExamPage?.Dispose()") && payment.Contains("PrintKind.KskReceipt, posting.Id") &&
            roster.IndexOf("size is 0 or > GroupRules.MaxBytes", StringComparison.Ordinal) <
            roster.IndexOf("reader.LoadAsync", StringComparison.Ordinal), "safe WinUI controls");
        return Task.CompletedTask;
    }

    internal sealed class Server(params string[] roles) : HttpMessageHandler
    {
        public int Calls, Prompts;
        public bool Confirm = true, Fail;
        public HttpStatusCode ReplyStatus = HttpStatusCode.OK;
        public string Summary = "";
        public object Reply = new { id = 1 };
        public JsonElement Body;
        public readonly HashSet<string> Keys = [];
        public ClinicSession? Session;

        public async Task<GroupExamDesk> Open()
        {
            Session = new ClinicSession(new Uri("https://clinic.invalid"), this);
            await Session.SignInAsync("demo", "synthetic-only", default);
            return new GroupExamDesk(new ClinicApi(Session), (_, summary, _) =>
            {
                Prompts++;
                Summary = summary;
                return Task.FromResult(Confirm);
            });
        }

        public string? At(string field) => Body.GetProperty(field).GetString();
        public long Id(string field) => Body.GetProperty(field).GetInt64();

        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken ct)
        {
            static HttpResponseMessage Json(object data) => new(HttpStatusCode.OK)
                { Content = new StringContent(JsonSerializer.Serialize(data, ClinicApi.Json), Encoding.UTF8, "application/json") };
            string url = request.RequestUri!.PathAndQuery;
            string token = new('c', 64);
            if (url == "/api/v2/login") return Json(new { token });
            Check(request.RequestUri.Scheme == "https" && request.Headers.Authorization?.Parameter == token, "authenticated TLS");
            if (url == "/api/v2/session") return Json(new { id = 1, display_name = "GIẢ", roles, locked = false });
            Calls++;
            if (request.Content is not null) Body = JsonSerializer.Deserialize<JsonElement>(await request.Content.ReadAsStringAsync(ct));
            if (url is "/api/v2/printing/preview?kind=ksk_receipt&id=23&paper=A4" or "/api/v2/printing/issue")
            {
                bool issued = request.Method == HttpMethod.Post;
                return Json(new { media_type = "application/pdf", data_base64 = "%PDF-GIA"u8.ToArray(),
                    print_count = issued ? 1 : 0, preview_version = new string('a', 64), issued, reprint = false, paper = "A4" });
            }
            Check(request.Method == HttpMethod.Post && url is "/api/v2/group-exam/query" or "/api/v2/group-exam/command",
                "no data in URLs");
            if (url.EndsWith("command", StringComparison.Ordinal))
                Check(Keys.Add(request.Headers.GetValues("Idempotency-Key").Single()), "unique key");
            else Check(!request.Headers.Contains("Idempotency-Key"), "read-only query");
            if (Fail) throw new HttpRequestException();
            var response = Json(Reply);
            response.StatusCode = ReplyStatus;
            return response;
        }
    }
}
