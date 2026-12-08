# Start the configured browser lab and keep its two loopback endpoints open.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$context = 'kind-aiforall-local-full'
$namespace = 'aiforall-local-full'
$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../..'))
$profile = Join-Path $env:LOCALAPPDATA 'AIForAll/kind-local-browser.json'

# The optional machine-local profile contains paths only. Explicit process
# environment settings take precedence and keep existing operator usage working.
if (Test-Path -LiteralPath $profile -PathType Leaf) {
    try { $inputs = ConvertFrom-Json ([IO.File]::ReadAllText($profile)) }
    catch { throw 'Invalid local browser profile; expected a JSON object with absolute path values.' }
    foreach ($key in @('KIND_LOCAL_PRIVATE_DIR', 'KIND_LOCAL_BAO', 'KIND_LOCAL_OPENBAO_CA_FILE',
            'KIND_LOCAL_OPENBAO_UNSEAL_INPUT', 'AIFORALL_HELM', 'KIND_LOCAL_PUBLIC_VALUES')) {
        $property = $inputs.PSObject.Properties[$key]
        if ($property -and -not [Environment]::GetEnvironmentVariable($key)) {
            $value = $property.Value
            if ($value -isnot [string] -or -not [IO.Path]::IsPathRooted($value)) {
                throw "The local browser profile must supply an absolute path for $key."
            }
            [Environment]::SetEnvironmentVariable($key, $value)
        }
    }
}

foreach ($key in @('KIND_LOCAL_BAO', 'KIND_LOCAL_OPENBAO_CA_FILE', 'KIND_LOCAL_OPENBAO_UNSEAL_INPUT')) {
    $value = [Environment]::GetEnvironmentVariable($key)
    if (-not $value -or -not [IO.Path]::IsPathRooted($value) -or -not (Test-Path -LiteralPath $value -PathType Leaf)) {
        throw "Set $key to an existing absolute file in $profile or in the process environment."
    }
}
if ($env:DOCKER_HOST) { throw 'DOCKER_HOST override is not supported for the fixed local lab.' }

function Start-Forward([string]$Service, [string]$Ports) {
    $process = [Diagnostics.Process]::new()
    $process.StartInfo = [Diagnostics.ProcessStartInfo]::new('kubectl.exe',
        "--context $context --namespace $namespace port-forward --address 127.0.0.1 service/$Service $Ports")
    $process.StartInfo.UseShellExecute = $false
    $process.StartInfo.RedirectStandardOutput = $true
    $process.StartInfo.RedirectStandardError = $true
    $started = $false
    try {
        $started = $process.Start()
        $errors = $process.StandardError.ReadToEndAsync()
        $first = $process.StandardOutput.ReadLineAsync()
        if (-not $first.Wait(15000) -or $first.Result -notlike 'Forwarding from 127.0.0.1:*') {
            throw "Could not open the local $Service endpoint on port $($Ports.Split(':')[0])."
        }
        # Drain connection notifications while the endpoints are serving.
        $output = $process.StandardOutput.ReadToEndAsync()
        return @{ Process = $process; Output = $output; Errors = $errors }
    } catch {
        if ($started -and -not $process.HasExited) { $process.Kill(); $process.WaitForExit() }
        $process.Dispose()
        throw
    }
}

$forwards = @()
Push-Location $root
try {
    $previous = $ErrorActionPreference
    try { $ErrorActionPreference = 'Continue'; $desktop = & docker.exe desktop status 2>$null; $code = $LASTEXITCODE }
    finally { $ErrorActionPreference = $previous }
    if ($code -ne 0 -or ($desktop -join "`n") -notmatch '(?im)^\s*Status:?[ \t]+running[ \t]*$') {
        & docker.exe desktop start
        if ($LASTEXITCODE -ne 0) { throw 'Docker Desktop did not start.' }
    }
    & (Join-Path $PSScriptRoot 'kind-local-runtime.ps1') -Action start
    foreach ($name in @('web', 'iam', 'ext-authz', 'oauth-connect', 'telegraph', 'mailhog', 'envoy-mesh')) {
        $ready = & kubectl.exe --context $context --namespace $namespace get deployment $name `
            -o 'jsonpath={.status.readyReplicas}'
        if ($LASTEXITCODE -ne 0 -or ($ready -join '').Trim() -ne '1') {
            throw "The configured browser lab requires a ready $name deployment."
        }
    }

    $forwards += Start-Forward 'envoy-mesh' '18443:10000'
    $forwards += Start-Forward 'mailhog' '8025:8025'
    Write-Host 'oodhive: https://127.0.0.1:18443/signup'
    Write-Host 'Local mail: http://127.0.0.1:8025/'
    Write-Host 'Keep this command running during testing. Ctrl+C closes the two local endpoints.'
    while ($true) {
        foreach ($forward in $forwards) {
            if ($forward.Process.WaitForExit(500)) {
                throw 'A local endpoint stopped. Run just local-up again to reconnect.'
            }
        }
    }
} finally {
    foreach ($forward in $forwards) {
        if (-not $forward.Process.HasExited) { $forward.Process.Kill(); $forward.Process.WaitForExit() }
        $forward.Process.Dispose()
    }
    Pop-Location
}
