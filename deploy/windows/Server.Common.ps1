#requires -Version 7.4
. "$PSScriptRoot/Package.Common.ps1"
Assert-WindowsSession $true

$serviceName = 'MinhDucApi'
$serviceAccount = 'NT SERVICE\MinhDucApi'
$ruleName = 'MinhDucApi-Https'
$programRoot = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'MinhDuc'
$program = Join-Path $programRoot 'Server'
$binary = Join-Path $program 'api.exe'
$image = '"' + $binary + '" windows-service'
$stateRoot = Join-Path ([Environment]::GetFolderPath('CommonApplicationData')) 'MinhDuc'
$stateDir = Join-Path $stateRoot 'Server'
$settings = Join-Path $stateDir 'config'
$tls = Join-Path $settings 'tls'
$scExe = Join-Path ([Environment]::SystemDirectory) 'sc.exe'
$admins = [Security.Principal.SecurityIdentifier]::new('S-1-5-32-544')
$system = [Security.Principal.SecurityIdentifier]::new('S-1-5-18')

function Invoke-ServiceControl {
    & $scExe @args | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "SCM command failed, exit code $LASTEXITCODE." }
}

function Get-OurService {
    $svc = Get-CimInstance Win32_Service -Filter "Name='MinhDucApi'"
    if ($svc -and ($svc.StartName -ine $serviceAccount -or $svc.PathName -ine $image)) {
        throw 'Service name collision or unexpected service identity. Stop.'
    }
    return $svc
}

function Get-OurRule {
    $rule = @(Get-NetFirewallRule -PolicyStore PersistentStore |
        Where-Object Name -EQ $ruleName)
    if (!$rule.Count) { return }
    if ($rule.Count -ne 1 -or ($rule[0] | Get-NetFirewallApplicationFilter).Program -ine $binary) {
        throw 'Firewall rule collision. No change made.'
    }
    return $rule[0]
}

function Get-ServiceIdentity {
    $sid = [Security.Principal.NTAccount]::new($serviceAccount).Translate([Security.Principal.SecurityIdentifier])
    if ($sid.Value -notlike 'S-1-5-80-*') { throw 'Expected a virtual service account.' }
    if (Get-LocalGroupMember -SID $admins | Where-Object { $_.SID -eq $sid }) {
        throw 'Refusing administrative service account.'
    }
    return $sid
}

function Get-DeploymentAcl([bool]$Directory, [string]$Grant) {
    if ($Directory) {
        $acl = [Security.AccessControl.DirectorySecurity]::new()
        $inheritance = 'ContainerInherit, ObjectInherit'
    } else {
        $acl = [Security.AccessControl.FileSecurity]::new()
        $inheritance = 'None'
    }
    $acl.SetOwner($admins)
    $acl.SetAccessRuleProtection($true, $false)
    foreach ($principal in $admins,$system,$serviceSid) {
        $rights = if ($principal -eq $serviceSid) { $Grant } else { 'FullControl' }
        $acl.AddAccessRule([Security.AccessControl.FileSystemAccessRule]::new(
            $principal, $rights, $inheritance, 'None', 'Allow'))
    }
    return $acl
}

function Assert-PrivateDirectory([string]$Path, [string]$Grant = 'ReadAndExecute') {
    Assert-PlainPath $Path
    $expected = Get-DeploymentAcl $true $Grant
    $actual = [IO.FileSystemAclExtensions]::GetAccessControl([IO.DirectoryInfo]::new($Path))
    # Compare the actual ACEs, not SDDL text: Windows may mark a DACL
    # auto-inherited even though all ACEs are explicit and protected.
    $want = [Security.AccessControl.RawSecurityDescriptor]::new($expected.GetSecurityDescriptorBinaryForm(), 0)
    $have = [Security.AccessControl.RawSecurityDescriptor]::new($actual.GetSecurityDescriptorBinaryForm(), 0)
    if (!$actual.AreAccessRulesProtected -or $have.Owner.Value -ne $admins.Value -or
        $null -eq $have.DiscretionaryAcl -or $have.DiscretionaryAcl.Count -ne 3 -or
        $have.DiscretionaryAcl.BinaryLength -ne $want.DiscretionaryAcl.BinaryLength) {
        throw 'Unexpected directory permissions or owner. Restore the documented ACL before continuing.'
    }
    foreach ($ace in $want.DiscretionaryAcl) {
        if (@($have.DiscretionaryAcl | Where-Object { $_.Equals($ace) }).Count -ne 1) {
            throw 'Unexpected directory permissions. Install stopped.'
        }
    }
}

function Initialize-PrivateDirectory([string]$Path, [string]$Grant = 'ReadAndExecute') {
    Assert-PlainPath ([IO.Path]::GetDirectoryName($Path))
    if (!(Test-Path -LiteralPath $Path)) {
        $acl = Get-DeploymentAcl $true $Grant
        [IO.FileSystemAclExtensions]::Create([IO.DirectoryInfo]::new($Path), $acl)
    }
    Assert-PrivateDirectory $Path $Grant
}

function Stop-OurService {
    $svc = Get-Service $serviceName
    if ($svc.Status -ne 'Stopped') {
        Stop-Service -InputObject $svc -ErrorAction Stop
        $svc.WaitForStatus('Stopped', [TimeSpan]::FromSeconds(45))
    }
}

function Set-LimitedRecovery {
    # Unlike restart/restart (last action repeats indefinitely), explicitly
    # finish the sequence with SC_ACTION_NONE and reset after one day.
    if (!('MinhDuc.Recovery' -as [type])) {
        Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
namespace MinhDuc {
    public static class Recovery {
        [StructLayout(LayoutKind.Sequential)]
        private struct FailureActions {
            public uint reset;
            public IntPtr reboot, command;
            public uint count;
            public IntPtr actions;
        }
        [DllImport("advapi32.dll", CharSet=CharSet.Unicode, SetLastError=true)]
        private static extern IntPtr OpenSCManager(string computer, string database, uint access);
        [DllImport("advapi32.dll", CharSet=CharSet.Unicode, SetLastError=true)]
        private static extern IntPtr OpenService(IntPtr scm, string name, uint access);
        [DllImport("advapi32.dll", CharSet=CharSet.Unicode, SetLastError=true)]
        private static extern bool ChangeServiceConfig2(IntPtr service, uint level, ref FailureActions config);
        [DllImport("advapi32.dll", CharSet=CharSet.Unicode, SetLastError=true)]
        private static extern bool ChangeServiceConfig2(IntPtr service, uint level, ref int flag);
        [DllImport("advapi32.dll")]
        private static extern bool CloseServiceHandle(IntPtr handle);
        public static void Apply() {
            IntPtr scm = IntPtr.Zero, svc = IntPtr.Zero, actions = IntPtr.Zero;
            try {
                scm = OpenSCManager(null,null,1);
                if (scm == IntPtr.Zero) throw new InvalidOperationException("Cannot open SCM");
                svc = OpenService(scm,"MinhDucApi",0x12);
                if (svc == IntPtr.Zero) throw new InvalidOperationException("Cannot configure service");
                // SC_ACTION array: type, delay in ms. Restart twice then NONE.
                int[] plan = {1,60000, 1,300000, 0,0};
                actions = Marshal.AllocHGlobal(4 * plan.Length);
                Marshal.Copy(plan,0,actions,plan.Length);
                var config = new FailureActions {reset=86400, count=3, actions=actions};
                if (!ChangeServiceConfig2(svc,2,ref config))
                    throw new InvalidOperationException("Cannot set bounded recovery");
                int flag = 1;
                if (!ChangeServiceConfig2(svc,4,ref flag))
                    throw new InvalidOperationException("Cannot configure recovery on non-zero stop codes");
            } finally {
                if (actions != IntPtr.Zero) Marshal.FreeHGlobal(actions);
                if (svc != IntPtr.Zero) CloseServiceHandle(svc);
                if (scm != IntPtr.Zero) CloseServiceHandle(scm);
            }
        }
    }
}
'@
    }
    [MinhDuc.Recovery]::Apply()
}
