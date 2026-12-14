using System.Net;
using System.Text.Json;
using MinhDuc.Core;

internal static class K21Cases
{
    public static IEnumerable<(string, Func<Task>)> All()
    {
        yield return ("K21: all sources resolve paper on the server, three refund sources share one setting", Documents);
        yield return ("K21: manager reads ten defaults, changes them together, can choose F4", Settings);
        yield return ("K21: settings role gate, invalid batches and malformed replies fail closed", SettingsSafety);
        yield return ("K21: paper pinned between preview and issuance, no cross-dialog override", Scope);
        yield return ("K21: preview, issue and reissue bind server paper for every source", PaperRoundTrip);
        yield return ("K21: invalid and mismatched sizes fail closed; dimensions exact, portrait only", InvalidPaper);
        yield return ("K21: preview does not issue; original, reprint and no duplicate request", Issue);
        yield return ("K21: stale or lost issuance never retried; errors remain distinct", Failure);
        yield return ("K26: member-bound provisional form on A4 only, no added fields, preview/issue/reprint", GroupForm);
        yield return ("K26: roster and finance roles remain distinct, including fixed A4 and failure paths", GroupFormSafety);
        yield return ("K21: native in-memory PDF and A4/A5/F4 safety without client stamp", Structure);
    }

    private static void Check(bool ok, string detail)
    { if (!ok) throw new Exception(detail); }

    private static async Task Reject<T>(Func<Task> action) where T : Exception
    {
        try { await action(); }
        catch (T) { return; }
        throw new Exception($"Expected {typeof(T).Name}");
    }

    private static readonly string[] Sources =
    [
        "exam", "prescription", "lab", "imaging", "service_receipt", "drug_receipt",
        "cls_order", "cls_receipt", "refund", "service_refund", "drug_refund", "settlement"
    ];

    private static async Task Documents()
    {
        using var mock = new PrintServer();
        using var session = await Open(mock);
        var api = new ClinicApi(session);
        foreach (var kind in Enum.GetValues<PrintKind>().Where(k => k is not (PrintKind.Appointment or PrintKind.KskReceipt or PrintKind.KskForm03)))
        {
            using var preview = await api.PreviewPrintAsync(kind, 91, default);
            Check(mock.Last == "printing/preview?kind=" + Sources[(int)kind] + "&id=91" &&
                preview.Paper == PrintPaper.A4 && !preview.Issued && preview.Data.SequenceEqual(PrintServer.Bytes), "server default");
        }
        mock.Defaults["refund"] = "F4";
        foreach (var kind in new[] { PrintKind.Refund, PrintKind.DrugRefund, PrintKind.ServiceRefund })
        {
            using var p = await api.PreviewPrintAsync(kind, 91, default);
            Check(p.Paper == PrintPaper.F4 && mock.Last == $"printing/preview?kind={Sources[(int)kind]}&id=91",
                "shared paper but distinct refund IDs");
        }
        Check(mock.Writes == 0 && mock.Reads == Sources.Length + 3 && mock.SettingsReads == 0, "preview needs no manager access");
    }

    private static async Task Settings()
    {
        using var mock = new PrintServer { Role = "manager" };
        using var session = await Open(mock);
        var api = new ClinicApi(session);
        var current = await api.ReadPaperDefaultsAsync(default);
        Check(current.Length == 10 && current.Select(x => x.Label).Distinct().Count() == 10 &&
            current.All(x => x.Paper == PrintPaper.A4), "ten A4 defaults");
        var changed = current.Select(x => x with { Paper = PrintPaper.F4 }).ToArray();
        var saved = await api.SavePaperDefaultsAsync(changed, default);
        Check(mock.SettingsReads == 1 && mock.Patches == 1 && mock.Body.GetProperty("items").GetArrayLength() == 10 &&
            saved.SequenceEqual(changed), "one atomic request, full response");
        saved = await api.SavePaperDefaultsAsync([new(PrintKind.ClsOrder, PrintPaper.A4), new(PrintKind.Exam, PrintPaper.A5)], default);
        Check(mock.Patches == 2 && mock.Body.GetProperty("items").GetArrayLength() == 2 &&
            mock.Defaults["cls_order"] == "A4" && mock.Defaults["exam"] == "A5" &&
            saved.Count(x => x.Paper == PrintPaper.F4) == 8, "PATCH only changed rows");
    }

    private static async Task SettingsSafety()
    {
        foreach (var role in new[] { "doctor", "reception", "admin", "lab_tech", "imaging_tech", "stockkeeper" })
        {
            using var denied = new PrintServer { Role = role };
            using var signedIn = await Open(denied);
            var printer = new ClinicApi(signedIn);
            await Reject<ClinicProblem>(() => printer.ReadPaperDefaultsAsync(default));
            await Reject<ClinicProblem>(() => printer.SavePaperDefaultsAsync([new(PrintKind.Exam, PrintPaper.F4)], default));
            Check(!NavigationPolicy.Allows(Screen.PaperDefaults, [role]) && denied.SettingsReads == 0 && denied.Patches == 0,
                "no access to settings: " + role);
        }
        using var mock = new PrintServer { Role = "manager" };
        using var session = await Open(mock);
        var api = new ClinicApi(session);
        var valid = new PaperDefault(PrintKind.Exam, PrintPaper.A5);
        foreach (PaperDefault[] batch in new PaperDefault[][] { [], [valid, valid], [valid, new(PrintKind.Lab, (PrintPaper)27)],
            [new(PrintKind.DrugRefund, PrintPaper.A4)] })
            await Reject<ArgumentException>(() => api.SavePaperDefaultsAsync(batch, default));
        Check(mock.Patches == 0, "invalid edits never sent");
        mock.Fail = 403;
        await Reject<ClinicProblem>(() => api.SavePaperDefaultsAsync([valid], default));
        Check(mock.Patches == 1 && mock.Defaults["exam"] == "A4", "permission lost: no retry");
        mock.Fail = 0;
        mock.Defaults["exam"] = "0";
        await Reject<JsonException>(() => api.ReadPaperDefaultsAsync(default));
        await Reject<DocumentPrintError>(() => api.PreviewPrintAsync(PrintKind.Exam, 1, default));
        mock.Defaults.Remove("exam");
        await Reject<JsonException>(() => api.ReadPaperDefaultsAsync(default));
        mock.Defaults.Add("service_refund", "A4");
        await Reject<JsonException>(() => api.ReadPaperDefaultsAsync(default));
    }

    private static async Task Scope()
    {
        using var mock = new PrintServer();
        using var session = await Open(mock);
        var api = new ClinicApi(session);
        mock.Defaults["exam"] = "F4";
        using var preview = await api.PreviewPrintAsync(PrintKind.Exam, 12, default);
        mock.Defaults["exam"] = "A5";
        using var issue = await api.IssuePrintAsync(preview, default);
        Check(issue.Paper == PrintPaper.F4 && mock.Body.GetProperty("paper").GetString() == "F4",
            "a later manager change does not alter a preview being issued");
        using var next = await api.PreviewPrintAsync(PrintKind.Exam, 12, default);
        using var manual = await api.PreviewPrintAsync(PrintKind.Exam, 12, default, PrintPaper.A4);
        using var copy = await api.IssuePrintAsync(manual, default);
        using var reopened = await api.PreviewPrintAsync(PrintKind.Exam, 12, default);
        Check(next.Paper == PrintPaper.A5 && copy.Paper == PrintPaper.A4 && copy.Reprint &&
            reopened.Paper == PrintPaper.A5 && mock.Patches == 0 && mock.Writes == 2,
            "explicit override wins only in that dialog and does not change the default");
    }

    private static async Task PaperRoundTrip()
    {
        foreach (var kind in Enum.GetValues<PrintKind>().Where(k => k is not (PrintKind.Appointment or PrintKind.KskReceipt or PrintKind.KskForm03)))
        {
            using var mock = new PrintServer();
            using var session = await Open(mock);
            var api = new ClinicApi(session);
            foreach (var paper in new[] { PrintPaper.A5, PrintPaper.F4, PrintPaper.A4 })
            {
                using var p = await api.PreviewPrintAsync(kind, 37, default, paper);
                Check(mock.Last == $"printing/preview?kind={Sources[(int)kind]}&id=37&paper={paper}" &&
                    p.Paper == paper && mock.Writes == p.Count, "right kind and paper on GET");
                using var issued = await api.IssuePrintAsync(p, default);
                Check(issued.Paper == paper && issued.Reprint == (p.Count > 0) &&
                    mock.Body.GetProperty("paper").GetString() == paper.ToString() &&
                    mock.Body.GetProperty("kind").GetString() == Sources[(int)kind] &&
                    mock.Body.GetProperty("id").GetInt64() == 37, "POST bound to actual preview and format");
            }
            Check(mock.Writes == 3 && mock.Reads == 3, "no replay or count reset on paper change");
        }
    }

    private static async Task InvalidPaper()
    {
        foreach (var (paper, width, height) in new[] { (PrintPaper.F4, 210, 330), (PrintPaper.A4, 210, 297), (PrintPaper.A5, 148, 210) })
        {
            const double dip = 96 / 25.4;
            Check(paper.Millimetres() == (width, height) && paper.Matches(width * dip, height * dip) &&
                !paper.Matches(height * dip, width * dip) && !paper.Matches(width * dip, (height + 2) * dip),
                "PDF and driver must match portrait " + paper);
        }
        using var mock = new PrintServer();
        using var session = await Open(mock);
        var api = new ClinicApi(session);
        await Reject<DocumentPrintError>(() => api.PreviewPrintAsync(PrintKind.Lab, 1, default, (PrintPaper)123));
        Check(mock.Reads == 0 && mock.Writes == 0, "unsupported format never sent");
        mock.WrongPaper = true;
        await Reject<DocumentPrintError>(() => api.PreviewPrintAsync(PrintKind.Lab, 1, default, PrintPaper.A4));
        mock.WrongPaper = false;
        using var ticket = await api.PreviewPrintAsync(PrintKind.Lab, 1, default, PrintPaper.A4);
        mock.WrongPaper = true;
        await Reject<DocumentPrintError>(() => api.IssuePrintAsync(ticket, default));
        await Reject<DocumentPrintError>(() => api.IssuePrintAsync(ticket, default));
        Check(mock.Writes == 1 && new ClinicProblem(400,
            new ApiProblem { Code = "INVALID_FIELD", Field = "paper" }).UserMessage.Contains("khổ", StringComparison.OrdinalIgnoreCase),
            "wrong paper not printed or retried; specific error");
    }

    private static async Task Issue()
    {
        using var mock = new PrintServer();
        using var session = await Open(mock);
        var api = new ClinicApi(session);
        foreach (var copy in new[] { false, true })
        {
            using var p = await api.PreviewPrintAsync(PrintKind.Exam, 1, default);
            using var result = await api.IssuePrintAsync(p, default);
            Check(result.Issued && result.Reprint == copy && mock.Body.GetProperty("reprint").GetBoolean() == copy &&
                mock.Body.GetProperty("expected_count").GetInt64() == (copy ? 1 : 0) &&
                mock.Body.GetProperty("preview_version").GetString() == new string('a', 64) &&
                mock.Body.EnumerateObject().Count() == 6, "round trip, no client content/stamp");
            await Reject<DocumentPrintError>(() => api.IssuePrintAsync(p, default));
            await Reject<DocumentPrintError>(() => api.IssuePrintAsync(result, default));
            result.Dispose();
            Check(result.Data.All(x => x == 0), "dispose zeros PDF");
        }
        Check(mock.Writes == 2, "no duplicate");
    }

    private static async Task Failure()
    {
        using var mock = new PrintServer();
        using var session = await Open(mock);
        var api = new ClinicApi(session);
        mock.BadPdf = true;
        await Reject<DocumentPrintError>(() => api.PreviewPrintAsync(PrintKind.Lab, 1, default));
        mock.BadPdf = false;
        using var p = await api.PreviewPrintAsync(PrintKind.Imaging, 1, default);
        mock.Fail = 409;
        await Reject<ClinicProblem>(() => api.IssuePrintAsync(p, default));
        await Reject<DocumentPrintError>(() => api.IssuePrintAsync(p, default));
        using var p2 = await api.PreviewPrintAsync(PrintKind.Imaging, 1, default);
        mock.Fail = 503;
        await Reject<HttpRequestException>(() => api.IssuePrintAsync(p2, default));
        await Reject<DocumentPrintError>(() => api.IssuePrintAsync(p2, default));
        Check(mock.Writes == 2, "no automatic writes");
    }

    private static async Task GroupForm()
    {
        foreach (var role in new[] { "ksk", "manager" })
        {
            using var mock = new PrintServer { Role = role };
            using var session = await Open(mock);
            var api = new ClinicApi(session);
            Check(NavigationPolicy.Resolve(true, [role], Screen.GroupExam, 4) == Shortcut.PrintPreview, "F4");
            foreach (var other in new[] { PrintPaper.F4, PrintPaper.A5 })
                await Reject<DocumentPrintError>(() => api.PreviewPrintAsync(PrintKind.KskForm03, 37, default, other));
            Check(mock.Reads == 0 && mock.Writes == 0, "invalid sizes never sent");
            for (int previous = 0; previous <= 1; previous++)
            {
                using var p = await api.PreviewPrintAsync(PrintKind.KskForm03, 37, default);
                Check(mock.Last == "printing/preview?kind=ksk_form03&id=37&paper=A4" &&
                    p.Count == previous && !p.Issued && p.Paper == PrintPaper.A4 && mock.Writes == previous,
                    "member ID only, fixed A4 preview");
                using var issued = await api.IssuePrintAsync(p, default);
                Check(p.Form03SetCode is { Length: 32 } && p.AcceptsPageCount(4) &&
                    !p.AcceptsPageCount(3) && !issued.AcceptsPageCount(5) &&
                    issued.Form03SetCode is { Length: 32 } && issued.Form03SetCode != p.Form03SetCode &&
                    issued.Paper == PrintPaper.A4 && issued.Reprint == (previous > 0) &&
                    mock.Body.GetProperty("kind").GetString() == "ksk_form03" &&
                    mock.Body.GetProperty("id").GetInt64() == 37 &&
                    mock.Body.GetProperty("paper").GetString() == "A4" &&
                    mock.Body.GetProperty("expected_count").GetInt64() == previous &&
                    mock.Body.GetProperty("reprint").GetBoolean() == (previous > 0) &&
                    mock.Body.GetProperty("preview_version").GetString() == new string('a', 64) &&
                    mock.Body.EnumerateObject().Count() == 6, "no identity document, extra data or client-side content");
                await Reject<DocumentPrintError>(() => api.IssuePrintAsync(p, default));
            }
            Check(mock.Writes == 2 && mock.Reads == 2 && mock.SettingsReads == 0, "no retries or paper overrides");
        }
        var roster = File.ReadAllText("client/Shell/Pages/GroupExamPage.Roster.cs");
        var preview = File.ReadAllText("client/Shell/DocumentPdfPrint.cs");
        Check(roster.Contains("desk.RecordAsync(member, scope)") && roster.Contains("PrintKind.KskForm03, row.Id") &&
            roster.Contains("GroupRules.Form03Notice") && preview.Contains("GroupRules.Form03Notice") &&
            GroupRules.Form03Notice == "[CẦN ĐỐI CHIẾU] — bản tạm, chưa phải mẫu pháp lý đã duyệt",
            "selected record only and visible provisional notice");
    }

    private static async Task GroupFormSafety()
    {
        foreach (var role in AccountRules.Roles.Keys)
        {
            using var mock = new PrintServer { Role = role };
            using var session = await Open(mock);
            var api = new ClinicApi(session);
            if (role is not ("ksk" or "manager"))
                await Reject<ClinicProblem>(() => api.PreviewPrintAsync(PrintKind.KskForm03, 17, default));
            if (role is not ("manager" or "cashier"))
                await Reject<ClinicProblem>(() => api.PreviewPrintAsync(PrintKind.KskReceipt, 17, default));
            Check(mock.Reads == 0 && mock.Writes == 0, "ineligible role " + role);
        }
        using var manager = new PrintServer { Role = "manager", WrongPaper = true };
        using var signedIn = await Open(manager);
        var printer = new ClinicApi(signedIn);
        await Reject<ArgumentException>(() => printer.SavePaperDefaultsAsync([new(PrintKind.KskForm03, PrintPaper.F4)], default));
        await Reject<DocumentPrintError>(() => printer.PreviewPrintAsync(PrintKind.KskForm03, 37, default));
        manager.WrongPaper = false;
        manager.MissingSetCode = true;
        await Reject<DocumentPrintError>(() => printer.PreviewPrintAsync(PrintKind.KskForm03, 37, default));
        manager.MissingSetCode = false;
        manager.BadSetCode = true;
        await Reject<DocumentPrintError>(() => printer.PreviewPrintAsync(PrintKind.KskForm03, 37, default));
        manager.BadSetCode = false;
        using var p = await printer.PreviewPrintAsync(PrintKind.KskForm03, 37, default);
        manager.ReusePreviewSetCode = true;
        await Reject<DocumentPrintError>(() => printer.IssuePrintAsync(p, default));
        await Reject<DocumentPrintError>(() => printer.IssuePrintAsync(p, default));
        manager.ReusePreviewSetCode = false;
        using var retry = await printer.PreviewPrintAsync(PrintKind.KskForm03, 37, default);
        manager.Fail = 409;
        await Reject<ClinicProblem>(() => printer.IssuePrintAsync(retry, default));
        await Reject<DocumentPrintError>(() => printer.IssuePrintAsync(retry, default));
        Check(manager.Writes == 2 && manager.Patches == 0 &&
            new ClinicProblem(409, new ApiProblem { Code = "KSK_FORM03_AGE" }).UserMessage.Contains("18 tuổi"),
            "mismatched PDF, stale preview, actionable age error");
    }

    private static Task Structure()
    {
        var source = File.ReadAllText("client/Shell/DocumentPdfPrint.cs");
        var shell = File.ReadAllText("client/Shell/MainWindow.xaml.cs");
        var toolbar = File.ReadAllText("client/Shell/MainWindow.xaml");
        Check(!shell.Contains("ShellPrint") && !shell.Contains("ReceiptPrint") &&
            !shell.Contains("Phiếu tiếp đón mẫu") &&
            NavigationPolicy.Resolve(true, ["reception"], Screen.Reception, 4) == Shortcut.None &&
            NavigationPolicy.Resolve(true, ["reception"], Screen.Queue, 4) == Shortcut.None &&
            NavigationPolicy.Resolve(true, ["reception"], Screen.Queue, 2) == Shortcut.Reception &&
            !toolbar.Contains("PaperChoice") && toolbar.Contains("DocumentChoice") &&
            !shell.Contains("PrintPaper.F4") && source.Contains("PrintPaper? paperOverride = null") &&
            source.Contains("var paper = preview.Paper") && source.Contains("choice.SelectedIndex = Array.IndexOf(sizes, paper)") &&
            source.Contains("paperOverride = selected"), "server-driven picker scoped to one dialog; F2 preserved");
        var settings = File.ReadAllText("client/Shell/Pages/PaperDefaultsPage.cs");
        Check(shell.Contains("Screen.PaperDefaults => paperDefaultsPage = new PaperDefaultsPage") &&
            settings.Contains("api.ReadPaperDefaultsAsync") && settings.Contains("api.SavePaperDefaultsAsync(changes, scope)") &&
            settings.Contains("AccountConfirmation.ShowAsync") && settings.Contains("SuppressEnter(save)") &&
            settings.Contains("Array.IndexOf(Sizes, item.Paper)") && settings.Contains("Except(selectors.Keys)") &&
            NavigationPolicy.Allows(Screen.PaperDefaults, ["manager"]) &&
            !NavigationPolicy.CanPrint(Screen.PaperDefaults, ["manager"]), "guarded manager batch editor");
        Check(source.Contains("PdfDocument.LoadFromStreamAsync") && source.Contains("InMemoryRandomAccessStream") &&
            source.Contains("DefaultButton = ContentDialogButton.Close") && source.Contains("SuppressEnter(send)") &&
            source.Contains("if (!confirmed) return") && source.Contains("NumberOfCopies == 1") &&
            source.Contains("ticket.Paper.Matches") && source.Split("paper.Matches(size.Width, size.Height)").Length == 3 &&
            source.Contains("choice.SelectionChanged") && source.Contains("PrintMediaSize.IsoA4") &&
            source.Contains("PrintMediaSize.IsoA5") && !source.Contains("File.") && !source.Contains("BẢN IN LẠI"),
            "only renders server bytes; safe default and exact paper");
        return Task.CompletedTask;
    }

    private static async Task<ClinicSession> Open(PrintServer server)
    {
        var session = new ClinicSession(new Uri("https://clinic.invalid"), server);
        await session.SignInAsync("synthetic", "synthetic-only", default);
        return session;
    }

    private sealed class PrintServer : HttpMessageHandler
    {
        internal static readonly byte[] Bytes = "%PDF-1.7\nGIẢ"u8.ToArray();
        internal string Last = "";
        internal JsonElement Body;
        internal int Writes, Reads, Count, Fail, SettingsReads, Patches;
        internal string Role = "doctor";
        internal readonly Dictionary<string, string> Defaults = Sources
            .Where(code => code is not ("service_refund" or "drug_refund"))
            .ToDictionary(code => code, _ => "A4");
        internal bool BadPdf, WrongPaper, MissingSetCode, BadSetCode, ReusePreviewSetCode;

        private static HttpResponseMessage Reply(object value, int status = 200) => new((HttpStatusCode)status)
            { Content = new StringContent(JsonSerializer.Serialize(value, ClinicApi.Json)) };

        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage req, CancellationToken ct)
        {
            Last = req.RequestUri!.PathAndQuery["/api/v2/".Length..];
            var token = new string('a', 64);
            if (Last == "login") return Reply(new { token });
            Check(req.RequestUri.Scheme == "https" && req.Headers.Authorization?.Parameter == token, "verified session");
            if (Last == "session") return Reply(new { id = 1, display_name = "GIẢ", roles = new[] { Role }, locked = false });
            if (Last == "printing/paper-defaults")
            {
                if (req.Method == HttpMethod.Get) SettingsReads++;
                else
                {
                    Check(req.Method == HttpMethod.Patch, "PATCH only");
                    Patches++;
                    if (Fail == 403) return Reply(new { code = "FORBIDDEN" }, 403);
                    using var edit = JsonDocument.Parse(await req.Content!.ReadAsByteArrayAsync(ct));
                    Body = edit.RootElement.Clone();
                    foreach (var change in Body.GetProperty("items").EnumerateArray())
                        Defaults[change.GetProperty("kind").GetString()!] = change.GetProperty("paper").GetString()!;
                }
                return Reply(new { items = Defaults.Reverse().Select(row => new { kind = row.Key, paper = row.Value }) });
            }
            var issued = req.Method == HttpMethod.Post;
            if (issued)
            {
                Writes++;
                using var parsed = JsonDocument.Parse(await req.Content!.ReadAsByteArrayAsync(ct));
                Body = parsed.RootElement.Clone();
                if (Fail == 409) return Reply(new { code = "PRINT_CHANGED", message = "Hãy xem trước lại" }, 409);
                if (Fail == 503) throw new HttpRequestException();
                Count++;
            }
            else Reads++;
            var query = Last.Split("&paper=");
            var kind = issued ? Body.GetProperty("kind").GetString()! : query[0].Split("kind=")[1].Split('&')[0];
            var paper = issued ? Body.GetProperty("paper").GetString() : query.Length == 2 ? query[1] :
                Defaults[kind is "drug_refund" or "service_refund" ? "refund" : kind];
            var setCode = kind != "ksk_form03" || MissingSetCode ? null :
                BadSetCode ? new string('Z', 32) : new string(issued && !ReusePreviewSetCode ? 'A' : 'B', 32);
            return Reply(new { form03_set_code = setCode, media_type = "application/pdf", data_base64 = BadPdf ? new byte[10] : Bytes,
                paper = WrongPaper ? "F4" : paper,
                print_count = Count, preview_version = new string('a',64), issued, reprint = issued && Count > 1 });
        }
    }
}
