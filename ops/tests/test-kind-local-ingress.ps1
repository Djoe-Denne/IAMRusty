# Offline: no private files, cluster, Docker or credentials.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../..'))
$validator = Join-Path $root 'ops/deploy/kind-local-ingress.ps1'
$sample = [IO.File]::ReadAllText((Join-Path $root 'ops/deploy/mesh/envoy.yaml'))

function Check-Input([string]$Label, [string]$Config, [bool]$Expected) {
    $result = $true
    try {
        $output = @(& $validator -Bytes ([Text.Encoding]::UTF8.GetBytes($Config)))
    } catch {
        if ($_.Exception.Message -ne 'Envoy ingress policy rejected the configuration.') { throw }
        $result = $false
        $output = @()
    }
    if ($output.Count -or $result -ne $Expected) { throw "Unexpected ingress verdict: $Label" }
    Write-Output "PASS $Label"
}

Check-Input 'bounded ingress' $sample $true
Check-Input 'wildcard host' ($sample.Replace('"localhost"', '"*"')) $false
Check-Input 'missing readiness authority' ($sample.Replace('"envoy-mesh"', '"other.invalid"')) $false
Check-Input 'underscores' ($sample.Replace('REJECT_REQUEST', 'ALLOW')) $false
Check-Input 'unbounded request' ($sample.Replace('request_timeout: 15s', 'request_timeout: 0s')) $false
Check-Input 'unbounded idle' ($sample.Replace('stream_idle_timeout: 30s', 'stream_idle_timeout: 0s')) $false
foreach ($timeout in @('0s', '60s')) {
    $changed = $sample.Replace('cluster: web}', "cluster: web, idle_timeout: $timeout}")
    if ($changed -ceq $sample) { throw 'Fixture does not exercise a route idle timeout' }
    Check-Input "route idle override $timeout" $changed $false
}
Check-Input 'larger body' ($sample.Replace('16384', '16385')) $false
Check-Input 'missing filter' ($sample.Replace('envoy.filters.http.buffer', 'other')) $false
Check-Input 'disabled filter' ($sample.Replace('name: envoy.filters.http.buffer', "name: envoy.filters.http.buffer`n                    disabled: true")) $false
Check-Input 'route override' ($sample.Replace('envoy.filters.http.ext_authz:', 'envoy.filters.http.buffer:')) $false
Check-Input 'multiple documents' ($sample + "`n---`n" + $sample) $false
Check-Input 'invalid YAML' 'inert-private-marker: [' $false
