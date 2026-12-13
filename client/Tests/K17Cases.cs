using System.Net;
using System.Text.Json;
using MinhDuc.Core;

internal static class K17Cases
{
    // All examples in this transport fixture are synthetic. No catalogue or patient data is bundled.
    internal static IEnumerable<(string Name, Func<Task> Run)> All()
    {
        yield return ("K17: name-only reception, independently versioned optional profile", Minimal);
        yield return ("K17: profile failure cannot resubmit a successful K3 intake", Intake);
        yield return ("K17: emergency contact, old address and sparse nulls retain historical labels", Patch);
        yield return ("K17: no write replay after field rejection, stale version or lost response", Errors);
        yield return ("K17: two-level official codes, retired items excluded from new selections", Catalog);
        yield return ("K17: read-only versions, metadata, previous labels and PL02 links", Versions);
        yield return ("K17: catalogue visibility by role and kind; no manager access via admin", Access);
        yield return ("K17: clinic creation requires name and reason, safe versioned update", Clinic);
        yield return ("K17: practitioner entered by manager from doctor list, not K1 role editor", Practitioner);
        yield return ("K17: completed exam reads only captured profile, no backfill or live data", Snapshot);
        yield return ("K17: open exam requests current administrative data only on explicit read", Doctor);
        yield return ("K17: WinUI routing, field errors, safe actions, no local import or printing", Structure);
    }

    private static void Check(bool ok, string reason)
    {
        if (!ok) throw new Exception(reason);
    }

    private static async Task<T> Fails<T>(Func<Task> work) where T : Exception
    {
        try { await work(); }
        catch (T error) { return error; }
        throw new Exception("Expected " + typeof(T).Name);
    }

    private static async Task Minimal()
    {
        using var server = new Server();
        var api = await server.Open("reception");
        Check(ClinicRules.Validate(new PatientInput("Bệnh nhân giả lập", null, null), new DateOnly(2030, 1, 1)) is null,
            "only name required");
        var p = await api.AdministrativeAsync(32, default);
        Check(p.CommuneCode == "00011" && p.Version == 5 && p.OccupationCode == "TEST" &&
            !p.ToString().Contains("Giả"), "optional fields and snapshot");
        await Fails<ArgumentException>(() => api.SaveAdministrativeAsync(p, p, default));
        await Fails<ArgumentException>(() => api.SaveAdministrativeAsync(p, p with { Id = 1 }, default));
        await Fails<ArgumentException>(() => api.SaveAdministrativeAsync(p, p with { Version = 9 }, default));
        Check(server.Writes == 0, "no cross-profile mutation");
    }

    private static async Task Intake()
    {
        using var server = new Server();
        var api = await server.Open("reception");
        var flow = new ReceptionWorkflow(api);
        var patient = await flow.CreateAsync(new PatientInput("Bệnh nhân giả lập", null, null), default);
        var before = await api.AdministrativeAsync(patient.Id, default);
        server.Fail = 503;
        await Fails<HttpRequestException>(() => api.SaveAdministrativeAsync(before, before with { Sex = "Khác" }, default));
        server.Fail = 0;
        var reopened = await api.AdministrativeAsync(patient.Id, default);
        Check(!flow.Creating && patient.Id == reopened.Id && server.Creates == 1 && server.Writes == 1, "do not recreate");
    }

    private static async Task Patch()
    {
        using var server = new Server();
        var api = await server.Open("reception");
        var before = await api.AdministrativeAsync(32, default);
        var next = before with { AddressDetail = "Địa chỉ cũ giả lập", EmergencyName = "Liên hệ giả lập",
            EmergencyRelationship = "Khác", EmergencyPhone = null, Sex = "Không rõ" };
        var receipt = await api.SaveAdministrativeAsync(before, next, default);
        var changed = server.Body.GetProperty("patient");
        Check(server.Method == HttpMethod.Patch && server.Path == "patients/administrative" &&
            server.Body.GetProperty("version").GetInt64() == 5 && server.Body.GetProperty("id").GetInt64() == 32 &&
            changed.EnumerateObject().Count() == 5 && changed.GetProperty("emergency_phone").ValueKind == JsonValueKind.Null &&
            changed.GetProperty("emergency_name").GetString() == next.EmergencyName &&
            changed.GetProperty("address_detail").GetString() == next.AddressDetail && receipt.Version == 6, "sparse edit");
        var edits = before.Changes(before with { ProvinceCode = "98", CommuneCode = null,
            OccupationCode = null, EthnicityCode = "UNKNOWN" });
        Check(edits["commune_code"] is null && edits["occupation_code"] is null &&
            edits["ethnicity_code"] == "UNKNOWN" && !edits.ContainsKey("ethnicity") && !edits.ContainsKey("occupation"),
            "only server resolves labels");
    }

    private static async Task Errors()
    {
        using var server = new Server();
        var api = await server.Open("reception");
        var p = await api.AdministrativeAsync(32, default);
        Task Submit() => api.SaveAdministrativeAsync(p, p with { AddressDetail = "Mới giả lập" }, default);
        server.Fail = 422;
        Check((await Fails<ClinicProblem>(Submit)).Problem?.Field == "commune_code", "server field");
        server.Fail = 409;
        Check((await Fails<ClinicProblem>(Submit)).Status == 409, "stale");
        server.Fail = 503;
        await Fails<HttpRequestException>(Submit);
        Check(server.Writes == 3 && server.Requests == 4, "one request per explicit action");
    }

    private static async Task Catalog()
    {
        using var server = new Server();
        var api = await server.Open("reception");
        await Fails<ArgumentException>(() => api.CatalogAsync("commune", null, "", 0, false, default));
        var rows = await api.CatalogAsync("commune", "99", "gia & lap", 30, false, default);
        Check(server.Requests == 1 && server.Path.Contains("limit=30&offset=30&parent_code=99&q=gia%20%26%20lap") &&
            rows.Items.Single().Code == "00011", "leading zeroes and escaped filter");
        await Fails<JsonException>(() => api.CatalogAsync("commune", "98", "", 0, false, default));
        server.Retired = true;
        await Fails<JsonException>(() => api.CatalogAsync("commune", "99", "", 0, false, default));
        Check(server.Writes == 0, "read only");
    }

    private static async Task Versions()
    {
        using var server = new Server { Retired = true };
        var api = await server.Open("stockkeeper");
        var version = (await api.CatalogVersionsAsync("commune", 0, default)).Items.Single();
        Check(version.Id == 4 && version.SourceDoc == "Nguồn giả" && version.EffectiveFrom == "2030-01-01" &&
            version.RowCount == 99 && version.ImportedBy == 2 && version.Sha256.Length == 64, "version");
        var rows = await api.CatalogAsync("commune", "99", "", 0, true, default, version.Id);
        Check(server.Path.Contains("version_id=4") && server.Path.Contains("include_inactive=true") &&
            !rows.Items.Single().Active, "historical filter");
        await Fails<JsonException>(() => api.CatalogAsync("commune", "99", "", 0, true, default, 5));
        var technical = await api.CatalogAsync("technical_pl02", null, "", 0, false, default);
        Check(technical.Items.Single().Links!.Single().NeedsReview && server.Writes == 0, "source link not inferred");
    }

    private static async Task Access()
    {
        foreach (var role in new[] { "manager", "reception", "doctor", "lab", "stockkeeper", "admin", "nurse", "ksk" })
        {
            var catalog = role is "admin" or "manager" or "reception" or "doctor" or "lab" or "stockkeeper";
            Check(NavigationPolicy.Allows(Screen.Catalogs, [role]) == catalog &&
                NavigationPolicy.AllowsCatalog("technical_pl02", [role]) == catalog &&
                NavigationPolicy.AllowsCatalog("province", [role]) == (catalog && role != "lab") &&
                !NavigationPolicy.CanPrint(Screen.Catalogs, [role]), "read navigation");
            foreach (var view in new[] { Screen.ClinicProfile, Screen.Practitioners })
                Check(NavigationPolicy.Allows(view, [role]) == (role == "manager") &&
                    !NavigationPolicy.CanPrint(view, [role]), "no administrator privilege inference");
            if (role == "manager") continue;
            using var server = new Server();
            var api = await server.Open(role);
            await Fails<ClinicProblem>(() => api.DoctorsAsync(default));
            await Fails<ClinicProblem>(() => api.ReadClinicAsync(default));
            Check(server.Requests == 0, "no management request");
        }
    }

    private static async Task Clinic()
    {
        using var server = new Server();
        var api = await server.Open("manager");
        var empty = await api.ReadClinicAsync(default);
        Check(empty.Version == 0, "not set");
        var p = empty with { Name = "Phòng khám giả lập", Address = "Địa chỉ giả", Phone = "0000000000",
            MedicalLead = "Người giả lập", LicenseNumber = "TEST", LogoPath = "fake/mark.svg" };
        await Fails<ClinicProblem>(() => api.SaveClinicAsync(empty, "Test", default));
        await Fails<ClinicProblem>(() => api.SaveClinicAsync(p, " \u200b ", default));
        Check(server.Writes == 0, "required reason and name");
        var ack = await api.SaveClinicAsync(p, "Kiểm thử", default);
        Check(ack.Version == 1 && server.Writes == 1 && server.Path == "clinic-profile" &&
            server.Body.GetProperty("expected_version").GetInt64() == 0 &&
            server.Body.GetProperty("reason").GetString() == "Kiểm thử" &&
            server.Body.GetProperty("logo_path").GetString() == p.LogoPath &&
            server.Body.GetProperty("medical_lead").GetString() == p.MedicalLead, "clinic request");
        server.Fail = 409;
        await Fails<ClinicProblem>(() => api.SaveClinicAsync(p, "Kiểm thử", default));
        Check(server.Writes == 2, "no implicit stale resubmission");
    }

    private static async Task Practitioner()
    {
        using var server = new Server();
        var api = await server.Open("manager");
        var doctor = (await api.DoctorsAsync(default)).Single();
        Check(!doctor.Active && doctor.UserId == 8, "inactive doctor retained");
        var p = await api.PractitionerAsync(doctor.UserId, default);
        Check(p.Scope == "Phạm vi giả" && p.Version == 1, "metadata");
        await Fails<ClinicProblem>(() => api.SavePractitionerAsync(p with { IssuedOn = "2030-02-31" }, default));
        var next = p with { IssuedOn = "2030-02-28", IssuedAt = "Nơi cấp giả", PrintName = null };
        var after = await api.SavePractitionerAsync(next, default);
        Check(server.Writes == 1 && server.Method == HttpMethod.Patch && server.Path == "users/practitioner" &&
            server.Body.GetProperty("user_id").GetInt64() == 8 && server.Body.GetProperty("expected_version").GetInt64() == 1 &&
            server.Body.GetProperty("print_name").ValueKind == JsonValueKind.Null &&
            server.Body.GetProperty("issued_on").GetString() == next.IssuedOn &&
            server.Body.GetProperty("issued_at").GetString() == next.IssuedAt &&
            !server.Body.TryGetProperty("roles", out _) && after.Version == 2, "doctor metadata only");
    }

    private static async Task Snapshot()
    {
        using var server = new Server { Closed = true };
        var exam = new ExamEditor(await server.Open("doctor"), 7);
        await exam.LoadAsync(default);
        var frozen = await exam.AdministrativeAsync(default);
        Check(exam.Completed && frozen?.AddressDetail == "Bản chụp giả" && exam.Patient.Phone is null && server.Requests == 3, "frozen metadata");
        server.Legacy = true;
        await exam.LoadAsync(default);
        Check(await exam.AdministrativeAsync(default) is null && server.Requests == 6, "never backfill");
    }

    private static async Task Doctor()
    {
        using var server = new Server();
        var exam = new ExamEditor(await server.Open("doctor"), 7);
        await exam.LoadAsync(default);
        Check(server.Requests == 3, "explicit request required");
        var profile = await exam.AdministrativeAsync(default);
        Check(profile?.Id == 32 && server.Requests == 4 && server.Method == HttpMethod.Get &&
            server.Path == "patients/administrative?id=32", "current profile only for open visit");
    }

    private static Task Structure()
    {
        var pages = "client/Shell/Pages/";
        var profile = File.ReadAllText(pages + "ProfileDialog.cs");
        var catalog = File.ReadAllText(pages + "CatalogPage.cs") + File.ReadAllText("client/Core/CatalogApi.cs");
        var practice = File.ReadAllText(pages + "PracticePage.cs");
        Check(profile.Contains("province.Changed = commune.Reset") && profile.Contains("emergency_phone") &&
            profile.Contains("SetIsDataValidForForm") && profile.Contains("DefaultButton = ContentDialogButton.Close") &&
            profile.Contains("SuppressEnter(dialog)") && profile.Contains("SuppressEnter(submit)") &&
            profile.Contains("if (busy || scope.IsCancellationRequested)") && profile.Contains("submit.IsEnabled = !stale"),
            "safe profile editor");
        Check(!catalog.Contains("HttpMethod.Post") && !catalog.Contains("HttpMethod.Patch") &&
            practice.IndexOf("AccountConfirmation.ShowAsync(dialogs, XamlRoot, \"Lưu phiên bản mới?", StringComparison.Ordinal) is var gate &&
            gate >= 0 && gate < practice.IndexOf("api.SaveClinicAsync", StringComparison.Ordinal) &&
            gate < practice.IndexOf("api.SavePractitionerAsync", StringComparison.Ordinal) && practice.Contains("SuppressEnter(save)") &&
            !practice.Contains("PrintAsync") && !practice.Contains("File.") && practice.Contains("LoadDoctorAsync") &&
            File.ReadAllText(pages + "ReceptionPage.xaml.cs").Contains("ProfileDialog.PatientAsync") &&
            File.ReadAllText(pages + "ExamPage.xaml.cs").Contains("ProfileDialog.ReadOnlyAsync"), "entry points");
        return Task.CompletedTask;
    }

    private sealed class Server : HttpMessageHandler
    {
        private readonly string token = new('a', 64);
        private readonly HashSet<string> keys = [];
        private string role = "";
        internal int Writes, Requests, Creates, Fail;
        internal bool Closed, Legacy, Retired;
        internal string Path = "";
        internal HttpMethod Method = HttpMethod.Get;
        internal JsonElement Body;
        internal async Task<ClinicApi> Open(string permission)
        {
            role = permission;
            var session = new ClinicSession(new Uri("https://clinic.internal"), this);
            await session.SignInAsync("test", "synthetic-only", default);
            return new ClinicApi(session);
        }

        private static HttpResponseMessage Reply(object value, int status = 200) =>
            new((HttpStatusCode)status) { Content = new StringContent(JsonSerializer.Serialize(value, ClinicApi.Json)) };

        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken ct)
        {
            Check(request.RequestUri!.Scheme == "https", "HTTPS");
            if (request.RequestUri.AbsolutePath == "/api/v2/login") return Reply(new { token });
            Check(request.Headers.Authorization?.Parameter == token, "session");
            if (request.RequestUri.AbsolutePath == "/api/v2/session")
                return Reply(new { id = 1, display_name = "Giả lập", roles = new[] { role }, locked = false });
            Path = request.RequestUri.PathAndQuery["/api/v2/".Length..];
            Method = request.Method;
            Requests++;
            if (Method == HttpMethod.Post && Path == "patients")
            {
                Creates++;
                return Reply(new { id = 32, code = "TEST", full_name = "Bệnh nhân giả lập" });
            }
            if (Method == HttpMethod.Patch)
            {
                Writes++;
                var key = request.Headers.GetValues("Idempotency-Key").Single();
                Check(key.Length == 32 && key.All(Uri.IsHexDigit) && keys.Add(key), "fresh idempotency key");
                using var doc = JsonDocument.Parse(await request.Content!.ReadAsByteArrayAsync(ct));
                Body = doc.RootElement.Clone();
                if (Fail == 422) return Reply(new { code = "INVALID_ADMINISTRATIVE_FIELD", field = "commune_code" }, 422);
                if (Fail == 409) return Reply(new { code = "STALE_VERSION" }, 409);
                if (Fail == 503) throw new HttpRequestException();
                return Reply(new { version = Path switch
                    { "patients/administrative" => 6, "users/practitioner" => 2, "clinic-profile" => 1, _ => throw new Exception() } });
            }
            Check(Method == HttpMethod.Get, "read only");
            return Path switch
            {
                "patients/administrative?id=32" => Reply(new { id = 32, version = 5,
                    province_code = "99", commune_code = "00011", emergency_phone = "0000000000",
                    occupation_code = "TEST", occupation = "Nghề giả", address_detail = "Giả" }),
                "visits?id=7" => Reply(new { id = 7, patient_id = 32, version = 1, doctor_id = 1,
                    service_date = "2030-01-02", status = Closed ? "completed" : "in_progress" }),
                "patients?id=32" => Reply(new { id = 32, code = "TEST", full_name = "Giả", phone = "0000000000", allergy = new { state = "unknown" } }),
                "exams?visit_id=7" => Reply(new { state = Closed ? "completed" : "draft", revision = 1, version = 1,
                    doctor_id = 1, data = new { patient = new { code = "TEST", full_name = "Giả", service_date = "2030-01-02",
                        administrative = Legacy ? null : new { id = 32, version = 2, address_detail = "Bản chụp giả" } },
                        diagnoses = Array.Empty<object>(), content = new { } } }),
                "practitioners" => Reply(new { items = new[] { new { user_id = 8, display_name = "Bác sĩ giả", active = false } } }),
                "users/practitioner?user_id=8" => Reply(new { user_id = 8, version = 1, print_name = "Giả lập", scope = "Phạm vi giả" }),
                "clinic-profile" => Reply(new { version = 0 }),
                "catalogs/versions?kind=commune&limit=30&offset=0" => Reply(new { total = 1,
                    items = new[] { new { id = 4, kind = "commune", row_count = 99, source_doc = "Nguồn giả",
                        effective_from = "2030-01-01", imported_by = 2, imported_at = "2030-01-01T00:00:00Z", sha256 = new string('a', 64) } } }),
                _ when Path.StartsWith("catalogs?kind=commune") => Reply(new { total = 31,
                    items = new[] { new { kind = "commune", code = "00011", parent_code = "99", active = !Retired,
                        version_id = 4, name = "Xã giả lập" } } }),
                _ when Path.StartsWith("catalogs?kind=technical_pl02") => Reply(new { total = 1,
                    items = new[] { new { kind = "technical_pl02", code = "1", active = true, name = "Giả", version_id = 2,
                        links = new[] { new { fragment = "FAKE", needs_review = true } } } } }),
                _ => throw new Exception("Unexpected path")
            };
        }
    }
}
