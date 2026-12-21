# Validate the exact private Envoy input locally. No YAML, JSON or parser
# diagnostics may reach Helm values, stdout or launcher diagnostics.
param([Parameter(Mandatory)][byte[]]$Bytes)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$OutputEncoding = [Text.UTF8Encoding]::new($false, $true)
$yq = if ($env:AIFORALL_YQ) { $env:AIFORALL_YQ } else { (Get-Command yq.exe -CommandType Application).Source }
$digest = 'a9d709afb70d6ac5dc1a4e710560158c856b62041ca2759aa7fdb2b1f8929878'
if (-not [IO.Path]::IsPathRooted($yq) -or (Get-FileHash -LiteralPath $yq -Algorithm SHA256).Hash -ne $digest) {
    throw 'The verified Windows amd64 release of yq v4.55.1 is required for local ingress validation.'
}

function Assert-IngressManager($Manager) {
    if ($Manager.'@type' -cne 'type.googleapis.com/envoy.extensions.filters.network.http_connection_manager.v3.HttpConnectionManager' -or
        $Manager.common_http_protocol_options.headers_with_underscores_action -cne 'REJECT_REQUEST' -or
        $Manager.request_timeout -cne '15s' -or $Manager.stream_idle_timeout -cne '30s') {
        throw 'HTTP protocol policy'
    }
    $buffer = $Manager.http_filters[0]
    if ($buffer.name -cne 'envoy.filters.http.buffer' -or
        $buffer.typed_config.'@type' -cne 'type.googleapis.com/envoy.extensions.filters.http.buffer.v3.Buffer' -or
        $buffer.typed_config.max_request_bytes -ne 16384 -or $buffer.PSObject.Properties['disabled']) {
        throw 'Request buffer policy'
    }
    $config = $Manager.route_config
    if ($config.ignore_port_in_host_matching -isnot [bool] -or -not $config.ignore_port_in_host_matching -or
        $config.virtual_hosts.Count -ne 1) { throw 'Virtual host policy' }
    $vhost = $config.virtual_hosts[0]
    $allowed = @('localhost', '127.0.0.1', 'envoy-mesh', 'envoy-mesh.aiforall-local-full.svc.cluster.local')
    if ($vhost.domains -cnotcontains '127.0.0.1' -or $vhost.domains -cnotcontains 'envoy-mesh') {
        throw 'Missing local endpoint or readiness authority'
    }
    foreach ($domain in $vhost.domains) {
        if ($allowed -cnotcontains $domain) { throw 'Unknown authority' }
    }
    foreach ($entry in @($vhost) + $vhost.routes) {
        if ($entry.PSObject.Properties['typed_per_filter_config'] -and
            $entry.typed_per_filter_config.PSObject.Properties['envoy.filters.http.buffer']) {
            throw 'Unexpected request buffer override'
        }
        if ($entry.PSObject.Properties['route']) {
            if ($entry.route.PSObject.Properties['idle_timeout']) { throw 'Unexpected idle timeout override' }
            if ($entry.route.PSObject.Properties['weighted_clusters']) {
                throw 'Weighted clusters are outside the local profile'
            }
        }
    }
}

try {
    $yaml = $OutputEncoding.GetString($Bytes)
    $documents = @($yaml | & $yq eval --security-disable-env-ops --security-disable-file-ops -o=json -I=0 '.' - 2>$null)
    if ($LASTEXITCODE -ne 0 -or $documents.Count -ne 1) { throw 'Invalid document' }
    $config = ConvertFrom-Json -InputObject $documents[0] -ErrorAction Stop
    if ($config.PSObject.Properties['dynamic_resources'] -or $config.static_resources.listeners.Count -ne 1) {
        throw 'Static listener required'
    }
    $listener = $config.static_resources.listeners[0]
    if ($listener.PSObject.Properties['default_filter_chain'] -or $listener.filter_chains.Count -ne 1) {
        throw 'One local filter chain required'
    }
    $filters = $listener.filter_chains[0].filters
    if ($filters.Count -ne 1 -or $filters[0].name -cne 'envoy.filters.network.http_connection_manager') {
        throw 'HTTP listener required'
    }
    Assert-IngressManager $filters[0].typed_config
} catch {
    throw 'Envoy ingress policy rejected the configuration.'
}
