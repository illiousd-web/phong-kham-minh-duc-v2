using System.Net;
using System.Text.Json;
using MinhDuc.Core;

internal static class K22Cases
{
    public static IEnumerable<(string Name, Func<Task> Run)> All()
    {
        yield return ("K22: Vietnamese day, quick dates across month/year/leap, preserve entered time", Calendar);
        yield return ("K22: Vietnamese limits before NFC, escaped JSON and no silent clipping", TextLimits);
        yield return ("K22: reject invalid dates before UTC conversion, quick date arithmetic and HTTP", DateLimits);
        yield return ("K22: invalid legacy appointments stay readable but cannot be changed or printed", LegacyDates);
        yield return ("K22: only reception/manager navigate, print and call appointment API", Roles);
        yield return ("K22: bounded searches in POST body, detail and malformed replies", Reads);
        yield return ("K22: appointment writes bind patient/visit/version and never retry automatically", Writes);
        yield return ("K22: fixed A4 appointment preview, native issue, server reprint", Printing);
        yield return ("K22: WinUI launch from patient/visit, draft quick choices and explicit cancellation", Layout);
    }

    private static void Check(bool value, string name)
    { if (!value) throw new Exception(name); }

    private static async Task Reject<T>(Func<Task> call) where T : Exception
    {
        try { await call(); }
        catch (T) { return; }
        throw new Exception("Expected " + typeof(T).Name);
    }

    private static Task Calendar()
    {
        var now = new DateTimeOffset(2026, 12, 31, 17, 15, 0, TimeSpan.Zero);
        var visit = new DateOnly(2028, 2, 22);
        Check(AppointmentRules.LocalDate(now) == new DateOnly(2027, 1, 1), "17:00 UTC enters next local day");
        Check(AppointmentRules.QuickDate(null, now, 7) == new DateOnly(2027, 1, 8), "independent appointment from VN today");
        Check(AppointmentRules.QuickDate(visit, now, 7) == new DateOnly(2028, 2, 29), "leap day");
        Check(AppointmentRules.QuickDate(visit, now, 14) == new DateOnly(2028, 3, 7), "leap month rollover");
        Check(AppointmentRules.QuickDate(new DateOnly(2026, 12, 12), now, 30) == new DateOnly(2027, 1, 11), "year rollover");
        var time = new TimeOnly(8, 43);
        var instant = AppointmentRules.At(AppointmentRules.QuickDate(visit, now, 7), time);
        Check(instant is DateTimeOffset when && when.Offset == TimeSpan.FromHours(7) && when.UtcDateTime.Hour == 1 &&
            when.Minute == time.Minute && AppointmentRules.WhenText(when) == "29/02/2028 08:43 (giờ Việt Nam)",
            "quick changing only the date does not change chosen time");
        Check(!AppointmentRules.TryDate("29/02/2027", out _) && !AppointmentRules.TryTime("24:00", out _) &&
            AppointmentRules.TryDate("29/02/2028", out var leap) && leap.Month == 2 &&
            AppointmentRules.TryTime("08:43", out var clock) && clock == time, "strict editable date and time");
        return Task.CompletedTask;
    }

    private static async Task TextLimits()
    {
        using var fake = new AppointmentServer();
        using var session = await Open(fake);
        var api = new ClinicApi(session);
        var time = new DateTimeOffset(2099, 12, 12, 8, 30, 0, TimeSpan.FromHours(7));
        // Synthetic: precomposed Vietnamese, combining marks and surrogate pairs.
        foreach (var suffix in new[] { "ắ", "a\u0306\u0301", "🗓" })
        {
            string Sample(int size) => new string('ể', size - suffix.EnumerateRunes().Count()) + suffix;
            foreach (int delta in new[] { -1, 0 })
            {
                fake.Status = "scheduled";
                var reason = Sample(500 + delta);
                var prep = Sample(1000 + delta);
                var row = await api.CreateAppointmentAsync(42, 7, time, reason, prep, default);
                var sent = fake.Requests[^1].Body;
                Check(fake.WireBytes > 8192 && sent.GetProperty("reason").GetString() == reason &&
                    sent.GetProperty("preparation").GetString() == prep, "escaped JSON before and at limits");
                await api.CancelAppointmentAsync(row, reason, default);
                Check(fake.Requests[^1].Body.GetProperty("reason").GetString() == reason, "exact cancel reason");
                await api.SearchAppointmentPatientsAsync(Sample(120 + delta), null, default);
            }
            fake.Status = "scheduled";
            var current = await api.AppointmentAsync(91, default);
            var before = fake.Requests.Count;
            await Reject<ArgumentException>(() => api.CreateAppointmentAsync(42, 7, time, Sample(501), "", default));
            await Reject<ArgumentException>(() => api.CreateAppointmentAsync(42, 7, time, "GIẢ", Sample(1001), default));
            await Reject<ArgumentException>(() => api.CancelAppointmentAsync(current, Sample(501), default));
            await Reject<ArgumentException>(() => api.SearchAppointmentPatientsAsync(Sample(121), null, default));
            Check(fake.Requests.Count == before, "over-limit scalar counts do not send");
        }
        Check(!AppointmentRules.ValidReason("\u200b") && !AppointmentRules.ValidReason("GIẢ\n") &&
            !AppointmentRules.ValidPreparation("GIẢ\t") && !AppointmentRules.ValidQuery("\ud800") &&
            !new ClinicProblem(413, null).UserMessage.Contains("413"), "reject controls, invalid UTF-16 and hide raw HTTP");
    }

    private static async Task DateLimits()
    {
        foreach (var text in new[] { "01/01/0001", "31/12/1600", "", null, "01/01/21000" })
            Check(!AppointmentRules.TryDate(text, out _), "invalid civil date");
        Check(!AppointmentRules.TryTime(null, out _) && !AppointmentRules.TryVisitDate("0001-01-01", out _) &&
            !AppointmentRules.TryVisitDate(null, out _) && !AppointmentRules.ValidRange(default, default), "no implicit min");
        Check(AppointmentRules.At(DateOnly.MinValue, new TimeOnly(0, 1)) is null &&
            AppointmentRules.At(null, default) is null && AppointmentRules.At(default(DateOnly), new TimeOnly(7, 0)) is null &&
            AppointmentRules.InVietnam(default(DateTimeOffset)) is null && AppointmentRules.InVietnam(null) is null &&
            AppointmentRules.InVietnam(DateTimeOffset.MaxValue) is null, "no UTC underflow or Vietnam overflow");
        var first = new DateOnly(1601, 1, 1);
        var last = DateOnly.MaxValue;
        Check(AppointmentRules.TryDate("01/01/1601", out var from) && from == first &&
            AppointmentRules.TryDate("31/12/9999", out var to) && to == last &&
            AppointmentRules.LocalDate(AppointmentRules.At(first, TimeOnly.MinValue)) == first &&
            AppointmentRules.LocalDate(AppointmentRules.At(last, new TimeOnly(23, 59))) == last,
            "accept both ends in Vietnam, not UTC");
        foreach (var days in new[] { 7, 14, 30 })
        {
            Check(AppointmentRules.QuickDate(DateOnly.MinValue, DateTimeOffset.UtcNow, days) is null &&
                AppointmentRules.QuickDate(null, null, days) is null &&
                AppointmentRules.QuickDate(null, DateTimeOffset.MaxValue, days) is null &&
                AppointmentRules.QuickDate(last.AddDays(1 - days), null, days) is null &&
                AppointmentRules.QuickDate(last.AddDays(-days), null, days) == last &&
                AppointmentRules.QuickDate(first, null, days) == first.AddDays(days), "bounded quick date");
        }
        using var fake = new AppointmentServer();
        using var session = await Open(fake);
        var api = new ClinicApi(session);
        var row = await api.AppointmentAsync(91, default);
        await Reject<ArgumentException>(() => api.SearchAppointmentsAsync(default, default, "", null, 0, default));
        foreach (var bad in new[] { DateTimeOffset.MinValue, DateTimeOffset.MaxValue })
        {
            await Reject<ArgumentException>(() => api.CreateAppointmentAsync(42, 7, bad, "GIẢ", "", default));
            await Reject<ArgumentException>(() => api.RescheduleAppointmentAsync(row, bad, default));
        }
        Check(fake.Requests.Count == 1, "no writes or search using invalid day");
    }

    private static async Task LegacyDates()
    {
        using var fake = new AppointmentServer();
        using var session = await Open(fake);
        var api = new ClinicApi(session);
        var today = new DateOnly(2099, 12, 12);
        var valid = fake.ScheduledAt;
        foreach (var invalid in new[] { null, "0001-01-01T00:00:00Z", "0001-01-01T00:00:00+07:00",
            "9999-12-31T17:00:00Z", "2099-12-12T08:30:00", "bad" })
        {
            fake.ScheduledAt = invalid;
            var row = (await api.SearchAppointmentsAsync(today, today, "", null, 0, default)).Items.Single();
            var detail = await api.AppointmentAsync(91, default);
            Check(AppointmentRules.WhenText(row.ScheduledAt) == AppointmentRules.InvalidDate &&
                AppointmentRules.DateProblem(detail) == AppointmentRules.InvalidDate, "bad row visible, marked invalid");
            var before = fake.Requests.Count;
            await Reject<ArgumentException>(() => api.ChangeAppointmentStatusAsync(row, "arrived", default));
            await Reject<ArgumentException>(() => api.RescheduleAppointmentAsync(detail, DateTimeOffset.UtcNow.AddDays(1), default));
            await Reject<ArgumentException>(() => api.CancelAppointmentAsync(detail, "GIẢ", default));
            Check(fake.Requests.Count == before, "malformed date is read-only");
        }
        fake.ScheduledAt = valid;
        foreach (var invalid in new[] { null, "0001-01-01", "1600-12-31" })
        {
            fake.VisitDate = invalid;
            var row = await api.AppointmentAsync(91, default);
            Check(AppointmentRules.DateProblem(row)?.Contains("lượt khám nguồn") == true, "no fallback for linked bad day");
        }
        fake.VisitDate = "1601-01-01";
        Check(AppointmentRules.DateProblem(await api.AppointmentAsync(91, default)) is null, "valid first visit day");
        fake.ScheduledAt = null;
        await Reject<JsonException>(() => api.CreateAppointmentAsync(42, 7, DateTimeOffset.UtcNow.AddDays(1), "GIẢ", "", default));
    }

    private static async Task Roles()
    {
        foreach (var role in AccountRules.Roles.Keys)
        {
            var allowed = role is "reception" or "manager";
            Check(NavigationPolicy.Allows(Screen.Appointments, [role]) == allowed &&
                (NavigationPolicy.Resolve(true, [role], Screen.Appointments, 4) == Shortcut.PrintPreview) == allowed,
                "navigation and F4 match server policy");
            if (allowed) continue;
            using var fake = new AppointmentServer { Role = role };
            using var session = await Open(fake);
            var api = new ClinicApi(session);
            await Reject<ClinicProblem>(() => api.AppointmentAsync(91, default));
            await Reject<ClinicProblem>(() => api.SearchAppointmentPatientsAsync("GIẢ", null, default));
            Check(fake.Requests.Count == 0, "unauthorized read not sent from UI");
        }
        Check(AppointmentRules.NextStatuses("scheduled").SequenceEqual(["arrived", "no_show"]) &&
            AppointmentRules.NextStatuses("arrived").SequenceEqual(["completed"]) &&
            AppointmentRules.NextStatuses("cancelled").Length == 0 && !AppointmentRules.CanCancel("arrived"),
            "client controls reflect permitted transitions");
    }

    private static async Task Reads()
    {
        using var fake = new AppointmentServer { Role = "manager" };
        using var session = await Open(fake);
        var api = new ClinicApi(session);
        var from = new DateOnly(2099, 12, 1);
        var to = from.AddDays(30);
        var result = await api.SearchAppointmentsAsync(from, to, "Tên GIẢ", "scheduled", 25, default);
        var read = fake.Requests[^1];
        Check(read.Method == HttpMethod.Post && read.Path == "/api/v2/appointments/search" && read.Key is null &&
            read.Body.GetProperty("q").GetString() == "Tên GIẢ" && read.Body.GetProperty("from").GetString() == "2099-12-01" &&
            read.Body.GetProperty("to").GetString() == "2099-12-31" && read.Body.GetProperty("offset").GetInt32() == 25 &&
            read.Body.GetProperty("status").GetString() == "scheduled" && result.Items.Length == 1, "names only in POST body");
        var people = await api.SearchAppointmentPatientsAsync("Mục GIẢ", 32, default);
        read = fake.Requests[^1];
        Check(read.Method == HttpMethod.Post && read.Path == "/api/v2/appointments/patients" && read.Key is null &&
            read.Body.GetProperty("q").GetString() == "Mục GIẢ" && read.Body.GetProperty("after").GetInt64() == 32 &&
            people.Items.Single().Id == 42, "scoped directory, no metadata or name in URL");
        var detail = await api.AppointmentAsync(91, default);
        Check(detail.Id == 91 && detail.PatientId == 42 && detail.Version == 1 &&
            fake.Requests[^1].Path == "/api/v2/appointments/91", "detail");
        await Reject<ArgumentException>(() => api.SearchAppointmentsAsync(from, to.AddDays(1), "", null, 0, default));
        Check(fake.Requests.Count == 3, "invalid window not sent");
        fake.Version = 0;
        await Reject<JsonException>(() => api.AppointmentAsync(91, default));
    }

    private static async Task Writes()
    {
        using var fake = new AppointmentServer();
        using var session = await Open(fake);
        var api = new ClinicApi(session);
        var time = AppointmentRules.At(new DateOnly(2099, 12, 20), new TimeOnly(8, 34)) ?? throw new Exception("valid day");
        var row = await api.CreateAppointmentAsync(42, 7, time, " Hẹn GIẢ ", " Chuẩn bị GIẢ ", default);
        Check(row.Id == 91 && fake.Requests[^1].Body.GetProperty("patient_id").GetInt64() == 42 &&
            fake.Requests[^1].Body.GetProperty("visit_id").GetInt64() == 7 &&
            fake.Requests[^1].Body.GetProperty("scheduled_at").GetDateTimeOffset().Offset == TimeSpan.FromHours(7) &&
            fake.Requests[^1].Body.GetProperty("preparation").GetString() == "Chuẩn bị GIẢ", "create payload");
        var old = row;
        row = await api.RescheduleAppointmentAsync(row, time.AddDays(7), default);
        Check(row.Version == 2 && fake.Requests[^1].Body.GetProperty("version").GetInt64() == old.Version &&
            fake.Requests[^1].Path.EndsWith("/91/reschedule"), "versioned reschedule");
        row = await api.ChangeAppointmentStatusAsync(row, "arrived", default);
        Check(row.Status == "arrived" && fake.Requests[^1].Body.GetProperty("status").GetString() == "arrived", "changed status");
        row = await api.ChangeAppointmentStatusAsync(row, "completed", default);
        await Reject<ArgumentException>(() => api.CancelAppointmentAsync(row, "GIẢ", default));
        await Reject<ArgumentException>(() => api.CreateAppointmentAsync(42, null, DateTimeOffset.UtcNow.AddMinutes(-1), "GIẢ", "", default));
        Check(fake.Requests.Count == 4, "past date and invalid transition do not send");
        fake.Status = "scheduled";
        var reopened = await api.AppointmentAsync(91, default);
        row = await api.CancelAppointmentAsync(reopened, " Lý do GIẢ ", default);
        Check(row.Status == "cancelled" && fake.Requests[^1].Body.GetProperty("reason").GetString() == "Lý do GIẢ", "cancel reason");
        var keys = fake.Requests.Where(r => r.Method == HttpMethod.Post).Select(r => r.Key).ToArray();
        Check(keys.Length == 5 && keys.All(key => key?.Length == 32) && keys.Distinct().Count() == keys.Length, "one key per explicit mutation");
        fake.FailNext = true;
        await Reject<HttpRequestException>(() => api.CancelAppointmentAsync(reopened, "GIẢ", default));
        Check(fake.Requests.Count == 7, "exactly one attempt even when result lost");
    }

    private static async Task Printing()
    {
        using var fake = new AppointmentServer();
        using var session = await Open(fake);
        var api = new ClinicApi(session);
        await Reject<DocumentPrintError>(() => api.PreviewPrintAsync(PrintKind.Appointment, 91, default, PrintPaper.F4));
        await Reject<DocumentPrintError>(() => api.PreviewPrintAsync(PrintKind.Appointment, 91, default, PrintPaper.A5));
        Check(fake.Requests.Count == 0, "other sizes disallowed before network");
        using (var preview = await api.PreviewPrintAsync(PrintKind.Appointment, 91, default))
        {
            Check(preview.Paper == PrintPaper.A4 && !preview.Issued &&
                fake.Requests[^1].Path == "/api/v2/printing/preview?kind=appointment&id=91&paper=A4", "fixed preview");
            using var issued = await api.IssuePrintAsync(preview, default);
            Check(issued.Paper == PrintPaper.A4 && issued.Issued && !issued.Reprint &&
                fake.Requests[^1].Body.GetProperty("paper").GetString() == "A4", "issue bound to preview");
        }
        using (var preview = await api.PreviewPrintAsync(PrintKind.Appointment, 91, default))
        {
            using var issued = await api.IssuePrintAsync(preview, default);
            Check(issued.Reprint && fake.Requests[^1].Body.GetProperty("reprint").GetBoolean(), "server reprint");
        }
        fake.WrongPaper = true;
        await Reject<DocumentPrintError>(() => api.PreviewPrintAsync(PrintKind.Appointment, 91, default));
    }

    private static Task Layout()
    {
        var page = File.ReadAllText("client/Shell/Pages/AppointmentPage.cs");
        var forms = File.ReadAllText("client/Shell/Pages/AppointmentDialogs.cs");
        var queue = File.ReadAllText("client/Shell/Pages/QueuePage.xaml.cs");
        var reception = File.ReadAllText("client/Shell/Pages/ReceptionPage.xaml.cs");
        var shell = File.ReadAllText("client/Shell/MainWindow.xaml.cs");
        Check(queue.Contains("visit.Id, sourceDate") && reception.Contains("OpenAppointment") == false &&
            reception.Contains("await openAppointment(new(new AppointmentPatient") &&
            shell.Contains("Screen.Appointments => appointmentPage = new AppointmentPage") &&
            shell.Contains("PrintKind.Appointment, appointmentPage?.PrintId"), "linked and independent launches and preview");
        Check(page.Contains("Không có lịch hẹn") && page.Contains("Đang tải lịch hẹn") &&
            page.Contains("Chưa tải được lịch hẹn") && page.Contains("Lý do hủy:") &&
            forms.Contains("new[] { 7, 14, 30 }") && forms.Contains("AppointmentRules.QuickDate(visitDate") &&
            forms.Contains("date.Text = AppointmentRules.DateText(target)") && forms.Contains("DefaultButton = ContentDialogButton.Close") &&
            forms.Contains("SuppressEnter(submit)") && forms.Contains("AppointmentRules.ValidReason(reason.Text)") &&
            !page.Contains("MaxLength =") && forms.Contains("AppointmentRules.At(day, clock) is not DateTimeOffset instant") &&
            forms.Contains("if (target is null)") && queue.Contains("AppointmentRules.TryVisitDate(visit.ServiceDate") &&
            page.Contains("AppointmentRules.DateProblem(row) is null ? row.Id : null") &&
            page.Contains("AppointmentRules.DateProblem(invalid)"),
            "draft quick dates, visible states, explicit guarded cancellation");
        return Task.CompletedTask;
    }

    private static async Task<ClinicSession> Open(AppointmentServer server)
    {
        var session = new ClinicSession(new Uri("https://clinic.invalid"), server);
        await session.SignInAsync("synthetic", "synthetic-only", default);
        return session;
    }

    private sealed record Request(HttpMethod Method, string Path, string? Key, JsonElement Body);
    private sealed class AppointmentServer : HttpMessageHandler
    {
        internal readonly List<Request> Requests = [];
        internal string Role = "reception";
        internal int Version = 1;
        internal bool FailNext, WrongPaper;
        internal int Count;
        internal string Status = "scheduled";
        internal string? ScheduledAt = "2099-12-12T01:30:00Z", VisitDate = "2099-12-01";
        internal int WireBytes;
        private object Appointment() => new
        {
            id = 91, patient_id = 42, patient_name = "Tên GIẢ", patient_code = "GIA0001", visit_id = 7,
            visit_date = VisitDate, scheduled_at = ScheduledAt,
            reason = "GIẢ", preparation = "GIẢ", status = Status, version = Version
        };
        private static HttpResponseMessage Reply(object data) => new(HttpStatusCode.OK)
        { Content = new StringContent(JsonSerializer.Serialize(data)) };

        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage req, CancellationToken ct)
        {
            var path = req.RequestUri!.PathAndQuery;
            if (path.EndsWith("/login")) return Reply(new { token = new string('a', 64) });
            if (path.EndsWith("/session"))
                return Reply(new { id = 1, display_name = "GIẢ", roles = new[] { Role }, locked = false });
            var wire = req.Content is null ? "{}"u8.ToArray() : await req.Content.ReadAsByteArrayAsync(ct);
            WireBytes = wire.Length;
            using var json = JsonDocument.Parse(wire);
            var body = json.RootElement.Clone();
            Requests.Add(new(req.Method, path, req.Headers.TryGetValues("Idempotency-Key", out var key) ? key.Single() : null, body));
            if (FailNext) { FailNext = false; throw new HttpRequestException("Kết nối giả bị ngắt"); }
            if (path.EndsWith("/appointments/patients"))
                return Reply(new { items = new[] { new { id = 42, code = "GIA0001", full_name = "Tên GIẢ" } } });
            if (path.EndsWith("/appointments/search")) return Reply(new { items = new[] { Appointment() } });
            if (path.Contains("/printing/", StringComparison.Ordinal))
            {
                var issue = req.Method == HttpMethod.Post;
                if (issue) Count++;
                return Reply(new { media_type = "application/pdf", data_base64 = "%PDF-1.7\nGIẢ"u8.ToArray(),
                    print_count = Count, preview_version = new string('a', 64), issued = issue,
                    reprint = issue && Count > 1, paper = WrongPaper ? "A5" : "A4" });
            }
            if (path.EndsWith("/reschedule") || path.EndsWith("/status") || path.EndsWith("/cancel")) Version++;
            if (path.EndsWith("/status")) Status = body.GetProperty("status").GetString()!;
            if (path.EndsWith("/cancel")) Status = "cancelled";
            return Reply(Appointment());
        }
    }
}
