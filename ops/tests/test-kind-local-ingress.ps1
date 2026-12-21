# Offline: no private files, cluster, Docker or credentials.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../..'))
$validator = Join-Path $root 'ops/deploy/kind-local-ingress.ps1'
$sample = [IO.File]::ReadAllText((Join-Path $root 'ops/deploy/mesh/envoy.yaml'))

function Check-Input([string]$Label, [string]$Config, [bool]$Expected, [string]$Rule = '') {
    $result = $true
    try {
        $output = @(& $validator -Bytes ([Text.Encoding]::UTF8.GetBytes($Config)))
    } catch {
        $reason = $_.Exception.Message
        if ($reason -cnotmatch '^Envoy ingress policy rejected the configuration(\.|: [a-z-]+\.)$' -or
            ($Rule -and $reason -cne "Envoy ingress policy rejected the configuration: $Rule.")) {
            throw "Unexpected or unsafe diagnostic: $Label"
        }
        $result = $false
        $output = @()
    }
    if ($output.Count -or $result -ne $Expected) { throw "Unexpected ingress verdict: $Label" }
    Write-Output "PASS $Label"
}

Check-Input 'bounded ingress' $sample $true
Check-Input 'wildcard host' ($sample.Replace('"localhost"', '"*"')) $false 'authority'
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
Check-Input 'invalid YAML' 'inert-private-marker: [' $false 'document'

$acs = @'
                        - match:
                            path: /work-connect/lyra/acs
                            headers: [{name: ':method', string_match: {exact: POST}}]
                          route: {cluster: work-connect}
                          typed_per_filter_config:
                            envoy.filters.http.buffer:
                              "@type": type.googleapis.com/envoy.extensions.filters.http.buffer.v3.BufferPerRoute
                              buffer: {max_request_bytes: 524288}
'@
function With-Route([string]$Route) {
    return $sample.Replace('                      routes:', "                      routes:`n$Route")
}
$previous = $env:KIND_LOCAL_SAML_SLUGS
try {
    $env:KIND_LOCAL_SAML_SLUGS = $null
    Check-Input 'default has no exception' (With-Route $acs) $false 'route-buffer'
    $env:KIND_LOCAL_SAML_SLUGS = 'lyra,northwindsso'
    Check-Input 'explicit post ACS' (With-Route $acs) $true
    Check-Input 'other slug' (With-Route $acs.Replace('lyra', 'other')) $false 'route-buffer'
    Check-Input 'other verb' (With-Route $acs.Replace('POST', 'GET')) $false 'route-buffer'
    Check-Input 'other cluster' (With-Route $acs.Replace('cluster: work-connect', 'cluster: iam')) $false 'route-buffer'
    Check-Input 'broad path' (With-Route $acs.Replace('path:', 'prefix:')) $false 'route-buffer'
    Check-Input 'inverted match' (With-Route $acs.Replace("name: ':method'", "name: ':method', invert_match: true")) $false 'route-buffer'
    Check-Input 'private SCIM' (With-Route $acs.Replace('lyra/acs', 'scim/v2/Groups')) $false 'route-buffer'
    Check-Input 'excess ACS budget' (With-Route $acs.Replace('524288', '524289')) $false 'route-buffer'
    Check-Input 'disabled ACS buffer' (With-Route $acs.Replace('buffer: {max_request_bytes: 524288}', 'disabled: true')) $false 'route-buffer'
} finally {
    $env:KIND_LOCAL_SAML_SLUGS = $previous
}
