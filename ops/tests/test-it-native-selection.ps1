#Requires -Version 5.1
# Pure PowerShell/AST checks: no Cargo executable, Docker, Kind or fixtures.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$path = Join-Path $PSScriptRoot 'it-native.ps1'
$tokens = $null
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile($path, [ref]$tokens, [ref]$errors)
if ($errors.Count) { throw 'IT launcher parse failed' }
$resolver = $ast.Find({ param($node)
    $node -is [Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq 'Resolve-ItTestBinary'
}, $true)
if ($null -eq $resolver) { throw 'Missing named selection resolver' }
. ([scriptblock]::Create($resolver.Extent.Text))
$names = @(
    'apparatus_p3_t4_gateway', 'apparatus_p3_t5_consent',
    'apparatus_p1_t1_migration', 'apparatus_p2_t2_migration', 'apparatus_p3_t2_migration',
    'apparatus_p2_t4_resume', 'apparatus_p2_t7_cleanup', 'transaction_readiness_tests',
    'runtime_writer_postgres', 'coverage90_member_persistence', 'apparatus_p1_t6_http',
    'project_visibility_acl_api_tests'
)
foreach ($name in $names) {
    if ((Resolve-ItTestBinary -Suites @('manifesto') -Binary $name) -cne $name) { throw 'Valid named selection rejected' }
    foreach ($badName in @($name.ToUpperInvariant(), (' ' + $name), ($name + ' '), ('tests/' + $name + '.rs'), ($name + '; anything'))) {
        try { $null = Resolve-ItTestBinary -Suites @('manifesto') -Binary $badName; throw 'unexpected-accept' }
        catch { if ($_.Exception.Message -eq 'unexpected-accept') { throw 'Non-exact Manifesto binary accepted' } }
    }
    foreach ($badSuites in @(@('iam'), @('Manifesto'), @('manifesto','manifesto'), @('manifesto','hive'))) {
        try { $null = Resolve-ItTestBinary -Suites $badSuites -Binary $name; throw 'unexpected-accept' }
        catch { if ($_.Exception.Message -eq 'unexpected-accept') { throw 'Cross-suite Manifesto selection accepted' } }
    }
}
$hiveBinaries = @('invitation_api_tests', 'coverage90_invitation_transitions', 'coverage90_member_roles', 'organization_api_tests',
                  'organization_custody', 'sqs_event_routing_tests', 'hive_custody_scope')
foreach ($name in $hiveBinaries) {
    if ((Resolve-ItTestBinary -Suites @('hive') -Binary $name) -cne $name) { throw 'Valid exact Hive selection rejected' }
    foreach ($badName in @($name.ToUpperInvariant(), (' ' + $name), ($name + ' '), ('tests/' + $name + '.rs'), ($name + '; anything'))) {
        try { $null = Resolve-ItTestBinary -Suites @('hive') -Binary $badName; throw 'unexpected-accept' }
        catch { if ($_.Exception.Message -eq 'unexpected-accept') { throw 'Non-exact Hive binary accepted' } }
    }
    foreach ($badSuites in @(@('iam'), @('manifesto'), @('Hive'), @('hive','hive'), @('hive','manifesto'))) {
        # Both packages own a target with this exact name. The package check below
        # exercises each invocation, and mixed selections must still fail.
        if ($name -ceq 'sqs_event_routing_tests' -and ($badSuites -join ',') -ceq 'iam') { continue }
        try { $null = Resolve-ItTestBinary -Suites $badSuites -Binary $name; throw 'unexpected-accept' }
        catch { if ($_.Exception.Message -eq 'unexpected-accept') { throw 'Cross-suite Hive selection accepted' } }
    }
}
if ((Resolve-ItTestBinary -Suites @('lazaret') -Binary 'redis_tls') -cne 'redis_tls') {
    throw 'Valid exact Lazaret Redis TLS selection rejected'
}
foreach ($suites in @(@('iam'), @('manifesto'), @('Lazaret'), @('lazaret','iam'), @('lazaret','lazaret'))) {
    try { $null = Resolve-ItTestBinary -Suites $suites -Binary 'redis_tls'; throw 'unexpected-accept' }
    catch { if ($_.Exception.Message -eq 'unexpected-accept') { throw 'Cross-suite Redis TLS selection accepted' } }
}
foreach ($binary in @('REDIS_TLS', ' redis_tls', 'redis_tls ', 'redis_tls.exe', 'tests/redis_tls.rs', 'redis_tls; anything')) {
    try { $null = Resolve-ItTestBinary -Suites @('lazaret') -Binary $binary; throw 'unexpected-accept' }
    catch { if ($_.Exception.Message -eq 'unexpected-accept') { throw 'Non-exact Redis TLS selection accepted' } }
}
if ((Resolve-ItTestBinary -Suites @('work-connect') -Binary 'protocols') -cne 'protocols') {
    throw 'Valid WorkConnect protocol suite rejected'
}
foreach ($suites in @(@('iam'), @('work-connect','iam'), @('Work-Connect'))) {
    try { $null = Resolve-ItTestBinary -Suites $suites -Binary 'protocols'; throw 'unexpected-accept' }
    catch { if ($_.Exception.Message -eq 'unexpected-accept') { throw 'Cross-suite WorkConnect selection accepted' } }
}
$oauthBinary = 'browser_session'
$telegraphBinaries = @('outbox_runtime_tests', 'outbox_tests', 'profile_email_verification_event_test', 'password_reset_requested_event_test',
                       'user_signup_event_test', 'event_consumer_resilience_test')
foreach ($name in $telegraphBinaries) {
    if ((Resolve-ItTestBinary -Suites @('telegraph') -Binary $name) -cne $name) {
        throw 'Valid exact Telegraph selection rejected'
    }
    foreach ($badSuites in @(@('iam'), @('manifesto'), @('Telegraph'), @('telegraph','telegraph'), @('telegraph','hive'))) {
        try { $null = Resolve-ItTestBinary -Suites $badSuites -Binary $name; throw 'unexpected-accept' }
        catch { if ($_.Exception.Message -eq 'unexpected-accept') { throw 'Cross-suite Telegraph selection accepted' } }
    }
    foreach ($badName in @($name.ToUpperInvariant(), (' ' + $name), ($name + ' '), ('tests/' + $name + '.rs'), ($name + '; anything'))) {
        try { $null = Resolve-ItTestBinary -Suites @('telegraph') -Binary $badName; throw 'unexpected-accept' }
        catch { if ($_.Exception.Message -eq 'unexpected-accept') { throw 'Non-exact Telegraph binary accepted' } }
    }
}
if ((Resolve-ItTestBinary -Suites @('iam') -Binary $oauthBinary) -cne $oauthBinary) { throw 'Valid IAM OAuth selection rejected' }
$iamBinaries = @(
    $oauthBinary, 'auth_transactions_postgres', 'oauth_cleanup_lifecycle',
    'auth_totp', 'auth_password_authority',
    'auth_email_password', 'auth_complete_registration', 'auth_resend_verification',
    'auth_password_reset', 'browser_recovery_race', 'jwks', 'sqs_event_routing_tests',
    'user', 'internal_provider_token', 'password_reset_cooldown',
    'verified_idp_https', 'organization_account_guard', 'work_connection_writer',
    'app_cleanup_supervision', 'request_trace_redaction', 'signing_epoch_writer',
    'profile_email_verification'
)
foreach ($name in $iamBinaries) {
    if ((Resolve-ItTestBinary -Suites @('iam') -Binary $name) -cne $name) { throw 'Valid exact IAM selection rejected' }
    foreach ($suiteName in @('manifesto', 'hive', 'telegraph', 'lazaret', 'IAM')) {
        if ($name -ceq 'sqs_event_routing_tests' -and $suiteName -ceq 'hive') { continue }
        try { $null = Resolve-ItTestBinary -Suites @($suiteName) -Binary $name; throw 'unexpected-accept' }
        catch { if ($_.Exception.Message -eq 'unexpected-accept') { throw 'Cross-suite IAM selection accepted' } }
    }
    foreach ($badName in @($name.ToUpperInvariant(), (' ' + $name), ($name + ' '), ('tests/' + $name + '.rs'), ($name + '; anything'))) {
        try { $null = Resolve-ItTestBinary -Suites @('iam') -Binary $badName; throw 'unexpected-accept' }
        catch { if ($_.Exception.Message -eq 'unexpected-accept') { throw 'Non-exact IAM binary accepted' } }
    }
    foreach ($badSuites in @(@('iam', 'iam'), @('iam', 'hive'))) {
        try { $null = Resolve-ItTestBinary -Suites $badSuites -Binary $name; throw 'unexpected-accept' }
        catch { if ($_.Exception.Message -eq 'unexpected-accept') { throw 'Multiple suites accepted' } }
    }
}
foreach ($suites in @(@('manifesto'), @('iam'), @('iam', 'hive'))) {
    if ((Resolve-ItTestBinary -Suites $suites -Binary '') -ne '') { throw 'Default suite selection changed' }
}
foreach ($case in @(
    @{suite=@('iam'); binary=$names[0]}, @{suite=@('manifesto','hive'); binary=$names[0]},
    @{suite=@(); binary=$names[0]}, @{suite=@('manifesto'); binary='unknown'},
    @{suite=@('manifesto'); binary=' apparatus_p3_t4_gateway'},
    @{suite=@('manifesto'); binary='apparatus_p3_t4_gateway '},
    @{suite=@('manifesto'); binary='APPARATUS_P3_T4_GATEWAY'},
    @{suite=@('manifesto'); binary='--jobs=1'}, @{suite=@('manifesto'); binary='-j 1'},
    @{suite=@('manifesto'); binary='apparatus_p3_t4_gateway; anything'},
    @{suite=@('manifesto'); binary=$oauthBinary}, @{suite=@('hive'); binary=$oauthBinary},
    @{suite=@('telegraph'); binary=$oauthBinary}, @{suite=@('lazaret'); binary=$oauthBinary},
    @{suite=@('IAM'); binary=$oauthBinary}, @{suite=@('iam','iam'); binary=$oauthBinary},
    @{suite=@('iam','hive'); binary=$oauthBinary}, @{suite=@(); binary=$oauthBinary},
    @{suite=@('iam'); binary='OAUTH_BROWSER_TRANSACTIONS'},
    @{suite=@('iam'); binary=' oauth_browser_transactions'},
    @{suite=@('iam'); binary='oauth_browser_transactions '},
    @{suite=@('iam'); binary='oauth_browser_transactions.exe'},
    @{suite=@('iam'); binary='tests/oauth_browser_transactions.rs'},
    @{suite=@('iam'); binary='--jobs=1'}, @{suite=@('iam'); binary='-j 1'},
    @{suite=@('iam'); binary='oauth_browser_transactions; anything'},
    @{suite=@('iam'); binary='token'},
    @{suite=@('iam'); binary='signup_sqs'}, @{suite=@('iam'); binary='signup_kafka'}
)) {
    $rejected = $false
    try { $null = Resolve-ItTestBinary -Suites $case.suite -Binary $case.binary } catch { $rejected = $true }
    if (-not $rejected) { throw 'Invalid named selection accepted' }
}
if ($ast.Extent.Text.IndexOf('$testBinary = Resolve-ItTestBinary') -gt $ast.Extent.Text.IndexOf('Get-Command cargo')) {
    throw 'Named selection must be validated before any runtime preflight'
}
foreach ($probe in @('Get-Command docker', '$observer = Start-Job')) {
    if ($ast.Extent.Text.IndexOf('$testBinary = Resolve-ItTestBinary') -gt $ast.Extent.Text.IndexOf($probe)) {
        throw 'Named selection validation must precede runtime or observer'
    }
}
$branch = $ast.Find({ param($node)
    $node -is [Management.Automation.Language.IfStatementAst] -and
    $node.Extent.Text.StartsWith('if ($IamOpenApi)') -and
    $node.Extent.Text.Contains('cargo @cargoArgs')
}, $true)
if ($null -eq $branch) { throw 'Missing actual Cargo selection branch' }
$providerSelection = $ast.Find({ param($node)
    $node -is [Management.Automation.Language.AssignmentStatementAst] -and
    $node.Left.Extent.Text -ceq '$usesTransit'
}, $true)
if ($null -eq $providerSelection) { throw 'Missing Transit fixture preflight selection' }
function cargo {
    $script:seen = @($args)
    for ($i = 0; $i -lt $script:simulatedPasses; $i++) {
        'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 15 filtered out; finished in 0.01s'
    }
}
$script:simulatedPasses = 0
$packages = @{manifesto='manifesto-service'; iam='iam-service'; hive='hive-service'; lazaret='lazaret-service'; telegraph='telegraph-service'}
$IamOpenApi = $false
foreach ($selected in @('manifesto', 'iam', 'hive', 'lazaret', 'telegraph')) {
    $selections = if ($selected -eq 'iam') { @('') + $iamBinaries }
                  elseif ($selected -eq 'hive') { @('') + $hiveBinaries }
                  elseif ($selected -eq 'lazaret') { @('', 'redis_tls') }
                  elseif ($selected -eq 'telegraph') { @('') + $telegraphBinaries }
                  else { @('') + $names }
    foreach ($testBinary in $selections) {
        $script:seen = @()
        . ([scriptblock]::Create($providerSelection.Extent.Text))
        . ([scriptblock]::Create($branch.Extent.Text))
        $expected = if ($testBinary -cin @('organization_custody', 'auth_password_authority')) {
                        @('test','--locked','-p',$packages[$selected],'--test',$testBinary,'--','--include-ignored','--nocapture')
                    }
                    elseif ($testBinary -ceq 'hive_custody_scope') {
                        @('test','--locked','-p','hive-infra','--lib',
                          'custody::tests::scoped::scoped_writer_reuses_one_connection_without_carrying_a_tenant',
                          '--','--ignored','--exact')
                    }
                    elseif ($testBinary) { @('test','--locked','-p',$packages[$selected],'--test',$testBinary) }
                    else { @('test','-p',$packages[$selected],'--tests') }
        if (($script:seen -join '|') -cne ($expected -join '|')) { throw 'Actual Cargo arguments do not match the closed selection' }
    }
}
$scopeVerdict = $ast.Find({ param($node)
    $node -is [Management.Automation.Language.IfStatementAst] -and
    $node.Extent.Text.StartsWith('if ($testBinary -ceq ''hive_custody_scope'' -and')
}, $true)
if ($null -eq $scopeVerdict) { throw 'Missing Hive scope exact-result guard' }
$selected = 'hive'
$testBinary = 'hive_custody_scope'
foreach ($count in @(0, 1, 2)) {
    $script:simulatedPasses = $count
    . ([scriptblock]::Create($providerSelection.Extent.Text))
    . ([scriptblock]::Create($branch.Extent.Text)) | Out-Null
    $refused = $false
    try { . ([scriptblock]::Create($scopeVerdict.Extent.Text)) } catch {
        if (-not $_.Exception.Message.Contains('must execute and pass exactly once')) { throw }
        $refused = $true
    }
    if ($refused -ne ($count -ne 1)) { throw "Incorrect verdict for $count Hive scope results" }
}
$script:simulatedPasses = 0
$IamOpenApi = $true
$script:seen = @()
. ([scriptblock]::Create($branch.Extent.Text))
if (($script:seen -join '|') -cne 'test|--locked|-p|iam-service|--test|auth_password_reset|iam_openapi_contract|--|--ignored|--exact') {
    throw 'OpenAPI selection must execute exactly the opt-in IAM test'
}

$oldPython = $env:AIFORALL_SCHEMATHESIS_PYTHON
try {
    $env:AIFORALL_SCHEMATHESIS_PYTHON = $null
    foreach ($case in @(
        @{suite=@('iam','hive'); binary=''; message='requires -Suite iam without -TestBinary'},
        @{suite=@('iam'); binary=$oauthBinary; message='requires -Suite iam without -TestBinary'},
        @{suite=@('iam'); binary=''; message='Set AIFORALL_SCHEMATHESIS_PYTHON'}
    )) {
        try {
            & $path -Suite $case.suite -TestBinary $case.binary -IamOpenApi
            throw 'Invalid OpenAPI selection accepted'
        } catch {
            if (-not $_.Exception.Message.Contains($case.message)) { throw }
        }
    }
} finally {
    $env:AIFORALL_SCHEMATHESIS_PYTHON = $oldPython
}
Write-Host 'PASS: exact named suite selections, default compatibility, IAM OpenAPI opt-in and refusals; no runtime executed'
