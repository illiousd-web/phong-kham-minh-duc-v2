namespace MinhDuc.Core;

// Retain the exact request and idempotency key for each stage until it has a definite result.
// The UI owns one instance per login; neither patient data nor keys are persisted.
public sealed class ReceptionWorkflow(ClinicApi api)
{
    private PatientInput? draft;
    private string? createKey;
    private string? confirmation;
    private long? patientId;
    private string? registerKey;
    private Visit? registered;
    private string? enqueueKey;

    public bool Creating => draft is not null;
    public bool Admitting => patientId is not null;
    public string? PatientCode { get; private set; }

    public async Task<Patient> CreateAsync(PatientInput input, CancellationToken ct)
    {
        if (Admitting) throw new InvalidOperationException();
        if (draft is not null && draft != input) throw new InvalidOperationException();
        draft ??= input;
        createKey ??= ClinicApi.NewKey();
        try
        {
            var patient = await api.CreateAsync(draft, confirmation, createKey, ct);
            ResetCreate();
            return patient;
        }
        catch (ClinicProblem e) when (e.Problem?.Code == "DUPLICATE_PATIENT")
        {
            confirmation = null; // New candidates always require a fresh human confirmation.
            throw;
        }
        catch (ClinicProblem e) when (e.Status < 500)
        {
            ResetCreate();
            throw;
        }
    }

    public void ConfirmDuplicate(string token) => confirmation = token;

    // Only call after a definitive duplicate rejection, never after an ambiguous connection loss.
    public void ResetCreate() { draft = null; createKey = null; confirmation = null; }

    public async Task<(Visit Visit, bool AlreadyQueued)> AdmitAsync(Patient patient, CancellationToken ct)
    {
        if (Creating) throw new InvalidOperationException();
        if (patientId is long current && current != patient.Id) throw new InvalidOperationException();
        patientId = patient.Id;
        PatientCode = patient.Code;
        registerKey ??= ClinicApi.NewKey();
        try
        {
            if (registered is null)
            {
                try { registered = await api.RegisterAsync(patient.Id, registerKey, ct); }
                catch (ClinicProblem e) when (e.Problem is { Code: "ACTIVE_VISIT", ActiveVisit: not null })
                { registered = e.Problem.ActiveVisit; }
            }
            if (registered.Status != "registered")
            {
                var existing = registered;
                ResetAdmission();
                return (existing, true);
            }
            enqueueKey ??= ClinicApi.NewKey();
            var enqueued = await api.EnqueueAsync(registered, enqueueKey, ct);
            ResetAdmission();
            return (enqueued, false);
        }
        catch (ClinicProblem e) when (e.Problem?.Code is "STALE_VERSION" or "INVALID_TRANSITION" && registered is not null)
        {
            registered = await api.VisitAsync(registered.Id, ct);
            enqueueKey = null;
            if (registered.Status is "cancelled" or "completed") ResetAdmission();
            throw;
        }
        catch (ClinicProblem e) when (e.Status < 500 && registered is null)
        {
            ResetAdmission();
            throw;
        }
    }

    private void ResetAdmission()
    { patientId = null; PatientCode = null; registerKey = null; registered = null; enqueueKey = null; }
}
