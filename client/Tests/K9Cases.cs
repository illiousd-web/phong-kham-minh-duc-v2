using System.Net;
using System.Text;
using System.Text.Json;
using System.Xml.Linq;
using MinhDuc.Core;

internal static class K9Cases
{
    public static IEnumerable<(string Name, Func<Task> Run)> All()
    {
        yield return ("K9: owner + existing exam required; completed orders read-only", Access);
        yield return ("K9: server search/cursor, all ingredients, catalog verification and historical snapshot", Catalog);
        yield return ("K9: catalog drift before PATCH blocks; drift during ordinary PATCH is disclosed", Drift);
        yield return ("K9: empty, duplicate, missing, dosage and integer errors are local to each field", Validation);
        yield return ("K9: K8 one-based server line and field errors preserve edits", RowErrors);
        yield return ("K9: MATCH names ingredient and line, requires affirmative override with a reason", () => Gate(Match));
        yield return ("K9: UNKNOWN with incomplete present history requires reason and override", () => Gate(Unknown));
        yield return ("K9: REVIEW shows verbatim history and all rows; sends only review token", () => Gate(Review));
        yield return ("K9: missing/unverified ingredients never offer override", Missing);
        yield return ("K9: each edit, edit+undo, reordering, reload and failed search revoke the prompt", Invalidation);
        yield return ("K9: stale order/confirmation discard server token and preserve RAM until safe reload", Stale);
        yield return ("K9: malformed warning cannot authorize a changed product or wrong-purpose token", InvalidWarning);
        yield return ("K9: network, 403 and 422 never repeat PATCH or reuse confirmation", Failures);
        yield return ("K9: no overlapping writes; successful PATCH + failed GET stays locked", Concurrent);
        yield return ("K9: clinical table, default back and Enter guards; no price, stock or printer", Structure);
    }

    private const string Match = "RX_ALLERGY_MATCH", Unknown = "RX_ALLERGY_UNKNOWN",
        Review = "RX_ALLERGY_REVIEW_REQUIRED", Detail = "Hai dòng tự do:\n  Chất Hai; kiểm tra thêm.  ";
    private static readonly string Code = new('b', 64);
    private static readonly Drug A = new("MA1", "Thuốc mẫu", ["Chất Một", "Chất Hai"], "Hàm lượng mẫu", 1, true);
    private static readonly Drug B = new("MA2", "Mẫu B", ["Chất Ba"], "Mẫu", 2, true);

    private static void Check(bool ok, string message)
    {
        if (!ok) throw new Exception(message);
    }

    private static void Add(PrescriptionEditor editor, int item = 0)
    {
        editor.Add(editor.Catalog[item]);
        var i = editor.Lines.Count - 1;
        editor.SetDosage(i, "Liều thử " + i);
        editor.SetQuantity(i, "2");
    }

    private static void Plain(JsonElement body)
    {
        Check(body.EnumerateObject().Select(p => p.Name).Order().SequenceEqual(new[] { "items", "version", "visit_id" }),
            "no credentials, reason, price or inventory fields");
        foreach (var item in body.GetProperty("items").EnumerateArray())
            Check(item.EnumerateObject().Select(p => p.Name).Order().SequenceEqual(new[] { "dosage", "drug_code", "quantity" }),
                "only K8 fields, no client ingredients");
    }

    private static async Task Access()
    {
        using var api = new Server { Owner = 3 };
        var e = await api.Open(false);
        Check(!e.CanEdit && e.Status.Contains("phụ trách") && api.Reads == 0, "different doctor");
        api.Owner = 4;
        api.MissingExam = true;
        await e.LoadAsync(default);
        Check(!e.Loaded && e.Status.Contains("nháp") && api.Reads == 0, "no draft");
        api.MissingExam = false;
        api.ReadError = 403;
        await e.LoadAsync(default);
        Check(!e.Loaded && !e.CanEdit && e.Status.Contains("phụ trách"), "server refused read");
        api.ReadError = 404;
        await e.LoadAsync(default);
        Check(!e.Loaded && !e.CanEdit, "generic 404 cannot create order");
        api.ReadError = 0;
        api.Completed = true;
        api.Stored = [Snapshot(A)];
        await e.LoadAsync(default);
        e.SetDosage(0, "Không đổi");
        await e.SaveAsync(default);
        Check(e.Loaded && e.Completed && !e.CanEdit && !e.Dirty && e.Patient.FullName == "Tên lúc chốt" &&
            e.Lines[0].Dosage == "Bản lưu" && api.Sent.Count == 0, "frozen snapshot");
    }

    private static async Task Catalog()
    {
        using var api = new Server { Stored = [Snapshot(A)], Catalog = [B] };
        var e = await api.Open();
        Check(e.Lines[0].Drug.Verified && api.Queries.Last().EndsWith("?q=MA1&after=MA0"), "exact code beyond first page");
        await e.SearchAsync("chat hai", null, default);
        Check(api.Queries.Last().EndsWith("?q=chat%20hai") && e.Next == "MA1", "q sent to server");
        var text = e.Catalog[0].IngredientsText;
        Check(text.Contains("Chất Một") && text.Contains("Chất Hai") && e.Lines[0].Drug.IngredientsText == text,
            "all components in results and on row");
        await e.SearchAsync("chat hai", e.Next, default);
        Check(api.Queries.Last().EndsWith("?q=chat%20hai&after=MA1"), "cursor");
        api.Catalog = [A with { Revision = 2, Ingredients = ["Công thức mới"] }];
        await e.SearchAsync("", null, default);
        Check(!e.Lines[0].Drug.Verified && e.Lines[0].Drug.IngredientsText.Contains("Chất Hai"), "no silent replacement");
        e.SetQuantity(0, "9");
        await e.SaveAsync(default);
        Check(api.Sent.Count == 0 && e.Warning?.Kind == RxWarningKind.IngredientsMissing, "stale formulation");
        e.Replace(0, e.Catalog[0]);
        Check(e.Lines[0].Dosage == "" && e.Lines[0].Quantity == "" && e.Lines[0].Drug.Verified, "re-enter dose after change");
    }

    private static async Task Drift()
    {
        using var api = new Server();
        var e = await api.Open();
        Add(e);
        api.Catalog = [A with { Revision = 3 }];
        await e.SaveAsync(default);
        Check(e.Dirty && api.Sent.Count == 0 && e.ErrorAt(0, "drug_code") != "", "detected before ordinary save");
        await e.SearchAsync("", null, default);
        e.Replace(0, e.Catalog[0]);
        e.SetDosage(0, "Đã rà lại");
        e.SetQuantity(0, "2");
        api.Delay = new(TaskCreationOptions.RunContinuationsAsynchronously);
        var saving = e.SaveAsync(default);
        await api.Entered.Task.WaitAsync(TimeSpan.FromSeconds(4));
        api.Catalog = [A with { Revision = 4, Ingredients = ["Thành phần mới"] }];
        api.Delay.SetResult();
        await saving;
        Check(!e.Dirty && api.Sent.Count == 1 && e.Status.Contains("kiểm tra ngay") &&
            e.Lines[0].Drug.IngredientsText.Contains("Thành phần mới"), "disclose race after confirmed save");
    }

    private static async Task Validation()
    {
        using var api = new Server();
        var e = await api.Open();
        Add(e);
        e.Add(e.Catalog[0]);
        e.SetQuantity(1, "1.5");
        e.SetDosage(1, " \u200B\u2060");
        await e.SaveAsync(default);
        Check(new[] { "drug_code", "dosage", "quantity" }.All(k => e.ErrorAt(1, k).Length > 0), "each field marked");
        e.Remove(1);
        e.SetDosage(0, new string('x', 501));
        e.SetQuantity(0, "100");
        await e.SaveAsync(default);
        Check(e.ErrorAt(0, "dosage") != "" && e.ErrorAt(0, "quantity") != "", "limits");
        e.Remove(0);
        await e.SaveAsync(default);
        Check(e.Dirty && api.Sent.Count == 0 && e.Status.Contains("ít nhất"), "empty order rejected locally");
    }

    private static async Task RowErrors()
    {
        using var api = new Server();
        var e = await api.Open();
        Add(e);
        Add(e, 1);
        var attempts = 0;
        foreach (var (code, field) in new[] { ("RX_LINE_INVALID", "quantity"), ("RX_LINE_INVALID", "dosage"),
            ("RX_DUPLICATE_DRUG", "drug_code"), ("RX_DRUG_NOT_FOUND", "drug_code") })
        {
            api.Reject = new { code, field, line = 2 };
            await e.SaveAsync(default);
            Check(e.ErrorAt(0, field) == "" && e.ErrorAt(1, field) != "" && e.Lines[1].Dosage == "Liều thử 1" &&
                  e.Lines[1].Quantity == "2" && e.Warning is null && e.Dirty && api.Sent.Count == ++attempts, code);
        }
    }

    private static async Task Gate(string code)
    {
        using var api = new Server { Gate = code };
        var e = await api.Open();
        Add(e);
        Add(e, 1);
        await e.SaveAsync(default);
        var warning = e.Warning!;
        var expected = code == Match ? RxWarningKind.Match : code == Review ? RxWarningKind.Review : RxWarningKind.Unknown;
        Check(warning.Kind == expected && warning.CanConfirm && warning.NeedsReason == (code != Review) &&
            !warning.ToString().Contains(Code) && e.Dirty && api.Sent.Count == 1, "explicit gate, no auto-PATCH");
        Plain(api.Sent[0]);
        Check(warning.Message.Contains("Chất Một") && warning.Message.Contains("Chất Hai") &&
            warning.Message.Contains("Chất Ba") && warning.Message.Contains("Liều thử 1"), "all rows");
        if (code == Match) Check(warning.Message.Contains("Dòng 1") && warning.Message.Contains("Hoạt chất trùng: Chất Hai"), "match");
        if (code != Unknown) Check(warning.Message.Contains(Detail), "verbatim allergy");
        if (code != Review)
            foreach (var reason in new[] { null, " ", "\u200B\u2060", new string('a', 501) })
                await e.ConfirmAsync(warning, reason, default);
        await e.ConfirmAsync(warning with { }, "Không đúng hộp", default);
        await e.SaveAsync(default);
        Check(api.Sent.Count == 1, "non-explicit path or invalid reason cannot advance");
        await e.ConfirmAsync(warning, "Đã kiểm tra", default);
        await e.ConfirmAsync(warning, "Đã kiểm tra", default);
        var body = api.Sent[1];
        Check(api.Sent.Count == 2 && !e.Dirty && e.Version == 1 && api.Reads == 2 &&
            e.Status.Contains("Đã lưu") && e.Warning is null, "one additional PATCH and authoritative reload");
        if (code == Review)
            Check(body.GetProperty("review_confirmation_token").GetString() == Code &&
                !body.TryGetProperty("confirmation_token", out _) && !body.TryGetProperty("override_reason", out _), "review only");
        else
            Check(body.GetProperty("confirmation_token").GetString() == Code &&
                body.GetProperty("override_reason").GetString() == "Đã kiểm tra" &&
                !body.TryGetProperty("review_confirmation_token", out _), "override only");
    }

    private static async Task Missing()
    {
        using var api = new Server { Catalog = [A, B with { IngredientsVerified = false }, A with { Code = "MA3", Ingredients = [] }] };
        var e = await api.Open();
        Check(!e.Catalog[1].Verified && e.Catalog[1].IngredientsText.Contains("Chất Ba") &&
            e.Catalog[1].IngredientsText.Contains("Chưa") && !e.Catalog[2].Verified &&
            e.Catalog[2].IngredientsText.Contains("Thiếu"), "unverified/empty");
        Add(e, 1);
        await e.SaveAsync(default);
        Check(api.Sent.Count == 0 && e.Warning is { Kind: RxWarningKind.IngredientsMissing, CanConfirm: false }, "local");
        e.Replace(0, e.Catalog[0]);
        e.SetDosage(0, "Thông tin mẫu");
        e.SetQuantity(0, "1");
        api.Reject = new { code = "RX_INGREDIENTS_MISSING", line = 1, field = "drug_code" };
        api.Status = 409;
        await e.SaveAsync(default);
        var warning = e.Warning!;
        await e.ConfirmAsync(warning, "Không được", default);
        Check(!warning.CanConfirm && warning.Message.Contains("MA1") && warning.Message.Contains("Dòng 1") &&
            !e.Lines[0].Drug.Verified && e.ErrorAt(0, "drug_code") != "" && api.Sent.Count == 1, "no override");
    }

    private static async Task Invalidation()
    {
        Action<PrescriptionEditor>[] edits = [e => e.SetDosage(0, "Đổi liều"), e => e.SetQuantity(0, "3"),
            e => e.Move(0, 1), e => e.Remove(1), e => e.Replace(1, e.Catalog[2]), e => e.Add(e.Catalog[2]),
            e => { e.SetDosage(0, "Đổi liều"); e.SetDosage(0, "Liều thử 0"); }, e => e.DismissWarning()];
        foreach (var gate in new[] { Review, Match })
        {
            for (var i = 0; i < edits.Length + 3; i++)
            {
                using var api = new Server { Catalog = [A, B, B with { Code = "MA3", Name = "Mẫu C" }] };
                var e = await api.Open();
                Add(e);
                Add(e, 1);
                api.Gate = gate;
                await e.SaveAsync(default);
                Check(e.Warning is { CanConfirm: true } && api.Sent.Count == 1, "real challenge before every mutation");
                var original = e.Warning!;
                var count = api.Sent.Count;
                if (i < edits.Length) edits[i](e);
                else
                {
                    api.DropGet = i != edits.Length;
                    if (i == edits.Length + 1) await e.LoadAsync(default);
                    else await e.SearchAsync("chat hai", null, default);
                }
                await e.ConfirmAsync(original, "Không dùng lại", default);
                Check(e.Warning is null && e.Dirty && api.Sent.Count == count, "old dialog revoked on mutation/GET");
                for (var j = 0; j < e.Lines.Count; j++)
                {
                    if (e.Lines[j].Dosage.Length == 0) e.SetDosage(j, "Liều khác");
                    if (e.Lines[j].Quantity.Length == 0) e.SetQuantity(j, "3");
                }
                api.Gate = gate;
                await e.SaveAsync(default);
                Check(api.Sent.Count == count + 1, "new explicit save after mutation");
                Plain(api.Sent.Last());
                await e.ConfirmAsync(original, "Không dùng lại", default);
                Check(api.Sent.Count == count + 1, "no stale callback on replacement prompt");
            }
        }
    }

    private static async Task Stale()
    {
        foreach (var code in new[] { "STALE_VERSION", "RX_CONFIRMATION_STALE" })
        {
            using var api = new Server { Gate = Match };
            var e = await api.Open();
            Add(e);
            await e.SaveAsync(default);
            var old = e.Warning!;
            api.Status = 409;
            api.Reject = new { code, review_confirmation_token = Code };
            await e.ConfirmAsync(old, "Lý do", default);
            var kind = code == "STALE_VERSION" ? RxWarningKind.VersionStale : RxWarningKind.ConfirmationStale;
            Check(e.Warning?.Kind == kind && !e.Warning.CanConfirm && !e.CanEdit && e.Dirty && e.NeedsReload, "stale");
            await e.ConfirmAsync(e.Warning!, null, default);
            e.DismissWarning();
            await e.SaveAsync(default);
            api.DropGet = true;
            await e.LoadAsync(default);
            Check(api.Sent.Count == 2 && e.Dirty && e.Lines[0].Dosage == "Liều thử 0" && !e.CanSave, "no overwrite/loss");
            api.Stored = [Snapshot(B)];
            await e.LoadAsync(default);
            e.SetQuantity(0, "4");
            await e.SaveAsync(default);
            Plain(api.Sent.Last());
            Check(api.Sent.Count == 3 && e.Lines[0].Drug.Code == B.Code && !e.Dirty, "reload then clean explicit save");
        }
    }

    private static async Task InvalidWarning()
    {
        foreach (var malformed in new[] { "drift", "wrong token" })
        {
            using var api = new Server { Gate = Review, Malformed = malformed };
            var e = await api.Open();
            Add(e);
            await e.SaveAsync(default);
            Check(e.NeedsReload && e.Warning?.CanConfirm != true && e.Dirty && api.Sent.Count == 1, "fail closed");
        }
    }

    private static async Task Failures()
    {
        using var api = new Server { Gate = Match };
        var e = await api.Open();
        Add(e);
        await e.SaveAsync(default);
        api.Reject = new { code = "RX_OVERRIDE_REASON", field = "override_reason" };
        api.Status = 422;
        await e.ConfirmAsync(e.Warning!, "Đã đối chiếu", default);
        Check(api.Sent.Count == 2 && e.Warning is null && e.Dirty && e.Status.Contains("lý do"), "422");
        api.DropPatch = true;
        await e.SaveAsync(default);
        Plain(api.Sent.Last());
        Check(api.Sent.Count == 3 && e.Warning is null && e.Dirty && e.Lines[0].Dosage == "Liều thử 0" &&
            !e.Status.Contains("Đã lưu") && e.Status.Contains("kết nối"), "no retry or false acknowledgement");
        api.Reject = new { code = "khong_phai_chu_luot" };
        api.Status = 403;
        await e.SaveAsync(default);
        await e.SaveAsync(default);
        Plain(api.Sent.Last());
        Check(api.Sent.Count == 4 && e.Warning is null && e.Dirty && !e.CanEdit && e.Status.Contains("phụ trách"), "403");
    }

    private static async Task Concurrent()
    {
        using var api = new Server { Delay = new(TaskCreationOptions.RunContinuationsAsynchronously) };
        var e = await api.Open();
        Add(e);
        var saving = e.SaveAsync(default);
        await api.Entered.Task.WaitAsync(TimeSpan.FromSeconds(4));
        await e.SaveAsync(default);
        e.SetQuantity(0, "5");
        Check(e.Busy && !e.CanEdit && e.Lines[0].Quantity == "2" && api.Sent.Count == 1, "no overlapping write");
        api.DropGet = true;
        api.Delay.SetResult();
        await saving;
        Check(e.NeedsReload && !e.CanSave && !e.Dirty && e.Version == 1 && e.Status.Contains("đã xác nhận lưu"), "ack + failed GET");
        await e.LoadAsync(default);
        Check(e.CanEdit && !e.Dirty && e.Version == 1 && api.Sent.Count == 1, "manual GET only");
    }

    private static Task Structure()
    {
        const string folder = "client/Shell/Pages/";
        var xml = XDocument.Load(folder + "PrescriptionPage.xaml");
        XNamespace x = "http://schemas.microsoft.com/winfx/2006/xaml";
        XElement Named(string name) => xml.Descendants().Single(n => (string?)n.Attribute(x + "Name") == name);
        Check(Named("MedicationRows").Ancestors().Contains(Named("RxScroll")) &&
              !Named("AllergyBanner").Ancestors().Contains(Named("RxScroll")), "scroll order, sticky banner");
        var ui = File.ReadAllText(folder + "PrescriptionPage.xaml.cs");
        var dialog = File.ReadAllText(folder + "PrescriptionWarningDialog.cs");
        var shell = File.ReadAllText("client/Shell/MainWindow.xaml.cs");
        Check(RxWarning.BackText == "Quay lại sửa đơn" && dialog.Contains("CloseButtonText = RxWarning.BackText") &&
            dialog.Contains("DefaultButton = ContentDialogButton.Close") && dialog.Contains("FindBackButton(dialog)") && dialog.Contains("safe.Focus(FocusState.Programmatic)") &&
            !dialog.Contains("PrimaryButtonText") && dialog.Contains("PreviewKeyDown") && dialog.Contains("PreviewKeyUp") &&
            dialog.Contains("VirtualKey.Enter") && dialog.Contains("args.Handled = true") &&
            dialog.Contains("SuppressEnter(explicitButton)") && dialog.Contains("explicitButton.Click +=") &&
            ui.Contains("SuppressEnter(SaveButton)"), "no default/Enter confirmation path");
        Check(ui.Contains("editor.ErrorAt") && ui.Contains("drug.IngredientsText") && ui.Contains("editor.Dirty") &&
            ui.Contains("editor.ConfirmAsync") && ui.Contains("editor.DismissWarning"), "editor binding");
        foreach (var term in new[] { "unitprice", "unit_price", "đơn giá", "thành tiền", "tồn kho", "thanh toán",
            "stock", "ShellPrint", "PrintManager" })
            Check(!(ui + xml).Contains(term, StringComparison.OrdinalIgnoreCase), "no commercial or printer surface");
        var start = shell.IndexOf("if (active == Screen.Prescription)", StringComparison.Ordinal);
        var end = shell.IndexOf("var document =", start, StringComparison.Ordinal);
        var preview = shell[start..end];
        Check(NavigationPolicy.Resolve(true, ["doctor"], Screen.Prescription, 4) == Shortcut.PrintPreview &&
            preview.Contains("return;") && preview.Contains("CloseButtonText") && !preview.Contains("PrimaryButtonText") &&
            !preview.Contains("printer.") && !preview.Contains("new ShellPrint"), "F4 sample only");
        return Task.CompletedTask;
    }

    private static RxSnapshot Snapshot(Drug d, string dosage = "Bản lưu", int quantity = 2) =>
        new(d.Code, d.Name, d.Ingredients.ToArray(), d.Strength, dosage, quantity, d.Revision);

    private sealed class Server : HttpMessageHandler
    {
        private readonly string bearer = new('c', 64);
        private ClinicSession? session;
        public int Owner = 4, Reads, ReadError, Status = 400;
        public bool Completed, MissingExam, DropGet, DropPatch;
        public List<string> Queries = [];
        public List<JsonElement> Sent = [];
        public Drug[] Catalog = [A, B];
        public RxSnapshot[]? Stored;
        public string? Gate, Malformed;
        public object? Reject;
        public TaskCompletionSource? Delay;
        public TaskCompletionSource Entered { get; } = new(TaskCreationOptions.RunContinuationsAsynchronously);
        private long version;

        public async Task<PrescriptionEditor> Open(bool success = true)
        {
            session = new ClinicSession(new Uri("https://clinic.internal"), this);
            await session.SignInAsync("test", "synthetic-only", default);
            var editor = new PrescriptionEditor(new ClinicApi(session), 7);
            await editor.LoadAsync(default);
            Check(editor.Loaded == success, "initial load");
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
            if (path == "/api/v2/login") return Reply(new { token = bearer });
            Check(r.Headers.Authorization?.Parameter == bearer && r.RequestUri.Scheme == "https", "HTTPS session");
            if (path == "/api/v2/session") return Reply(new { id = 4, display_name = "Bác sĩ thử", locked = false,
                roles = new[] { "doctor" } });
            if (r.Method == HttpMethod.Get)
            {
                if (DropGet) { DropGet = false; throw new HttpRequestException(); }
                if (path == "/api/v2/visits?id=7") return Reply(new { id = 7, patient_id = 9, version = 3,
                    doctor_id = Owner, service_date = "2026-12-13", status = Completed ? "completed" : "in_progress" });
                if (path == "/api/v2/exams?visit_id=7") return MissingExam ? MissingRecord() :
                    Reply(new { state = Completed ? "completed" : "draft", revision = Completed ? 1 : 0,
                        version = Completed ? 0 : 3, doctor_id = Owner, data = new
                        {
                            patient = new { code = "BN9", full_name = "Tên lúc chốt", service_date = "2026-12-13" },
                            diagnoses = Array.Empty<object>(), content = new { }
                        } });
                if (path == "/api/v2/patients?id=9") return Reply(new { id = 9, code = "BN9", full_name = "Tên hiện tại",
                    allergy = new { state = "none" } });
                if (path == "/api/v2/prescriptions?visit_id=7")
                {
                    Reads++;
                    if (ReadError != 0) return Reply(new { code = ReadError == 403 ? "khong_phai_chu_luot" : "OTHER" }, ReadError);
                    if (Stored is null) return MissingRecord();
                    if (version == 0) version = 1;
                    return Read();
                }
                Check(path.StartsWith("/api/v2/drugs?q="), "GET contract");
                Queries.Add(path);
                if (path.EndsWith("?q=MA1") && Catalog.Length == 1 && Catalog[0] == B)
                    return Reply(new { items = Array.Empty<Drug>(), next = "MA0" });
                if (path.EndsWith("?q=MA1&after=MA0") || path.EndsWith("?q=chat%20hai"))
                    return Reply(new { items = new[] { A }, next = "MA1" });
                return Reply(new { items = Catalog });
            }
            Check(r.Method == HttpMethod.Patch && path == "/api/v2/prescriptions", "only K8 PATCH");
            var body = JsonSerializer.Deserialize<JsonElement>(await r.Content!.ReadAsStringAsync(ct));
            Sent.Add(body);
            Entered.TrySetResult();
            if (Delay is not null) await Delay.Task.WaitAsync(ct);
            if (DropPatch) { DropPatch = false; throw new HttpRequestException(); }
            if (Reject is { } problem) { Reject = null; return Reply(problem, Status); }
            Check(body.GetProperty("version").GetInt64() == version && body.GetProperty("visit_id").GetInt64() == 7,
                "same visit, loaded version");
            var items = body.GetProperty("items").Deserialize<RxRequest[]>(ClinicApi.Json)!
                .Select(i => Snapshot(Catalog.Single(d => d.Code == i.DrugCode), i.Dosage, i.Quantity)).ToArray();
            if (Gate is { } code)
            {
                Gate = null;
                if (Malformed == "drift") items[0] = items[0] with { CatalogRevision = 20 };
                var review = code == Review && Malformed != "wrong token";
                var blocks = code == Match ? new[] { new RxBlock(1, A.Code, A.Name, false, ["Chất Hai"]) }
                    : code == Unknown ? items.Select((s, i) => new RxBlock(i + 1, s.DrugCode, s.Name, false, [])).ToArray() : [];
                return Reply(new { code, allergy_state = "present", allergy = new { state = "present",
                    details = code == Unknown ? "…" : Detail }, blocking_lines = blocks, review_items = items,
                    confirmation_token = review ? null : Code, review_confirmation_token = review ? Code : null }, 409);
            }
            version++;
            Stored = items;
            return Read();
        }

        private HttpResponseMessage Read() => Reply(new { visit_id = 7, version, items = Stored });
        private static HttpResponseMessage MissingRecord() => Reply(new { code = "RECORD_NOT_FOUND" }, 404);
        private static HttpResponseMessage Reply(object payload, int status = 200) => new((HttpStatusCode)status)
        {
            Content = new StringContent(JsonSerializer.Serialize(payload, ClinicApi.Json), Encoding.UTF8, "application/json")
        };
    }
}
