# Resolve a verified decoder without any downloads or machine-wide changes.
# -Pin copies an already verified binary into this checkout's ignored tools.
param([switch]$Pin)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$version = 'v4.55.1'
# yq_windows_amd64.exe from https://github.com/mikefarah/yq/releases/tag/v4.55.1
$digest = 'a9d709afb70d6ac5dc1a4e710560158c856b62041ca2759aa7fdb2b1f8929878'
$directory = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot "../../.tmp/tools/yq/$version/windows_amd64"))
$pinned = Join-Path $directory 'yq.exe'

function Assert-Decoder([string]$Path) {
    if (-not $Path -or -not [IO.Path]::IsPathRooted($Path) -or
        -not (Test-Path -LiteralPath $Path -PathType Leaf) -or
        (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash -ne $digest) {
        throw "Expected yq $version (Windows x64) with its published SHA-256. See ops/deploy/kind-minimal.md."
    }
}

$candidate = if ($env:AIFORALL_YQ) {
    $env:AIFORALL_YQ
} elseif (Test-Path -LiteralPath $pinned -PathType Leaf) {
    $pinned
} else {
    $command = Get-Command yq.exe -CommandType Application -ErrorAction SilentlyContinue
    if ($command) { $command.Source }
}
Assert-Decoder $candidate
if ($Pin) {
    if (-not (Test-Path -LiteralPath $pinned)) {
        $null = [IO.Directory]::CreateDirectory($directory)
        [IO.File]::Copy($candidate, $pinned, $false)
    }
    Assert-Decoder $pinned
    return $pinned
}
return $candidate
