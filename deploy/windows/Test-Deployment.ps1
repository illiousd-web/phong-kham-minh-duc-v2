#requires -Version 7.4
# Read-only: no SQL from a shell and no config secrets in standard mode; only readiness CLI probes may run.
# -Uat validates the installed isolated server configuration before any probe.
# Health performs a read-only schema readiness check on the configured DB; it never migrates.
[CmdletBinding()]
param(
    [string]$Mode,
    [string]$ServerUrl = '',
    [string]$BackupRoot = '',
    [int]$MaxAgeHours = 36,
    [int]$MinFreeGB = 5,
    [switch]$SchemaViaCli,
    [switch]$Uat
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
Set-StrictMode -Version Latest

function Read-Origin([string]$Text) {
    $uri = [uri]::new($Text.Trim(), [UriKind]::Absolute)
    if ($uri.Scheme -ne 'https' -or !$uri.Host -or $uri.UserInfo -or $uri.Fragment -or
        $uri.PathAndQuery -ne '/' -or $uri.Port -le 0 -or $uri.IsUnc) { throw 'origin' }
    return $uri
}

function Read-AppDirectory([bool]$Server) {
    if ($Server) { return Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'MinhDuc/Server' }
    return Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'MinhDuc/Workstation/app'
}

function Read-UatSettingsDirectory {
    return Join-Path ([Environment]::GetFolderPath('CommonApplicationData')) 'MinhDuc/Server/config'
}

function Read-UatSettings([uri]$Origin) {
    # Accept ONLY the KE1 installer's exact DSN shape. No URI options, whitespace,
    # additional hosts, owner login, backup key or fallback to inherited settings.
    $directory = Read-UatSettingsDirectory
    $config = Read-FileInfo (Join-Path $directory 'service.env')
    if ($config.PSIsContainer -or $config.Length -gt 8192) { throw 'config' }
    $fields = [Collections.Generic.Dictionary[string,string]]::new([StringComparer]::Ordinal)
    foreach ($line in [IO.File]::ReadAllLines($config.FullName, [Text.UTF8Encoding]::new($false, $true))) {
        if (!$line -or $line.StartsWith('#')) { continue }
        $pair = $line.Split('=', 2)
        if ($pair.Count -ne 2 -or $pair[0] -cnotin 'V2_DATABASE_URL','V2_BIND','V2_TLS_NAME','V2_TLS_DIR','V2_INTEGRITY_KEY' -or
            !$fields.TryAdd($pair[0], $pair[1])) { throw 'field' }
    }
    if ($fields.Count -ne 5 -or
        ![regex]::IsMatch($fields['V2_DATABASE_URL'], '\Apostgresql://minhduc_uat_app:[A-Fa-f0-9]{64}@127\.0\.0\.1:55445/minhduc_uat\z') -or
        ![regex]::IsMatch($fields['V2_INTEGRITY_KEY'], '\A[0-9A-Fa-f]{64}\z') -or
        $fields['V2_BIND'] -cne ('127.0.0.1:{0}' -f $Origin.Port) -or
        $fields['V2_TLS_NAME'] -cne 'minhduc-uat.internal' -or
        $fields['V2_TLS_DIR'] -cne (Join-Path $directory 'tls')) { throw 'isolation' }
    if ($fields['V2_DATABASE_URL'].Contains((':' + $fields['V2_INTEGRITY_KEY'] + '@'), [StringComparison]::OrdinalIgnoreCase)) {
        throw 'separate credentials'
    }
    return $fields
}

function Read-Addresses([uri]$Origin) {
    return [Net.Dns]::GetHostAddresses($Origin.DnsSafeHost)
}

function New-ReadOnlyProbe($Settings) {
    # No command in PATH and no user-supplied binary or arguments. Outside
    # UAT only, the operator supplies the app DSN and key via protected env.
    $dir = Read-AppDirectory $true
    $exe = Get-LocalPath (Join-Path $dir 'api.exe')
    $start = [Diagnostics.ProcessStartInfo]::new($exe)
    $start.WorkingDirectory = $dir
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    if ($Uat) {
        $start.ArgumentList.Add('runtime-readiness')
        $start.ArgumentList.Add('--challenge')
    }
    else { $start.ArgumentList.Add('schema-version') }
    foreach ($key in @($start.Environment.Keys)) {
        if ($key -notin 'SystemRoot','WINDIR','V2_DATABASE_URL','V2_INTEGRITY_KEY') { $null = $start.Environment.Remove($key) }
    }
    if ($Uat) {
        $start.Environment['V2_DATABASE_URL'] = $Settings['V2_DATABASE_URL']
        $start.Environment['V2_INTEGRITY_KEY'] = $Settings['V2_INTEGRITY_KEY']
    }
    return $start
}

function Read-LocalSchema($Settings) {
    $start = New-ReadOnlyProbe $Settings
    $process = [Diagnostics.Process]::Start($start)
    try {
        $stdout = $process.StandardOutput.ReadToEndAsync()
        $null = $process.StandardError.ReadToEndAsync()
        if (!$process.WaitForExit(15000)) {
            $process.Kill($true)
            $null = $process.WaitForExit(3000)
            throw 'schema'
        }
        if ($process.ExitCode -ne 0) { throw 'schema' }
        $result = $stdout.GetAwaiter().GetResult() | ConvertFrom-Json
        if ($result.schema -isnot [long] -or $result.schema -lt 0 -or $result.schema -gt [int]::MaxValue) {
            throw 'schema'
        }
        return $result
    } finally { $process.Dispose() }
}

function Read-Health([uri]$Origin, [string]$Challenge = '') {
    # No proxy, credentials, redirects or certificate override. K2 returns the
    # remaining life of the very certificate loaded for this HTTPS listener.
    $handler = [Net.Http.HttpClientHandler]::new()
    $handler.AllowAutoRedirect = $false
    $handler.UseCookies = $false
    $handler.UseProxy = $false
    $client = [Net.Http.HttpClient]::new($handler)
    try {
        $client.Timeout = [TimeSpan]::FromSeconds(8)
        $client.MaxResponseContentBufferSize = 16384
        if ($Uat) {
            # Pin TCP to this VM even if DNS changes. Keep the expected HTTPS
            # Host (TLS SNI/certificate verification) and do not follow redirects.
            if ($Challenge) { $client.DefaultRequestHeaders.Add('X-MinhDuc-Runtime-Challenge', $Challenge) }
            $client.DefaultRequestHeaders.Host = $Origin.Authority
            $Origin = [uri]::new(('https://127.0.0.1:{0}' -f $Origin.Port))
        }
        $response = $client.GetAsync([uri]::new($Origin, '/api/v2/health')).GetAwaiter().GetResult()
        try {
            if ([int]$response.StatusCode -ne 200) { throw 'health' }
            return ($response.Content.ReadAsStringAsync().GetAwaiter().GetResult() | ConvertFrom-Json)
        } finally { $response.Dispose() }
    } finally { $client.Dispose() }
}

function Get-LocalPath([string]$Path) {
    if (![IO.Path]::IsPathFullyQualified($Path)) { throw 'absolute path' }
    $full = [IO.Path]::GetFullPath($Path)
    if ($IsWindows) {
        if ($full -notmatch '\A[a-z]:\\' -or $full.Substring(2).Contains(':')) { throw 'local path' }
        if ([IO.DriveInfo]::new([IO.Path]::GetPathRoot($full)).DriveType -ne [IO.DriveType]::Fixed) {
            throw 'local fixed drive'
        }
    }
    # Walk from the root so that an untrusted reparse point cannot redirect
    # the checker to a network filesystem or to a different archive tree.
    $parts = [Collections.Generic.Stack[string]]::new()
    for ($p = $full; $p; $p = [IO.Path]::GetDirectoryName($p)) { $parts.Push($p) }
    foreach ($p in $parts) {
        if ([IO.File]::GetAttributes($p) -band [IO.FileAttributes]::ReparsePoint) { throw 'link' }
    }
    return $full
}

function Read-FileInfo([string]$Path) {
    $info = Get-Item -LiteralPath (Get-LocalPath $Path) -Force
    if ($info.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'link' }
    return $info
}

function Read-Json([string]$Path, [int]$MaxBytes) {
    $info = Read-FileInfo $Path
    if ($info.PSIsContainer -or $info.Length -gt $MaxBytes) { throw 'size' }
    return ([IO.File]::ReadAllText($info.FullName) | ConvertFrom-Json -Depth 10)
}

function Read-Package([string]$Directory, [string]$Component, [string]$ExeName) {
    $meta = Read-Json (Join-Path $Directory manifest.json) 2097152
    if ($meta.product -cne 'MinhDuc' -or $meta.component -cne $Component -or $meta.architecture -cne 'x64' -or
        $meta.version -isnot [string] -or $meta.version -cnotmatch '\A[0-9]{1,8}(?:\.[0-9]{1,8}){2,3}\z' -or
        $meta.schema -isnot [long] -or $meta.schema -lt 1 -or $meta.schema -gt [int]::MaxValue) { throw 'metadata' }
    $record = @($meta.files | Where-Object { $_.path -ceq "app/$ExeName" })
    $exe = Read-FileInfo (Join-Path $Directory $ExeName)
    if ($record.Count -ne 1 -or $record[0].sha256 -notmatch '\A[0-9a-f]{64}\z' -or
        $exe.Length -le 0 -or $record[0].sha256 -ne (Get-FileHash -LiteralPath $exe.FullName -Algorithm SHA256).Hash) {
        throw 'binary'
    }
    return $meta
}

function Read-NewestBackup([string]$Directory, [int]$Schema) {
    if (![IO.Path]::IsPathFullyQualified($Directory)) { throw 'backup' }
    $vault = Read-FileInfo $Directory
    $latest = Get-ChildItem -LiteralPath $vault.FullName -Directory -Force |
        Where-Object { $_.Name -cmatch '\Amdv2-[0-9]{20}-[a-f0-9]{38}\z' } |
        Sort-Object Name -Descending | Select-Object -First 1
    if ($null -eq $latest -or $latest.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'latest' }
    $manifest = Read-Json (Join-Path $latest.FullName manifest.json) 4096
    if ($manifest.PSObject.Properties.Name.Count -ne 5 -or
        $manifest.format -isnot [long] -or $manifest.format -ne 1 -or
        $manifest.created_unix_ns -isnot [long] -or $manifest.created_unix_ns -le 0 -or
        $manifest.migration -isnot [long] -or $manifest.migration -ne $Schema -or
        $manifest.nonce -isnot [string] -or $manifest.nonce -cnotmatch '\A[a-f0-9]{38}\z' -or
        $manifest.sha256 -isnot [string] -or $manifest.sha256 -cnotmatch '\A[a-f0-9]{64}\z' -or
        $latest.Name -cne ('mdv2-{0:D20}-{1}' -f $manifest.created_unix_ns, $manifest.nonce)) { throw 'manifest' }
    $data = Read-FileInfo (Join-Path $latest.FullName data.enc)
    if ($data.Length -lt 16 -or (Get-FileHash -LiteralPath $data.FullName -Algorithm SHA256).Hash -ne $manifest.sha256) {
        throw 'digest'
    }
    $ms = [long][Math]::Floor(([decimal]$manifest.created_unix_ns / 1000000))
    return [DateTimeOffset]::FromUnixTimeMilliseconds($ms)
}

function Read-Rule {
    $rules = @(Get-NetFirewallRule -PolicyStore ActiveStore -Name 'MinhDucApi-Https')
    if ($rules.Count -ne 1) { throw 'rule' }
    $port = @($rules[0] | Get-NetFirewallPortFilter)
    $app = @($rules[0] | Get-NetFirewallApplicationFilter)
    if ($port.Count -ne 1 -or $app.Count -ne 1) { throw 'filter' }
    $local = @()
    if ($Uat) {
        $filter = @($rules[0] | Get-NetFirewallAddressFilter)
        if ($filter.Count -ne 1) { throw 'address filter' }
        $local = @($filter[0].LocalAddress)
    }
    return [pscustomobject]@{
        LocalAddress = $local
        Enabled = [string]$rules[0].Enabled
        Direction = [string]$rules[0].Direction
        Action = [string]$rules[0].Action
        Profile = [string]$rules[0].Profile
        Protocol = [string]$port[0].Protocol
        Port = @($port[0].LocalPort)
        Program = [string]$app[0].Program
    }
}

function Read-ServiceState {
    return Get-CimInstance -ClassName Win32_Service -Filter "Name='MinhDucApi'"
}

function Test-Listener([uri]$Origin, [int]$Owner) {
    if ($Owner -le 0) { return $false }
    $listeners = @(Get-NetTCPConnection -State Listen -OwningProcess $Owner)
    if ($listeners.Count -ne 1 -or $listeners[0].LocalPort -ne $Origin.Port) { return $false }
    $ip = [ipaddress]::Parse($listeners[0].LocalAddress)
    if ($ip.Equals([ipaddress]::Any) -or $ip.Equals([ipaddress]::IPv6Any)) { return $false }
    $ips = @(Read-Addresses $Origin)
    return $ips.Length -gt 0 -and @($ips | Where-Object { !$ip.Equals($_) }).Count -eq 0
}

function Read-FreeGB([string]$Path) {
    $drive = [IO.DriveInfo]::new([IO.Path]::GetPathRoot((Get-LocalPath $Path)))
    return [Math]::Floor($drive.AvailableFreeSpace / 1GB)
}

function Invoke-DeploymentChecks {
    $results = [Collections.Generic.List[bool]]::new()
    function Report([string]$Name, [scriptblock]$Probe) {
        $detail = ''
        try {
            $value = & $Probe
            if ($value -is [bool]) { $ok = $value }
            elseif ($value -is [string] -and $value -cmatch '\A[0-9. :/A-Z-]+\z') {
                $ok = $true
                $detail = " $value"
            } else { $ok = $false }
        } catch { $ok = $false }
        # No exception text, URLs, filenames, account names or response bodies.
        $results.Add($ok)
        if ($ok) { Write-Host "[PASS] $Name$detail" } else { Write-Host "[FAIL] $Name" }
    }
    if ($Mode -notin 'Server', 'Workstation' -or $MaxAgeHours -lt 1 -or $MinFreeGB -lt 1 -or
        ($SchemaViaCli -and $Mode -ne 'Server')) {
        Write-Host '[FAIL] Tham số kiểm tra không hợp lệ.'
        return 1
    }
    $server = $Mode -eq 'Server'
    $root = Read-AppDirectory $server
    $file = if ($server) { 'api.exe' } else { 'Shell.exe' }
    $package = $null
    try { $package = Read-Package $root $Mode $file } catch {}
    Report 'Phiên bản gói và SHA-256 chương trình' { $package.version }

    $origin = $null
    try {
        if ($server) { $origin = Read-Origin $ServerUrl }
        else {
            $config = Read-FileInfo (Join-Path ([IO.Path]::GetDirectoryName($root)) 'server-url.txt')
            if ($config.Length -gt 2048) { throw 'origin' }
            $installed = Read-Origin ([IO.File]::ReadAllText($config.FullName))
            if ($ServerUrl -and (Read-Origin $ServerUrl) -ne $installed) { throw 'mismatch' }
            $origin = $installed
        }
    } catch {}
    Report 'Địa chỉ HTTPS' { $null -ne $origin }

    $settings = $null
    if ($Uat) {
        Report 'UAT: gói có kiểm toàn vẹn KN2' { $null -ne $package -and $package.schema -ge 30 }
        Report 'UAT: tên HTTPS riêng chỉ tới loopback' {
            if (!$ServerUrl -or $origin.DnsSafeHost -cne 'minhduc-uat.internal' -or $origin.Port -eq 55445) { return $false }
            $addresses = @(Read-Addresses $origin)
            $addresses.Count -gt 0 -and @($addresses | Where-Object { !$_.Equals([ipaddress]::Loopback) }).Count -eq 0
        }
        if ($results.Contains($false)) { return 1 }
        if ($server) {
            Report 'UAT: kho sao lưu riêng UAT-Backups' {
                [IO.Path]::GetFileName([IO.Path]::TrimEndingDirectorySeparator((Get-LocalPath $BackupRoot))) -eq 'UAT-Backups'
            }
            Report 'UAT: PostgreSQL chỉ nghe loopback cổng 55445' {
                $pg = @(Get-NetTCPConnection -State Listen -LocalPort 55445)
                $pg.Count -eq 1 -and $pg[0].LocalAddress -ceq '127.0.0.1'
            }
            try { $settings = Read-UatSettings $origin } catch {}
            Report 'UAT: đúng DB, vai app, khóa và cấu hình TLS riêng' { $null -ne $settings }
            if ($results.Contains($false)) { return 1 }
        }
    }

    if ($server) {
        $service = $null
        try { $service = Read-ServiceState } catch {}
        $program = Join-Path $root 'api.exe'
        Report 'Dịch vụ đang chạy' { $service.State -eq 'Running' -and $service.ProcessId -gt 0 }
        Report 'Tài khoản dịch vụ ảo, không LocalSystem' { $service.StartName -eq 'NT SERVICE\MinhDucApi' }
        Report 'Đường dẫn và lệnh dịch vụ' { $service.PathName.Trim() -eq ('"{0}" windows-service' -f $program) }
        $rule = $null
        try { $rule = Read-Rule } catch {}
        Report 'Tường lửa chỉ Domain, Private (không Public)' {
            $p = @($rule.Profile -split ',' | ForEach-Object { $_.Trim() })
            $p.Count -eq 2 -and $p -contains 'Domain' -and $p -contains 'Private'
        }
        if ($Uat) {
            Report 'UAT: tường lửa chỉ mở cho địa chỉ loopback' {
                $rule.LocalAddress.Count -eq 1 -and $rule.LocalAddress[0] -ceq '127.0.0.1'
            }
        }
        Report 'Tường lửa cho phép đúng chương trình và cổng TCP vào' {
            $rule.Enabled -eq 'True' -and $rule.Direction -eq 'Inbound' -and $rule.Action -eq 'Allow' -and
            $rule.Program -eq $program -and $rule.Protocol -eq 'TCP' -and
            $rule.Port.Count -eq 1 -and [string]$rule.Port[0] -eq [string]$origin.Port
        }
        Report 'Cổng đang nghe, đúng địa chỉ và PID dịch vụ' { Test-Listener $origin $service.ProcessId }
        $latest = $null
        try { $latest = Read-NewestBackup $BackupRoot $package.schema } catch {}
        Report 'Bản mới nhất: manifest K10 và SHA-256 (chưa xác thực khóa)' {
            $latest.UtcDateTime.ToString("yyyy-MM-dd HH:mm:ss'Z'", [Globalization.CultureInfo]::InvariantCulture)
        }
        Report 'Tuổi bản sao lưu trong giới hạn (giờ)' {
            $age = ([DateTimeOffset]::UtcNow - $latest).TotalHours
            if ($age -lt 0 -or $age -gt $MaxAgeHours) { return $false }
            return $age.ToString('F2', [Globalization.CultureInfo]::InvariantCulture)
        }
        Report 'Dung lượng trống ổ sao lưu (GiB)' {
            $gb = Read-FreeGB $BackupRoot
            if ($gb -lt $MinFreeGB) { return $false }
            return [string]$gb
        }
    }
    Report 'Dung lượng trống ổ cài đặt (GiB)' {
        $gb = Read-FreeGB $root
        if ($gb -lt $MinFreeGB) { return $false }
        return [string]$gb
    }
    $probeResult = $null
    $challenge = ''
    if ($SchemaViaCli -or ($Uat -and $server)) {
        # UAT must pass local runtime readiness first. Never accept an old
        # binary which only returns the schema version, even if health is 200.
        $label = if ($Uat) { 'Schema CLI / yêu cầu (vai app, quyền và toàn vẹn KN2, chỉ đọc)' }
                 else { 'Schema CLI / yêu cầu (SELECT chỉ đọc)' }
        if ($null -ne $package -and $server) {
            try { $probeResult = Read-LocalSchema $settings } catch {}
        }
        Report $label {
            if ($null -eq $probeResult -or $probeResult.schema -ne $package.schema) { return $false }
            return "$($probeResult.schema)/$($package.schema)"
        }
        if ($Uat) {
            Report 'UAT: phiên đối chiếu mới từ CLI' {
                $probeResult.challenge -is [string] -and $probeResult.challenge -cmatch '\A[0-9a-f]{128}\z' -and
                $probeResult.expected -is [string] -and $probeResult.expected -cmatch '\A[0-9a-f]{64}\z'
            }
            if ($results.Contains($false)) { return 1 }
            $challenge = $probeResult.challenge
        }
    }
    $health = $null
    if ($null -ne $origin) {
        try { $health = Read-Health $origin $challenge } catch {}
    }
    if ($Uat -and $server) {
        Report 'UAT: dịch vụ đang chạy dùng đúng CSDL và cấu hình đã kiểm' {
            $null -ne $health -and $health.runtime_proof -is [string] -and
                [string]::Equals($health.runtime_proof, $probeResult.expected, [StringComparison]::Ordinal)
        }
    }
    Report 'Kết nối HTTPS /api/v2/health và phiên bản máy chủ' {
        $null -ne $health -and $health.version -is [string] -and $health.version -ceq $package.version
    }
    Report 'Chứng chỉ HTTPS còn hạn (ngày)' {
        if ($health.tls.days_remaining -isnot [long] -or $health.tls.days_remaining -le 0) { return $false }
        return [string]$health.tls.days_remaining
    }
    if (!$SchemaViaCli -or $null -ne $health) {
        Report 'Schema HTTPS / yêu cầu (SELECT chỉ đọc)' {
            if ($health.database_ok -isnot [bool] -or !$health.database_ok -or
                $health.migration_version -isnot [long] -or $health.migration_version -ne $package.schema) { return $false }
            return "$($health.migration_version)/$($package.schema)"
        }
    }
    if ($results.Contains($false)) { return 1 }
    return 0
}

try { exit (Invoke-DeploymentChecks) }
catch { Write-Host '[FAIL] Không thể đọc trạng thái triển khai.'; exit 1 }
