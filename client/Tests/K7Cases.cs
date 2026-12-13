using System.Net;
using System.Text;
using System.Text.Json;
using System.Xml.Linq;
using MinhDuc.Core;

internal static class K7Cases
{
    public static IEnumerable<(string Name, Func<Task> Run)> All()
    {
        yield return ("K7: sticky contextual allergy, header, two columns, three vital columns", Structure);
        yield return ("K7: dirty 30-second cadence, no overlap, edits during PATCH are retained", AutoSave);
        yield return ("K7: vital ranges and decimals, blanks absent, primary omitted on draft but required to finish", Validation);
        yield return ("K7: 409 freezes writes; failed reload preserves RAM; confirmed reload replaces with server data", Conflict);
        yield return ("K7: network retry, validation and 403 preserve local data", Failures);
        yield return ("K7: finish locks, reloads frozen data; correction requires reason and returns to read-only", Finish);
        yield return ("K7: uncertain finalization retries same body/key, confirmed finish stays locked after GET error", Uncertain);
        yield return ("K7: never create version zero for a completed, non-owner or missing visit", ReadSafety);
    }

    private static void Check(bool value, string check)
    {
        if (!value) throw new Exception(check);
    }

    private static Task Structure()
    {
        var xaml = XDocument.Load("client/Shell/Pages/ExamPage.xaml");
        XNamespace x = "http://schemas.microsoft.com/winfx/2006/xaml";
        XElement Named(string name) => xaml.Descendants().Single(node => (string?)node.Attribute(x + "Name") == name);
        int Columns(string name) => Named(name).Elements().Single(n => n.Name.LocalName == "Grid.ColumnDefinitions")
            .Elements().Count(n => n.Name.LocalName == "ColumnDefinition");
        Check(Columns("ExamColumns") == 2 && Columns("VitalGrid") == 3, "column counts");
        var banner = Named("AllergyBanner");
        Check(banner.Parent == Named("ExamScroll").Parent && banner.Parent == Named("ExamHeader").Parent &&
              Named("AllergyStatus").Ancestors().Contains(banner), "sticky sibling outside scrolling content");
        var code = File.ReadAllText("client/Shell/Pages/ExamPage.xaml.cs");
        Check(code.Contains("editor.TickAsync") && code.Contains("editor.HasUnsaved") &&
              code.Contains("editor.NeedsReload") && code.Contains("editor.CanEdit"), "editor wiring");
        return Task.CompletedTask;
    }

    private static async Task AutoSave()
    {
        using var test = new Harness();
        var editor = await test.Open();
        test.Clock.Step(60);
        await editor.TickAsync(default);
        Check(test.Patches == 0, "no clean save");
        editor.Set("clinical", "Thử");
        test.Clock.Step(29);
        await editor.TickAsync(default);
        Check(test.Patches == 0, "not at 29 seconds");
        test.Clock.Step(1);
        test.Delay = new(TaskCreationOptions.RunContinuationsAsynchronously);
        var first = editor.TickAsync(default);
        await test.Entered.Task.WaitAsync(TimeSpan.FromSeconds(3));
        Check(editor.Busy && editor.CanEdit && !editor.CanFinish, "draft in flight");
        editor.Set("clinical", "Sửa tiếp");
        test.Clock.Step(30);
        await editor.TickAsync(default);
        await editor.SaveAsync(default);
        Check(test.Patches == 1, "no overlapping save");
        test.Delay.SetResult();
        await first;
        Check(editor.Dirty && editor.Version == 1 && editor.Get("clinical") == "Sửa tiếp" &&
              editor.Status.Contains("07:02:00"), "latest input retained and previous acknowledgement timestamped");
        await editor.TickAsync(default);
        Check(!editor.Dirty && test.Patches == 2 && test.Body.GetProperty("version").GetInt64() == 1 &&
              test.Content.GetProperty("clinical").GetString() == "Sửa tiếp", "acknowledged next generation");
    }

    private static async Task Validation()
    {
        using var test = new Harness();
        var editor = await test.Open();
        editor.Set("pulse", " ");
        editor.Set("height_cm", "170.5");
        editor.Set("temperature_c", "36,5");
        editor.Set("weight_kg", "60,55");
        editor.Set("systolic", "90");
        editor.Set("diastolic", "90");
        editor.Set("spo2", "101");
        await editor.SaveAsync(default);
        Check(test.Patches == 0 && editor.Get("weight_kg") == "60,55" &&
              new[] { "weight_kg", "diastolic", "spo2" }.All(editor.Errors.ContainsKey), "inline validation");
        editor.Set("weight_kg", "60,5");
        editor.Set("diastolic", "70");
        editor.Set("spo2", "98");
        await editor.SaveAsync(default);
        Check(!test.Content.TryGetProperty("pulse", out _) && !test.Content.TryGetProperty("primary", out _) &&
              test.Content.GetProperty("temperature_c").GetDecimal() == 36.5m &&
              test.Content.GetProperty("height_cm").GetDecimal() == 170.5m, "omission and decimal wire values");
        await editor.FinishAsync(default);
        Check(editor.Errors.ContainsKey("primary") && test.Posts.Count == 0 && test.Patches == 1, "ICD required");
        editor.Set("pulse", "80.0");
        editor.Set("height_cm", "170,000");
        await editor.SaveAsync(default);
        Check(editor.Errors.Count == 2 && test.Patches == 1, "reject non-integer format and thousands");
    }

    private static async Task Conflict()
    {
        using var test = new Harness();
        var editor = await test.Open();
        editor.Set("clinical", "Cục bộ");
        test.Reject = (409, "STALE_VERSION", null);
        await editor.SaveAsync(default);
        test.Clock.Step(60);
        await editor.TickAsync(default);
        await editor.SaveAsync(default);
        await editor.FinishAsync(default);
        Check(editor.Conflict && editor.NeedsReload && !editor.CanEdit && test.Patches == 1, "conflict freezes writes");
        test.FailRead = true;
        await editor.LoadAsync(default);
        Check(editor.Conflict && editor.Dirty && editor.Get("clinical") == "Cục bộ", "failed reload keeps RAM");
        test.Version = 4;
        test.Content = JsonSerializer.SerializeToElement(new { clinical = "Từ máy chủ" });
        await editor.LoadAsync(default);
        Check(!editor.Conflict && !editor.Dirty && editor.Version == 4 && editor.Get("clinical") == "Từ máy chủ",
            "explicit reload installs server draft");
    }

    private static async Task Failures()
    {
        using var test = new Harness();
        var editor = await test.Open();
        editor.Set("primary", "TEST");
        test.DropWrite = true;
        await editor.SaveAsync(default);
        Check(editor.Dirty && editor.Get("primary") == "TEST" && editor.Version == 0 && editor.CanSave, "network failure");
        test.Reject = (400, "INVALID_FIELD", "primary");
        await editor.RetryAsync(default);
        Check(editor.Dirty && editor.Errors.ContainsKey("primary"), "server field error");
        editor.Set("primary", "TEST2");
        await editor.RetryAsync(default);
        Check(!editor.Dirty && editor.Version == 1, "confirmed retry");
        editor.Set("conclusion", "Cục bộ");
        test.Reject = (403, "khong_phai_chu_luot", null);
        await editor.SaveAsync(default);
        Check(editor.Dirty && editor.Status.Contains("không phải bác sĩ") && !editor.CanEdit, "owner denial");
    }

    private static async Task Finish()
    {
        using var test = new Harness();
        var editor = await test.Open();
        editor.Set("primary", "TEST");
        await editor.FinishAsync(default);
        Check(editor.Completed && !editor.CanEdit && !editor.CanSave && editor.CanCorrect && editor.Revision == 1 &&
              editor.Patient.FullName == "Tên đã chốt" && editor.Diagnoses.Single().Name == "Danh mục khi chốt" &&
              editor.Patient.Allergy?.State == "unknown", "locked server snapshot + live allergy");
        Check(test.Body.GetProperty("visit_version").GetInt64() == 3 && test.Body.GetProperty("version").GetInt64() == 1,
            "separate visit and draft versions");
        editor.Set("clinical", "Không được ghi");
        test.Clock.Step(60);
        await editor.TickAsync(default);
        Check(editor.Get("clinical") == "" && test.Patches == 1, "completed disables editing/autosave");
        editor.BeginCorrection();
        editor.Set("clinical", "Điều chỉnh");
        editor.Set("correction_reason", " \u200b ");
        await editor.CorrectAsync(default);
        Check(editor.Errors.ContainsKey("correction_reason") && test.Posts.Count == 1, "blocked blank reason");
        editor.Set("correction_reason", "Đính chính");
        test.Clock.Step(60);
        await editor.TickAsync(default);
        Check(test.Patches == 1, "no correction autosave");
        test.Reject = (422, "INVALID_FIELD", "reason");
        await editor.CorrectAsync(default);
        Check(editor.Get("clinical") == "Điều chỉnh" && editor.Errors.ContainsKey("correction_reason"), "422 retained");
        await editor.CorrectAsync(default);
        Check(editor.Completed && !editor.Correcting && editor.Revision == 2 && !editor.CanEdit &&
              test.Body.GetProperty("revision").GetInt64() == 1 && editor.Get("clinical") == "Điều chỉnh",
            "appended correction from revision one");
    }

    private static async Task Uncertain()
    {
        using var test = new Harness();
        var editor = await test.Open();
        editor.Set("primary", "TEST");
        await editor.SaveAsync(default);
        test.DropWrite = true;
        await editor.FinishAsync(default);
        Check(editor.PendingPost && editor.HasUnsaved && !editor.CanEdit, "ambiguous write freezes editor");
        test.MissingVisit = true;
        await editor.LoadAsync(default);
        Check(editor.PendingPost && editor.HasUnsaved && editor.NeedsReload && !editor.CanEdit,
            "failed GET does not invalidate pending POST key");
        test.MissingVisit = false;
        test.FailRead = true;
        await editor.RetryAsync(default);
        Check(test.Posts.Count == 2 && test.Posts[0] == test.Posts[1] && test.Posts[0].Key.Length == 32,
            "exact idempotent retry");
        Check(!editor.PendingPost && editor.Completed && editor.NeedsReload && !editor.CanEdit && !editor.CanCorrect,
            "never unlock after confirmed finish plus failed GET");
        await editor.LoadAsync(default);
        Check(editor.Completed && editor.CanCorrect && !editor.CanEdit, "refresh locked snapshot");
    }

    private static async Task ReadSafety()
    {
        using var test = new Harness { Owner = 5 };
        var editor = await test.Open(expectSuccess: false);
        Check(!editor.Loaded && !editor.CanSave && test.Patches == 0, "not owner");
        test.Owner = 4;
        test.MissingExam = true;
        test.Revision = 1;
        await editor.LoadAsync(default);
        Check(!editor.Loaded && !editor.CanEdit, "completed 404 is not a new draft");
        test.Revision = 0;
        test.MissingVisit = true;
        await editor.LoadAsync(default);
        Check(!editor.Loaded && !editor.CanEdit, "visit missing");
    }

    private sealed class FakeClock : TimeProvider
    {
        private long seconds;
        public override long TimestampFrequency => 1;
        public override long GetTimestamp() => seconds;
        public override DateTimeOffset GetUtcNow() => DateTimeOffset.UnixEpoch.AddSeconds(seconds);
        public void Step(int count) => seconds += count;
    }

    private sealed class Harness : HttpMessageHandler
    {
        private readonly string token = new('c', 64);
        private ClinicSession? session;
        public FakeClock Clock { get; } = new();
        public long Owner = 4;
        public int Version, Revision, Patches;
        public bool DropWrite, FailRead, MissingExam, MissingVisit;
        public (int Status, string Code, string? Field)? Reject;
        public TaskCompletionSource? Delay;
        public TaskCompletionSource Entered { get; } = new(TaskCreationOptions.RunContinuationsAsynchronously);
        public List<(string Key, string Body)> Posts { get; } = [];
        public JsonElement Body, Content;

        public async Task<ExamEditor> Open(bool expectSuccess = true)
        {
            session = new ClinicSession(new Uri("https://clinic.internal"), this);
            await session.SignInAsync("demo", "synthetic-only", default);
            var editor = new ExamEditor(new ClinicApi(session), 7, Clock);
            await editor.LoadAsync(default);
            Check(editor.Loaded == expectSuccess, "open exam");
            return editor;
        }

        protected override void Dispose(bool disposing)
        {
            var old = session;
            session = null;
            old?.Dispose();
            base.Dispose(disposing);
        }

        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage r, CancellationToken ct)
        {
            var path = r.RequestUri!.PathAndQuery;
            if (path == "/api/v2/login") return Reply(new { token });
            Check(r.Headers.Authorization?.Parameter == token, "session required");
            if (path == "/api/v2/session") return Reply(new { id = 4, display_name = "Bác sĩ thử", locked = false,
                roles = new[] { "doctor" } });
            if (r.Method == HttpMethod.Get)
            {
                if (FailRead) { FailRead = false; throw new HttpRequestException(); }
                if (path == "/api/v2/visits?id=7")
                    return MissingVisit ? Missing() : Reply(new { id = 7, patient_id = 9, version = 3, doctor_id = Owner,
                        service_date = "2026-12-13", status = Revision > 0 ? "completed" : "in_progress",
                        registered_at = "2026-12-13T00:00:00Z" });
                if (path == "/api/v2/patients?id=9") return Reply(new { id = 9, code = "BN9", full_name = "Tên hiện tại",
                    allergy = new { state = "unknown" } });
                Check(path == "/api/v2/exams?visit_id=7", "exam read contract");
                if (MissingExam || Version == 0 && Revision == 0) return Missing();
                return Reply(new { state = Revision > 0 ? "completed" : "draft", revision = Revision,
                    version = Revision == 0 ? Version : 0, doctor_id = Owner, data = new
                    {
                        patient = new { code = "BN9", full_name = "Tên đã chốt", service_date = "2026-12-13" },
                        diagnoses = new[] { new { code = "TEST", name = "Danh mục khi chốt" } }, content = Content
                    } });
            }
            var payload = await r.Content!.ReadAsStringAsync(ct);
            Body = JsonSerializer.Deserialize<JsonElement>(payload);
            if (r.Method == HttpMethod.Post) Posts.Add((r.Headers.GetValues("Idempotency-Key").Single(), payload));
            else Patches++;
            if (DropWrite) { DropWrite = false; throw new HttpRequestException(); }
            if (Reject is var (status, code, field)) { Reject = null; return Reply(new { code, field }, status); }
            if (r.Method == HttpMethod.Patch && path == "/api/v2/exams")
            {
                Entered.TrySetResult();
                if (Delay is not null) await Delay.Task.WaitAsync(ct);
                Content = Body.GetProperty("content");
                return Reply(new { version = ++Version });
            }
            Check(path is "/api/v2/exams/finish" or "/api/v2/exams/corrections", "finalization route");
            if (path.EndsWith("/corrections")) Content = Body.GetProperty("content");
            return Reply(new { revision = ++Revision });
        }

        private static HttpResponseMessage Missing() => Reply(new { code = "RECORD_NOT_FOUND" }, 404);
        private static HttpResponseMessage Reply(object payload, int status = 200) =>
            new((HttpStatusCode)status) { Content = new StringContent(JsonSerializer.Serialize(payload), Encoding.UTF8, "application/json") };
    }
}
