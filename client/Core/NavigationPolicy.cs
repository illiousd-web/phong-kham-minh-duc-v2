namespace MinhDuc.Core;

public enum Screen { Reception, Queue, Exam, Prescription, Cls, Lab, Imaging, Billing, Prices, Stock, DrugSales, Settlement, Reports, Accounts, Catalogs, ClinicProfile, Practitioners, PaperDefaults, Appointments, GroupExam, MyPassword }
public enum Shortcut { None, Reception, PrintPreview }

/// <summary>Navigation only. The API makes all actual authorization decisions.</summary>
public static class NavigationPolicy
{
    public static bool Allows(Screen screen, IReadOnlyCollection<string> roles) => screen switch
    {
        Screen.Reception => roles.Contains("reception"),
        Screen.Queue => roles.Contains("reception") || roles.Contains("doctor") || roles.Contains("nurse") || roles.Contains("manager"),
        // Prescription is in the physician's clinical workflow, not a pharmacy module.
        Screen.Exam or Screen.Prescription => roles.Contains("doctor"),
        Screen.Lab => roles.Contains("doctor") || roles.Contains("lab_tech"),
        Screen.Imaging => roles.Contains("doctor") || roles.Contains("imaging_tech"),
        Screen.Reports => roles.Contains("manager"),
        Screen.Billing or Screen.Settlement or Screen.Appointments => roles.Contains("reception") || roles.Contains("manager"),
        Screen.Cls or Screen.Prices => roles.Contains("reception") || roles.Contains("manager") || roles.Contains("doctor"),
        Screen.Stock or Screen.DrugSales => roles.Any(r => r is "stockkeeper" or "manager" or "doctor" or "reception"),
        Screen.GroupExam => GroupRules.Operations(roles) || GroupRules.Finance(roles),
        Screen.Accounts => roles.Contains("admin"),
        Screen.Catalogs => roles.Any(r => r is "admin" or "manager" or "reception" or "doctor" or "lab" or "stockkeeper"),
        Screen.ClinicProfile or Screen.Practitioners or Screen.PaperDefaults => roles.Contains("manager"),
        Screen.MyPassword => roles.Count > 0, // Any authenticated identity; not an admin operation.
        _ => false
    };

    public static bool AllowsCatalog(string kind, IReadOnlyCollection<string> roles) =>
        roles.Any(r => r is "admin" or "manager" or "reception" or "doctor" or "stockkeeper") ||
        (roles.Contains("lab") && kind is "clinical_index" or "technical_pl01" or "technical_pl02");

    public static bool CanPrint(Screen screen, IReadOnlyCollection<string> roles) =>
        screen switch
        {
            // Screen-level eligibility only. Each desk supplies the specific
            // closed documents for the selected source and the session roles.
            Screen.Billing or Screen.DrugSales or Screen.Appointments => roles.Contains("reception") || roles.Contains("manager"),
            Screen.GroupExam => GroupRules.Finance(roles),
            Screen.Settlement => roles.Contains("manager"),
            Screen.Exam or Screen.Prescription or Screen.Lab or Screen.Imaging or Screen.Cls or Screen.Reports =>
                Allows(screen, roles),
            _ => false
        };

    public static Shortcut Resolve(bool signedIn, IReadOnlyCollection<string> roles, Screen? screen, int key)
    {
        if (!signedIn) return Shortcut.None;
        return key switch
        {
            2 when Allows(Screen.Reception, roles) => Shortcut.Reception,
            4 when screen is Screen current && CanPrint(current, roles) => Shortcut.PrintPreview,
            _ => Shortcut.None
        };
    }
}
