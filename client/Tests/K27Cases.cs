using System.Net;
using System.Text.Json;
using MinhDuc.Core;
using Server = K25Cases.Server;

internal static class K27Cases
{
    // Synthetic: three roster entries, two admissions and one completed visit.
    private static readonly GroupContract Contract = new(19, 3, 11, "Doanh nghiệp GIẢ", "HĐ-GIẢ", "2028-01-01",
        "2028-01-01", "2028-12-31", "closed", null, new(375), 12, 6, "Gói GIẢ", new(125), null);
    private static readonly GroupSettlementSnapshot Data = new(11, Contract.Number, 3, 2, 1,
        new(125), new(250), new(200), new(40), new(60), new(100), new(150));
    private static readonly GroupSettlement Draft = new(19, "draft", new string('a', 64), true, Data, null, null);
    private static readonly GroupSettlement Confirmed = Draft with
    {
        Status = "confirmed", CanConfirm = false, ConfirmedBy = 1, ConfirmedAt = "29/02/2028 14:30:09"
    };

    public static IEnumerable<(string, Func<Task>)> All()
    {
        yield return ("K27: financial roles only, reception veto, cashier read-only", Roles);
        yield return ("K27: current closed contract and server permission required", Eligibility);
        yield return ("K27: reviewed roster, admissions, completed visits, net and outstanding; explicit confirm", Confirm);
        yield return ("K27: stale preview or uncertain response invalidates review without retry", Stale);
        yield return ("K27: inconsistent, incomplete or cross-contract data cannot be approved", Malformed);
        yield return ("K27: WinUI opens settlement per contract and protects confirmation", Structure);
    }

    private static void Check(bool value, string label)
    { if (!value) throw new Exception(label); }

    private static async Task<T> Reject<T>(Func<Task> call) where T : Exception
    {
        try { await call(); }
        catch (T e) { return e; }
        throw new Exception("Expected " + typeof(T).Name);
    }

    private static async Task Roles()
    {
        foreach (string[] roles in new string[][] { ["reception"], ["manager", "cashier", "reception"],
            ["ksk"], ["doctor"], ["admin"] })
        {
            using var denied = new Server(roles);
            var desk = await denied.Open();
            await Reject<GroupError>(() => desk.SettlementAsync(Contract, default));
            await Reject<GroupError>(() => desk.ConfirmSettlementAsync(Draft, default));
            Check(denied.Calls == 0 && denied.Prompts == 0, "no disclosure or confirmation");
        }
        using var server = new Server("cashier") { Reply = Draft };
        var cashier = await server.Open();
        var row = await cashier.SettlementAsync(Contract, default);
        await Reject<GroupError>(() => cashier.ConfirmSettlementAsync(row, default));
        server.Reply = Confirmed;
        Check(await cashier.SettlementAsync(Contract, default) == Confirmed &&
            server.Prompts == 0 && server.Keys.Count == 0, "even unexpected can_confirm cannot grant manager role");
    }

    private static async Task Eligibility()
    {
        using var server = new Server("manager") { Reply = Draft };
        var desk = await server.Open();
        foreach (var state in new[] { "draft", "active", "cancelled" })
        {
            var open = await desk.SettlementAsync(Contract with { Status = state }, default);
            await Reject<GroupError>(() => desk.ConfirmSettlementAsync(open, default));
        }
        var first = await desk.SettlementAsync(Contract, default);
        await Reject<GroupError>(() => desk.ConfirmSettlementAsync(first with { }, default));
        server.Reply = Draft with { CanConfirm = false };
        var denied = await desk.SettlementAsync(Contract, default);
        await Reject<GroupError>(() => desk.ConfirmSettlementAsync(first, default));
        await Reject<GroupError>(() => desk.ConfirmSettlementAsync(denied, default));
        server.Reply = Confirmed;
        var sealedRow = await desk.SettlementAsync(Contract, default);
        await Reject<GroupError>(() => desk.ConfirmSettlementAsync(sealedRow, default));
        Check(server.Keys.Count == 0 && server.Prompts == 0, "only a current permitted draft");
    }

    private static async Task Confirm()
    {
        using var server = new Server("manager") { Reply = Draft, Confirm = false };
        var desk = await server.Open();
        var row = await desk.SettlementAsync(Contract, default);
        Check(row == Draft && desk.CanConfirmSettlement(row) && server.At("action") == "settlement" &&
            server.Id("contract_id") == Contract.Id && server.Body.EnumerateObject().Count() == 2, "scope");
        Check(await desk.ConfirmSettlementAsync(row, default) is null && server.Calls == 1 &&
            server.Summary.Contains(Data.Counts()) && server.Summary.Contains(Data.Amounts()) &&
            server.Summary.Contains(Contract.Number), "safe cancellation after review");
        server.Reply = Confirmed;
        server.Confirm = true;
        var saved = await desk.ConfirmSettlementAsync(row, default);
        Check(saved == Confirmed && !desk.CanConfirmSettlement(row) && server.Calls == 2 &&
            server.Keys.Count == 1 && server.At("action") == "confirm_settlement" &&
            server.At("source_version") == Draft.SourceVersion && server.Id("contract_id") == Contract.Id &&
            server.Body.EnumerateObject().Count() == 3, "one keyed write, no client-supplied totals or actor");
        await Reject<GroupError>(() => desk.ConfirmSettlementAsync(row, default));
    }

    private static async Task Stale()
    {
        foreach (var mode in new[] { "stale", "offline", "wrong_snapshot" })
        {
            using var server = new Server("manager") { Reply = Draft };
            var desk = await server.Open();
            var draft = await desk.SettlementAsync(Contract, default);
            if (mode == "stale")
            {
                server.ReplyStatus = HttpStatusCode.Conflict;
                server.Reply = new { code = "GROUP_STALE", message = "Dữ liệu đã thay đổi. Hãy tải lại." };
                var stale = await Reject<ClinicProblem>(() => desk.ConfirmSettlementAsync(draft, default));
                Check(GroupError.MessageFor(stale).Contains("tải lại"), "stale feedback");
            }
            else if (mode == "offline")
            {
                server.Fail = true;
                await Reject<HttpRequestException>(() => desk.ConfirmSettlementAsync(draft, default));
            }
            else
            {
                server.Reply = Confirmed with { Snapshot = Data with { ExaminedCount = 2 } };
                await Reject<JsonException>(() => desk.ConfirmSettlementAsync(draft, default));
            }
            await Reject<GroupError>(() => desk.ConfirmSettlementAsync(draft, default));
            Check(server.Keys.Count == 1 && server.Calls == 2 && server.Prompts == 1, "no retry: " + mode);
        }
    }

    private static async Task Malformed()
    {
        using var server = new Server("manager");
        var desk = await server.Open();
        foreach (var bad in new[] { Draft with { ContractId = 88 }, Draft with { SourceVersion = "x" },
            Draft with { Snapshot = Data with { CompanyId = 12 } }, Draft with { Snapshot = Data with { ExaminedCount = 3 } },
            Draft with { Snapshot = Data with { Due = new(125) } }, Draft with { Snapshot = Data with { Remaining = new(1) } },
            Draft with { Snapshot = Data with { Cancelled = new(0) } }, Confirmed with { ConfirmedBy = null } })
        {
            server.Reply = bad;
            await Reject<GroupError>(() => desk.SettlementAsync(Contract, default));
        }
        server.Reply = new { contract_id = 19, status = "draft", source_version = Draft.SourceVersion,
            can_confirm = true, snapshot = new { company_id = 11, contract_number = Contract.Number } };
        await Reject<JsonException>(() => desk.SettlementAsync(Contract, default));
        server.Reply = Draft with { Snapshot = Data with { PlannedCount = long.MaxValue, AdmittedCount = long.MaxValue } };
        await Reject<OverflowException>(() => desk.SettlementAsync(Contract, default));
        Check(server.Keys.Count == 0, "malformed numbers cannot be approved");
    }

    private static Task Structure()
    {
        var page = File.ReadAllText("client/Shell/Pages/GroupExamPage.cs");
        var finance = File.ReadAllText("client/Shell/Pages/GroupExamPage.Finance.cs");
        var dialog = File.ReadAllText("client/Shell/Pages/AccountConfirmation.cs");
        Check(page.Contains("Quyết toán hợp đồng") && page.Contains("AccountConfirmation.ShowAsync") &&
            finance.Contains("desk.CanConfirmSettlement(data)") && finance.Contains("Confirm(data), sensitive: true") &&
            finance.Contains("desk.ConfirmSettlementAsync") && finance.Contains("Tải lại quyết toán") &&
            dialog.Contains("DefaultButton = ContentDialogButton.Close") && dialog.Contains("SuppressEnter(execute)"),
            "guarded action and manual refresh");
        return Task.CompletedTask;
    }
}
