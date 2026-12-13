using System.Net;
using System.Text.Json;
using MinhDuc.Core;

// All identifiers, prices, lots and patients are synthetic. Exercise the production
// HTTP serializers, guards, confirmation text and receipt builder, not a local stock model.
internal static class K15Cases
{
    private const string Ref = "  CK- GiẢ\u200b-15 ";
    private static readonly SaleLot[] Lots = [new(1, "GIẢ-A", new(2032, 2, 1), 1),
        new(2, "GIẢ-B", new(2032, 3, 4), 2)];
    private static readonly SaleLine Line = new("FAKE01", "Thuốc giả", "viên", new(101), 3, new(301), Lots);
    private static readonly DrugPrices Book = new(8, [new("FAKE01", "Thuốc giả", 17, new(101))]);
    private static readonly SaleOrder Order = new(91, 42, "Bệnh nhân giả", 3,
        [new("FAKE01", "Thuốc giả", "viên", 8, 3, 4, new(101)), new("FAKE02", "Mẫu B", null, 6, 0, 0, null)]);
    private static readonly DrugSale Receipt = new(31, 91, 42, "Bệnh nhân giả", 3, 8, new(303), new(2), new(301),
        "transfer", Ref, "Lễ tân mẫu", DateTimeOffset.UnixEpoch, new(0), "paid", 0, null, [Line]);
    private static readonly SaleReturn Pending = new(45, 31, [new("FAKE01", "Thuốc giả", 1, new(100), [Lots[0]])],
        new(100), "Dữ liệu giả", "pending", 8);
    private static readonly ReturnDisposal Disposal = new(51, 31, "FAKE01", "Thuốc giả", "viên", 1,
        "GIẢ-A", Lots[0].ExpiresOn, 1, "Thử", DateTimeOffset.UnixEpoch, false, null, null, null);
    private static Dictionary<string, string> Qty(string amount = "3", string code = "FAKE01") => new() { [code] = amount };

    internal static IEnumerable<(string, Func<Task>)> All()
    {
        yield return ("K15: server roles, independent drug price view and private receipts", Roles);
        yield return ("K15: whole-dong price patches and exact-cart manager discount", Prices);
        yield return ("K15: order quantities, stock, prescribed remainder, no extra drugs", Limits);
        yield return ("K15: partial sale, explicit FEFO confirmation, full amount only", Pay);
        yield return ("K15: raw K13/K15 transfers, duplicate and line errors kept distinct", Transfers);
        yield return ("K15: reject inconsistent FEFO, locked order and stale quote", Stale);
        yield return ("K15: no double checkout or retry on indeterminate result", Ambiguous);
        yield return ("K15: return linked to original quantity, independent approval and rejection", Returns);
        yield return ("K15: disposal acknowledgment, no return to availability or ordinary reversal", Destruction);
        yield return ("K15: F4 A4 issuance separate, original once, reprint and status", Print);
        yield return ("K15: WinUI controlled fields, safe Enter, no retry and no real-valued money", Structure);
    }

    private static void Check(bool value, string message)
    {
        if (!value) throw new Exception(message);
    }

    private static async Task Reject(Func<Task> action, string field = "")
    {
        try { await action(); }
        catch (Exception e) when (e is SaleError or ClinicProblem or HttpRequestException or JsonException)
        {
            Check(SaleRules.Explain(e).Field == field, "field: " + field);
            return;
        }
        throw new Exception("unexpected success");
    }

    private static async Task Roles()
    {
        foreach (var role in new[] { "doctor", "stockkeeper", "cashier", "admin", "pharmacy", "nurse", "manager", "reception" })
        {
            using var server = new Server();
            var desk = await server.Open(role);
            var approved = Pending with { Status = "approved", RefundId = 51, Method = "cash" };
            Check(desk.Printable(Receipt).Count == (role == "reception" ? 1 : 0) &&
                desk.Printable(Pending).Count == 0 && desk.Printable(approved with { RefundId = null }).Count == 0 &&
                (role == "manager" ? desk.Printable(approved).Single() is { Kind: PrintKind.DrugRefund, Id: 51 }
                    : desk.Printable(approved).Count == 0), "approved refund only for manager, sale only for reception");
            var prices = role is "doctor" or "stockkeeper" or "manager" or "reception";
            Check(prices == NavigationPolicy.Allows(Screen.DrugSales, [role]), "navigation");
            if (prices) Check((await desk.PricesAsync(default)).Items.Single() == Book.Items[0], "real price projection");
            else await Reject(() => desk.PricesAsync(default));
            if (role is not ("reception" or "manager"))
            {
                await Reject(() => desk.OrdersAsync(null, default));
                await Reject(() => desk.ReceiptsAsync(null, default));
                await Reject(() => desk.ReturnsAsync(null, default));
            }
            if (role != "reception")
            {
                await Reject(() => desk.PayAsync(Order, Qty(), "cash", "", default));
                await Reject(() => desk.RequestAsync(Receipt, Qty(), "X", default));
                await Reject(() => desk.PreviewAndIssueAsync(Receipt, default));
            }
            if (role != "manager")
            {
                await Reject(() => desk.PublishAsync(Book, Book.Items[0], "33", default));
                await Reject(() => desk.DiscountAsync(Order, Qty(), "2", "X", default));
                await Reject(() => desk.DecideAsync(Pending, true, "X", "cash", "", default));
                await Reject(() => desk.CancelAsync(Receipt, "X", default));
            }
            if (role is not ("stockkeeper" or "manager")) await Reject(() => desk.DisposalsAsync(default));
            if (role != "stockkeeper") await Reject(() => desk.DisposeReturnAsync([Disposal], "X", default));
            Check(server.Paths.Count == (prices ? 1 : 0) && server.Confirmations == 0, "no unauthorized API calls");
        }
    }

    private static async Task Prices()
    {
        using var server = new Server();
        var manager = await server.Open("manager");
        var book = await manager.PricesAsync(default);
        foreach (var bad in new[] { "0", "-1", "1.2", "9223372036854775808" })
            await Reject(() => manager.PublishAsync(book, book.Items[0], bad, default), "price");
        Check(await manager.PublishAsync(book, book.Items[0], "9.999", default) == 9 &&
            server.Body.GetProperty("version").GetInt64() == 8 &&
            server.Body.GetProperty("items")[0].GetProperty("price").GetInt64() == 9999 &&
            server.Body.GetProperty("items")[0].GetProperty("catalog_revision").GetInt64() == 17 &&
            ReceiptText.Preview(Receipt).Lines.Any(l => l.Contains("101 đ")), "independent immutable prices");
        manager = await server.Open("manager");
        await Reject(() => manager.DiscountAsync(Order, Qty(), "3", "  ", default), "reason");
        await Reject(() => manager.DiscountAsync(Order, Qty(), "304", "X", default), "amount");
        Check(await manager.DiscountAsync(Order, Qty(), "3", "Giả", default) == 25 &&
            server.Body.GetProperty("amount").GetInt64() == 3 && server.Details.Contains("300 đ"), "discount");
    }

    private static async Task Limits()
    {
        using var server = new Server();
        var desk = await server.Open("reception");
        var order = (await desk.OrdersAsync(92, default)).Items.Single();
        Check(order.Lines[0].Limit == 4 && order.Lines[1].Limit == 0, "available vs remainder");
        foreach (var bad in new[] { "0", "5", "-1", "3.4", "999999999999999999999999" })
            await Reject(() => desk.PayAsync(order, Qty(bad), "cash", "", default), bad == "0" ? "quantity" : "quantity:FAKE01");
        foreach (var code in new[] { "FAKE02", "OUTSIDE" })
            await Reject(() => desk.PayAsync(order, Qty("1", code), "cash", "", default), "quantity:" + code);
        Check(server.Paths.Single() == "orders?before=92" && server.Confirmations == 0, "no preview or POST");
        var next = order with { Lines = [order.Lines[0] with { Sold = 6 }] };
        Check(next.Lines[0].Limit == 2, "later sale bounded by cumulative dispensing");
        await Reject(() => desk.PayAsync(next, Qty(), "cash", "", default), "quantity:FAKE01");
    }

    private static async Task Pay()
    {
        foreach (var method in new[] { "cash", "transfer" })
        {
            using var server = new Server { Accept = false };
            var desk = await server.Open("reception");
            Check(await desk.PayAsync(Order, Qty(), method, Ref, default) is null &&
                server.Paths.SequenceEqual(["preview"]) && server.Details.Contains("GIẢ-A") &&
                server.Details.Contains("GIẢ-B") && server.Details.Contains("04/03/2032") &&
                server.Details.Contains("101 đ") && server.Details.Contains("301 đ") &&
                !server.Details.Contains(server.Token), "Back after exact FEFO details and price");
            server.Accept = true;
            Check(await desk.PayAsync(Order, Qty(), method, Ref, default) == 31 &&
                server.Paths.SequenceEqual(["preview", "preview", "pay"]), "fresh plan before checkout");
            var body = server.Body;
            var item = body.GetProperty("items")[0];
            Check(body.GetProperty("amount").GetInt64() == 301 && body.GetProperty("preview_token").GetString() == server.Token
                && body.TryGetProperty("transaction_code", out var code) == (method == "transfer")
                && (method == "cash" || code.GetString() == Ref) && item.GetProperty("quantity").GetInt64() == 3
                && item.EnumerateObject().Count() == 2 && !body.TryGetProperty("patient_id", out _), "full payment and no overrides");
            await Reject(() => desk.PayAsync(Order, Qty(), method, Ref, default));
            Check(server.Writes == 1, "confirmed sale cannot submit again");
        }
    }

    private static async Task Transfers()
    {
        Check(BillingRules.Transaction("transfer", Ref) == Ref, "shared K13 and K15 raw code");
        using var server = new Server();
        var desk = await server.Open("reception");
        foreach (var value in new[] { "", " -./\u200B", "X\u202E", "A\rB", new string('x', 101) })
            await Reject(() => desk.PayAsync(Order, Qty(), "transfer", value, default), "transaction_code");
        server.Error = Reply(new { code = "TRANSFER_CODE_DUPLICATE", field = "transaction_code" }, 409);
        await Reject(() => desk.PayAsync(Order, Qty(), "transfer", Ref, default), "transaction_code");
        Check(server.Writes == 1 && !desk.NeedsReload && BillingDesk.Message(new ClinicProblem(409,
            new ApiProblem { Code = "TRANSFER_CODE_DUPLICATE" })).Contains("đã được sử dụng"), "duplicate rejected");
        server.Error = Reply(new { code = "SALE_QUANTITY", field = "quantity", drug_code = "FAKE01" }, 422);
        await Reject(() => desk.PayAsync(Order, Qty(), "cash", "", default), "quantity:FAKE01");
        Check(server.Writes == 2 && server.Confirmations == 2, "no retry");
    }

    private static async Task Stale()
    {
        using var server = new Server { PreviewLine = Line with { Lots = Lots.Reverse().ToArray() } };
        var desk = await server.Open("reception");
        await Reject(() => desk.PayAsync(Order, Qty(), "cash", "", default), "quantity:FAKE01");
        server.PreviewLine = Line with { Lots = [Lots[0]] };
        await Reject(() => desk.PayAsync(Order, Qty(), "cash", "", default));
        server.PreviewError = Reply(new { code = "SALE_RX_LOCKED" }, 409);
        await Reject(() => desk.PayAsync(Order, Qty(), "cash", "", default));
        Check(server.Confirmations == 0 && server.Writes == 0, "invalid plan not confirmed");
        server.PreviewError = null;
        server.PreviewLine = Line;
        server.Error = Reply(new { code = "STALE_VERSION" }, 409);
        await Reject(() => desk.PayAsync(Order, Qty(), "cash", "", default));
        await Reject(() => desk.PayAsync(Order, Qty(), "cash", "", default));
        Check(server.Writes == 1 && desk.NeedsReload, "no retry on stale plan");
    }

    private static async Task Ambiguous()
    {
        using var server = new Server { Waiting = new() };
        var desk = await server.Open("reception");
        var first = desk.PayAsync(Order, Qty(), "cash", "", default);
        await server.Started.Task.WaitAsync(TimeSpan.FromSeconds(5));
        await Reject(() => desk.PayAsync(Order, Qty(), "cash", "", default));
        server.Waiting.SetException(new HttpRequestException());
        await Reject(() => first);
        await Reject(() => desk.PayAsync(Order, Qty(), "cash", "", default));
        Check(server.Confirmations == 1 && desk.NeedsReload && server.Writes == 1, "ambiguous write not replayed");
    }

    private static async Task Returns()
    {
        using var server = new Server();
        var desk = await server.Open("reception");
        var sale = (await desk.ReceiptsAsync(null, default)).Items.Single();
        await Reject(() => desk.RequestAsync(sale, Qty("4"), "X", default), "quantity:FAKE01");
        await Reject(() => desk.RequestAsync(sale, Qty(), " ", default), "reason");
        Check(await desk.RequestAsync(sale, Qty("1"), "Trả mẫu", default) == 45 &&
            server.Body.GetProperty("items")[0].GetProperty("returned").GetInt64() == 0 &&
            !server.Body.TryGetProperty("amount", out _) && server.Details.Contains("GIẢ-A") &&
            !server.Details.Contains("GIẢ-B"), "quantity bound, exact lot and amount server only");
        Check(SaleRules.ExpectedReturn(Line with { Returned = 1 }, 1).Single() == Lots[1] with { Quantity = 1 },
            "previously returned lot skipped");
        var manager = await server.Open("manager");
        var request = (await manager.ReturnsAsync(null, default)).Items.Single();
        await Reject(() => manager.DecideAsync(request, true, "  ", "cash", "", default), "reason");
        await Reject(() => manager.DecideAsync(request, true, "X", "transfer", "", default), "transaction_code");
        await Reject(() => manager.DecideAsync(request with { ActorId = 7 }, true, "X", "cash", "", default));
        await Reject(() => manager.DecideAsync(request with { Status = "approved" }, true, "X", "cash", "", default));
        Check(await manager.DecideAsync(request, true, "X", "transfer", Ref, default) == 51 &&
            server.Details.Contains("GIẢ-A") && server.Details.Contains("100 đ") &&
            server.Body.GetProperty("transaction_code").GetString() == Ref, "approved refund");
        manager = await server.Open("manager");
        Check(await manager.DecideAsync(request, false, "X", "cash", "", default) == 45 &&
            server.Body.EnumerateObject().Count() == 2, "reject has no financial fields");
        manager = await server.Open("manager");
        await Reject(() => manager.CancelAsync(sale, "", default), "reason");
        Check(await manager.CancelAsync(sale, "X", default) == 31 && server.Details.Contains("Không hoàn tiền"), "void distinct");
    }

    private static async Task Destruction()
    {
        using var server = new Server();
        var desk = await server.Open("stockkeeper");
        var rows = await desk.DisposalsAsync(default);
        await Reject(() => desk.DisposeReturnAsync(rows, "", default), "reason");
        await Reject(() => desk.DisposeReturnAsync([rows[0] with { Acknowledged = true }], "X", default));
        Check(await desk.DisposeReturnAsync(rows, "X", default) == 51 &&
            server.Paths.SequenceEqual(["disposals", "dispose"]) && server.Body.EnumerateObject().Count() == 2 &&
            server.Details.Contains("GIẢ-A") && server.Details.Contains("Không thay đổi tồn"), "linked destruction only");
        Check(File.ReadAllText("client/Core/StockApi.cs").Contains("SaleId: null") &&
            File.ReadAllText("client/Shell/Pages/StockPage.cs").Contains("row.SaleId"), "no ordinary stock reversal");
    }

    private static async Task Print()
    {
        using var server = new Server { Accept = false };
        var desk = await server.Open("reception");
        Check(await desk.PreviewAndIssueAsync(Receipt, default) is null && server.Writes == 0 &&
            server.Details.Contains("XEM TRƯỚC") && server.Paths.Single() == "receipts?before=32", "preview only");
        server.Accept = true;
        var paper = await desk.PreviewAndIssueAsync(Receipt, default);
        Check(paper is { IsPreview: false } && paper.Heading.Contains("BIÊN LAI BÁN THUỐC") &&
            paper.Stamp.Contains("BẢN GỐC") && paper.Lines.Any(x => x.Contains(Ref)) &&
            paper.Lines.Any(x => x.Contains("GIẢ-B")) && server.Body.GetProperty("print_count").GetInt64() == 0,
            "fresh original capture");
        server.Sale = Receipt with { PrintCount = 1 };
        desk = await server.Open("reception");
        Check((await desk.PreviewAndIssueAsync(server.Sale, default))!.Stamp.Contains("IN LẠI · Lần 2"), "reprint");
        foreach (var status in new[] { "returned", "cancelled", "partial_return" })
        {
            var returned = status == "returned" ? 3 : status == "partial_return" ? 1 : 0;
            server.Sale = Receipt with { Status = status, Lines = [Line with { Returned = returned }],
                Refunded = returned == 3 ? new(301) : new(returned * 100) };
            desk = await server.Open("reception");
            var copy = await desk.PreviewAndIssueAsync(server.Sale, default);
            Check(copy!.Stamp.Contains("IN LẠI") && copy.Stamp.Contains(SaleRules.Status(status).ToUpperInvariant()),
                "never unmarked after return/void");
        }
    }

    private static Task Structure()
    {
        var shell = File.ReadAllText("client/Shell/MainWindow.xaml.cs");
        var page = File.ReadAllText("client/Shell/Pages/DrugSalesPage.cs");
        var sources = File.ReadAllText("client/Shell/Pages/DrugSalesForms.cs") +
            File.ReadAllText("client/Core/DrugSaleApi.cs") + File.ReadAllText("client/Core/DrugSaleRules.cs");
        Check(shell.Contains("DocumentPdfPreview.ShowAsync") && sources.Contains("showDocuments(desk.Printable(sale))") &&
            sources.Contains("showDocuments(desk.Printable(row))") && page.Contains("AccountConfirmation.ShowAsync") &&
            page.Contains("SuppressEnter(button)") && page.Contains("SetIsDataValidForForm") &&
            !page.Contains("new ReceiptPrint("), "WinUI guarded, PDF from server");
        foreach (var role in new[] { "doctor", "manager", "reception", "stockkeeper" })
            Check(NavigationPolicy.CanPrint(Screen.DrugSales, [role]) == (role is "reception" or "manager"), "seller receipt or manager refund F4");
        Check(!new[] { "NumberBox", "float ", "decimal ", "double ", "Task.Delay", "Task.Run(" }.Any(sources.Contains),
            "no real-valued money or implicit retry");
        return Task.CompletedTask;
    }

    private static HttpResponseMessage Reply(object value, int status = 200) =>
        new((HttpStatusCode)status) { Content = new StringContent(JsonSerializer.Serialize(value, new JsonSerializerOptions(ClinicApi.Json)
            { DefaultIgnoreCondition = System.Text.Json.Serialization.JsonIgnoreCondition.Never })) };

    private sealed class Server : HttpMessageHandler
    {
        private string[] roles = [];
        private readonly string bearer = new('c', 64);
        private readonly HashSet<string> keys = [];
        public readonly string Token = new('e', 64);
        public readonly List<string> Paths = [];
        public int Writes => keys.Count;
        public int Confirmations;
        public bool Accept = true;
        public string Details = "";
        public SaleLine PreviewLine = Line;
        public DrugSale Sale = Receipt;
        public JsonElement Body;
        public HttpResponseMessage? Error, PreviewError;
        public TaskCompletionSource? Waiting;
        public readonly TaskCompletionSource Started = new(TaskCreationOptions.RunContinuationsAsynchronously);

        public async Task<DrugSaleDesk> Open(string role)
        {
            roles = [role];
            var session = new ClinicSession(new Uri("https://clinic.internal"), this);
            await session.SignInAsync("fake", "synthetic-only", default);
            return new DrugSaleDesk(new ClinicApi(session), (_, text, _) =>
            {
                Confirmations++;
                Details = text;
                return Task.FromResult(Accept);
            });
        }

        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken ct)
        {
            var uri = request.RequestUri!;
            Check(uri.Scheme == "https", "TLS required");
            if (uri.AbsolutePath == "/api/v2/login") return Reply(new { token = bearer });
            Check(request.Headers.Authorization?.Parameter == bearer, "bearer");
            if (uri.AbsolutePath == "/api/v2/session")
                return Reply(new { id = 7, display_name = "Mẫu", roles, locked = false });
            const string prefix = "/api/v2/drug-sales/";
            Check(uri.AbsolutePath.StartsWith(prefix), "drug sales only");
            var path = uri.AbsolutePath[prefix.Length..];
            Paths.Add(path + uri.Query);
            if (request.Method == HttpMethod.Get)
                return path switch
                {
                    "prices" => Reply(Book),
                    "orders" => Reply(new { items = new[] { Order } }),
                    "receipts" => Reply(new { items = new[] { Sale } }),
                    "returns" => Reply(new { items = new[] { Pending } }),
                    "disposals" => Reply(new { items = new[] { Disposal } }),
                    _ => throw new Exception("unknown read")
                };
            Check(request.Method == HttpMethod.Post, "append only");
            using var doc = JsonDocument.Parse(await request.Content!.ReadAsByteArrayAsync(ct));
            Body = doc.RootElement.Clone();
            if (path == "preview")
            {
                Check(!request.Headers.Contains("Idempotency-Key") && Body.EnumerateObject().Count() == 2,
                    "read-only quote");
                return PreviewError ?? Reply(new { Order.VisitId, Order.PatientId, Order.PatientName, Order.RxVersion,
                    price_version = 8, preview_token = Token, gross = 303, discount = 2, total = 301, lines = new[] { PreviewLine } });
            }
            var key = request.Headers.GetValues("Idempotency-Key").Single();
            Check(key.Length == 32 && key.All(Uri.IsHexDigit) && keys.Add(key), "new key per deliberate submission");
            Started.TrySetResult();
            if (Waiting is not null) await Waiting.Task.WaitAsync(ct);
            return Error ?? (path switch
            {
                "prices" => Reply(new { version = 9 }),
                "discount" => Reply(new { discount_id = 25 }),
                "pay" or "cancel" => Reply(new { sale_id = 31 }),
                "request" or "reject" => Reply(new { request_id = 45, amount = 100 }),
                "approve" => Reply(new { refund_id = 51, amount = 100 }),
                "dispose" => Reply(new { refund_id = 51, acknowledged = true }),
                "print" => Reply(Sale with { PrintCount = Sale.PrintCount + 1, PrintedAt = DateTimeOffset.UnixEpoch }),
                _ => throw new Exception("unknown write")
            });
        }
    }
}
