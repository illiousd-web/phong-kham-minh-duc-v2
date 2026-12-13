using System.Net;
using System.Text.Json;
using MinhDuc.Core;

internal static class K21Cases
{
    public static IEnumerable<(string, Func<Task>)> All()
    {
        yield return ("K21: ten document types including three refund sources, default F4", Documents);
        yield return ("K21: preview, issue and reissue bind server paper for every source", PaperRoundTrip);
        yield return ("K21: invalid and mismatched sizes fail closed; dimensions exact, portrait only", InvalidPaper);
        yield return ("K21: preview does not issue; original, reprint and no duplicate request", Issue);
        yield return ("K21: stale or lost issuance never retried; errors remain distinct", Failure);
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
        foreach (var kind in Enum.GetValues<PrintKind>())
        {
            using var preview = await api.PreviewPrintAsync(kind, 91, default);
            Check(mock.Last == "printing/preview?kind=" + Sources[(int)kind] + "&id=91&paper=F4" &&
                preview.Paper == PrintPaper.F4 && !preview.Issued && preview.Data.SequenceEqual(PrintServer.Bytes), "valid server PDF");
        }
        Check(mock.Writes == 0 && mock.Reads == Sources.Length, "preview is read only");
    }

    private static async Task PaperRoundTrip()
    {
        foreach (var kind in Enum.GetValues<PrintKind>())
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
        Check(mock.Writes == 1 && new ClinicProblem(422,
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
            toolbar.Contains("PaperChoice") && toolbar.Contains("DocumentChoice") &&
            shell.Contains("Array.IndexOf(papers, PrintPaper.F4)"), "only actual documents and F2 preserved");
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
        internal int Writes, Reads, Count, Fail;
        internal bool BadPdf, WrongPaper;

        private static HttpResponseMessage Reply(object value, int status = 200) => new((HttpStatusCode)status)
            { Content = new StringContent(JsonSerializer.Serialize(value, ClinicApi.Json)) };

        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage req, CancellationToken ct)
        {
            Last = req.RequestUri!.PathAndQuery["/api/v2/".Length..];
            var token = new string('a', 64);
            if (Last == "login") return Reply(new { token });
            Check(req.RequestUri.Scheme == "https" && req.Headers.Authorization?.Parameter == token, "verified session");
            if (Last == "session") return Reply(new { id = 1, display_name = "GIẢ", roles = new[] { "doctor" }, locked = false });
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
            var paper = issued ? Body.GetProperty("paper").GetString() : Last.Split("&paper=").Last();
            return Reply(new { media_type = "application/pdf", data_base64 = BadPdf ? new byte[10] : Bytes,
                paper = WrongPaper ? "F4" : paper,
                print_count = Count, preview_version = new string('a',64), issued, reprint = issued && Count > 1 });
        }
    }
}
