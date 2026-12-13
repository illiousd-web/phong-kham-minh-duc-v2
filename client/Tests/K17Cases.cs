using System.Net;
using System.Text.Json;
using MinhDuc.Core;

// Synthetic transport fixtures only. No patient or public catalogue data.
internal static class K17Cases
{
    private const string Draft = """
        {"kind":"province","document_number":"TEST","source":"Giả lập","version":"1",
         "items":[{"code":"99","name":"Tỉnh giả lập"}]}
        """;

    internal static IEnumerable<(string Name, Func<Task> Run)> All()
    {
        yield return ("K17: masked document search uses exact HTTPS body, not URL", Search);
        yield return ("K17: independent patient version, sparse PATCH, explicit nulls and snapshots", Patch);
        yield return ("K17: document type change and occupation transitions", Changes);
        yield return ("K17: no replay after field rejection, stale version or transport loss", Errors);
        yield return ("K17: parent-scoped catalogue choices and PL02 links", Catalog);
        yield return ("K17: catalogue proof bound to preview; change, cancel, replay and stale", Import);
        yield return ("K17: non-admin cannot open or import catalogue; malformed input rejected", Access);
        yield return ("K17: account practitioner metadata from server, no role mutation", Practitioner);
        yield return ("K17: doctor sees separate live administrative metadata only on explicit read", Doctor);
        yield return ("K17: WinUI wiring, safe actions and input cleanup", Structure);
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

    private static async Task Search()
    {
        using var server = new Server();
        var api = await server.Open("reception");
        var list = await api.SearchDocumentAsync(" FAKE0001 ", 12, default);
        var row = list.Items.Single();
        Check(server.Path == "patients/document-search" && server.Method == HttpMethod.Post &&
            server.Body.GetProperty("document_number").GetString() == "FAKE0001" &&
            server.Body.GetProperty("after").GetInt64() == 12 && list.Cursor == "32", "document body and cursor");
        Check(row.Patient.Id == 32 && row.Masked == "••••0001" &&
            (row with { DocumentMasked = "ABCD" }).Masked == "••••", "mask");
    }

    private static async Task Patch()
    {
        using var server = new Server();
        var api = await server.Open("reception");
        var before = await api.AdministrativeAsync(32, default);
        Check(before.OfficialCommuneCode == "00011" && before.Version == 5 && before.OccupationCode == "TEST" &&
            !before.ToString().Contains("FAKE0001"), "snapshot");
        var receipt = await api.SaveAdministrativeAsync(before, before with { Workplace = null }, default);
        var changed = server.Body.GetProperty("patient");
        Check(server.Method == HttpMethod.Patch && server.Path == "patients/administrative" &&
            server.Body.GetProperty("version").GetInt64() == 5 && server.Body.GetProperty("id").GetInt64() == 32 &&
            changed.EnumerateObject().Single().Name == "workplace" &&
            changed.GetProperty("workplace").ValueKind == JsonValueKind.Null, "sparse deletion");
        Check(receipt.Version == 6 && receipt.Warnings.Length == 1, "warning despite success");
        await Fails<ArgumentException>(() => api.SaveAdministrativeAsync(before, before, default));
        await Fails<ArgumentException>(() => api.SaveAdministrativeAsync(before, before with { Id = 1 }, default));
        await Fails<ArgumentException>(() => api.SaveAdministrativeAsync(before, before with { Version = 9 }, default));
        Check(server.Writes == 1, "no unsafe PATCH");
    }

    private static async Task Changes()
    {
        using var server = new Server();
        var api = await server.Open("reception");
        var p = await api.AdministrativeAsync(32, default);
        var edits = p.Changes(p with { ProvinceCode = "98", CommuneCode = null, OccupationCode = null,
            Occupation = "Tự khai giả lập", DocumentType = "none", DocumentNumber = null });
        Check(edits["commune_code"] is null && edits["occupation_code"] is null &&
            edits["occupation"] == "Tự khai giả lập" && edits["document_number"] is null &&
            !edits.ContainsKey("official_commune_code") && !edits.ContainsKey("ethnicity"), "dependent clears");
        var typed = p with { DocumentType = "identity", DocumentNumber = new string('0', 12) };
        Check(typed.Changes(typed with { DocumentType = "passport" })["document_number"] == typed.DocumentNumber,
            "type change requires explicitly retyped number");
        var selected = p.Changes(p with { OccupationCode = "TEST2", Occupation = null });
        Check(selected.Count == 1 && selected["occupation_code"] == "TEST2", "code only");
    }

    private static async Task Errors()
    {
        using var server = new Server();
        var api = await server.Open("reception");
        var p = await api.AdministrativeAsync(32, default);
        Task Submit() => api.SaveAdministrativeAsync(p, p with { AddressDetail = "Giả" }, default);
        server.Fail = 422;
        var invalid = await Fails<ClinicProblem>(Submit);
        Check(invalid.Problem?.Field == "commune_code", "server field");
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
            rows.Items.Single().OfficialCode == "00011" && rows.Items.Single().Code == "09", "TMS and official code");
        await Fails<JsonException>(() => api.CatalogAsync("commune", "98", "", 0, false, default));
        var technical = await api.CatalogAsync("technical_pl02", null, "", 0, false, default);
        Check(technical.Items.Single().Links!.Single().NeedsReview, "source link not inferred");
    }

    private static async Task Import()
    {
        using var server = new Server();
        var api = await server.Open("admin");
        var batch = new CatalogImport(api);
        await Fails<ArgumentException>(() => batch.ApplyAsync(Draft, default));
        await batch.PreviewAsync(Draft, default);
        Check(batch.Ready && !server.Body.TryGetProperty("proof", out _), "no pre-approved proof");
        await Fails<ArgumentException>(() => batch.ApplyAsync(Draft + " ", default));
        await batch.PreviewAsync(Draft, default);
        batch.Discard();
        await Fails<ArgumentException>(() => batch.ApplyAsync(Draft, default));
        var page = await batch.PreviewAsync(Draft, default);
        var result = await batch.ApplyAsync(Draft, default);
        Check(page.Total == 1 && page.Inactive == 8 && server.Imports == 1 && result.ImportId == 72 &&
            server.Body.GetProperty("proof").GetString() == "SYNTHETIC" &&
            server.Body.GetProperty("items")[0].GetProperty("code").GetString() == "99", "exact preview and proof");
        await Fails<ArgumentException>(() => batch.ApplyAsync(Draft, default));
        await batch.PreviewAsync(Draft, default);
        server.Fail = 409;
        await Fails<ClinicProblem>(() => batch.ApplyAsync(Draft, default));
        Check(!batch.Ready && server.Imports == 2, "no replay after stale proof");
    }

    private static async Task Access()
    {
        foreach (var role in new[] { "manager", "reception", "doctor", "lab", "stockkeeper" })
        {
            using var server = new Server();
            var api = await server.Open(role);
            Check(!NavigationPolicy.Allows(Screen.Catalogs, [role]), "no administration screen");
            await Fails<ClinicProblem>(() => new CatalogImport(api).PreviewAsync(Draft, default));
            Check(server.Requests == 0, "no preview");
        }
        using var admin = new Server();
        var batch = new CatalogImport(await admin.Open("admin"));
        Check(NavigationPolicy.Allows(Screen.Catalogs, ["admin"]) &&
            !NavigationPolicy.CanPrint(Screen.Catalogs, ["admin"]), "admin UI only");
        await Fails<ArgumentException>(() => batch.PreviewAsync(Draft.Replace("\"kind\"", "\"proof\":\"fake\",\"kind\""), default));
        await Fails<JsonException>(() => batch.PreviewAsync(Draft.Replace("\"kind\"", "\"kind\":\"fake\",\"kind\""), default));
        Check(admin.Requests == 0, "no malformed request");
    }

    private static async Task Practitioner()
    {
        using var server = new Server();
        var api = await server.Open("admin");
        var p = await api.PractitionerAsync(8, default);
        Check(p.AllowedScopes.Length == 2 && p.Scopes.Single() == "Nội", "server scopes");
        await Fails<ArgumentException>(() => api.SavePractitionerAsync(p, "A", null, null, ["Sai"], default));
        var after = await api.SavePractitionerAsync(p, null, p.ProfessionalTitle, p.LicenseNumber, [], default);
        Check(server.Writes == 1 && server.Method == HttpMethod.Patch && server.Path == "users/practitioner" &&
            server.Body.GetProperty("user_id").GetInt64() == 8 && server.Body.GetProperty("version").GetInt64() == 1 &&
            server.Body.GetProperty("print_name").ValueKind == JsonValueKind.Null &&
            server.Body.GetProperty("scopes").GetArrayLength() == 0 && server.Body.EnumerateObject().Count() == 4 &&
            after.Version == 2, "metadata only");
    }

    private static async Task Doctor()
    {
        using var server = new Server();
        var api = await server.Open("doctor");
        var profile = await api.AdministrativeAsync(32, default);
        var exam = File.ReadAllText("client/Shell/Pages/ExamPage.xaml.cs");
        var form = File.ReadAllText("client/Shell/Pages/ProfileDialog.cs");
        var view = form[form.IndexOf("Task ReadOnlyAsync", StringComparison.Ordinal)..
            form.IndexOf("Task<AdministrativeSave?> PatientAsync", StringComparison.Ordinal)];
        Check(profile.Id == 32 && server.Requests == 1 && server.Method == HttpMethod.Get &&
            exam.Contains("editor.Visit.DoctorId != api.User.Id") && exam.Contains("ProfileDialog.ReadOnlyAsync") &&
            !view.Contains("SaveAdministrativeAsync") && !view.Contains("Print") &&
            view.Contains("view.Opened") && view.Contains("api.AdministrativeAsync"), "explicit and read-only");
    }

    private static Task Structure()
    {
        var pages = "client/Shell/Pages/";
        var profile = File.ReadAllText(pages + "ProfileDialog.cs");
        var catalog = File.ReadAllText(pages + "CatalogPage.cs");
        Check(profile.Contains("province.Changed = commune.Reset") && profile.Contains("number.ClearUndoRedoHistory()") &&
            profile.Contains("row.Masked") && profile.Contains("SetIsDataValidForForm") &&
            profile.Contains("DefaultButton = ContentDialogButton.Close") && profile.Contains("SuppressEnter(dialog)") &&
            profile.Contains("SuppressEnter(submit)") && profile.Contains("if (busy || scope.IsCancellationRequested)") &&
            profile.Contains("submit.IsEnabled = !stale"), "safe profile editor");
        Check(catalog.Contains("AccountConfirmation.ShowAsync") && catalog.Contains("SuppressEnter(button)") &&
            catalog.Contains("batch.TextChanging") && catalog.Contains("import.Discard()") &&
            File.ReadAllText(pages + "AccountPage.cs").Contains("ProfileDialog.PractitionerAsync") &&
            File.ReadAllText(pages + "ReceptionPage.xaml.cs").Contains("ProfileDialog.PatientAsync"), "K6 and K11 entry points");
        return Task.CompletedTask;
    }

    private sealed class Server : HttpMessageHandler
    {
        private readonly string token = new('a', 64);
        private string role = "";
        internal int Writes, Requests, Imports, Fail;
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
            if (Method == HttpMethod.Patch) Writes++;
            if (Path == "catalogs/import") Imports++;
            if (request.Content is not null)
            {
                using var doc = JsonDocument.Parse(await request.Content.ReadAsByteArrayAsync(ct));
                Body = doc.RootElement.Clone();
            }
            if (Fail == 422) return Reply(new { code = "INVALID_ADMINISTRATIVE_FIELD", field = "commune_code" }, 422);
            if (Fail == 409) return Reply(new { code = Path == "catalogs/import" ? "CATALOG_STALE" : "STALE_VERSION" }, 409);
            if (Fail == 503) throw new HttpRequestException();
            return Path switch
            {
                "patients/administrative?id=32" => Reply(new { id = 32, version = 5,
                    document_type = "passport", document_number = "FAKE0001", province_code = "99", commune_code = "09",
                    official_commune_code = "00011", occupation_code = "TEST", occupation = "Nghề giả", workplace = "Giả" }),
                "patients/administrative" => Reply(new { id = 32, version = 6, warnings = new[] { "Trùng" } }),
                "patients/document-search" => Reply(new { items = new[] { new { id = 32, full_name = "Giả lập",
                    code = "TEST", document_masked = "••••0001" } }, next = 32 }),
                "users/practitioner?user_id=8" => Reply(new { user_id = 8, version = 1, print_name = "Giả lập",
                    allowed_scopes = new[] { "Nội", "Ngoại" }, scopes = new[] { "Nội" } }),
                "users/practitioner" => Reply(new { user_id = 8, version = 2,
                    allowed_scopes = new[] { "Nội", "Ngoại" }, scopes = Array.Empty<string>() }),
                "catalogs/preview" => Reply(new { fingerprint = "SYNTHETIC", total = 1, added = 1, updated = 0, inactive = 8,
                    items = new[] { new { kind = "province", code = "99", name = "Tỉnh giả lập", active = true } } }),
                "catalogs/import" => Reply(new { imported = 1, import_id = 72, added = 1, updated = 0, inactive = 8 }),
                _ when Path.StartsWith("catalogs?kind=commune") => Reply(new { total = 31,
                    items = new[] { new { kind = "commune", code = "09", parent_code = "99", active = true,
                        official_code = "00011", name = "Xã giả lập" } } }),
                _ when Path.StartsWith("catalogs?kind=technical_pl02") => Reply(new { total = 1,
                    items = new[] { new { kind = "technical_pl02", code = "1", active = true, name = "Giả",
                        links = new[] { new { fragment = "FAKE", needs_review = true } } } } }),
                _ => throw new Exception("Unexpected path")
            };
        }
    }
}
