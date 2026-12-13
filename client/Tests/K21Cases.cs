using System.Net;
using System.Text.Json;
using MinhDuc.Core;

internal static class K21Cases
{
    public static IEnumerable<(string, Func<Task>)> All()
    {
        yield return ("K21: six document kinds, PDF bytes only from HTTPS server", Six);
        yield return ("K21: preview does not issue; original, reprint and no duplicate request", Issue);
        yield return ("K21: stale or lost issuance never retried; errors remain distinct", Failure);
        yield return ("K21: native in-memory PDF and F4 safety without client stamp", Structure);
    }

    private static void Check(bool ok, string detail)
    { if (!ok) throw new Exception(detail); }

    private static async Task Reject<T>(Func<Task> action) where T : Exception
    {
        try { await action(); }
        catch (T) { return; }
        throw new Exception($"Expected {typeof(T).Name}");
    }

    private static async Task Six()
    {
        using var mock = new PrintServer();
        using var session = await Open(mock);
        var api = new ClinicApi(session);
        var expected = new[] { "exam", "prescription", "lab", "imaging", "service_receipt", "drug_receipt" };
        foreach (var kind in Enum.GetValues<PrintKind>())
        {
            using var preview = await api.PreviewPrintAsync(kind, 91, default);
            Check(mock.Last == "printing/preview?kind=" + expected[(int)kind] + "&id=91" &&
                !preview.Issued && preview.Data.SequenceEqual(PrintServer.Bytes), "valid server PDF");
        }
        Check(mock.Writes == 0 && mock.Reads == 6, "preview is read only");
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
                mock.Body.EnumerateObject().Count() == 5, "round trip, no client content/stamp");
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
        Check(source.Contains("PdfDocument.LoadFromStreamAsync") && source.Contains("InMemoryRandomAccessStream") &&
            source.Contains("DefaultButton = ContentDialogButton.Close") && source.Contains("SuppressEnter(send)") &&
            source.Contains("if (!confirmed) return") && source.Contains("NumberOfCopies == 1") &&
            source.Contains("IsF4") && !source.Contains("File.") && !source.Contains("BẢN IN LẠI"),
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
        internal bool BadPdf;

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
            return Reply(new { media_type = "application/pdf", data_base64 = BadPdf ? new byte[10] : Bytes,
                print_count = Count, preview_version = new string('a',64), issued, reprint = issued && Count > 1 });
        }
    }
}
