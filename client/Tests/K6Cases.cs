using System.Net;
using System.Text.Json;
using MinhDuc.Core;

internal static class K6Cases
{
    public static IEnumerable<(string Name, Func<Task> Run)> All()
    {
        yield return ("K6 manager read does not widen actions; start and cancel/transfer matrix", Sync(Policy));
        yield return ("K6 three visible accessible allergy labels and clinical-only lookup", Sync(Allergy));
        yield return ("K6 reception search/create/register/enqueue retries reuse the exact operation key", Reception);
        yield return ("K6 possible duplicate never confirms automatically; explicit confirmation reuses key", Duplication);
        yield return ("K6 resumes an existing registered visit after ACTIVE_VISIT", Resume);
        yield return ("K6 queue validates reason locally, sends start without reason and handles 403/422", Queue);
    }

    private static Func<Task> Sync(Action action) => () => { action(); return Task.CompletedTask; };
    private static void Check(bool ok, string reason) { if (!ok) throw new Exception(reason); }
    private static Identity User(string role) => new(4, "Mẫu", [role]);
    private static Visit Row(string status, long? doctor = null) => new(8, 7, 4, "2026-12-13", status,
        6, doctor, "BN00000007", "Người giả lập", false);
    private static Patient TestPatient() => new(7, "BN00000007", "Người giả lập", null, null, null, null);

    private static void Policy()
    {
        var manager = User("manager");
        var doctor = User("doctor");
        var waiting = Row("waiting");
        Check(NavigationPolicy.Allows(Screen.Queue, manager.Roles), "manager queue");
        Check(!NavigationPolicy.Allows(Screen.Reception, manager.Roles), "no reception grant");
        foreach (var (who, row, actions) in new (Identity, Visit, QueueAction[])[]
        {
            (manager, waiting, [QueueAction.Cancel, QueueAction.Transfer]),
            (manager, Row("in_progress", 3), [QueueAction.Cancel, QueueAction.Transfer]),
            (manager, Row("completed", 3), []),
            (User("reception"), waiting, [QueueAction.Cancel]),
            (User("reception"), Row("in_progress", 4), []),
            (User("nurse"), waiting, []),
            (doctor, waiting, [QueueAction.Start]),
            (doctor, Row("waiting", 3), []),
            (doctor, Row("waiting", 4), [QueueAction.Start, QueueAction.Cancel, QueueAction.Transfer]),
            (doctor, Row("in_progress", 4), [QueueAction.Cancel, QueueAction.Transfer]),
            (doctor, Row("in_progress", 3), []),
            (doctor, Row("completed", 4), [])
        })
            Check(Enum.GetValues<QueueAction>().Where(a => ClinicRules.Allows(who, row, a)).SequenceEqual(actions),
                who.Roles.First() + " " + row.Status);
    }

    private static void Allergy()
    {
        Check(ClinicRules.AllergyLabel("present").Text == "Có dị ứng" &&
            ClinicRules.AllergyLabel("none").Text == "Không ghi nhận" &&
            ClinicRules.AllergyLabel("unknown").Text == "Chưa xác minh", "three Dots states");
        Check(ClinicRules.CanReadAllergy(User("doctor")) && ClinicRules.CanReadAllergy(User("nurse")) &&
            !ClinicRules.CanReadAllergy(User("manager")) && !ClinicRules.CanReadAllergy(User("reception")), "existing disclosure");
        var chip = File.ReadAllText("client/Shell/Pages/AllergyChip.cs");
        Check(chip.Contains("Text = text") && chip.Contains("AutomationProperties.SetName"), "text plus screen reader name");
    }

    private static async Task Reception()
    {
        using var transport = new TestApi("reception");
        using var session = await SignIn(transport);
        var api = new ClinicApi(session);
        var flow = new ReceptionWorkflow(api);
        var patient = await api.SearchAsync("Người mẫu", null, default);
        Check(patient.Items.Length == 0, "search reply");
        Check(ClinicRules.Validate(new("Mẫu", "2027-01-01", null), new(2026, 12, 13)) is not null, "future DOB");
        Check(ClinicRules.Validate(new("Mẫu", null, "1a234567"), new(2026, 12, 13)) is not null, "invalid phone");
        var input = new PatientInput("Người giả lập", "2001-01-02", "+84 90 123 4567");
        transport.FailNext = "/api/v2/patients";
        try { await flow.CreateAsync(input, default); throw new Exception("expected timeout"); }
        catch (HttpRequestException) { Check(flow.Creating, "retain pending creation"); }
        var created = await flow.CreateAsync(input, default);
        transport.FailNext = "/api/v2/queue";
        try { await flow.AdmitAsync(created, default); throw new Exception("expected timeout"); }
        catch (HttpRequestException) { Check(flow.Admitting, "retain pending queue"); }
        var result = await flow.AdmitAsync(created, default);
        Check(result.Visit.Status == "waiting" && !result.AlreadyQueued && !flow.Admitting, "queue complete");
        var calls = transport.Calls;
        Check(calls.Select(x => x.Route).SequenceEqual(new[] { "/api/v2/patients/search", "/api/v2/patients",
            "/api/v2/patients", "/api/v2/visits", "/api/v2/queue", "/api/v2/queue" }), "all HTTP stages");
        Check(calls[0].Key is null && calls[0].Body.Contains("\"q\""), "search payload");
        Check(calls[1] == calls[2] && calls[4] == calls[5] && calls[4].Body.Contains("\"version\":4"), "exact retries");
        string?[] keys = [calls[1].Key, calls[3].Key, calls[4].Key];
        Check(keys.All(k => k?.Length == 32 && k.All(Uri.IsHexDigit)) && keys.Distinct().Count() == 3,
            "distinct per-operation keys");
    }

    private static async Task Duplication()
    {
        using var transport = new TestApi("reception") { Duplicate = true };
        using var session = await SignIn(transport);
        var flow = new ReceptionWorkflow(new ClinicApi(session));
        var input = new PatientInput("Người giả lập", "2001-01-02", null);
        try { await flow.CreateAsync(input, default); throw new Exception("expected duplicate"); }
        catch (ClinicProblem problem)
        {
            Check(problem.Problem?.Candidates?.Length == 1 && transport.Calls.Count == 1 &&
                !transport.Calls[0].Body.Contains("confirm_duplicates"), "no automatic confirmation");
            flow.ConfirmDuplicate(problem.Problem!.ConfirmationToken!);
        }
        var created = await flow.CreateAsync(input, default);
        Check(created.Id == 7 && transport.Calls[0].Key == transport.Calls[1].Key &&
            transport.Calls[1].Body.Contains("\"confirm_duplicates\":\"mock-confirmation\""), "explicit confirm");
    }

    private static async Task Resume()
    {
        using var transport = new TestApi("reception") { Active = true };
        using var session = await SignIn(transport);
        var flow = new ReceptionWorkflow(new ClinicApi(session));
        var received = await flow.AdmitAsync(TestPatient(), default);
        Check(received.Visit.Status == "waiting" && !received.AlreadyQueued &&
            transport.Calls.Select(i => i.Route).SequenceEqual(new[] { "/api/v2/visits", "/api/v2/queue" }),
            "resume without another registration");
    }

    private static async Task Queue()
    {
        using var transport = new TestApi("doctor");
        using var session = await SignIn(transport);
        var api = new ClinicApi(session);
        foreach (var action in new[] { QueueAction.Cancel, QueueAction.Transfer })
        foreach (var bad in new string?[] { null, "", " \t\u200b" })
        {
            try { await api.ChangeAsync(Row("in_progress", 4), action, bad, 9, default); throw new Exception("expected validation"); }
            catch (ClinicProblem problem) { Check(problem.Status == 422 && transport.Calls.Count == 0, "blocked before HTTP"); }
        }
        await api.ChangeAsync(Row("waiting"), QueueAction.Start, null, null, default);
        Check(transport.Calls[0].Method == "PATCH" && transport.Calls[0].Route == "/api/v2/queue" &&
            !transport.Calls[0].Body.Contains("reason"), "start without reason");
        transport.RejectNext = HttpStatusCode.Forbidden;
        try { await api.ChangeAsync(Row("in_progress", 4), QueueAction.Cancel, "Lý do giả", null, default); throw new Exception("expected 403"); }
        catch (ClinicProblem problem) { Check(problem.Problem?.Code == "khong_phai_chu_luot" &&
            problem.UserMessage.Contains("không phải bác sĩ phụ trách"), "not-owner message"); }
        transport.RejectNext = HttpStatusCode.UnprocessableEntity;
        try { await api.ChangeAsync(Row("in_progress", 4), QueueAction.Transfer, "Lý do giả", 9, default); throw new Exception("expected 422"); }
        catch (ClinicProblem problem) { Check(problem.Status == 422 && problem.UserMessage.Contains("lý do"), "422 message"); }
        Check(transport.Calls[1].Route == "/api/v2/visits" && transport.Calls[2].Route == "/api/v2/visits/transfer",
            "change endpoints");
    }

    private static async Task<ClinicSession> SignIn(TestApi transport)
    {
        var session = new ClinicSession(new Uri("https://clinic.internal"), transport);
        try { await session.SignInAsync("demo", "synthetic-only", default); return session; }
        catch { session.Dispose(); throw; }
    }

    private sealed class TestApi(string role) : HttpMessageHandler
    {
        private static readonly string MockToken = new('f', 64);
        private const string Registered = """{"id":8,"patient_id":7,"version":4,"service_date":"2026-12-13","status":"registered"}""";
        private const string Waiting = """{"id":8,"patient_id":7,"version":5,"service_date":"2026-12-13","status":"waiting","queue_number":6}""";
        public List<(string Method, string Route, string Body, string? Key)> Calls { get; } = [];
        public string? FailNext { get; set; }
        public HttpStatusCode? RejectNext { get; set; }
        public bool Duplicate { get; set; }
        public bool Active { get; set; }

        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage r, CancellationToken cancellationToken)
        {
            var path = r.RequestUri!.AbsolutePath;
            Check(r.RequestUri.Scheme == "https", "transport");
            if (path == "/api/v2/login") return Response(JsonSerializer.Serialize(new { token = MockToken }));
            Check(r.Headers.Authorization?.Parameter == MockToken, "bearer");
            if (path == "/api/v2/session") return Response(JsonSerializer.Serialize(new { id = 4,
                display_name = "Mẫu", locked = false, roles = new[] { role } }));
            var body = r.Content is null ? "" : await r.Content.ReadAsStringAsync(cancellationToken);
            Calls.Add((r.Method.Method, path, body, r.Headers.TryGetValues("Idempotency-Key", out var key) ? key.Single() : null));
            if (FailNext == path) { FailNext = null; throw new HttpRequestException(); }
            if (RejectNext is HttpStatusCode status)
            {
                RejectNext = null;
                return Response(status == HttpStatusCode.Forbidden ? """{"code":"khong_phai_chu_luot"}""" : """{"code":"INVALID_FIELD","field":"reason"}""", status);
            }
            if (path == "/api/v2/patients" && Duplicate && !body.Contains("confirm_duplicates"))
                return Response("""{"code":"DUPLICATE_PATIENT","confirmation_token":"mock-confirmation","candidates":[{"code":"BN00000003","full_name":"Mẫu","reasons":["name_birth_date"]}]}""",
                    HttpStatusCode.Conflict);
            if (path == "/api/v2/visits" && Active)
                return Response("""{"code":"ACTIVE_VISIT","active_visit":""" + Registered + "}", HttpStatusCode.Conflict);
            return path switch
            {
                "/api/v2/patients/search" => Response("""{"items":[],"next":null}"""),
                "/api/v2/patients" => Response("""{"id":7,"code":"BN00000007","version":1}"""),
                "/api/v2/visits" => Response(Registered),
                "/api/v2/queue" => Response(Waiting),
                _ => throw new Exception("unexpected endpoint")
            };
        }

        private static HttpResponseMessage Response(string json, HttpStatusCode code = HttpStatusCode.OK) =>
            new(code) { Content = new StringContent(json, System.Text.Encoding.UTF8, "application/json") };
    }
}
