using System.Net;
using System.Security.Cryptography;
using System.Text.Json;
using MinhDuc.Core;

// K20: synthetic identities, labels and bytes only. The server suite covers real image codecs.
internal static class K20Cases
{
    public static IEnumerable<(string, Func<Task>)> All()
    {
        yield return ("K20: imaging_tech / doctor enter; review restricted to doctors; PDF navigation scoped", Roles);
        yield return ("KN1: ECG-only confirmed PDF upload, boundaries and lock after submission", EcgUpload);
        yield return ("KN1: ECG PDF audited view/download, hash mismatch denies approval", EcgRead);
        yield return ("K20: bounded upload via HTTPS; no file name, payment check or client hash", Upload);
        yield return ("K20: audited, uncached preview requires matching image, server verdict and SHA-256", Preview);
        yield return ("K20: no invented template; partial draft saved with no image; exact sections", Draft);
        yield return ("K20: submit requires conclusion, mandatory sections and same-order images", Submit);
        yield return ("K20: original template after reimport, ordering, detach and version guards", Images);
        yield return ("K20: review by separate doctor only, including prior editors", Review);
        yield return ("KN1: self-approval only for the submitting ultrasound doctor when enabled", Ultrasound);
        yield return ("KN1: self-approved label comes from the historical snapshot, not today's switch", UltrasoundLabel);
        yield return ("KN1: manager-only ultrasound switch with version-checked confirmation", UltrasoundManager);
        yield return ("K20: adjustment reason, historical snapshot and unmodified official", Adjust);
        yield return ("K20: cancel, lost reply, double click and stale write never replay", Conflict);
        yield return ("K20: WinUI preview in memory, safe confirmation, dirty guard, no local print rendering", Layout);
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

    private static readonly byte[] Fake = "K20-GIA"u8.ToArray();
    private static readonly string A = new('a', 32), B = new('b', 32);
    private static readonly string Hash = Convert.ToHexStringLower(SHA256.HashData(Fake));

    private static async Task Roles()
    {
        foreach (var role in AccountRules.Roles.Keys)
        {
            using var server = new Server();
            var desk = await server.Open(role);
            if (role is "imaging_tech" or "doctor")
            {
                await Select(desk);
                if (role == "imaging_tech") await Reject<ImagingError>(() => desk.LoadAsync(true, null, default));
            }
            else await Reject<ImagingError>(() => desk.LoadAsync(false, null, default));
            Check(server.Writes == 0 && NavigationPolicy.CanPrint(Screen.Imaging, [role]) == (role is "doctor" or "imaging_tech"), role);
        }
    }

    private static async Task EcgUpload()
    {
        using var server = new Server();
        var desk = await server.Open("imaging_tech");
        await Select(desk);
        await Reject<ImagingError>(() => desk.UploadEcgAsync(Fake, "gia.pdf", default));
        server.Modality = "ecg";
        await Select(desk);
        await Reject<ImagingError>(() => desk.UploadEcgAsync(Fake, "gia.exe", default));
        await Reject<ImagingError>(() => desk.UploadEcgAsync(new byte[ImagingDesk.MaxEcg + 1], "gia.pdf", default));
        server.Accept = false;
        Check(await desk.UploadEcgAsync(Fake, "gia.pdf", default) == null && server.Writes == 0, "cancel");
        server.Accept = true;
        Check(await desk.UploadEcgAsync(Fake, "gia.pdf", default) == A && server.Last == "imaging/ecg" &&
            server.Body.GetProperty("file_name").GetString() == "gia.pdf" &&
            server.Body.GetProperty("declared_mime").GetString() == "application/pdf", "PDF upload");
        server.Stage = "submitted";
        await Select(desk);
        await Reject<ImagingError>(() => desk.UploadEcgAsync(Fake, "gia.pdf", default));
        Check(server.Writes == 1, "no late uploads or retries");
    }

    private static async Task EcgRead()
    {
        using var server = new Server { Modality = "ecg", Stage = "submitted", HasEcgFile = true };
        var desk = await server.Open("doctor");
        var detail = await Select(desk, true);
        var file = detail.EcgFiles.Single();
        await Reject<ImagingError>(() => desk.ReadEcgAsync(file with { OrderId = 99 }, false, default));
        server.ViewMode = "wrong bytes";
        await Reject<ImagingError>(() => desk.ReadEcgAsync(file, false, default));
        Check(!desk.CanApprove, "integrity failure");
        server.ViewMode = "verified";
        foreach (bool download in new[] { false, true })
            Check((await desk.ReadEcgAsync(file, download, default)).SequenceEqual(Fake) &&
                server.Last.EndsWith(download ? "purpose=download" : "purpose=view"), "private PDF link");
        Check(desk.CanApprove && server.Views == 3 && server.Writes == 0, "audited preview / download");
    }

    private static async Task Upload()
    {
        foreach (var role in new[] { "imaging_tech", "doctor" })
        {
            using var server = new Server();
            var desk = await server.Open(role);
            await Select(desk);
            await Reject<ImagingError>(() => desk.UploadAsync([], ".jpg", default));
            await Reject<ImagingError>(() => desk.UploadAsync(new byte[ImagingDesk.MaxUpload + 1], ".jpg", default));
            await Reject<ImagingError>(() => desk.UploadAsync(Fake, ".exe", default));
            Check(await desk.UploadAsync(Fake, ".JpEg", default) == A, "upload acknowledgement");
            Check(server.Last == "imaging/images" && server.Writes == 1 && server.Body.EnumerateObject().Count() == 3 &&
                server.Body.GetProperty("declared_mime").GetString() == "image/jpeg" &&
                server.Body.GetProperty("data_base64").GetBytesFromBase64().SequenceEqual(Fake) &&
                server.Body.GetProperty("order_id").GetInt64() == 3, "minimal upload");
        }
    }

    private static async Task Preview()
    {
        using var server = new Server { Stage = "submitted" };
        var desk = await server.Open("doctor");
        var info = await Select(desk, true);
        var image = info.Image(A);
        Check(desk.Integrity(A) is null && desk.CanApprove, "not yet viewed");
        await Reject<ImagingError>(() => desk.ViewAsync(image with { Id = B }, default));
        foreach (var mode in new[] { "corrupt", "wrong bytes", "wrong id" })
        {
            server.ViewMode = mode;
            await Reject<ImagingError>(() => desk.ViewAsync(image, default));
            Check(!desk.CanApprove && desk.Integrity(A) == false, "blocked preview and approval");
        }
        server.ViewMode = "verified";
        for (var i = 0; i < 2; i++)
            Check((await desk.ViewAsync(image, default)).SequenceEqual(Fake), "preview bytes");
        Check(desk.Integrity(A) == true && desk.CanApprove && server.Views == 5 && server.Writes == 0, "audited views");
    }

    private static async Task Draft()
    {
        using var server = new Server { MissingTemplate = true };
        var desk = await server.Open("imaging_tech");
        var info = await Select(desk);
        Check(info.Templates.Length == 0, "no local template");
        await Reject<ImagingError>(() => Task.FromResult(desk.Edit(new ImagingTemplate("GIA", "GIẢ", []))));
        server.MissingTemplate = false;
        info = await Select(desk);
        var draft = desk.Edit(info.Templates.Single());
        draft.Fields["first"] = "GIẢ";
        Check(await desk.SaveAsync(draft, false, default) == 45, "draft acknowledged");
        Check(server.Last == "imaging/reports" && server.Writes == 1 &&
            server.Body.GetProperty("image_ids").GetArrayLength() == 0 && !server.Body.GetProperty("submit").GetBoolean() &&
            server.Body.GetProperty("fields").GetProperty("first").GetString() == "GIẢ" &&
            server.Body.GetProperty("template_code").GetString() == "FAKE" &&
            server.Body.GetProperty("expected_template_id").GetInt64() == 51, "partial draft pins seen import");
    }

    private static async Task Submit()
    {
        using var server = new Server();
        var desk = await server.Open("doctor");
        var info = await Select(desk);
        var draft = desk.Edit(info.Templates.Single());
        Task<long?> Send() => desk.SaveAsync(draft, true, default);
        draft.Fields["conclusion"] = "GIẢ";
        draft.ImageIds.Add(A);
        await Reject<ImagingError>(Send);
        draft.Fields["first"] = "GIẢ";
        draft.Fields["conclusion"] = "  ";
        await Reject<ImagingError>(Send);
        draft.Fields["conclusion"] = "GIẢ";
        draft.ImageIds.Clear();
        await Reject<ImagingError>(Send);
        draft.ImageIds.Add(new string('0', 32));
        await Reject<ImagingError>(Send);
        draft.ImageIds[0] = A;
        draft.ImageIds.Add(A);
        await Reject<ImagingError>(Send);
        draft.ImageIds.Clear();
        draft.ImageIds.AddRange([B, A]);
        await Send();
        Check(server.Writes == 1 && server.Body.GetProperty("submit").GetBoolean() &&
            server.Body.GetProperty("image_ids")[0].GetString() == B &&
            server.Body.GetProperty("image_ids")[1].GetString() == A, "ordered submission");
    }

    private static async Task Images()
    {
        using var server = new Server { Stage = "draft" };
        var desk = await server.Open("imaging_tech");
        var info = await Select(desk);
        await Reject<ImagingError>(() => Task.FromResult(desk.Edit(info.Templates.Single())));
        var draft = desk.Edit(info.Pending!.Template);
        Check(draft.Template.Name == "GIẢ CŨ" && draft.ImageIds.SequenceEqual([A]), "pinned template");
        draft.ImageIds.Clear();
        draft.ImageIds.Add(B);
        await desk.SaveAsync(draft, true, default);
        Check(server.Body.GetProperty("expected_version_id").GetInt64() == 35 &&
            !server.Body.TryGetProperty("expected_official_id", out _) &&
            !server.Body.TryGetProperty("expected_template_id", out _) &&
            server.Body.GetProperty("image_ids").GetArrayLength() == 1 &&
            server.Body.GetProperty("image_ids")[0].GetString() == B && info.Pending.ImageIds.Single() == A,
            "detach did not mutate old version");
    }

    private static async Task Review()
    {
        foreach (var (role, author, prior, allowed) in new[] {
            ("doctor", 1, false, false), ("doctor", 2, true, false),
            ("imaging_tech", 2, false, false), ("doctor", 2, false, true) })
        {
            using var server = new Server { Stage = "submitted", Author = author, PriorEditor = prior };
            var desk = await server.Open(role);
            await Select(desk, role == "doctor");
            Check(desk.CanApprove == allowed, "review role");
            if (allowed)
            {
                Check(await desk.ApproveAsync(default) == 35 && server.Last == "imaging/approve" &&
                    server.Body.GetProperty("version_id").GetInt64() == 35 &&
                    server.Body.EnumerateObject().Count() == 2, "approval");
            }
            else await Reject<ImagingError>(() => desk.ApproveAsync(default));
            Check(server.Writes == (allowed ? 1 : 0), "no unauthorized call");
        }
    }

    private static async Task Ultrasound()
    {
        foreach (var (role, modality, enabled, author, prior, self) in new[] {
            ("doctor","ultrasound",true,1,false,true), ("doctor","ultrasound",false,1,false,false),
            ("doctor","ultrasound",true,2,true,false), ("doctor","imaging",true,1,false,false),
            ("doctor","ecg",true,1,false,false), ("imaging_tech","ultrasound",true,1,false,false) })
        {
            using var server = new Server { Stage = "submitted", Author = author, PriorEditor = prior,
                Modality = modality, UltrasoundEnabled = enabled };
            var desk = await server.Open(role);
            await Select(desk, role == "doctor");
            Check(desk.IsSelfApproval == self && desk.CanApprove == self, "doctor + own + ultrasound + enabled");
            if (self)
            {
                server.Accept = false;
                Check(await desk.ApproveAsync(default) is null && server.Writes == 0, "cancel safe");
                server.Accept = true;
                Check(await desk.ApproveAsync(default) == 35 && server.Confirmation.Contains("TỰ DUYỆT") &&
                    server.Body.EnumerateObject().Count() == 2 && server.Writes == 1,
                    "explicit confirmation; no client-provided approval flags");
            }
            else await Reject<ImagingError>(() => desk.ApproveAsync(default));
        }
    }

    private static async Task UltrasoundLabel()
    {
        foreach (var self in new[] { false, true })
        {
            using var server = new Server { Official = true, SelfApproved = self, Modality = "ultrasound",
                UltrasoundEnabled = !self };
            var detail = await Select(await server.Open("doctor"));
            Check(detail.Official!.Audit.Contains("TỰ DUYỆT") == self &&
                detail.History.Single().Audit.Contains("TỰ DUYỆT") == self, "pinned approval label");
        }
        using var invalid = new Server { Official = true, SelfApproved = true, Modality = "imaging" };
        await Reject<JsonException>(async () => await Select(await invalid.Open("doctor")));
    }

    private static async Task UltrasoundManager()
    {
        using var server = new Server();
        var api = await server.OpenApi("manager");
        var flag = await api.UltrasoundSettingsAsync(default);
        var changed = await api.ChangeUltrasoundSettingsAsync(flag, default);
        Check(flag.Enabled && !changed.Enabled && server.Body.GetProperty("expected_version").GetInt64() == 1 &&
            !server.Body.GetProperty("enabled").GetBoolean() && server.Writes == 1, "turn off by revision");
        var doctor = await server.OpenApi("doctor");
        await Reject<ClinicProblem>(() => doctor.ChangeUltrasoundSettingsAsync(flag,default));
        Check(server.Writes == 1, "no doctor write");
        var page = File.ReadAllText("client/Shell/Pages/PracticePage.cs");
        Check(page.Contains("SuppressEnter(ultrasound)") && page.Contains("ConfigureUltrasoundAsync") &&
            page.Contains("AccountConfirmation.ShowAsync") && page.Contains("ChangeUltrasoundSettingsAsync"),
            "manager control uses explicit confirmation");
    }

    private static async Task Adjust()
    {
        using var server = new Server { Official = true };
        var desk = await server.Open("doctor");
        var info = await Select(desk);
        var current = info.Official!;
        Check(!desk.CanApprove && current.Snapshot!.Label.Contains("GIẢ CŨ") &&
            current.Snapshot.Images[0].Sha256 == Hash && info.History.Single().Id == 30, "official snapshot");
        var draft = desk.Edit(current.Template);
        draft.Fields["conclusion"] = "GIẢ MỚI";
        draft.Reason = "  ";
        await Reject<ImagingError>(() => desk.SaveAsync(draft, false, default));
        draft.Reason = " Lý do GIẢ ";
        await desk.SaveAsync(draft, true, default);
        Check(server.Writes == 1 && current.Fields["conclusion"] == "GIẢ" &&
            server.Body.GetProperty("reason").GetString() == "Lý do GIẢ" &&
            server.Body.GetProperty("expected_version_id").GetInt64() == 30 &&
            server.Body.GetProperty("expected_official_id").GetInt64() == 30, "revision guards");
    }

    private static async Task Conflict()
    {
        foreach (var fail in new[] { 409, 503 })
        {
            using var server = new Server { Accept = false };
            var desk = await server.Open("doctor");
            var info = await Select(desk);
            var draft = desk.Edit(info.Templates.Single());
            draft.Fields["conclusion"] = "Nội dung GIẢ đang soạn";
            Task<long?> Send() => desk.SaveAsync(draft, false, default);
            Check(await Send() is null && !desk.NeedsReload && server.Writes == 0, "cancel");
            server.Block = new();
            server.Fail = fail;
            var sending = Send();
            await Reject<ImagingError>(Send);
            server.Block.SetResult(true);
            if (fail == 409)
            {
                try { await sending; throw new InvalidOperationException("Expected a template conflict"); }
                catch (ClinicProblem e)
                {
                    Check(e.Problem?.Code == "IMAGING_TEMPLATE_CHANGED" &&
                        ImagingError.Explain(e).Contains("Mẫu CĐHA đã thay đổi") &&
                        ImagingError.Explain(e).Contains("tải lại"), "specific template conflict with reload guidance");
                }
            }
            else await Reject<HttpRequestException>(() => sending);
            Check(draft.Fields["conclusion"] == "Nội dung GIẢ đang soạn" &&
                server.Body.GetProperty("expected_template_id").GetInt64() == 51, "keep draft and never switch IDs");
            await Reject<ImagingError>(Send);
            Check(desk.NeedsReload && server.Writes == 1, "no replay");
        }
    }

    private static Task Layout()
    {
        var page = File.ReadAllText("client/Shell/Pages/ImagingPage.cs");
        var shell = File.ReadAllText("client/Shell/MainWindow.xaml.cs");
        Check(page.Contains("AccountConfirmation.ShowAsync") && page.Contains("SuppressEnter(button)") &&
            page.Contains("InMemoryRandomAccessStream") && page.Contains("ZeroMemory(bytes)") &&
            page.Contains("SHA-256") && page.Contains("Gỡ khỏi phiếu") && page.Contains("Lịch sử phiên bản") &&
            !page.Contains("Clipboard") && !page.Contains("new ReceiptPrint(") && !page.Contains("UriSource"), "safe UI");
        Check(shell.Contains("new ImagingPage(") && shell.Contains("imagingPage?.ConfirmLeaveAsync") &&
            shell.Contains("imagingPage?.Dispose()"), "reachable and dirty guard");
        return Task.CompletedTask;
    }

    private static async Task<ImagingDetail> Select(ImagingDesk desk, bool review = false)
    {
        await desk.LoadAsync(review, null, default);
        await desk.OpenAsync(desk.Orders.Single(), default);
        return desk.Selected!;
    }

    private sealed class Server : HttpMessageHandler
    {
        private string role = "";
        public string? Stage;
        public bool HasEcgFile;
        public bool MissingTemplate, Official, PriorEditor, SelfApproved, UltrasoundEnabled;
        public string Modality = "imaging", Confirmation = "";
        public int Author = 2, Writes, Views, Fail;
        public string Last = "", ViewMode = "verified";
        public bool Accept = true;
        public JsonElement Body;
        public TaskCompletionSource<bool>? Block;
        private readonly HashSet<string> keys = [];

        public async Task<ImagingDesk> Open(string role) =>
            new(await OpenApi(role), (title, message, action) =>
            {
                Confirmation = title + message + action;
                return Block?.Task ?? Task.FromResult(Accept);
            });

        public async Task<ClinicApi> OpenApi(string role)
        {
            this.role = role;
            var session = new ClinicSession(new Uri("https://clinic.invalid"), this);
            await session.SignInAsync("synthetic", "synthetic-only", default);
            return new ClinicApi(session);
        }

        private static object Image(string id) => new { id, mime = "image/png", width = 2, height = 3, sha256 = Hash };
        private static object Ecg() => new { id = B, order_id = 3, file_name = "gia.pdf",
            byte_size = Fake.Length, pages = 1, sha256 = Hash };
        private object Detail()
        {
            object Template(string label) => new { code = "FAKE", name = label,
                import_id = label == "GIẢ MỚI" ? 51 : 49, sections = new[] {
                new { key = "first", label = "A GIẢ", required = true },
                new { key = "conclusion", label = "B GIẢ", required = true } } };
            object Version(int id, string status, int author) => new
            {
                id, status, template = Template("GIẢ CŨ"), fields = new { first = "GIẢ A", conclusion = "GIẢ" },
                image_ids = HasEcgFile ? Array.Empty<string>() : [A], entered_by = author, entered_at = 100,
                approved_by = status == "approved" ? (SelfApproved ? author : 3) : (int?)null,
                approved_at = status == "approved" ? 200 : (int?)null,
                snapshot = status == "approved" ? new
                {
                    patient = new { code = "BN-GIA", full_name = "GIẢ CŨ" },
                    order = new { id = 3, visit_id = 9, service_code = "0000001", service_name = "CĐHA GIẢ" },
                    self_approved = SelfApproved, modality = Modality,
                    ultrasound_self_approval_enabled = SelfApproved, images = new[] { Image(A) }
                } : null
            };
            var official = Official ? Version(30, "approved", 2) : null;
            var pending = Stage is null ? null : Version(35, Stage, Author);
            var history = new List<object>();
            if (pending is not null) history.Add(pending);
            if (PriorEditor) history.Add(Version(32, "draft", 1));
            if (official is not null) history.Add(official);
            return new
            {
                id = 3, visit_id = 9, service_code = "0000001", service_name = "CĐHA GIẢ", patient_name = "BN GIẢ",
                modality = Modality, ultrasound_self_approval_enabled = UltrasoundEnabled,
                ecg_files = HasEcgFile ? new[] { Ecg() } : Array.Empty<object>(),
                templates = MissingTemplate ? Array.Empty<object>() : [Template("GIẢ MỚI")],
                images = new[] { Image(A), Image(B) }, official, pending, history
            };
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
                if (Last == "imaging/ultrasound-settings") return Reply(new { enabled = true, version = 1 });
                if (Last == "imaging/orders?queue=entry&limit=30" ||
                    role == "doctor" && Last == "imaging/orders?queue=review&limit=30")
                    return Reply(new { items = new[] { new { id = 3, visit_id = 9, patient_name = "BN GIẢ",
                        service_code = "0000001", service_name = "CĐHA GIẢ", pending = Stage == "submitted" } } });
                if (Last == "imaging/order?order_id=3") return Reply(Detail());
                if (Last.StartsWith($"imaging/ecg-file?file_id={B}&purpose="))
                {
                    Views++;
                    return Reply(new { integrity = "verified", file = Ecg(),
                        data_base64 = ViewMode == "wrong bytes" ? new byte[] { 1 } : Fake });
                }
                Check(Last == $"imaging/image?image_id={A}&purpose=view", "view purpose");
                Views++;
                if (ViewMode == "corrupt") return Reply(new { integrity = "corrupt" });
                return Reply(new { integrity = "verified", image = Image(ViewMode == "wrong id" ? B : A),
                    data_base64 = ViewMode == "wrong bytes" ? new byte[] { 1 } : Fake });
            }
            var key = req.Headers.GetValues("Idempotency-Key").Single();
            Check(req.Method == HttpMethod.Post && keys.Add(key) && key.Length == 32 && key.All(Uri.IsHexDigit), "key");
            Writes++;
            using var doc = JsonDocument.Parse(await req.Content!.ReadAsByteArrayAsync(ct));
            Body = doc.RootElement.Clone();
            if (Fail == 409) return Reply(new { code = "IMAGING_TEMPLATE_CHANGED" }, 409);
            if (Fail == 503) throw new HttpRequestException();
            if (Last == "imaging/ultrasound-settings") return Reply(new { enabled = false, version = 2 });
            if (Last is "imaging/images" or "imaging/ecg") return Reply(new { id = A });
            return Reply(new { id = Last == "imaging/approve" ? 35 : 45 });
        }
    }
}
