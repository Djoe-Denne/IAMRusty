# Validate the exact private Envoy input locally. No YAML, JSON or parser
# diagnostics may reach Helm values, stdout or launcher diagnostics.
param([Parameter(Mandatory)][byte[]]$Bytes)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$OutputEncoding = [Text.UTF8Encoding]::new($false, $true)
$yq = & (Join-Path $PSScriptRoot 'kind-local-yq.ps1')

function Assert-Fields($Object, [string[]]$Names) {
    $actual = @($Object.PSObject.Properties.Name)
    if ($actual.Count -ne $Names.Count) { throw 'Unexpected fields' }
    foreach ($name in $Names) {
        if ($actual -cnotcontains $name) { throw 'Missing field' }
    }
}

function Assert-AcsBuffer($Entry) {
    $override = $Entry.typed_per_filter_config.'envoy.filters.http.buffer'
    Assert-Fields $override @('@type', 'buffer')
    Assert-Fields $override.buffer @('max_request_bytes')
    if ($override.'@type' -cne 'type.googleapis.com/envoy.extensions.filters.http.buffer.v3.BufferPerRoute' -or
        $override.buffer.max_request_bytes -ne 524288) { throw 'Invalid ACS budget' }
    Assert-Fields $Entry.route @('cluster')
    Assert-Fields $Entry.match @('path', 'headers')
    if ($Entry.route.cluster -cne 'work-connect' -or $Entry.match.headers.Count -ne 1 -or
        $Entry.match.path -cnotmatch '\A/work-connect/([a-z]{1,50})/acs\z' -or
        ($env:KIND_LOCAL_SAML_SLUGS -split ',') -cnotcontains $Matches[1]) { throw 'Unknown ACS' }
    $method = $Entry.match.headers[0]
    Assert-Fields $method @('name', 'string_match')
    Assert-Fields $method.string_match @('exact')
    if ($method.name -cne ':method' -or $method.string_match.exact -cne 'POST') { throw 'Invalid ACS method' }
}

function Assert-IngressManager($Manager) {
    $script:rule = 'http-protocol'
    if ($Manager.'@type' -cne 'type.googleapis.com/envoy.extensions.filters.network.http_connection_manager.v3.HttpConnectionManager' -or
        $Manager.common_http_protocol_options.headers_with_underscores_action -cne 'REJECT_REQUEST') {
        throw 'HTTP protocol policy'
    }
    $script:rule = 'request-timeout'
    if ($Manager.request_timeout -cne '15s') { throw 'Request timeout' }
    $script:rule = 'stream-idle-timeout'
    if ($Manager.stream_idle_timeout -cne '30s') { throw 'Stream timeout' }
    $script:rule = 'request-buffer'
    $buffer = $Manager.http_filters[0]
    if ($buffer.name -cne 'envoy.filters.http.buffer' -or
        $buffer.typed_config.'@type' -cne 'type.googleapis.com/envoy.extensions.filters.http.buffer.v3.Buffer' -or
        $buffer.typed_config.max_request_bytes -ne 16384 -or $buffer.PSObject.Properties['disabled']) {
        throw 'Request buffer policy'
    }
    $script:rule = 'virtual-host'
    $config = $Manager.route_config
    if ($config.ignore_port_in_host_matching -isnot [bool] -or -not $config.ignore_port_in_host_matching -or
        $config.virtual_hosts.Count -ne 1) { throw 'Virtual host policy' }
    $vhost = $config.virtual_hosts[0]
    $script:rule = 'authority'
    $allowed = @('localhost', '127.0.0.1', 'envoy-mesh', 'envoy-mesh.aiforall-local-full.svc.cluster.local')
    if ($vhost.domains -cnotcontains '127.0.0.1' -or $vhost.domains -cnotcontains 'envoy-mesh') {
        throw 'Missing local endpoint or readiness authority'
    }
    foreach ($domain in $vhost.domains) {
        if ($allowed -cnotcontains $domain) { throw 'Unknown authority' }
    }
    $script:rule = 'host-buffer'
    if ($vhost.PSObject.Properties['typed_per_filter_config'] -and
        $vhost.typed_per_filter_config.PSObject.Properties['envoy.filters.http.buffer']) {
        throw 'Virtual host override'
    }
    foreach ($entry in $vhost.routes) {
        $script:rule = 'route-buffer'
        if ($entry.PSObject.Properties['typed_per_filter_config'] -and
            $entry.typed_per_filter_config.PSObject.Properties['envoy.filters.http.buffer']) {
            Assert-AcsBuffer $entry
        }
        if ($entry.PSObject.Properties['route']) {
            $script:rule = 'route-idle-timeout'
            if ($entry.route.PSObject.Properties['idle_timeout']) { throw 'Unexpected idle timeout override' }
            $script:rule = 'weighted-clusters'
            if ($entry.route.PSObject.Properties['weighted_clusters']) {
                throw 'Weighted clusters are outside the local profile'
            }
        }
    }
}

try {
    $script:rule = 'document'
    $yaml = $OutputEncoding.GetString($Bytes)
    $documents = @($yaml | & $yq eval --security-disable-env-ops --security-disable-file-ops -o=json -I=0 '.' - 2>$null)
    if ($LASTEXITCODE -ne 0 -or $documents.Count -ne 1) { throw 'Invalid document' }
    $config = ConvertFrom-Json -InputObject $documents[0] -ErrorAction Stop
    $script:rule = 'listener'
    if ($config.PSObject.Properties['dynamic_resources'] -or $config.static_resources.listeners.Count -ne 1) {
        throw 'Static listener required'
    }
    $listener = $config.static_resources.listeners[0]
    $script:rule = 'filter-chain'
    if ($listener.PSObject.Properties['default_filter_chain'] -or $listener.filter_chains.Count -ne 1) {
        throw 'One local filter chain required'
    }
    $filters = $listener.filter_chains[0].filters
    $script:rule = 'http-manager'
    if ($filters.Count -ne 1 -or $filters[0].name -cne 'envoy.filters.network.http_connection_manager') {
        throw 'HTTP listener required'
    }
    Assert-IngressManager $filters[0].typed_config
} catch {
    # The stage is a constant from this script. Never include a parser error,
    # request value, host, route, or other private input in the diagnostic.
    throw "Envoy ingress policy rejected the configuration: $script:rule."
}
