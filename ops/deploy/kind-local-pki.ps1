# Native OpenSSL issuance/reuse for the local lab. No deployment state or implicit rotation.
param(
    [Parameter(Mandatory = $true)][string]$Directory,
    [string]$OpenSslPath = $(if ($env:OPENSSL) { $env:OPENSSL } else { 'openssl.exe' }),
    [switch]$RenewWorkloadLeaves,
    [switch]$IncludeHiveAddress
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$OpenSslPath = (Get-Command $OpenSslPath -CommandType Application -ErrorAction Stop).Source
$Directory = [IO.Path]::GetFullPath($Directory)
$configuration = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../scripts/local-full-certificates.cnf'))
. (Join-Path $PSScriptRoot 'private-path.ps1')

function Invoke-OpenSsl {
    $previous = $ErrorActionPreference
    $ErrorActionPreference = 'Continue' # OpenSSL progress on stderr is not failure.
    try {
        $output = & $OpenSslPath @args 2>$null
        $code = $LASTEXITCODE
    } finally { $ErrorActionPreference = $previous }
    if ($code -ne 0) { throw "OpenSSL $($args[0]) failed (exit $code); existing keys are not rotated." }
    return $output
}

function Assert-KeyPair([string]$Key, [string]$Cert, [string]$Name) {
    Set-KindPrivatePath $Key
    Invoke-OpenSsl pkey -in $Key -check -noout | Out-Null
    $keyPublic = (Invoke-OpenSsl pkey -in $Key -pubout) -join "`n"
    $certPublic = (Invoke-OpenSsl x509 -in $Cert -noout -pubkey) -join "`n"
    if (-not $keyPublic -or $keyPublic -cne $certPublic) { throw "Certificate/key mismatch: $Name. No rotation." }
}

function Get-WorkloadWindow([string]$Name, [string]$Cert, [string]$Key, [string]$Ca) {
    Assert-KeyPair $Key $Cert $Name
    $san = @(Invoke-OpenSsl x509 -in $Cert -noout -ext subjectAltName)
    $eku = @(Invoke-OpenSsl x509 -in $Cert -noout -ext extendedKeyUsage)
    $expectedByRole = @{
        'hive-address'      = 'DNS:hive-address'
        'envoy-mesh'        = 'DNS:envoy-mesh, DNS:envoy-mesh.aiforall-local-full.svc.cluster.local, DNS:localhost, IP Address:127.0.0.1'
        'ext-authz'         = 'DNS:ext-authz, DNS:ext-authz.aiforall-local-full.svc.cluster.local, DNS:localhost, IP Address:127.0.0.1'
        'iam-service'       = 'DNS:iam-service, DNS:iam, DNS:iam.aiforall-local-full.svc.cluster.local, DNS:localhost, IP Address:127.0.0.1'
        'hive-service'      = 'DNS:hive-service, DNS:hive, DNS:hive.aiforall-local-full.svc.cluster.local, DNS:localhost, IP Address:127.0.0.1'
        'telegraph-service' = 'DNS:telegraph-service, DNS:telegraph, DNS:telegraph.aiforall-local-full.svc.cluster.local, DNS:localhost, IP Address:127.0.0.1'
        'manifesto-service' = 'DNS:manifesto-service, DNS:manifesto, DNS:manifesto.aiforall-local-full.svc.cluster.local, DNS:localhost, IP Address:127.0.0.1'
    }
    if (-not $expectedByRole.ContainsKey($Name)) { throw "Unsupported workload role: $Name." }
    $expected = $expectedByRole[$Name]
    $usage = if ($Name -eq 'hive-address') {
        'TLS Web Client Authentication'
    } else {
        'TLS Web Server Authentication, TLS Web Client Authentication'
    }
    if ($san.Count -ne 2 -or $san[1].Trim() -cne $expected -or $eku.Count -ne 2 -or $eku[1].Trim() -cne $usage) {
        throw "Unexpected workload SAN or purpose: $Name."
    }
    $dates = @(Invoke-OpenSsl x509 -in $Cert -noout -dateopt iso_8601 -dates)
    if ($dates.Count -ne 2) { throw "Missing workload certificate dates: $Name." }
    $culture = [Globalization.CultureInfo]::InvariantCulture
    $style = [Globalization.DateTimeStyles]::AssumeUniversal
    $before = [DateTimeOffset]::ParseExact($dates[0], "'notBefore='yyyy-MM-dd HH:mm:ss'Z'", $culture, $style).ToUnixTimeSeconds()
    $after = [DateTimeOffset]::ParseExact($dates[1], "'notAfter='yyyy-MM-dd HH:mm:ss'Z'", $culture, $style).ToUnixTimeSeconds()
    $now = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
    $duration = $after - $before
    if ($before -gt $now -or $duration -le 0) { throw "Invalid workload interval: $Name." }
    # An expired leaf must still authenticate under this CA before explicit
    # renewal. It is never eligible for reuse or publication.
    $at = if ($now -ge $after) { $before } else { $now }
    $verify = @('verify', '-CAfile', "$Ca.crt", '-no-CApath', '-no-CAstore', '-attime', $at, '-verify_hostname', $Name)
    Invoke-OpenSsl @verify -purpose sslclient $Cert | Out-Null
    if ($Name -ne 'hive-address') { Invoke-OpenSsl @verify -purpose sslserver $Cert | Out-Null }
    return @{
        Start = $before
        Duration = $duration
        Fresh = $duration -le 3600 -and $now -lt ($before + [Math]::Floor($duration / 2))
    }
}

function New-WorkloadCertificate([string]$Name, [string]$Key, [string]$Ca, [string]$Stage) {
    # Keep OpenSSL 3.0's required CA index and serial-named copies private.
    # The existing gateway profile stays in local-full-certificates.cnf.
    $issuer = Join-Path $Stage 'issuer.cnf'
    @'
[ca]
default_ca = issuer
[issuer]
database = index
new_certs_dir = .
rand_serial = yes
default_md = sha256
policy = subject
[subject]
commonName = supplied
[mesh/hive-address]
basicConstraints = critical,CA:FALSE
subjectAltName = DNS:hive-address
keyUsage = critical,digitalSignature
extendedKeyUsage = clientAuth
'@ | Set-Content -LiteralPath $issuer -Encoding Ascii
    $extension = if ($Name -eq 'hive-address') { $issuer } else { $configuration }
    Push-Location -LiteralPath $Stage
    try {
        [IO.File]::WriteAllText((Join-Path $Stage 'index'), '')
        $request = Join-Path $Stage 'leaf.csr'
        $output = Join-Path $Stage 'leaf.crt'
        Invoke-OpenSsl req -new -key $Key -out $request -subj "/CN=$Name" -config $configuration | Out-Null
        $start = [DateTimeOffset]::UtcNow
        $culture = [Globalization.CultureInfo]::InvariantCulture
        $before = $start.ToString("yyyyMMddHHmmss'Z'", $culture)
        $after = $start.AddHours(1).ToString("yyyyMMddHHmmss'Z'", $culture)
        Invoke-OpenSsl ca -batch -notext -rand_serial -config $issuer -cert "$Ca.crt" -keyfile "$Ca.key" `
            -in $request -out $output -startdate $before -enddate $after -extfile $extension -extensions "mesh/$Name" | Out-Null
        return $start.ToUnixTimeSeconds()
    } finally { Pop-Location }
}

function Prepare-WorkloadPair([string]$Name, [string]$Base) {
    $ca = Join-Path $Directory 'mesh/ca'
    $stage = "$Base.issuer"
    # Exclusive creation: never adopt another writer's staging directory.
    $null = New-Item -ItemType Directory -Path $stage -ErrorAction Stop
    try {
        Set-KindPrivatePath $stage -Folder
        $key = "$Base.key"
        $cert = "$Base.crt"
        $existing = Test-Path -LiteralPath $cert
        if ($existing -xor (Test-Path -LiteralPath $key)) {
            throw "Incomplete workload pair: $Name. No overwrite."
        }
        if ($existing) {
            foreach ($path in @($key, $cert)) {
                $file = Get-Item -LiteralPath $path -Force
                if ($file.PSIsContainer -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
                    throw "Unexpected workload path: $Name."
                }
            }
            $current = Get-WorkloadWindow $Name $cert $key $ca
            if ($current.Fresh) { return }
            if (-not $RenewWorkloadLeaves) { throw "$Name requires explicit renewal (-RenewWorkloadLeaves)." }
        } else {
            $key = Join-Path $stage 'leaf.key'
            Invoke-OpenSsl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:2048 -out $key | Out-Null
            Set-KindPrivatePath $key
        }
        $issued = New-WorkloadCertificate $Name $key $ca $stage
        $candidate = Join-Path $stage 'leaf.crt'
        $window = Get-WorkloadWindow $Name $candidate $key $ca
        if (-not $window.Fresh -or $window.Duration -ne 3600 -or $window.Start -ne $issued) {
            throw "Unexpected issued workload lifetime: $Name."
        }
        if ($existing) {
            [IO.File]::Replace($candidate, $cert, (Join-Path $stage 'previous.crt'))
        } else {
            [IO.File]::Move($key, "$Base.key")
            Set-KindPrivatePath "$Base.key"
            [IO.File]::Move($candidate, $cert)
        }
    } finally {
        Remove-Item -LiteralPath $stage -Recurse -Force
    }
}

function Prepare-Pair([string]$Folder, [string]$Name, [string]$Section, [string]$Authority = '', [switch]$Client) {
    $base = Join-Path (Join-Path $Directory $Folder) $Name
    $shortLivedWorkloads = @('envoy-mesh', 'hive-address', 'iam-service', 'hive-service',
                             'telegraph-service', 'manifesto-service', 'ext-authz')
    if ($Folder -eq 'mesh' -and $Name -in $shortLivedWorkloads) {
        Prepare-WorkloadPair $Name $base
        return
    }
    $key = "$base.key"
    $cert = "$base.crt"
    if ((Test-Path -LiteralPath $key) -xor (Test-Path -LiteralPath $cert)) {
        throw "Incomplete certificate/key pair: $Folder/$Name. Restore or explicitly dispose it; no overwrite."
    }
    if (-not (Test-Path -LiteralPath $cert)) {
        Invoke-OpenSsl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:2048 -out $key | Out-Null
        Set-KindPrivatePath $key
        if (-not $Authority) {
            Invoke-OpenSsl req -new -x509 -key $key -out $cert -days 3650 -subj "/CN=aiforall-local-$Folder-ca" -config $configuration -extensions authority | Out-Null
        } else {
            $ca = Join-Path (Join-Path $Directory $Authority) 'ca'
            Invoke-OpenSsl req -new -key $key -out "$base.csr" -subj "/CN=$Name" -config $configuration | Out-Null
            $serial = Invoke-OpenSsl rand -hex 16
            Invoke-OpenSsl x509 -req -in "$base.csr" -CA "$ca.crt" -CAkey "$ca.key" -set_serial "0x$serial" -out $cert -days 365 -extfile $configuration -extensions $Section | Out-Null
            Remove-Item -LiteralPath "$base.csr"
        }
    }
    Assert-KeyPair $key $cert "$Folder/$Name"
    if ($Authority -eq 'mesh') {
        $san = @(Invoke-OpenSsl x509 -in $cert -noout -ext subjectAltName) -join ','
        foreach ($reserved in @('envoy-mesh', 'envoy-mesh.aiforall-local-full.svc.cluster.local', 'hive-address',
                                'iam-service', 'hive-service', 'telegraph-service', 'manifesto-service', 'ext-authz')) {
            if ($san -imatch "(^|[,\s])DNS:$([regex]::Escape($reserved))([,\s]|$)") {
                throw "Reserved workload SAN in ${Folder}/${Name}: $reserved."
            }
        }
    }
    Invoke-OpenSsl x509 -in $cert -noout -checkend 86400 | Out-Null
    $caCert = if ($Authority) { Join-Path (Join-Path $Directory $Authority) 'ca.crt' } else { $cert }
    Invoke-OpenSsl verify -CAfile $caCert $cert | Out-Null
    if ($Authority) {
        $dns = if ($Folder -eq 'workload') { 'lazaret' } else { $Name }
        Invoke-OpenSsl verify -CAfile $caCert -verify_hostname $dns -purpose sslserver $cert | Out-Null
        if ($Client) { Invoke-OpenSsl verify -CAfile $caCert -purpose sslclient $cert | Out-Null }
    }
}

foreach ($folder in @($Directory, (Join-Path $Directory 'mesh'), (Join-Path $Directory 'workload'))) {
    $null = New-Item -ItemType Directory -Force -Path $folder
    Set-KindPrivatePath $folder -Folder
}
Prepare-Pair mesh ca authority
Prepare-Pair workload ca authority
$transportPublic = (Invoke-OpenSsl pkey -in (Join-Path $Directory 'mesh/ca.key') -pubout) -join "`n"
$workloadPublic = (Invoke-OpenSsl pkey -in (Join-Path $Directory 'workload/ca.key') -pubout) -join "`n"
if ($transportPublic -ceq $workloadPublic) { throw 'Transport and workload authorities must differ.' }
foreach ($name in @('iam-service', 'hive-service', 'telegraph-service', 'manifesto-service',
                    'envoy-mesh', 'ext-authz', 'mesh-client')) {
    Prepare-Pair mesh $name "mesh/$name" mesh -Client
}
if ($IncludeHiveAddress) { Prepare-Pair mesh hive-address mesh/hive-address mesh -Client }
foreach ($name in @('postgres', 'redis', 'openfga', 'localstack', 'zot')) {
    Prepare-Pair mesh $name "mesh/$name" mesh
}
foreach ($name in @('openbao', 'oauth-connect')) {
    Prepare-Pair mesh $name $name mesh
}
Prepare-Pair workload server workload/server workload
$localRoots = [IO.File]::ReadAllText((Join-Path $Directory 'mesh/ca.crt')) + "`n" +
    [IO.File]::ReadAllText((Join-Path $Directory 'workload/ca.crt'))
[IO.File]::WriteAllText((Join-Path $Directory 'ca-bundle.crt'), $localRoots, [Text.UTF8Encoding]::new($false))
Write-Output 'Local PKI ready: existing CA/key pairs reused; no implicit rotation.'
